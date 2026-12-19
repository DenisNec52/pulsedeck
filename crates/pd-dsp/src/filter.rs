//! Filtro DJ a un solo knob: sinistra passa-basso, destra passa-alto, centro bypass.

use crate::biquad::{Biquad, FilterKind};
use crate::{StereoProcessor, flush};

const DEAD_LO: f32 = 0.47;
const DEAD_HI: f32 = 0.53;
const LP_MIN_HZ: f32 = 80.0; // knob 0.0
const LP_MAX_HZ: f32 = 20_000.0; // knob 0.47
const HP_MIN_HZ: f32 = 20.0; // knob 0.53
const HP_MAX_HZ: f32 = 10_000.0; // knob 1.0
const Q: f32 = 1.0;
/// Ogni quanti frame si ricalcolano i coefficienti (seno/coseno costano).
const BLOCK: usize = 32;

/// Due biquad in cascata = 4 poli (24 dB/ottava).
#[derive(Clone)]
struct Chain {
    a: Biquad,
    b: Biquad,
    kind: FilterKind,
    /// ln(frequenza di taglio in Hz) corrente (smussata).
    lf: f64,
    /// ln(frequenza) obiettivo.
    lf_target: f64,
    /// peso (0..1) di questa catena nell'uscita, con rampa.
    mix: f32,
    mix_target: f32,
}

impl Chain {
    fn new(kind: FilterKind, edge_hz: f32, sr: f32) -> Self {
        Chain {
            a: Biquad::new(kind, edge_hz, Q, 0.0, sr),
            b: Biquad::new(kind, edge_hz, Q, 0.0, sr),
            kind,
            lf: (edge_hz as f64).ln(),
            lf_target: (edge_hz as f64).ln(),
            mix: 0.0,
            mix_target: 0.0,
        }
    }

    #[inline]
    fn active(&self) -> bool {
        self.mix > 0.0 || self.mix_target > 0.0
    }

    fn retune(&mut self) {
        let f = self.lf.exp() as f32;
        self.a.set(self.kind, f, Q, 0.0);
        self.b.set(self.kind, f, Q, 0.0);
    }

    fn reset(&mut self) {
        self.a.reset();
        self.b.reset();
    }
}

pub struct DjFilter {
    lp: Chain,
    hp: Chain,
    dry: f32,
    dry_target: f32,
    /// passo della rampa del crossfade per campione (~20 ms)
    mix_step: f32,
    /// coefficiente di smussamento della frequenza, applicato ogni BLOCK frame (~10 ms)
    freq_coef: f64,
    counter: usize,
}

#[inline]
fn ramp(cur: f32, target: f32, step: f32) -> f32 {
    if cur < target {
        (cur + step).min(target)
    } else {
        (cur - step).max(target)
    }
}

impl DjFilter {
    pub fn new(sr: f32) -> Self {
        DjFilter {
            lp: Chain::new(FilterKind::LowPass, LP_MAX_HZ, sr),
            hp: Chain::new(FilterKind::HighPass, HP_MIN_HZ, sr),
            dry: 1.0,
            dry_target: 1.0,
            mix_step: 1.0 / (0.020 * sr),
            freq_coef: 1.0 - (-(BLOCK as f64) / (0.010 * sr as f64)).exp(),
            counter: 0,
        }
    }

    /// 0..1. Zona morta 0.47..0.53 = bypass; sotto passa-basso da 20 kHz a 80 Hz
    /// (scala esponenziale), sopra passa-alto da 20 Hz a 10 kHz.
    pub fn set_knob(&mut self, knob: f32) {
        let k = if knob.is_nan() { 0.5 } else { knob.clamp(0.0, 1.0) };
        let (lp_on, hp_on);
        if k < DEAD_LO {
            // Interpolazione lineare del logaritmo della frequenza = scala esponenziale.
            let t = (k / DEAD_LO) as f64;
            let (a, b) = ((LP_MIN_HZ as f64).ln(), (LP_MAX_HZ as f64).ln());
            self.lp.lf_target = a + (b - a) * t;
            lp_on = true;
            hp_on = false;
        } else if k > DEAD_HI {
            let t = ((k - DEAD_HI) / (1.0 - DEAD_HI)) as f64;
            let (a, b) = ((HP_MIN_HZ as f64).ln(), (HP_MAX_HZ as f64).ln());
            self.hp.lf_target = a + (b - a) * t;
            lp_on = false;
            hp_on = true;
        } else {
            lp_on = false;
            hp_on = false;
        }
        // Le catene non attive "riposano" al bordo aperto, così rientrare è dolce.
        if !lp_on {
            self.lp.lf_target = (LP_MAX_HZ as f64).ln();
        }
        if !hp_on {
            self.hp.lf_target = (HP_MIN_HZ as f64).ln();
        }
        let was_inactive = !self.lp.active() || !self.hp.active();
        self.lp.mix_target = lp_on as u8 as f32;
        self.hp.mix_target = hp_on as u8 as f32;
        self.dry_target = (!lp_on && !hp_on) as u8 as f32;
        if was_inactive {
            // Una catena appena attivata deve avere coefficienti aggiornati subito.
            self.counter = 0;
        }
    }

