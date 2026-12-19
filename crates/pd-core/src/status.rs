//! Stato audio → UI tramite atomici.
//!
//! Il thread audio scrive, la UI legge ~60 volte al secondo. Gli atomici
//! non bloccano mai: nel peggiore dei casi la UI legge un valore vecchio di
//! un buffer (pochi millisecondi), cosa invisibile a occhio.
//!
//! Gli `f64`/`f32` non esistono come atomici in std: li salviamo come bit
//! dentro `AtomicU64`/`AtomicU32` con `to_bits`/`from_bits`.
//! `Ordering::Relaxed` basta perché ogni valore è indipendente dagli altri.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::{HOT_CUES, MAX_DECKS};

#[derive(Default)]
pub struct AtomicF64(AtomicU64);
impl AtomicF64 {
    #[inline]
    pub fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Relaxed))
    }
    #[inline]
    pub fn set(&self, v: f64) {
        self.0.store(v.to_bits(), Relaxed)
    }
}

#[derive(Default)]
pub struct AtomicF32(AtomicU32);
impl AtomicF32 {
    #[inline]
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    #[inline]
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed)
    }
    /// Lato audio: memorizza il massimo tra il valore attuale e `v`.
    /// Così un picco breve non va perso se la UI legge solo ogni 16 ms.
    #[inline]
    pub fn raise(&self, v: f32) {
        if v > self.get() {
            self.set(v);
        }
    }
    /// Lato UI: legge il valore e lo azzera in un'unica operazione atomica.
    #[inline]
    pub fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Relaxed))
    }
}

impl AtomicF64 {
    pub fn new(v: f64) -> Self {
        Self(AtomicU64::new(v.to_bits()))
    }
}

/// Stato pubblico di un deck. Le posizioni "assenti" (hot cue vuoto,
/// loop non impostato) valgono `f64::NAN`.
pub struct DeckStatus {
    pub loaded: AtomicBool,
    pub playing: AtomicBool,
    /// Posizione della testina, secondi del brano.
    pub position: AtomicF64,
    /// Durata del brano caricato, secondi.
    pub duration: AtomicF64,
    /// Picco del segnale post-fader dell'ultimo intervallo (per il VU), 0..1+.
    pub peak: AtomicF32,
    /// Variazione di tempo corrente (es. 0.02 = +2 %), nudge escluso.
    pub tempo: AtomicF32,
    /// BPM effettivi (BPM del brano × velocità); 0 se ignoti.
    pub bpm: AtomicF32,
    pub keylock: AtomicBool,
    pub cue_point: AtomicF64,
    pub hot_cues: [AtomicF64; HOT_CUES],
    pub loop_start: AtomicF64,
    pub loop_end: AtomicF64,
    pub loop_active: AtomicBool,
    /// Ascolto in cuffia attivo.
    pub pfl: AtomicBool,
}

impl Default for DeckStatus {
    fn default() -> Self {
        Self {
            loaded: AtomicBool::new(false),
            playing: AtomicBool::new(false),
            position: AtomicF64::new(0.0),
            duration: AtomicF64::new(0.0),
            peak: AtomicF32::default(),
            tempo: AtomicF32::default(),
            bpm: AtomicF32::default(),
            keylock: AtomicBool::new(false),
            cue_point: AtomicF64::new(0.0),
            hot_cues: std::array::from_fn(|_| AtomicF64::new(f64::NAN)),
            loop_start: AtomicF64::new(f64::NAN),
            loop_end: AtomicF64::new(f64::NAN),
            loop_active: AtomicBool::new(false),
            pfl: AtomicBool::new(false),
        }
    }
}

/// Tutto lo stato condiviso; la UI lo tiene in un `Arc<SharedStatus>`.
#[derive(Default)]
pub struct SharedStatus {
    pub decks: [DeckStatus; MAX_DECKS],
    pub master_peak_l: AtomicF32,
    pub master_peak_r: AtomicF32,
    /// Riduzione di guadagno applicata dal limiter (0 = nessuna, 1 = -∞).
    pub limiter_reduction: AtomicF32,
    /// Frequenza della scheda audio in uso.
    pub device_sample_rate: AtomicU32,
    /// Messo a `true` dalla callback d'errore di cpal (es. device scollegato).
    pub device_error: AtomicBool,
    /// Il registratore sta ricevendo audio.
    pub recording: AtomicBool,
    /// Frame persi dal registratore (disco troppo lento): dovrebbe restare 0.
    pub recording_dropped: AtomicU64,
}

impl SharedStatus {
    pub fn deck(&self, id: crate::DeckId) -> &DeckStatus {
        &self.decks[id.index()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn atomic_float_roundtrip() {
        let a = AtomicF64::default();
        a.set(123.456);
        assert_eq!(a.get(), 123.456);
        let b = AtomicF32::default();
        b.set(-0.5);
        assert_eq!(b.get(), -0.5);
    }
}
