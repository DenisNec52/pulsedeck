//! Waveform a 3 bande (bassi / medi / alti) per la visualizzazione.
//!
//! Scelta: per ogni finestra usiamo l'**RMS** (non il picco). Il picco di un
//! brano compresso è quasi sempre al massimo e produrrebbe una waveform
//! "piatta"; l'RMS segue l'energia percepita e distingue bene kick e hi-hat.

use pd_core::{Track, Waveform};

/// Filtro biquad (forma trasposta II), calcolato in f64 per stabilità a basse frequenze.
/// Coefficienti dal "Audio EQ Cookbook" (Robert Bristow-Johnson), Butterworth (Q = 1/√2).
#[derive(Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn new(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0, z1: 0.0, z2: 0.0 }
    }

    fn lowpass(fc: f64, sr: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * fc / sr;
        let alpha = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let c = w.cos();
        Self::new((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha)
    }

    fn highpass(fc: f64, sr: f64) -> Self {
        let w = 2.0 * std::f64::consts::PI * fc / sr;
        let alpha = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let c = w.cos();
        Self::new((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha)
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[inline]
fn cascade(f: &mut [Biquad; 2], x: f64) -> f64 {
    let y = f[0].process(x);
    f[1].process(y)
}

/// Calcola la waveform a `points_per_sec` punti al secondo.
///
/// Bande: basse < 250 Hz, medie 250..4000 Hz, alte > 4000 Hz.
/// Le tre bande sono normalizzate con **un solo massimo comune**, così le
/// proporzioni reali tra bande restano vere; poi una radice quadrata
/// (curva percettiva) rende leggibili anche i passaggi piano.
pub fn compute_waveform(track: &Track, points_per_sec: u32) -> Waveform {
    let pps = points_per_sec.max(1) as u64;
    let sr = track.sample_rate.max(1) as u64;
    let frames = track.frames();
    let len = (frames as u64 * pps).div_ceil(sr) as usize;

    let srf = sr as f64;
    // Ogni filtro è una cascata di due biquad (4° ordine, -24 dB/ottava): con uno
    // solo le bande sconfinerebbero troppo l'una nell'altra.
    let mut lp_low = [Biquad::lowpass(250.0, srf); 2];
    let mut hp_mid = [Biquad::highpass(250.0, srf); 2];
    let mut lp_mid = [Biquad::lowpass(4000.0, srf); 2];
    let mut hp_high = [Biquad::highpass(4000.0, srf); 2];

    let mut low = Vec::with_capacity(len);
    let mut mid = Vec::with_capacity(len);
    let mut high = Vec::with_capacity(len);

    let s = &track.samples;
    let mut frame = 0usize;
    for i in 0..len {
        // fine della finestra i-esima (intera, senza accumulo di errori di arrotondamento)
        let end = (((i as u64 + 1) * sr) / pps) as usize;
        let end = end.min(frames).max(frame);
        let (mut el, mut em, mut eh) = (0.0f64, 0.0f64, 0.0f64);
        let n = (end - frame).max(1) as f64;
        while frame < end {
            let x = (s[2 * frame] + s[2 * frame + 1]) as f64 * 0.5;
            let l = cascade(&mut lp_low, x);
            let m = cascade(&mut lp_mid, cascade(&mut hp_mid, x));
            let h = cascade(&mut hp_high, x);
            el += l * l;
            em += m * m;
            eh += h * h;
            frame += 1;
        }
        low.push((el / n).sqrt() as f32);
        mid.push((em / n).sqrt() as f32);
        high.push((eh / n).sqrt() as f32);
    }

    // Massimo comune alle tre bande.
    let max = low.iter().chain(&mid).chain(&high).cloned().fold(0.0f32, f32::max);
    if max > 0.0 {
        for v in low.iter_mut().chain(mid.iter_mut()).chain(high.iter_mut()) {
            *v = (*v / max).sqrt();
        }
    }
    Waveform { points_per_sec: points_per_sec.max(1), low, mid, high }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::testsig::tones;

    fn mean(v: &[f32]) -> f32 {
        v.iter().sum::<f32>() / v.len() as f32
    }

    #[test]
    fn sinusoide_100hz_e_tutta_nei_bassi() {
        let t = tones(&[(100.0, 0.5)], 3.0, 44100);
        let w = compute_waveform(&t, 150);
        assert_eq!(w.len(), 450);
        assert!(mean(&w.low) > 5.0 * mean(&w.high), "low {} high {}", mean(&w.low), mean(&w.high));
        assert!(mean(&w.low) > 5.0 * mean(&w.mid));
        assert!(w.low.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn sinusoide_8khz_e_tutta_negli_alti() {
        let t = tones(&[(8000.0, 0.5)], 3.0, 44100);
        let w = compute_waveform(&t, 150);
        assert_eq!(w.len(), 450);
        assert!(mean(&w.high) > 5.0 * mean(&w.low));
    }

    #[test]
    fn lunghezza_e_silenzio() {
        let t = tones(&[(440.0, 0.0)], 2.5, 48000);
        let w = compute_waveform(&t, 150);
        assert_eq!(w.len(), 375);
        assert!(w.low.iter().chain(&w.mid).chain(&w.high).all(|&v| v == 0.0));
    }
}