    #[inline]
    fn bypassed(&self) -> bool {
        self.dry == 1.0 && self.dry_target == 1.0 && !self.lp.active() && !self.hp.active()
    }

    fn block_update(&mut self) {
        for c in [&mut self.lp, &mut self.hp] {
            c.lf += (c.lf_target - c.lf) * self.freq_coef;
            if c.active() {
                c.retune();
            }
        }
    }
}

impl StereoProcessor for DjFilter {
    fn process(&mut self, buf: &mut [f32]) {
        for fr in buf.as_chunks_mut::<2>().0.iter_mut() {
            if self.counter == 0 {
                self.block_update();
            }
            self.counter = (self.counter + 1) % BLOCK;

            if self.bypassed() {
                continue; // segnale invariato, bit per bit
            }
            let (l, r) = (fr[0] as f64, fr[1] as f64);
            let mut out_l = l * self.dry as f64;
            let mut out_r = r * self.dry as f64;
            for c in [&mut self.lp, &mut self.hp] {
                if c.active() {
                    let (a, b) = c.a.tick(l, r);
                    let (a, b) = c.b.tick(a, b);
                    out_l += a * c.mix as f64;
                    out_r += b * c.mix as f64;
                }
                c.mix = ramp(c.mix, c.mix_target, self.mix_step);
                if !c.active() {
                    c.reset(); // niente residui quando verrà riattivata
                }
            }
            self.dry = ramp(self.dry, self.dry_target, self.mix_step);
            fr[0] = flush(out_l) as f32;
            fr[1] = flush(out_r) as f32;
        }
    }

    fn reset(&mut self) {
        self.lp.reset();
        self.hp.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[test]
    fn bypass_al_centro_identico() {
        let mut f = DjFilter::new(SR);
        f.set_knob(0.1);
        let mut warm = sine(1000.0, 0.5, 4800);
        f.process(&mut warm);
        f.set_knob(0.5);
        let mut warm = sine(1000.0, 0.5, 4800); // 100 ms > crossfade di 20 ms
        f.process(&mut warm);
        let input = sine(440.0, 0.5, 4800);
        let mut out = input.clone();
        f.process(&mut out);
        assert_eq!(input, out);
    }

    #[test]
    fn knob_basso_passa_basso() {
        let mut f = DjFilter::new(SR);
        f.set_knob(0.1);
        assert!(gain_db(&mut f, 5000.0, 0.5) < -20.0);
        f.reset();
        assert!(gain_db(&mut f, 100.0, 0.5).abs() < 1.5);
    }

    #[test]
    fn knob_alto_passa_alto() {
        let mut f = DjFilter::new(SR);
        f.set_knob(0.95);
        assert!(gain_db(&mut f, 100.0, 0.5) < -20.0);
        f.reset();
        assert!(gain_db(&mut f, 12_000.0, 0.5).abs() < 3.0);
    }

    #[test]
    fn spazzata_senza_nan_ne_picchi() {
        let mut f = DjFilter::new(SR);
        let mut seed = 12345u32;
        let mut out_all_ok = true;
        for step in 0..=1000 {
            f.set_knob(step as f32 / 1000.0);
            let mut buf = [0.0f32; 128];
            for x in buf.iter_mut() {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *x = (seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0;
            }
            f.process(&mut buf);
            out_all_ok &= buf.iter().all(|x| x.is_finite() && x.abs() <= 4.0);
        }
        // ...e ritorno da 1 a 0.
        for step in (0..=1000).rev() {
            f.set_knob(step as f32 / 1000.0);
            let mut buf = [0.7f32; 128];
            f.process(&mut buf);
            out_all_ok &= buf.iter().all(|x| x.is_finite() && x.abs() <= 4.0);
        }
        assert!(out_all_ok);
    }

    #[test]
    fn buffer_da_1_e_4096_frame() {
        let mut f = DjFilter::new(SR);
        f.set_knob(0.2);
        for n in [1usize, 4096] {
            let mut buf = sine(440.0, 0.5, n);
            f.process(&mut buf);
            assert_eq!(buf.len(), n * 2);
        }
    }
}
