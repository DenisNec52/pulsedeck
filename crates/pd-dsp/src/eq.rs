//! Isolatore DJ a 3 bande (low / mid / high) con incroci Linkwitz-Riley 4° ordine.

use crate::biquad::{Biquad, FilterKind};
use crate::{StereoProcessor, flush};

/// Converte la posizione del knob (0..1) in guadagno lineare.
/// - 0.0 -> 0.0 esatto (kill)
/// - (0, 0.5] -> dB lineare da -40 a 0
/// - (0.5, 1] -> dB lineare da 0 a +6
pub fn eq_knob_to_gain(knob: f32) -> f32 {
    let k = if knob.is_nan() { 0.5 } else { knob.clamp(0.0, 1.0) };
    if k <= 0.0 {
        return 0.0;
    }
    let db = if k <= 0.5 {
        -40.0 + 80.0 * k
    } else {
        12.0 * (k - 0.5)
    };
    10f32.powf(db / 20.0)
}

/// Filtro Linkwitz-Riley 4° ordine = due Butterworth 2° ordine (Q = 1/sqrt(2)) in cascata.
///
/// Perché LR4 e non Butterworth: low-pass e high-pass LR4 alla stessa frequenza
/// sono in fase tra loro e in -6 dB all'incrocio, quindi LP + HP dà ampiezza
/// piatta (somma = filtro passa-tutto). È la base di un isolatore senza "buchi".
#[derive(Clone)]
struct Lr4 {
    a: Biquad,
    b: Biquad,
}

const BUTTERWORTH_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;

impl Lr4 {
    fn new(kind: FilterKind, freq: f32, sr: f32) -> Self {
        Lr4 {
            a: Biquad::new(kind, freq, BUTTERWORTH_Q, 0.0, sr),
            b: Biquad::new(kind, freq, BUTTERWORTH_Q, 0.0, sr),
        }
    }

    #[inline]
    fn tick(&mut self, l: f64, r: f64) -> (f64, f64) {
        let (l, r) = self.a.tick(l, r);
        self.b.tick(l, r)
    }

    fn reset(&mut self) {
        self.a.reset();
        self.b.reset();
    }
}

const XOVER_LOW: f32 = 300.0;
const XOVER_HIGH: f32 = 4000.0;

pub struct Isolator3 {
    lp_low: Lr4,  // LP4 @300 (banda bassa)
    hp_low: Lr4,  // HP4 @300 (tutto il resto)
    ap_lp: Lr4,   // LP4 @4000 applicato alla banda bassa (parte 1 dell'allpass)
    ap_hp: Lr4,   // HP4 @4000 applicato alla banda bassa (parte 2 dell'allpass)
    mid_lp: Lr4,  // LP4 @4000 sul "resto" -> mid
    high_hp: Lr4, // HP4 @4000 sul "resto" -> high
    target: [f64; 3],
    current: [f64; 3],
    smooth: f64,
}

impl Isolator3 {
    pub fn new(sr: f32) -> Self {
        // Costante di tempo ~3 ms: la rampa si assesta in circa 10 ms.
        let smooth = 1.0 - (-1.0 / (0.003 * sr as f64)).exp();
        Isolator3 {
            lp_low: Lr4::new(FilterKind::LowPass, XOVER_LOW, sr),
            hp_low: Lr4::new(FilterKind::HighPass, XOVER_LOW, sr),
            ap_lp: Lr4::new(FilterKind::LowPass, XOVER_HIGH, sr),
            ap_hp: Lr4::new(FilterKind::HighPass, XOVER_HIGH, sr),
            mid_lp: Lr4::new(FilterKind::LowPass, XOVER_HIGH, sr),
            high_hp: Lr4::new(FilterKind::HighPass, XOVER_HIGH, sr),
            target: [1.0; 3],
            current: [1.0; 3],
            smooth,
        }
    }

    /// Guadagni lineari target per le tre bande. Vengono raggiunti con una rampa
    /// morbida (per campione) per evitare click sui cambi di knob.
    pub fn set_gains(&mut self, low: f32, mid: f32, high: f32) {
        self.target = [low, mid, high].map(|g| if g.is_finite() { g.max(0.0) as f64 } else { 1.0 });
    }
}

