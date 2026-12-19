//! # pd-engine — motore audio in tempo reale
//!
//! - `smooth`:  parametri con rampa (anti-click)
//! - `deck`:    lettore di un brano (interpolazione, keylock, scratch, loop)
//! - `channel`: catena del mixer per deck (trim, EQ, filtro, FX, fader)
//! - `sampler`: 8 pad one-shot
//! - `core`:    mix di tutto, gira nel thread audio
//! - qui:       apertura dei dispositivi con cpal (WASAPI su Windows),
//!   uscita cuffia e registrazione su WAV

pub mod channel;
pub mod core;
pub mod deck;
pub mod sampler;
pub mod smooth;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread::JoinHandle;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use pd_core::{Command, PdError, PdResult, SharedStatus, Track};

use crate::core::EngineCore;

/// Il core lavora a blocchi di al massimo questi frame. I buffer di
/// appoggio vengono allocati UNA volta, prima di avviare lo stream.
const CHUNK_FRAMES: usize = core::MAX_BLOCK;

/// Dove va il pre-ascolto in cuffia.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum HeadphoneOut {
    /// Nessuna uscita cuffia.
    #[default]
    None,
    /// Canali 3/4 della stessa scheda (schede DJ con 4 uscite).
    Channels34,
    /// Un secondo dispositivo (es. cuffie USB).
    Device(String),
}

/// Nomi dei dispositivi di uscita disponibili, con il numero di canali.
pub fn list_output_devices() -> Vec<String> {
    let host = cpal::default_host();
    match host.output_devices() {
        Ok(devs) => devs.filter_map(|d| d.description().ok().map(|x| x.name().to_string())).collect(),
        Err(e) => {
            log::warn!("impossibile elencare i dispositivi: {e}");
            Vec::new()
        }
    }
}

fn find_device(name: Option<&str>) -> PdResult<cpal::Device> {
    let host = cpal::default_host();
    let wanted = name.and_then(|name| host.output_devices().ok()?.find(|d| d.description().is_ok_and(|x| x.name() == name)));
    match wanted {
        Some(d) => Ok(d),
        None => host.default_output_device().ok_or_else(|| PdError::Device("nessuna uscita audio".into())),
    }
}

fn dev_err(e: impl std::fmt::Display) -> PdError {
    PdError::Device(e.to_string())
}

/// Registrazione in corso: il thread che scrive il WAV.
struct Recording {
    path: PathBuf,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: JoinHandle<(rtrb::Consumer<f32>, Result<(), String>)>,
}

/// Lato "UI" del motore. Finché esiste, l'audio suona; il drop chiude gli stream.
pub struct Engine {
    _stream: cpal::Stream,
    _hp_stream: Option<cpal::Stream>,
    commands: rtrb::Producer<Command>,
    garbage: rtrb::Consumer<Track>,
    status: Arc<SharedStatus>,
    device_name: String,
    channels: u16,
    sample_rate: u32,
    rec_consumer: Option<rtrb::Consumer<f32>>,
    recording: Option<Recording>,
    hp_warning: Option<String>,
}

impl Engine {
    /// Apre il dispositivo indicato (o quello predefinito se `None` o non
    /// trovato) e avvia lo stream; con `headphones` apre anche la cuffia.
    pub fn start(device_name: Option<&str>, headphones: &HeadphoneOut) -> PdResult<Engine> {
        let device = find_device(device_name)?;
        let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "?".into());

        let supported = device.default_output_config().map_err(dev_err)?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.config();
        let sample_rate = config.sample_rate;
        let channels = config.channels;

        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(1024);
        let (gar_tx, gar_rx) = rtrb::RingBuffer::new(32);
        // 4 secondi di margine per la registrazione: basta a coprire i
        // rallentamenti del disco più comuni.
        let (rec_tx, rec_rx) = rtrb::RingBuffer::new(sample_rate as usize * 2 * 4);
        let status = Arc::new(SharedStatus::default());
        let mut core = EngineCore::new(sample_rate, cmd_rx, gar_tx, status.clone());
        core.set_recorder(rec_tx);

        // Cuffia su un secondo dispositivo: il thread audio principale
        // passa i campioni a quello della cuffia con un altro ring buffer.
        let mut hp_warning = None;
        let mut hp_stream = None;
        let mut hp_tx = None;
        let use_34 = match headphones {
            HeadphoneOut::Channels34 if channels >= 4 => true,
            HeadphoneOut::Channels34 => {
                hp_warning = Some(format!("'{name}' ha solo {channels} canali: cuffia sui canali 3/4 non disponibile"));
                false
            }
            HeadphoneOut::Device(hp_name) => {
                match open_headphones(hp_name, sample_rate) {
                    Ok((stream, tx)) => {
                        hp_stream = Some(stream);
                        hp_tx = Some(tx);
                    }
                    Err(e) => hp_warning = Some(format!("cuffia non disponibile: {e}")),
                }
                false
            }
            HeadphoneOut::None => false,
        };

