//! # pd-engine — motore audio in tempo reale
//!
//! - `smooth`: parametri con rampa (anti-click)
//! - `deck`:   lettore di un brano con interpolazione
//! - `core`:   mix di tutti i deck, gira nel thread audio
//! - qui:      apertura del dispositivo con cpal (WASAPI su Windows)

pub mod core;
pub mod deck;
pub mod smooth;

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use pd_core::{Command, PdError, PdResult, SharedStatus, Track};

use crate::core::EngineCore;

/// Il core lavora a blocchi di al massimo questi frame. Il buffer di
/// appoggio viene allocato UNA volta, prima di avviare lo stream.
const CHUNK_FRAMES: usize = 1024;

/// Nomi dei dispositivi di uscita disponibili (per il menu "Uscita audio").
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

/// Lato "UI" del motore. Finché esiste, l'audio suona; il drop chiude lo stream.
pub struct Engine {
    _stream: cpal::Stream,
    commands: rtrb::Producer<Command>,
    garbage: rtrb::Consumer<Track>,
    status: Arc<SharedStatus>,
    device_name: String,
    sample_rate: u32,
}

impl Engine {
    /// Apre il dispositivo indicato (o quello predefinito se `None` o non
    /// trovato) e avvia lo stream.
    pub fn start(device_name: Option<&str>) -> PdResult<Engine> {
        let host = cpal::default_host();
        let dev_err = |e: &dyn std::fmt::Display| PdError::Device(e.to_string());

        let wanted = device_name.and_then(|name| {
            host.output_devices().ok()?.find(|d| d.description().is_ok_and(|x| x.name() == name))
        });
        let device = match wanted {
            Some(d) => d,
            None => host.default_output_device().ok_or_else(|| PdError::Device("nessuna uscita audio".into()))?,
        };
        let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "?".into());

        let supported = device.default_output_config().map_err(|e| dev_err(&e))?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.config();
        let sample_rate = config.sample_rate;

        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::new(1024);
        let (gar_tx, gar_rx) = rtrb::RingBuffer::new(32);
        let status = Arc::new(SharedStatus::default());
        let core = EngineCore::new(sample_rate, cmd_rx, gar_tx, status.clone());

        // La scheda può volere formati diversi: costruiamo la callback per
        // il tipo giusto. Il core lavora sempre in f32.
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, config, core, status.clone()),
            SampleFormat::I32 => build::<i32>(&device, config, core, status.clone()),
            SampleFormat::I16 => build::<i16>(&device, config, core, status.clone()),
            SampleFormat::U16 => build::<u16>(&device, config, core, status.clone()),
            other => return Err(PdError::Device(format!("formato campioni non gestito: {other}"))),
        }
        .map_err(|e| dev_err(&e))?;
        stream.play().map_err(|e| dev_err(&e))?; // cpal 0.18: gli stream nascono in pausa

        log::info!("audio avviato su '{name}' a {sample_rate} Hz, formato {format}");
        Ok(Engine { _stream: stream, commands: cmd_tx, garbage: gar_rx, status, device_name: name, sample_rate })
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
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
    /// `true` se il dispositivo ha dato errore (es. cuffie USB scollegate).
    pub fn has_failed(&self) -> bool {
        self.status.device_error.load(Relaxed)
    }
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut core: EngineCore,
    status: Arc<SharedStatus>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    // Allocazione fatta QUI, prima che parta il thread audio.
    let mut scratch = vec![0.0f32; CHUNK_FRAMES * 2];

    device.build_output_stream::<T, _, _>(
        config,
        move |data: &mut [T], _info| {
            // La scheda può chiedere più frame del nostro buffer, e avere
            // più di 2 canali: elaboriamo a blocchi e mettiamo L/R sui primi
            // due canali, silenzio sugli altri.
            for out in data.chunks_mut(CHUNK_FRAMES * channels) {
                let frames = out.len() / channels;
                let buf = &mut scratch[..frames * 2];
                core.process(buf);
                for (dst, src) in out.chunks_exact_mut(channels).zip(buf.as_chunks::<2>().0) {
                    for (c, s) in dst.iter_mut().enumerate() {
                        let v = if c < 2 { src[c.min(1)] } else { 0.0 };
                        *s = T::from_sample(v);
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
