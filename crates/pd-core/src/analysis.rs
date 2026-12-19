//! Risultati dell'analisi di un brano (M3), condivisi tra pd-analysis,
//! pd-library (salvataggio nel DB) e pd-app (disegno della waveform).

/// Waveform "a 3 bande": per ogni punto l'energia di bassi, medi e alti,
/// normalizzata 0..1 rispetto al massimo del brano. I colori della waveform
/// nascono da qui (bassi rossi, medi arancio, alti azzurri, nella nostra skin).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Waveform {
    /// Punti per secondo di audio (tipicamente 150).
    pub points_per_sec: u32,
    pub low: Vec<f32>,
    pub mid: Vec<f32>,
    pub high: Vec<f32>,
}

impl Waveform {
    pub fn len(&self) -> usize {
        self.low.len()
    }
    pub fn is_empty(&self) -> bool {
        self.low.is_empty()
    }
}

/// Tutto ciò che sappiamo di un brano dopo l'analisi.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Analysis {
    /// BPM stimati, normalizzati nell'intervallo 70..180. 0 = non rilevato.
    pub bpm: f32,
    /// Secondi del primo beat della griglia (può essere > 0 se c'è silenzio).
    pub first_beat: f64,
    pub waveform: Waveform,
    /// Tonalità in notazione Camelot (es. "8A"), se rilevata.
    pub key: Option<String>,
}

impl Analysis {
    /// Durata di un beat in secondi.
    pub fn beat_len(&self) -> f64 {
        if self.bpm > 0.0 { 60.0 / self.bpm as f64 } else { 0.0 }
    }
}
