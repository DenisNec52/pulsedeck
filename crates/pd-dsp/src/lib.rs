//! pd-dsp: elaborazione del segnale (filtri, EQ, limiter) per PulseDeck.
//!
//! Tutto il codice di questo crate gira nel thread audio real-time:
//! in `process`/`set_*` non ci sono allocazioni, lock, I/O o log.
//! I buffer audio sono `&mut [f32]` stereo interleaved: [L0, R0, L1, R1, ...].

pub mod biquad;
pub mod fx;
pub mod stretch;
pub mod eq;
pub mod filter;
pub mod limiter;

pub use biquad::{Biquad, FilterKind};
pub use eq::{Isolator3, eq_knob_to_gain};
pub use filter::DjFilter;
pub use fx::FxSlot;
pub use stretch::Wsola;
pub use limiter::Limiter;

/// Un processore di audio stereo interleaved, in place.
pub trait StereoProcessor: Send {
    /// Elabora `buf` (L,R,L,R,...) sul posto. Nessuna allocazione.
    fn process(&mut self, buf: &mut [f32]);
    /// Azzera lo stato interno (code di ritardo, memorie dei filtri).
    fn reset(&mut self);
}

/// Azzera i valori minuscoli (denormali): su alcune CPU rallentano molto i calcoli.
#[inline]
pub(crate) fn flush(x: f64) -> f64 {
    if x.abs() < 1e-30 { 0.0 } else { x }
}

/// Utilità condivise dai test: sinusoidi sintetiche e misure di livello.
#[cfg(test)]
pub(crate) mod testutil {
    pub const SR: f32 = 48_000.0;

    /// Sinusoide stereo interleaved (stessa onda su L e R).
    pub fn sine(freq: f32, amp: f32, frames: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(frames * 2);
        for n in 0..frames {
            let s = amp * (2.0 * std::f64::consts::PI * freq as f64 * n as f64 / SR as f64).sin() as f32;
            v.push(s);
            v.push(s);
        }
        v
    }

    /// Livello RMS in dB del canale L, scartando il primo 20% (transitorio).
    pub fn rms_db(buf: &[f32]) -> f32 {
        let frames = buf.len() / 2;
        let start = frames / 5;
        let mut acc = 0.0f64;
        for n in start..frames {
            let x = buf[2 * n] as f64;
            acc += x * x;
        }
        let rms = (acc / (frames - start) as f64).sqrt();
        (20.0 * rms.max(1e-12).log10()) as f32
    }

    /// Guadagno misurato in dB (uscita - ingresso) di un processore su una sinusoide.
    pub fn gain_db<P: crate::StereoProcessor>(p: &mut P, freq: f32, amp: f32) -> f32 {
        let input = sine(freq, amp, SR as usize);
        let mut out = input.clone();
        p.process(&mut out);
        rms_db(&out) - rms_db(&input)
    }
}
pub mod sounds;
