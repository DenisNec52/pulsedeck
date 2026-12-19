//! Stato dell'applicazione e disegno dell'interfaccia (M1: un deck).
//!
//! Thread in gioco:
//! - **UI** (questo file): disegna ~60 volte al secondo, invia `Command`.
//! - **caricamento**: un thread per ogni file aperto, decodifica in RAM.
//! - **audio**: gestito da pd-engine, non lo tocchiamo mai direttamente.

use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use eframe::egui::{self, RichText};
use pd_core::{Command, DeckId, PdResult, Track};
use pd_engine::Engine;

use crate::{theme, widgets};

const AUDIO_EXTS: &[&str] = &["mp3", "flac", "wav", "ogg", "m4a", "aac", "aiff", "aif"];

/// Risultato di un caricamento, inviato dal thread di decodifica alla UI.
type LoadResult = (DeckId, PathBuf, PdResult<Track>);

pub struct PulseDeckApp {
    engine: Option<Engine>,
    devices: Vec<String>,
    selected_device: Option<String>,
    load_tx: Sender<LoadResult>,
    load_rx: Receiver<LoadResult>,
    loading: Option<PathBuf>,
    /// Copia (economica: è un Arc) del brano sul deck A, per ricaricarlo se
    /// cambiamo scheda audio.
    track_a: Option<Track>,
    master_volume: f32,
    seek_preview: Option<f32>,
    vu: [f32; 2],
    message: Option<String>,
}