        let route = Route { channels: channels as usize, use_34, hp_tx };
        // La scheda può volere formati diversi: costruiamo la callback per
        // il tipo giusto. Il core lavora sempre in f32.
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, config, core, route, status.clone()),
            SampleFormat::I32 => build::<i32>(&device, config, core, route, status.clone()),
            SampleFormat::I16 => build::<i16>(&device, config, core, route, status.clone()),
            SampleFormat::U16 => build::<u16>(&device, config, core, route, status.clone()),
            other => return Err(PdError::Device(format!("formato campioni non gestito: {other}"))),
        }
        .map_err(dev_err)?;
        stream.play().map_err(dev_err)?; // cpal 0.18: gli stream nascono in pausa
        if let Some(s) = &hp_stream {
            s.play().map_err(dev_err)?;
        }

        log::info!("audio avviato su '{name}' a {sample_rate} Hz, {channels} canali, formato {format}");
        Ok(Engine {
            _stream: stream,
            _hp_stream: hp_stream,
            commands: cmd_tx,
            garbage: gar_rx,
            status,
            device_name: name,
            channels,
            sample_rate,
            rec_consumer: Some(rec_rx),
            recording: None,
            hp_warning,
        })
    }

    /// Accoda un comando per il thread audio. Se la coda è piena (succede
    /// solo se l'audio è bloccato) il comando viene restituito.
    pub fn send(&mut self, cmd: Command) -> Result<(), Command> {
        self.commands.push(cmd).map_err(|rtrb::PushError::Full(c)| c)
    }

    /// Libera (qui, nel thread UI) i brani che il motore non usa più.
    /// Va chiamata spesso, ad esempio a ogni frame della UI.
    pub fn collect_garbage(&mut self) {
        while let Ok(track) = self.garbage.pop() {
            drop(track);
        }
    }

    pub fn status(&self) -> &Arc<SharedStatus> {
        &self.status
    }
    pub fn device_name(&self) -> &str {
        &self.device_name
    }
    pub fn channels(&self) -> u16 {
        self.channels
    }
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
    /// `true` se il dispositivo ha dato errore (es. cuffie USB scollegate).
    pub fn has_failed(&self) -> bool {
        self.status.device_error.load(Relaxed)
    }
    /// Avviso sulla configurazione della cuffia, se qualcosa non è andato.
    pub fn headphone_warning(&self) -> Option<&str> {
        self.hp_warning.as_deref()
    }

    // ------------------------------------------------------------------
    // Registrazione
    // ------------------------------------------------------------------

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn recording_path(&self) -> Option<&Path> {
        self.recording.as_ref().map(|r| r.path.as_path())
    }

    /// Avvia la registrazione del master in un WAV a 32 bit float.
    /// Un thread separato svuota il ring buffer e scrive su disco: il
    /// thread audio non tocca mai il file.
    pub fn start_recording(&mut self, path: &Path) -> PdResult<()> {
        if self.recording.is_some() {
            return Ok(());
        }
        let Some(mut rx) = self.rec_consumer.take() else {
            return Err(PdError::Device("registratore non disponibile".into()));
        };
        // Svuota eventuali residui di una registrazione precedente.
        while rx.pop().is_ok() {}
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: self.sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = match hound::WavWriter::create(path, spec) {
            Ok(w) => w,
            Err(e) => {
                self.rec_consumer = Some(rx);
                return Err(PdError::Device(format!("impossibile creare {}: {e}", path.display())));
            }
        };
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();
        let thread = std::thread::Builder::new()
            .name("pd-recorder".into())
            .spawn(move || {
                let mut result = Ok(());
                loop {
                    let done = stop2.load(Relaxed);
                    while let Ok(s) = rx.pop() {
                        if let Err(e) = writer.write_sample(s) {
                            result = Err(e.to_string());
                        }
                    }
                    if done {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                if let Err(e) = writer.finalize() {
                    result = Err(e.to_string());
                }
                (rx, result)
            })
            .map_err(dev_err)?;
        self.status.recording_dropped.store(0, Relaxed);
        self.status.recording.store(true, Relaxed);
        self.recording = Some(Recording { path: path.to_path_buf(), stop, thread });
        Ok(())
    }

    /// Ferma la registrazione e chiude il file. Restituisce il percorso.
    pub fn stop_recording(&mut self) -> PdResult<Option<PathBuf>> {
        let Some(rec) = self.recording.take() else { return Ok(None) };
        self.status.recording.store(false, Relaxed);
        // Un attimo di margine perché l'ultimo blocco audio arrivi nel ring.
        std::thread::sleep(std::time::Duration::from_millis(30));
        rec.stop.store(true, Relaxed);
        match rec.thread.join() {
            Ok((rx, result)) => {
                self.rec_consumer = Some(rx);
                result.map_err(PdError::Device)?;
                Ok(Some(rec.path))
            }
            Err(_) => Err(PdError::Device("il thread di registrazione è andato in panic".into())),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Non perdiamo una registrazione in corso chiudendo l'app.
        let _ = self.stop_recording();
    }
}

/// Come distribuire master e cuffia sui canali d'uscita.
struct Route {
    channels: usize,
    use_34: bool,
    hp_tx: Option<rtrb::Producer<f32>>,
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut core: EngineCore,
    mut route: Route,
    status: Arc<SharedStatus>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = route.channels;
    // Allocazione fatta QUI, prima che parta il thread audio.
    let mut scratch = vec![0.0f32; CHUNK_FRAMES * 2];

    device.build_output_stream::<T, _, _>(
        config,
        move |data: &mut [T], _info| {
            // La scheda può chiedere più frame del nostro buffer, e avere
            // più di 2 canali: elaboriamo a blocchi; master su 1/2, cuffia
            // su 3/4 se richiesto, silenzio sugli altri.
            for out in data.chunks_mut(CHUNK_FRAMES * channels) {
                let frames = out.len() / channels;
                let buf = &mut scratch[..frames * 2];
                core.process(buf);
                let hp = core.headphones(frames);
                for ((dst, m), h) in out.chunks_exact_mut(channels).zip(buf.as_chunks::<2>().0).zip(hp.as_chunks::<2>().0) {
                    for (c, s) in dst.iter_mut().enumerate() {
                        let v = match c {
                            0 => m[0],
                            1 => m[1],
                            2 if route.use_34 => h[0],
                            3 if route.use_34 => h[1],
                            _ => 0.0,
                        };
                        *s = T::from_sample(if channels == 1 { (m[0] + m[1]) * 0.5 } else { v });
                    }
                }
                if let Some(tx) = &mut route.hp_tx
                    && tx.slots() >= hp.len()
                {
                    for &s in hp {
                        let _ = tx.push(s);
                    }
                }
            }
        },
        move |err| {
            // Callback d'errore: NON è il percorso real-time, qui si può loggare.
            log::error!("errore stream audio: {err}");
            status.device_error.store(true, Relaxed);
        },
        None,
    )
}

/// Apre il dispositivo cuffia. Deve lavorare alla stessa frequenza della
/// scheda principale: due schede hanno comunque orologi leggermente diversi,
/// quindi il ring buffer tra le due può svuotarsi o riempirsi piano piano.
/// Gestiamo la deriva nel modo più semplice: se manca audio suoniamo
/// silenzio, se ce n'è troppo scartiamo l'eccesso (un piccolo click ogni
/// tanto in cuffia è accettabile, in sala no).
fn open_headphones(name: &str, sample_rate: u32) -> PdResult<(cpal::Stream, rtrb::Producer<f32>)> {
    let device = find_device(Some(name))?;
    let real = device.description().map(|d| d.name().to_string()).unwrap_or_default();
    if real != name {
        return Err(PdError::Device(format!("dispositivo '{name}' non trovato")));
    }
    let supported = device
        .supported_output_configs()
        .map_err(dev_err)?
        .filter(|r| r.sample_format() == SampleFormat::F32)
        .find_map(|r| r.try_with_sample_rate(sample_rate))
        .ok_or_else(|| PdError::Device(format!("'{name}' non supporta {sample_rate} Hz in f32")))?;
    let config: cpal::StreamConfig = supported.config();
    let channels = config.channels as usize;
    let target = sample_rate as usize / 20 * 2; // ~50 ms di riserva
    let (tx, mut rx) = rtrb::RingBuffer::<f32>::new(target * 4);
    let stream = device
        .build_output_stream::<f32, _, _>(
            config,
            move |data: &mut [f32], _| {
                // Troppa riserva accumulata (orologio della cuffia più lento):
                // scartiamo l'eccesso per non aumentare la latenza.
                let excess = rx.slots().saturating_sub(target * 2) & !1;
                for _ in 0..excess {
                    let _ = rx.pop();
                }
                for frame in data.chunks_exact_mut(channels) {
                    let l = rx.pop().unwrap_or(0.0);
                    let r = rx.pop().unwrap_or(0.0);
                    for (c, s) in frame.iter_mut().enumerate() {
                        *s = match c {
                            0 => l,
                            1 => r,
                            _ => 0.0,
                        };
                    }
                }
            },
            |err| log::error!("errore stream cuffia: {err}"),
            None,
        )
        .map_err(dev_err)?;
    Ok((stream, tx))
}