impl StereoProcessor for Isolator3 {
    fn process(&mut self, buf: &mut [f32]) {
        for fr in buf.as_chunks_mut::<2>().0.iter_mut() {
            let (l, r) = (fr[0] as f64, fr[1] as f64);

            // Banda bassa: LP4@300, poi allpass LR4@4000 (= LP4@4000 + HP4@4000)
            // così la sua fase combacia con quella di mid e high, che hanno
            // già attraversato l'incrocio a 4 kHz. Senza questo passo la somma
            // delle tre bande non sarebbe piatta (cancellazioni vicino a 300 Hz).
            let (ll, lr) = self.lp_low.tick(l, r);
            let (al, ar) = self.ap_lp.tick(ll, lr);
            let (bl, br) = self.ap_hp.tick(ll, lr);
            let (low_l, low_r) = (al + bl, ar + br);

            // Resto (sopra 300 Hz) diviso in mid e high a 4 kHz.
            let (rl, rr) = self.hp_low.tick(l, r);
            let (mid_l, mid_r) = self.mid_lp.tick(rl, rr);
            let (hi_l, hi_r) = self.high_hp.tick(rl, rr);

            // Rampa per campione dei guadagni (un polo); aggancio finale al target
            // altrimenti un "kill" non arriverebbe mai a zero esatto.
            for i in 0..3 {
                let d = self.target[i] - self.current[i];
                self.current[i] = if d.abs() < 1e-7 {
                    self.target[i]
                } else {
                    self.current[i] + d * self.smooth
                };
            }
            let [gl, gm, gh] = self.current;
            fr[0] = flush(low_l * gl + mid_l * gm + hi_l * gh) as f32;
            fr[1] = flush(low_r * gl + mid_r * gm + hi_r * gh) as f32;
        }
    }

    fn reset(&mut self) {
        for f in [
            &mut self.lp_low,
            &mut self.hp_low,
            &mut self.ap_lp,
            &mut self.ap_hp,
            &mut self.mid_lp,
            &mut self.high_hp,
        ] {
            f.reset();
        }
        self.current = self.target;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[test]
    fn knob_to_gain_punti_chiave() {
        assert_eq!(eq_knob_to_gain(0.0), 0.0);
        assert!((eq_knob_to_gain(0.25) - 0.1).abs() < 1e-6); // -20 dB
        assert_eq!(eq_knob_to_gain(0.5), 1.0);
        let max = eq_knob_to_gain(1.0);
        assert!((20.0 * max.log10() - 6.0).abs() < 1e-3);
        assert!((eq_knob_to_gain(0.01) - 10f32.powf(-39.2 / 20.0)).abs() < 1e-6);
    }

    #[test]
    fn somma_piatta_con_guadagni_unitari() {
        let mut iso = Isolator3::new(SR);
        for &f in &[60.0f32, 300.0, 1000.0, 4000.0, 12_000.0] {
            iso.reset();
            let g = gain_db(&mut iso, f, 0.5);
            assert!(g.abs() < 0.5, "f={f} Hz: {g} dB");
        }
    }

    #[test]
    fn kill_low_e_kill_high() {
        let mut iso = Isolator3::new(SR);
        iso.set_gains(0.0, 1.0, 1.0);
        assert!(gain_db(&mut iso, 60.0, 0.5) < -30.0);
        iso.reset();
        assert!(gain_db(&mut iso, 1000.0, 0.5).abs() < 1.0);

        let mut iso = Isolator3::new(SR);
        iso.set_gains(1.0, 1.0, 0.0);
        assert!(gain_db(&mut iso, 12_000.0, 0.5) < -30.0);
        iso.reset();
        assert!(gain_db(&mut iso, 1000.0, 0.5).abs() < 1.0);
    }

    #[test]
    fn kill_mid_taglia_il_centro() {
        let mut iso = Isolator3::new(SR);
        iso.set_gains(1.0, 0.0, 1.0);
        assert!(gain_db(&mut iso, 1000.0, 0.5) < -30.0);
    }

    #[test]
    fn buffer_da_1_e_4096_frame() {
        let mut iso = Isolator3::new(SR);
        for n in [1usize, 4096] {
            let mut buf = sine(440.0, 0.5, n);
            iso.process(&mut buf);
            assert_eq!(buf.len(), n * 2);
            assert!(buf.iter().all(|x| x.is_finite()));
        }
    }
}
