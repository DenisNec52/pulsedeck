//! Lavori in background della libreria: scansione cartelle e analisi BPM/key.
//!
//! Ogni thread apre la PROPRIA connessione `Library::open(db_path)`: una
//! connessione SQLite non può essere condivisa tra thread, mentre il file è
//! condiviso senza problemi. I risultati tornano alla UI tramite un canale.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use eframe::egui;
use crossbeam_channel::{unbounded, Receiver, Sender};
use pd_library::{Library, ScanReport};

pub enum JobMsg {
    ScanProgress { done: usize, total: usize },
    ScanDone(Result<ScanReport, String>),
    AnalysisProgress { done: usize, total: usize },
    #[allow(dead_code)] // id/bpm/key: oggi il pannello ricarica dal DB, restano per usi futuri
    Analyzed { id: i64, bpm: f32, key: Option<String> },
    AnalysisDone,
}

/// Azzera il flag "in corso" quando il thread termina, anche in caso di panic.
struct RunGuard(Arc<AtomicBool>);
impl Drop for RunGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub struct Jobs {
    tx: Sender<JobMsg>,
    rx: Receiver<JobMsg>,
    scanning: Arc<AtomicBool>,
    analyzing: Arc<AtomicBool>,
    cancel_scan: Arc<AtomicBool>,
    cancel_analysis: Arc<AtomicBool>,
}

impl Default for Jobs {
    fn default() -> Self {
        Self::new()
    }
}

impl Jobs {
    pub fn new() -> Self {
        let (tx, rx) = unbounded();
        Self {
            tx,
            rx,
            scanning: Arc::new(AtomicBool::new(false)),
            analyzing: Arc::new(AtomicBool::new(false)),
            cancel_scan: Arc::new(AtomicBool::new(false)),
            cancel_analysis: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn start_scan(&mut self, db_path: PathBuf, folder: PathBuf, ctx: egui::Context) {
        // swap: evita di avviare due scansioni insieme
        if self.scanning.swap(true, Ordering::SeqCst) {
            return;
        }
        self.cancel_scan.store(false, Ordering::SeqCst);
        let tx = self.tx.clone();
        let flag = self.scanning.clone();
        let cancel = self.cancel_scan.clone();
        std::thread::spawn(move || {
            let _guard = RunGuard(flag);
            let send = |m: JobMsg| {
                let _ = tx.send(m);
                ctx.request_repaint();
            };
            let res = (|| -> Result<ScanReport, String> {
                let mut lib = Library::open(&db_path).map_err(|e| e.to_string())?;
                let mut last = 0usize;
                let mut progress = |done: usize, total: usize| {
                    // limita i messaggi: uno ogni 10 file (e l'ultimo)
                    if done == total || done >= last + 10 || done == 0 {
                        last = done;
                        send(JobMsg::ScanProgress { done, total });
                    }
                };
                lib.scan_folder(&folder, &mut progress, &cancel).map_err(|e| e.to_string())
            })();
            send(JobMsg::ScanDone(res));
        });
    }

    pub fn start_analysis(&mut self, db_path: PathBuf, tracks: Vec<(i64, PathBuf)>, ctx: egui::Context) {
        if tracks.is_empty() || self.analyzing.swap(true, Ordering::SeqCst) {
            return;
        }
        self.cancel_analysis.store(false, Ordering::SeqCst);
        let tx = self.tx.clone();
        let flag = self.analyzing.clone();
        let cancel = self.cancel_analysis.clone();
        std::thread::spawn(move || {
            let _guard = RunGuard(flag);
            let send = |m: JobMsg| {
                let _ = tx.send(m);
                ctx.request_repaint();
            };
            if let Ok(mut lib) = Library::open(&db_path) {
                let total = tracks.len();
                for (i, (id, path)) in tracks.iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    // Un decoder difettoso non deve far morire il thread.
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        if let Some(a) = pd_analysis::cache::load(path) {
                            return Some(a);
                        }
                        let track = pd_analysis::decode_file(path).ok()?;
                        let a = pd_analysis::analyze(&track);
                        let _ = pd_analysis::cache::save(path, &a);
                        Some(a)
                    }))
                    .ok()
                    .flatten();
                    // File illeggibile: bpm 0 e "analizzato", così non si riprova all'infinito.
                    let (bpm, key) = match result {
                        Some(a) => (a.bpm, a.key),
                        None => (0.0, None),
                    };
                    if lib.set_analysis(*id, bpm, key.as_deref()).is_ok() {
                        send(JobMsg::Analyzed { id: *id, bpm, key });
                    }
                    send(JobMsg::AnalysisProgress { done: i + 1, total });
                }
            }
            send(JobMsg::AnalysisDone);
        });
    }

    pub fn cancel(&self) {
        self.cancel_scan.store(true, Ordering::SeqCst);
        self.cancel_analysis.store(true, Ordering::SeqCst);
    }

    pub fn is_scanning(&self) -> bool {
        self.scanning.load(Ordering::SeqCst)
    }

    /// Vero se l'ultima scansione è stata annullata dall'utente.
    pub fn scan_cancelled(&self) -> bool {
        self.cancel_scan.load(Ordering::SeqCst)
    }

    pub fn is_analyzing(&self) -> bool {
        self.analyzing.load(Ordering::SeqCst)
    }

    /// Non bloccante: restituisce i messaggi arrivati dall'ultima chiamata.
    pub fn poll(&mut self) -> Vec<JobMsg> {
        self.rx.try_iter().collect()
    }
}
