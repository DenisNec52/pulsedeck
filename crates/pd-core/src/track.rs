//! Un brano decodificato, tenuto interamente in RAM.

use std::sync::Arc;

/// Audio stereo già decodificato, pronto per il motore.
///
/// I campioni sono `f32` in [-1, 1], **interleaved** (alternati):
/// `[L0, R0, L1, R1, ...]`. Un "frame" è una coppia L/R.
///
/// Perché `Arc<[f32]>`: il thread di caricamento crea il buffer una volta
/// sola, poi il motore e la UI (es. per disegnare la waveform) lo condividono
/// senza copiarlo. Clonare un `Track` costa solo un incremento atomico.
#[derive(Clone, Debug)]
pub struct Track {
    pub samples: Arc<[f32]>,
    /// Frequenza di campionamento originale del file (es. 44100).
    /// Il motore la converte "al volo" verso quella della scheda audio.
    pub sample_rate: u32,
    /// Nome mostrato all'utente (di solito il nome del file).
    pub title: String,
}

impl Track {
    /// Numero di frame stereo.
    #[inline]
    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }

    /// Durata in secondi.
    pub fn duration_secs(&self) -> f64 {
        self.frames() as f64 / self.sample_rate as f64
    }
}
