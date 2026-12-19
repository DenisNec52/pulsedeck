//! Limiter master con lookahead.
//!
//! Idea: il segnale audio viene ritardato di D = N-1 campioni (N = 1.5 ms). Prima
//! di uscire, ogni campione ha già "visto" in anticipo cosa sta arrivando e il
//! guadagno ha avuto il tempo di scendere dolcemente (rampa lunga N campioni)
//! invece di tagliare di colpo il picco (distorsione).
//!
//! Catena del guadagno, per ogni frame in ingresso:
//! 1. `req`  = guadagno necessario a tenere il picco sotto il ceiling (<= 1);
//! 2. `env`  = attacco istantaneo, rilascio esponenziale (~150 ms): env <= req;
//! 3. `min`  = minimo di `env` sugli ultimi N campioni;
//! 4. `gain` = media mobile su N campioni di `min` (smussa le discese).
//!
//! Con ritardo D = N-1 si dimostra che gain(k) <= env(k) <= req(k) per ogni
//! campione k in uscita: il picco non supera mai il ceiling.

use crate::StereoProcessor;

const CEILING: f64 = 0.97;

pub struct Limiter {
    enabled: bool,
    n: usize,
    pos: usize,
    delay_l: Vec<f32>,
    delay_r: Vec<f32>,
    env_hist: Vec<f64>,
    min_hist: Vec<f64>,
    env: f64,
    release: f64,
    gr: f32,
}

impl Limiter {
    pub fn new(sr: f32) -> Self {
        let n = ((0.0015 * sr as f64).round() as usize).max(2);
        Limiter {
            enabled: true,
            n,
            pos: 0,
            delay_l: vec![0.0; n],
            delay_r: vec![0.0; n],
            env_hist: vec![1.0; n],
            min_hist: vec![1.0; n],
            env: 1.0,
            release: 1.0 - (-1.0 / (0.150 * sr as f64)).exp(),
            gr: 0.0,
        }
    }

    pub fn set_enabled(&mut self, on: bool) {
        if on && !self.enabled {
            self.clear(); // niente audio vecchio nella coda
        }
        self.enabled = on;
        if !on {
            self.gr = 0.0;
        }
    }

    /// 0 = nessuna riduzione, 1 = silenzio (per il display).
    pub fn gain_reduction(&self) -> f32 {
        self.gr
    }

    fn clear(&mut self) {
        self.delay_l.fill(0.0);
        self.delay_r.fill(0.0);
        self.env_hist.fill(1.0);
        self.min_hist.fill(1.0);
        self.env = 1.0;
        self.pos = 0;
        self.gr = 0.0;
    }
}

impl StereoProcessor for Limiter {
    fn process(&mut self, buf: &mut [f32]) {
        if !self.enabled {
            return; // spento: segnale invariato e senza ritardo
        }
        let n = self.n;
        for fr in buf.as_chunks_mut::<2>().0.iter_mut() {
            let l = if fr[0].is_finite() { fr[0] } else { 0.0 };
            let r = if fr[1].is_finite() { fr[1] } else { 0.0 };

            // 1-2: guadagno richiesto (link stereo: si guarda il canale più forte).
            let peak = l.abs().max(r.abs()) as f64;
            let req = if peak > CEILING { CEILING / peak } else { 1.0 };
            self.env = if req < self.env {
                req
            } else {
                self.env + (req - self.env) * self.release
            }
            .min(req);

            // 3: minimo sulla finestra di N campioni.
            self.env_hist[self.pos] = self.env;
            let mut m = 1.0f64;
            for &e in &self.env_hist {
                m = m.min(e);
            }
            // 4: media mobile su N campioni del minimo.
            self.min_hist[self.pos] = m;
            let mut sum = 0.0f64;
            for &v in &self.min_hist {
                sum += v;
            }
            let gain = sum / n as f64;

            // Ritardo: scrivo il nuovo campione, leggo il più vecchio (N-1 frame fa).
            self.delay_l[self.pos] = l;
            self.delay_r[self.pos] = r;
            self.pos = (self.pos + 1) % n;
            let dl = self.delay_l[self.pos];
            let dr = self.delay_r[self.pos];

            fr[0] = (dl as f64 * gain) as f32;
            fr[1] = (dr as f64 * gain) as f32;
            self.gr = (1.0 - gain) as f32;
        }
    }

    fn reset(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[test]
    fn sinusoide_forte_non_supera_il_ceiling() {
        let mut lim = Limiter::new(SR);
        let mut buf = sine(440.0, 4.0, 48_000);
        lim.process(&mut buf);
        let max = buf.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(max <= 0.97 + 1e-4, "max {max}");
        assert!(lim.gain_reduction() > 0.5);
    }

    #[test]
    fn sinusoide_debole_invariata_a_parte_il_ritardo() {
        let mut lim = Limiter::new(SR);
        let input = sine(440.0, 0.5, 4800);
        let mut out = input.clone();
        lim.process(&mut out);
        let d = lim.n - 1;
        for k in d..4800 {
            assert!((out[2 * k] - input[2 * (k - d)]).abs() < 1e-6, "frame {k}");
        }
        assert!(lim.gain_reduction().abs() < 1e-6);
    }

    #[test]
    fn spento_passa_invariato() {
        let mut lim = Limiter::new(SR);
        lim.set_enabled(false);
        let input = sine(440.0, 4.0, 1000);
        let mut out = input.clone();
        lim.process(&mut out);
        assert_eq!(input, out);
    }

    #[test]
    fn rilascia_dopo_il_picco() {
        let mut lim = Limiter::new(SR);
        let mut burst = sine(440.0, 4.0, 4800);
        lim.process(&mut burst);
        let mut quiet = sine(440.0, 0.3, 48_000);
        lim.process(&mut quiet);
        assert!(lim.gain_reduction() < 0.05);
    }

    #[test]
    fn buffer_da_1_e_4096_frame() {
        let mut lim = Limiter::new(SR);
        for n in [1usize, 4096] {
            let mut buf = sine(440.0, 2.0, n);
            lim.process(&mut buf);
            assert_eq!(buf.len(), n * 2);
            assert!(buf.iter().all(|x| x.is_finite() && x.abs() <= 0.97 + 1e-4));
        }
    }
}