impl PulseDeckApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let (load_tx, load_rx) = crossbeam_channel::unbounded();
        let mut app = Self {
            engine: None,
            devices: pd_engine::list_output_devices(),
            selected_device: None,
            load_tx,
            load_rx,
            loading: None,
            track_a: None,
            master_volume: 1.0,
            seek_preview: None,
            vu: [0.0; 2],
            message: None,
        };
        app.restart_engine();
        app
    }

    /// (Ri)apre il dispositivo selezionato. Il brano caricato viene
    /// rimesso sul deck alla stessa posizione.
    fn restart_engine(&mut self) {
        let (pos, was_playing) = self
            .engine
            .as_ref()
            .map(|e| {
                let st = e.status().deck(DeckId::A);
                (st.position.get(), st.playing.load(Relaxed))
            })
            .unwrap_or((0.0, false));
        self.engine = None; // chiude prima il vecchio stream
        match Engine::start(self.selected_device.as_deref()) {
            Ok(mut e) => {
                self.selected_device = Some(e.device_name().to_string());
                let _ = e.send(Command::SetMasterVolume(self.master_volume));
                if let Some(t) = self.track_a.clone() {
                    let _ = e.send(Command::Load(DeckId::A, t));
                    let _ = e.send(Command::Seek(DeckId::A, pos));
                    if was_playing {
                        let _ = e.send(Command::Play(DeckId::A));
                    }
                }
                self.engine = Some(e);
                self.message = None;
            }
            Err(err) => self.message = Some(format!("Audio non disponibile: {err}")),
        }
    }

    fn send(&mut self, cmd: Command) {
        if let Some(e) = &mut self.engine
            && e.send(cmd).is_err()
        {
            log::warn!("coda comandi piena");
        }
    }

    fn open_file_dialog(&mut self, deck: DeckId, ctx: &egui::Context) {
        let picked = rfd::FileDialog::new().add_filter("Audio", AUDIO_EXTS).add_filter("Tutti i file", &["*"]).pick_file();
        if let Some(path) = picked {
            self.load_path(deck, path, ctx);
        }
    }

    /// Decodifica in un thread separato: un MP3 di 6 minuti richiede
    /// qualche centinaio di ms, la UI non deve bloccarsi.
    fn load_path(&mut self, deck: DeckId, path: PathBuf, ctx: &egui::Context) {
        self.loading = Some(path.clone());
        let tx = self.load_tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("pd-loader".into())
            .spawn(move || {
                let result = pd_analysis::decode_file(&path);
                let _ = tx.send((deck, path, result));
                ctx.request_repaint(); // sveglia la UI
            })
            .expect("impossibile creare il thread di caricamento");
    }

    fn poll_loads(&mut self) {
        while let Ok((deck, path, result)) = self.load_rx.try_recv() {
            self.loading = None;
            match result {
                Ok(track) => {
                    log::info!("caricato {} ({:.1} s, {} Hz)", path.display(), track.duration_secs(), track.sample_rate);
                    self.track_a = Some(track.clone());
                    self.send(Command::Load(deck, track));
                    self.message = None;
                }
                Err(e) => self.message = Some(format!("Impossibile aprire {}: {e}", path.display())),
            }
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("PULSEDECK").strong().size(18.0).color(theme::ACCENT));
            ui.separator();
            ui.label("Uscita audio:");
            let current = self.selected_device.clone().unwrap_or_else(|| "predefinita".into());
            let mut chosen = None;
            egui::ComboBox::from_id_salt("device").selected_text(current.clone()).width(260.0).show_ui(ui, |ui| {
                for d in &self.devices {
                    if ui.selectable_label(*d == current, d).clicked() {
                        chosen = Some(d.clone());
                    }
                }
            });
            if ui.button("⟳").on_hover_text("Aggiorna l'elenco dei dispositivi").clicked() {
                self.devices = pd_engine::list_output_devices();
            }
            if let Some(d) = chosen
                && Some(&d) != self.selected_device.as_ref()
            {
                self.selected_device = Some(d);
                self.restart_engine();
            }
            if let Some(e) = &self.engine {
                ui.label(RichText::new(format!("{} Hz", e.sample_rate())).color(theme::TEXT_DIM));
            }
        });
    }

    fn deck_panel(&mut self, ui: &mut egui::Ui) {
        let id = DeckId::A;
        let (loaded, playing, pos, dur) = match &self.engine {
            Some(e) => {
                let st = e.status().deck(id);
                (st.loaded.load(Relaxed), st.playing.load(Relaxed), st.position.get(), st.duration.get())
            }
            None => (false, false, 0.0, 0.0),
        };

        egui::Frame::new().fill(theme::BG).corner_radius(8.0).inner_margin(14.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("DECK {}", id.letter())).strong().color(theme::ACCENT));
                let title = self.track_a.as_ref().map_or("— nessun brano —", |t| t.title.as_str());
                ui.label(RichText::new(title).size(16.0));
            });
            ui.add_space(8.0);

            let frac = if dur > 0.0 { (pos / dur) as f32 } else { 0.0 };
            if let Some(f) = widgets::seek_bar(ui, frac, &mut self.seek_preview)
                && loaded
            {
                self.send(Command::Seek(id, f as f64 * dur));
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new(widgets::fmt_time(pos)).monospace().size(20.0));
                ui.label(RichText::new(format!("/ {}   −{}", widgets::fmt_time(dur), widgets::fmt_time(dur - pos))).monospace().color(theme::TEXT_DIM));
            });
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                let label = if playing { "⏸  PAUSA" } else { "▶  PLAY" };
                if ui.add_enabled(loaded, egui::Button::new(RichText::new(label).size(16.0)).min_size(egui::vec2(120.0, 36.0))).clicked() {
                    self.send(Command::TogglePlay(id));
                }
                if ui.add_enabled(loaded, egui::Button::new("⏮").min_size(egui::vec2(36.0, 36.0))).on_hover_text("Torna all'inizio").clicked() {
                    self.send(Command::Seek(id, 0.0));
                }
                if ui.add_enabled(self.loading.is_none(), egui::Button::new("📂  Apri…").min_size(egui::vec2(90.0, 36.0))).clicked() {
                    let ctx = ui.ctx().clone();
                    self.open_file_dialog(id, &ctx);
                }
                if let Some(p) = &self.loading {
                    ui.spinner();
                    ui.label(format!("Carico {}…", p.file_name().unwrap_or_default().to_string_lossy()));
                }
            });
        });
    }

    fn master_panel(&mut self, ui: &mut egui::Ui) {
        // Ballistica del VU: sale subito, scende lentamente (~20 dB/s),
        // come i VU veri. `take()` azzera il picco accumulato dall'audio.
        if let Some(e) = &self.engine {
            let st = e.status();
            let peaks = [st.master_peak_l.take(), st.master_peak_r.take()];
            for (vu, p) in self.vu.iter_mut().zip(peaks) {
                *vu = p.max(*vu * 0.93);
            }
        }
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("MASTER").strong().color(theme::TEXT_DIM));
            ui.horizontal(|ui| {
                widgets::vu_meter(ui, self.vu[0]);
                widgets::vu_meter(ui, self.vu[1]);
                let resp = ui.add(egui::Slider::new(&mut self.master_volume, 0.0..=1.5).vertical().show_value(false));
                if resp.changed() {
                    let v = self.master_volume;
                    self.send(Command::SetMasterVolume(v));
                }
            });
            ui.label(RichText::new(format!("{:+.1} dB", 20.0 * self.master_volume.max(1e-4).log10())).monospace());
        });
    }

    fn handle_input(&mut self, ui: &mut egui::Ui) {
        // Spazio = play/pausa. Trascinare un file sulla finestra lo carica.
        let (space, dropped) = ui.input(|i| (i.key_pressed(egui::Key::Space), i.raw.dropped_files.first().map(|f| f.path().to_path_buf())));
        if space && self.track_a.is_some() {
            self.send(Command::TogglePlay(DeckId::A));
        }
        if let Some(path) = dropped {
            let ctx = ui.ctx().clone();
            self.load_path(DeckId::A, path, &ctx);
        }
    }
}

impl eframe::App for PulseDeckApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_loads();
        self.handle_input(ui);
        if let Some(e) = &mut self.engine {
            e.collect_garbage();
            if e.has_failed() && self.message.is_none() {
                self.message = Some("Il dispositivo audio ha smesso di rispondere (scollegato?).".into());
            }
        }

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(msg) = self.message.clone() {
                ui.horizontal(|ui| {
                    ui.colored_label(theme::WARN, msg);
                    if ui.button("Riavvia audio").clicked() {
                        self.restart_engine();
                    }
                });
                ui.add_space(6.0);
            }
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width() - 120.0);
                    self.deck_panel(ui);
                });
                self.master_panel(ui);
            });
        });

        // Ridisegna regolarmente per far muovere tempo e VU (~60 fps).
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
}
