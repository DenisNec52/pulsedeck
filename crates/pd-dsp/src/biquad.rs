//! Filtro biquad (due poli, due zeri) con le formule RBJ "Audio EQ Cookbook".
//!
//! Un biquad realizza H(z) = (b0 + b1 z^-1 + b2 z^-2) / (1 + a1 z^-1 + a2 z^-2).
//! Scelte numeriche:
//! - coefficienti calcolati in f64 e già normalizzati per a0;
//! - stato in f64: a frequenze basse (80 Hz a 48 kHz) i poli stanno vicinissimi
//!   a z = 1 e in f32 il rumore di arrotondamento sarebbe udibile;
//! - forma "transposed direct form II": poche operazioni e buona precisione.

use crate::{StereoProcessor, flush};
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    LowPass,
    HighPass,
    BandPass,
    LowShelf,
    HighShelf,
    Peak,
    AllPass,
}

#[derive(Clone, Debug)]
pub struct Biquad {
    sr: f64,
    // coefficienti normalizzati (a0 = 1)
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    // stato separato per L e R
    z1l: f64,
    z2l: f64,
    z1r: f64,
    z2r: f64,
}

impl Biquad {
    pub fn new(kind: FilterKind, freq: f32, q: f32, gain_db: f32, sr: f32) -> Self {
        let mut b = Biquad {
            sr: sr as f64,
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1l: 0.0,
            z2l: 0.0,
            z1r: 0.0,
            z2r: 0.0,
        };
        b.set(kind, freq, q, gain_db);
        b
    }

    /// Ricalcola i coefficienti mantenendo lo stato (nessun click per piccoli cambi).
    pub fn set(&mut self, kind: FilterKind, freq: f32, q: f32, gain_db: f32) {
        // Limiti di sicurezza: frequenza sotto Nyquist e Q positivo.
        let f = (freq as f64).clamp(1.0, self.sr * 0.49);
        let q = (q as f64).max(0.05);
        let w0 = 2.0 * PI * f / self.sr;
        let (sin_w, cos_w) = w0.sin_cos();
        let alpha = sin_w / (2.0 * q);
        // A = 10^(dB/40): ampiezza "a metà" per shelf e peak (RBJ).
        let a = 10f64.powf(gain_db as f64 / 40.0);

        let (b0, b1, b2, a0, a1, a2) = match kind {
            FilterKind::LowPass => {
                let b = (1.0 - cos_w) / 2.0;
                (b, 1.0 - cos_w, b, 1.0 + alpha, -2.0 * cos_w, 1.0 - alpha)
            }
            FilterKind::HighPass => {
                let b = (1.0 + cos_w) / 2.0;
                (b, -(1.0 + cos_w), b, 1.0 + alpha, -2.0 * cos_w, 1.0 - alpha)
            }
            FilterKind::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos_w, 1.0 - alpha),
            FilterKind::AllPass => (
                1.0 - alpha,
                -2.0 * cos_w,
                1.0 + alpha,
                1.0 + alpha,
                -2.0 * cos_w,
                1.0 - alpha,
            ),
            FilterKind::Peak => (
                1.0 + alpha * a,
                -2.0 * cos_w,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos_w,
                1.0 - alpha / a,
            ),
            FilterKind::LowShelf => {
                let t = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos_w + t),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w),
                    a * ((a + 1.0) - (a - 1.0) * cos_w - t),
                    (a + 1.0) + (a - 1.0) * cos_w + t,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos_w),
                    (a + 1.0) + (a - 1.0) * cos_w - t,
                )
            }
            FilterKind::HighShelf => {
                let t = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos_w + t),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w),
                    a * ((a + 1.0) + (a - 1.0) * cos_w - t),
                    (a + 1.0) - (a - 1.0) * cos_w + t,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos_w),
                    (a + 1.0) - (a - 1.0) * cos_w - t,
                )
            }
        };
        let inv = 1.0 / a0;
        self.b0 = b0 * inv;
        self.b1 = b1 * inv;
        self.b2 = b2 * inv;
        self.a1 = a1 * inv;
        self.a2 = a2 * inv;
    }

    /// Un frame stereo in f64 (usato internamente dai filtri in cascata per non
    /// perdere precisione tra uno stadio e l'altro).
    #[inline]
    pub(crate) fn tick(&mut self, l: f64, r: f64) -> (f64, f64) {
        let yl = self.b0 * l + self.z1l;
        self.z1l = flush(self.b1 * l - self.a1 * yl + self.z2l);
        self.z2l = flush(self.b2 * l - self.a2 * yl);
        let yr = self.b0 * r + self.z1r;
        self.z1r = flush(self.b1 * r - self.a1 * yr + self.z2r);
        self.z2r = flush(self.b2 * r - self.a2 * yr);
        (yl, yr)
    }

    #[inline]
    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (a, b) = self.tick(l as f64, r as f64);
        (a as f32, b as f32)
    }

    /// Risposta teorica in ampiezza (dB) alla frequenza `freq`, valutando H(z)
    /// sul cerchio unitario z = e^{jw}.
    pub fn magnitude_db(&self, freq: f32) -> f32 {
        let w = 2.0 * PI * freq as f64 / self.sr;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        let num = nr * nr + ni * ni;
        let den = dr * dr + di * di;
        (10.0 * (num / den.max(1e-300)).max(1e-300).log10()) as f32
    }
}

