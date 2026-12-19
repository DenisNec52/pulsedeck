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

use crate::MAX_DECKS;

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

/// Stato pubblico di un deck.
#[derive(Default)]
pub struct DeckStatus {
    pub loaded: AtomicBool,
    pub playing: AtomicBool,
    /// Posizione della testina, secondi del brano.
    pub position: AtomicF64,
    /// Durata del brano caricato, secondi.
    pub duration: AtomicF64,
    /// Picco del segnale dell'ultimo buffer (per il VU), 0..1+.
    pub peak: AtomicF32,
}

/// Tutto lo stato condiviso; la UI lo tiene in un `Arc<SharedStatus>`.
#[derive(Default)]
pub struct SharedStatus {
    pub decks: [DeckStatus; MAX_DECKS],
    pub master_peak_l: AtomicF32,
    pub master_peak_r: AtomicF32,
    /// Frequenza della scheda audio in uso.
    pub device_sample_rate: AtomicU32,
    /// Messo a `true` dalla callback d'errore di cpal (es. device scollegato).
    pub device_error: AtomicBool,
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
