//! Analisi audio di PulseDeck: decodifica dei file (e, nei prossimi passi, BPM e waveform).

pub mod decode;
pub use decode::decode_file;
