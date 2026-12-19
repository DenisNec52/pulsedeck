//! Decodifica di file audio (MP3, FLAC, WAV, OGG, AAC...) in un `Track` stereo f32.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use pd_core::{PdError, PdResult, Track};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Decodifica l'intero file in RAM come stereo interleaved f32.
///
/// Interleaved = campioni alternati `[L0, R0, L1, R1, ...]`: è il formato che
/// la scheda audio consuma, quindi il motore non deve riordinare nulla.
pub fn decode_file(path: &Path) -> PdResult<Track> {
    let file = File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    // L'estensione aiuta il probe a scegliere subito il parser giusto.
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| PdError::UnsupportedFormat(e.to_string()))?;

    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| PdError::UnsupportedFormat("nessuna traccia audio".into()))?;
    let track_id = track.id;
    let n_frames = track.num_frames;

    let audio_params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| PdError::UnsupportedFormat("parametri audio mancanti".into()))?;
    let mut sample_rate = audio_params.sample_rate;

    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(audio_params, &AudioDecoderOptions::default())
        .map_err(|e| PdError::UnsupportedFormat(e.to_string()))?;

    let mut out: Vec<f32> = Vec::with_capacity(n_frames.map_or(0, |n| (n as usize).saturating_mul(2)));
    let mut scratch: Vec<f32> = Vec::new();

    loop {
        // Un "packet" è un piccolo blocco di dati compressi; il decoder lo
        // trasforma in campioni PCM.
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break, // fine stream
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(PdError::Decode(e.to_string())),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let spec = buf.spec();
                sample_rate.get_or_insert(spec.rate());
                let ch = spec.channels().count();
                if ch == 0 {
                    continue;
                }
                buf.copy_to_vec_interleaved(&mut scratch);
                match ch {
                    1 => out.extend(scratch.iter().flat_map(|&s| [s, s])),
                    2 => out.extend_from_slice(&scratch),
                    // Oltre due canali: teniamo solo i primi due.
                    _ => out.extend(scratch.chunks_exact(ch).flat_map(|f| [f[0], f[1]])),
                }
            }
            Err(SymError::DecodeError(msg)) => log::warn!("pacchetto saltato: {msg}"),
            Err(e) => return Err(PdError::Decode(e.to_string())),
        }
    }

    if out.is_empty() {
        return Err(PdError::Decode("nessun campione decodificato".into()));
    }
    let sample_rate =
        sample_rate.ok_or_else(|| PdError::Decode("frequenza di campionamento ignota".into()))?;
    let title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    Ok(Track { samples: Arc::from(out), sample_rate, title })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_wav(name: &str, channels: u16, rate: u32, amp: f32) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(name);
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..rate {
            let t = i as f32 / rate as f32;
            let v = (amp * (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 32767.0) as i16;
            for _ in 0..channels {
                w.write_sample(v).unwrap();
            }
        }
        w.finalize().unwrap();
        path
    }

    #[test]
    fn stereo_44100() {
        let p = write_wav("pd_test_stereo.wav", 2, 44100, 0.5);
        let t = decode_file(&p).unwrap();
        assert_eq!(t.sample_rate, 44100);
        assert!((t.frames() as i64 - 44100).abs() <= 2);
        assert_eq!(t.title, "pd_test_stereo");
        let peak = t.samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.01, "picco {peak}");
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn mono_duplicato_su_lr() {
        let p = write_wav("pd_test_mono.wav", 1, 48000, 0.5);
        let t = decode_file(&p).unwrap();
        assert_eq!(t.sample_rate, 48000);
        assert!((t.frames() as i64 - 48000).abs() <= 2);
        assert!(t.samples.as_chunks::<2>().0.iter().all(|f| f[0] == f[1]));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn file_inesistente() {
        assert!(decode_file(Path::new("non_esiste_pd.wav")).is_err());
    }
}
