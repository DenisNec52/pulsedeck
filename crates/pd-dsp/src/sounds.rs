//! Suoni originali per i pad del sampler, sintetizzati da zero (solo std).

use std::f32::consts::TAU;

/// Nomi dei pad, nello stesso ordine di `synth_pad`.
pub const PAD_NAMES: [&str; 8] = [
    "Air horn", "Sirena", "Laser", "Kick", "Snare", "Clap", "Riser", "Sub drop",
];

/// Picco finale dei suoni.
const PEAK: f32 = 0.8;

/// Generatore di rumore xorshift32 deterministico, in [-1, 1).
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 8_388_608.0 - 1.0
    }
}

/// Onda a dente di sega da una fase in [0, 1).
fn saw(phase: f32) -> f32 {
    phase * 2.0 - 1.0
}

/// Onda triangolare in [-1, 1] da una fase qualsiasi (periodo 1).
fn tri(x: f32) -> f32 {
    4.0 * (x.fract() - 0.5).abs() - 1.0
}

/// Avanza un accumulatore di fase di un campione alla frequenza `f`.
fn advance(phase: &mut f32, f: f32, sr: f32) -> f32 {
    let p = *phase;
    *phase = (p + f / sr).fract();
    p
}

/// Genera `dur` secondi di mono chiamando `f(t)` per ogni campione.
fn render(sr: u32, dur: f32, mut f: impl FnMut(f32) -> f32) -> Vec<f32> {
    let n = (dur * sr as f32).round() as usize;
    (0..n).map(|i| f(i as f32 / sr as f32)).collect()
}

/// Normalizza al picco, applica fade-in 5 ms e fade-out 20 ms.
fn finish(mut m: Vec<f32>, sr: u32) -> Vec<f32> {
    let peak = m.iter().fold(0.0_f32, |a, &x| a.max(x.abs()));
    if peak > 0.0 {
        let g = PEAK / peak;
        m.iter_mut().for_each(|x| *x *= g);
    }
    let n = m.len();
    let fin = ((0.005 * sr as f32) as usize).min(n);
    let fout = ((0.020 * sr as f32) as usize).min(n);
    for (i, x) in m.iter_mut().enumerate().take(fin) {
        *x *= i as f32 / fin as f32;
    }
    for i in 0..fout {
        m[n - 1 - i] *= i as f32 / fout as f32;
    }
    m
}

/// Mono -> stereo interleaved; il canale destro può essere ritardato.
fn to_stereo(m: &[f32], delay: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(m.len() * 2);
    for i in 0..m.len() {
        out.push(m[i]);
        out.push(if i >= delay { m[i - delay] } else { 0.0 });
    }
    out
}