impl StereoProcessor for Biquad {
    fn process(&mut self, buf: &mut [f32]) {
        for fr in buf.as_chunks_mut::<2>().0.iter_mut() {
            let (l, r) = self.process_frame(fr[0], fr[1]);
            fr[0] = l;
            fr[1] = r;
        }
    }

    fn reset(&mut self) {
        self.z1l = 0.0;
        self.z2l = 0.0;
        self.z1r = 0.0;
        self.z2r = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[test]
    fn lowpass_1k_ha_meno_3_db_al_taglio() {
        let b = Biquad::new(FilterKind::LowPass, 1000.0, std::f32::consts::FRAC_1_SQRT_2, 0.0, SR);
        assert!((b.magnitude_db(1000.0) + 3.0).abs() < 0.2);
        assert!(b.magnitude_db(10_000.0) < -35.0);
    }

    #[test]
    fn peak_piu_6_db() {
        let b = Biquad::new(FilterKind::Peak, 1000.0, 1.0, 6.0, SR);
        assert!((b.magnitude_db(1000.0) - 6.0).abs() < 0.05);
    }

    #[test]
    fn misura_reale_coincide_con_teoria() {
        for &f in &[100.0f32, 1000.0, 3000.0, 8000.0] {
            let mut b = Biquad::new(FilterKind::LowPass, 1000.0, std::f32::consts::FRAC_1_SQRT_2, 0.0, SR);
            let th = b.magnitude_db(f);
            let me = gain_db(&mut b, f, 0.5);
            assert!((th - me).abs() < 0.5, "f={f}: teoria {th} misura {me}");
        }
        for &f in &[200.0f32, 1000.0, 5000.0] {
            let mut b = Biquad::new(FilterKind::Peak, 1000.0, 1.0, 6.0, SR);
            let th = b.magnitude_db(f);
            let me = gain_db(&mut b, f, 0.5);
            assert!((th - me).abs() < 0.5, "peak f={f}: teoria {th} misura {me}");
        }
    }

    #[test]
    fn tutti_i_tipi_sono_finiti() {
        use FilterKind::*;
        for k in [LowPass, HighPass, BandPass, LowShelf, HighShelf, Peak, AllPass] {
            let mut b = Biquad::new(k, 2000.0, 0.9, 6.0, SR);
            assert!(b.magnitude_db(500.0).is_finite());
            let mut buf = sine(500.0, 0.5, 256);
            b.process(&mut buf);
            assert!(buf.iter().all(|x| x.is_finite()));
        }
    }

    #[test]
    fn buffer_da_1_e_4096_frame() {
        let mut b = Biquad::new(FilterKind::HighPass, 100.0, 0.7, 0.0, SR);
        for n in [1usize, 4096] {
            let mut buf = sine(440.0, 0.5, n);
            b.process(&mut buf);
            assert_eq!(buf.len(), n * 2);
        }
        b.reset();
    }
}