/// Suono del pad `index` (0..8) come stereo interleaved a `sr` Hz.
/// Per `index >= 8` restituisce un vettore vuoto.
pub fn synth_pad(index: usize, sr: u32) -> Vec<f32> {
    let srf = sr as f32;
    let mut delay = 0;
    let mono = match index {
        // Air horn: tre denti di sega con vibrato, tre colpi, soft clip.
        0 => {
            delay = (0.0003 * srf).round() as usize;
            let freqs = [440.0_f32, 554.0, 659.0];
            let mut ph = [0.0_f32; 3];
            let hits = [(0.0_f32, 0.18_f32), (0.25, 0.43), (0.5, 1.2)];
            render(sr, 1.2, |t| {
                let vib = 1.0 + 0.005 * (TAU * 6.0 * t).sin();
                let mut s = 0.0;
                for k in 0..3 {
                    s += saw(advance(&mut ph[k], freqs[k] * vib, srf));
                }
                // Inviluppo dei colpi con rampa di 3 ms per evitare click.
                let mut env = 0.0_f32;
                for &(a, b) in &hits {
                    if t >= a && t < b {
                        env = ((t - a) / 0.003).min((b - t) / 0.003).clamp(0.0, 1.0);
                    }
                }
                (s * env * 0.5).tanh()
            })
        }
        // Sirena: sinusoide 600..1200 Hz con LFO triangolare a 2 Hz.
        1 => {
            let mut ph = 0.0;
            render(sr, 2.0, |t| {
                let f = 900.0 + 300.0 * tri(2.0 * t);
                (TAU * advance(&mut ph, f, srf)).sin()
            })
        }
        // Laser: quadra che scende da 3000 a 150 Hz in modo esponenziale.
        2 => {
            let mut ph = 0.0;
            render(sr, 0.5, |t| {
                let f = 3000.0 * (150.0_f32 / 3000.0).powf(t / 0.5);
                let sq = if advance(&mut ph, f, srf) < 0.5 { 1.0 } else { -1.0 };
                sq * (-6.0 * t).exp()
            })
        }
        // Kick: sinusoide 150 -> 45 Hz più un click di rumore di 2 ms.
        3 => {
            let mut ph = 0.0;
            let mut nz = Noise(0x1234_5678);
            render(sr, 0.5, |t| {
                let f = 45.0 + 105.0 * (-t / 0.04).exp();
                let body = (TAU * advance(&mut ph, f, srf)).sin() * (-8.0 * t).exp();
                let click = if t < 0.002 { nz.next() * 0.5 } else { 0.0 };
                body + click
            })
        }
        // Snare: tono a 180 Hz più rumore.
        4 => {
            let mut ph = 0.0;
            let mut nz = Noise(0x9e37_79b9);
            render(sr, 0.35, |t| {
                let tone = (TAU * advance(&mut ph, 180.0, srf)).sin() * (-20.0 * t).exp();
                tone + nz.next() * (-12.0 * t).exp() * 0.7
            })
        }
        // Clap: tre burst di rumore ravvicinati, coda e passa-alto a un polo.
        5 => {
            let mut nz = Noise(0xdead_beef);
            let (mut px, mut py) = (0.0_f32, 0.0_f32);
            render(sr, 0.4, |t| {
                let mut env = 0.0;
                for start in [0.0_f32, 0.01, 0.02] {
                    if t >= start {
                        env += (-120.0 * (t - start)).exp();
                    }
                }
                if t >= 0.02 {
                    env += (-15.0 * (t - 0.02)).exp();
                }
                let x = nz.next() * env;
                let y = 0.9 * (py + x - px);
                px = x;
                py = y;
                y
            })
        }
        // Riser: rumore con passa-basso che si apre più sinusoide in salita.
        6 => {
            let mut ph = 0.0;
            let mut nz = Noise(0x2545_f491);
            let mut lp = 0.0_f32;
            render(sr, 3.0, |t| {
                let u = t / 3.0;
                lp += (0.02 + 0.9 * u * u) * (nz.next() - lp);
                let f = 200.0 * 10.0_f32.powf(u);
                let s = (TAU * advance(&mut ph, f, srf)).sin() * 0.3;
                (lp + s) * u
            })
        }
        // Sub drop: sinusoide 120 -> 30 Hz con decadimento.
        7 => {
            let mut ph = 0.0;
            render(sr, 1.5, |t| {
                let f = 120.0 * 0.25_f32.powf(t / 1.5);
                (TAU * advance(&mut ph, f, srf)).sin() * (-2.5 * t).exp()
            })
        }
        _ => return Vec::new(),
    };
    to_stereo(&finish(mono, sr), delay)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 44_100;
    const DURS: [f32; 8] = [1.2, 2.0, 0.5, 0.5, 0.35, 0.4, 3.0, 1.5];

    #[test]
    fn tutti_i_pad_sono_validi() {
        for i in 0..8 {
            let v = synth_pad(i, SR);
            assert!(!v.is_empty(), "pad {i} vuoto");
            assert_eq!(v.len() % 2, 0, "pad {i} non stereo");
            assert!(v.iter().all(|x| x.is_finite() && x.abs() <= 1.0), "pad {i}");
            let peak = v.iter().fold(0.0_f32, |a, &x| a.max(x.abs()));
            assert!(peak > 0.3, "pad {i} troppo basso: {peak}");
        }
    }

    #[test]
    fn indice_fuori_range_e_vuoto() {
        assert!(synth_pad(8, SR).is_empty());
        assert!(synth_pad(usize::MAX, SR).is_empty());
    }

    #[test]
    fn durate_attese() {
        for (i, d) in DURS.iter().enumerate() {
            let secs = synth_pad(i, SR).len() as f32 / 2.0 / SR as f32;
            assert!((secs - d).abs() <= d * 0.01, "pad {i}: {secs} s");
        }
    }

    #[test]
    fn nomi_completi() {
        assert_eq!(PAD_NAMES.len(), 8);
    }
}
