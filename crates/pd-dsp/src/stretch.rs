//! Time-stretch WSOLA (Waveform Similarity Overlap-Add) per il keylock:
//! cambia la velocità del brano senza cambiare l'intonazione.
//!
//! Idea: si taglia il brano in "grani" di ~40 ms, ognuno pesato con una finestra
//! di Hann, e si sommano con sovrapposizione del 50 % (la Hann periodica a 50 %
//! somma esattamente a 1). A tempo 1.0 i grani si prendono a passo di mezzo
//! grano e il suono è identico all'originale. Con tempo > 1 i grani sorgente
//! vengono presi più distanti (si "salta" materiale = più veloce), con tempo < 1
//! più vicini (si ripete materiale). Il difetto: se i grani vengono incollati
//! in punti a caso, le onde non sono in fase e si sente un "ronzio". WSOLA lo
//! evita cercando, intorno alla posizione nominale (±10 ms), il punto in cui il
//! grano sorgente assomiglia di più alla *continuazione naturale* del grano
//! precedente (massima correlazione normalizzata): così la forma d'onda resta
//! continua. La ricerca è fatta su un segnale mono decimato di 4 (grossolana) e
//! poi affinata a piena risoluzione su ±3 campioni.
//!
//! Costo stimato: per ogni grano (hs = 960 frame d'uscita a 48 kHz) circa 58k MAC
//! di correlazione grossolana + ~1.7k MAC di affinamento + ~2.5k letture mono +
//! 1920 letture stereo del grano. Per frame d'uscita: ~60 MAC + ~5 letture
//! (con interpolazione del chiamante): nell'ordine di 200-300 operazioni float,
//! cioè ~10-15 Mflop/s per deck, <1 % di un core: 4 deck sono tranquilli.

use std::f64::consts::PI;

const DEC: usize = 4; // decimazione della ricerca grossolana
const REFINE: isize = 3; // affinamento a piena risoluzione: ±3 frame

pub struct Wsola {
    g: usize,  // lunghezza grano (frame)
    hs: usize, // passo di sintesi = g/2
    search: usize,
    win: Vec<f32>,  // finestra di Hann periodica, lunga g
    acc: Vec<f32>,  // accumulo overlap-add stereo interleaved, g frame
    tmpl: Vec<f32>, // modello mono decimato (hs/DEC)
    cand: Vec<f32>, // finestra di ricerca mono decimata
    ridx: usize,    // frame già consumati dal blocco pronto acc[0..hs]
    primed: bool,   // c'è già un grano precedente?
    prev_start: f64,
    last_pos: f64, // ultimo `pos` scritto: se cambia da fuori è un salto
}

impl Wsola {
    pub fn new(sr: f32) -> Self {
        let hs = (((0.020 * sr as f64) / DEC as f64).round() as usize).max(4) * DEC;
        let g = 2 * hs;
        let search = (((0.010 * sr as f64) / DEC as f64).round() as usize).max(1) * DEC;
        let win = (0..g)
            .map(|i| (0.5 * (1.0 - (2.0 * PI * i as f64 / g as f64).cos())) as f32)
            .collect();
        Wsola {
            g,
            hs,
            search,
            win,
            acc: vec![0.0; 2 * g],
            tmpl: vec![0.0; hs / DEC],
            cand: vec![0.0; 2 * search / DEC + hs / DEC + 2],
            ridx: hs,
            primed: false,
            prev_start: 0.0,
            last_pos: f64::NAN,
        }
    }

    /// Da chiamare dopo seek/salti: il prossimo grano parte da `*pos` senza ricerca.
    pub fn reset(&mut self) {
        self.primed = false;
        self.ridx = self.hs;
        self.acc.fill(0.0);
        self.last_pos = f64::NAN;
    }

    #[inline]
    fn mono<R: Fn(f64) -> (f32, f32)>(read: &R, p: f64) -> f32 {
        let (l, r) = read(p);
        0.5 * (l + r)
    }

    /// Crea il prossimo grano con posizione nominale `q` e lo somma in `acc`.
    fn make_grain<R: Fn(f64) -> (f32, f32)>(&mut self, read: &R, q: f64, step: f64) {
        let (hs, m) = (self.hs, self.hs / DEC);
        let mut start = q;
        if self.primed {
            // Modello: la continuazione naturale del grano precedente.
            for (k, t) in self.tmpl.iter_mut().enumerate() {
                *t = Self::mono(read, self.prev_start + (hs + DEC * k) as f64 * step);
            }
            // Finestra di ricerca decimata: offset d = DEC*k - search (in frame d'uscita).
            let s = self.search as isize;
            let na = 2 * self.search / DEC + 1; // numero di candidati
            for (k, slot) in self.cand.iter_mut().enumerate().take(na + m - 1) {
                let d = (DEC * k) as isize - s;
                *slot = Self::mono(read, q + d as f64 * step);
            }
            let center = (self.search / DEC) as isize;
            let mut e: f32 = self.cand[..m].iter().map(|x| x * x).sum();
            let (mut best_a, mut best_score) = (center as usize, f32::NEG_INFINITY);
            for a in 0..na {
                let c: f32 = self.tmpl.iter().zip(&self.cand[a..a + m]).map(|(t, x)| t * x).sum();
                let d = (DEC as isize * (a as isize - center)).unsigned_abs() as f32;
                // Correlazione normalizzata + piccola penalità per l'allontanamento dal
                // centro (a parità di somiglianza, es. silenzio, meglio non muoversi).
                let score = c / (e.max(0.0) + 1e-9).sqrt() - 1e-4 * d;
                if score > best_score {
                    best_score = score;
                    best_a = a;
                }
                if a + 1 < na {
                    e += self.cand[a + m] * self.cand[a + m] - self.cand[a] * self.cand[a];
                }
            }
            // Affinamento a piena risoluzione attorno al migliore grossolano.
            let d0 = DEC as isize * (best_a as isize - center);
            let mut best_d = d0;
            let mut best_fine = f32::NEG_INFINITY;
            for d in d0 - REFINE..=d0 + REFINE {
                if d.abs() > s {
                    continue;
                }
                let (mut c, mut en) = (0.0f32, 0.0f32);
                for (k, t) in self.tmpl.iter().enumerate() {
                    let x = Self::mono(read, q + (d + (DEC * k) as isize) as f64 * step);
                    c += *t * x;
                    en += x * x;
                }
                let score = c / (en + 1e-9).sqrt() - 1e-4 * d.unsigned_abs() as f32;
                if score > best_fine {
                    best_fine = score;
                    best_d = d;
                }
            }
            start = q + best_d as f64 * step;
            // Scorri l'accumulo: la seconda metà del grano vecchio diventa la prima.
            self.acc.copy_within(2 * hs.., 0);
            self.acc[2 * hs..].fill(0.0);
        } else {
            self.acc.fill(0.0);
        }
        // Somma il grano pesato. Il primo grano dopo un reset non ha il fade-in
        // (prima metà a peso 1) per non "mangiare" l'attacco dopo un salto.
        for i in 0..self.g {
            let w = if !self.primed && i < hs { 1.0 } else { self.win[i] };
            let (l, r) = read(start + i as f64 * step);
            self.acc[2 * i] += l * w;
            self.acc[2 * i + 1] += r * w;
        }
        self.primed = true;
        self.prev_start = start;
        self.ridx = 0;
    }

    /// Riempie `out` (stereo interleaved). `read(p)` dà il frame del brano alla
    /// posizione frazionaria `p` (0 fuori dal brano). `*pos` avanza di
    /// frames*step*tempo. `step` = frame brano per frame d'uscita a velocità 1.
    /// `tempo` 0.5..2.0. Funziona con blocchi di qualsiasi lunghezza.
    pub fn render<R: Fn(f64) -> (f32, f32)>(
        &mut self,
        read: R,
        pos: &mut f64,
        step: f64,
        tempo: f64,
        out: &mut [f32],
    ) {
        let tempo = if tempo.is_finite() { tempo.clamp(0.5, 2.0) } else { 1.0 };
        let step = if step.is_finite() { step.max(1e-6) } else { 1.0 };
        // Se qualcuno ha spostato `pos` (seek, loop) senza reset, trattalo come salto.
        if pos.to_bits() != self.last_pos.to_bits() {
            self.primed = false;
            self.ridx = self.hs;
        }
        let frames = out.len() / 2;
        let mut cur = *pos;
        let mut o = 0;
        while o < frames {
            if self.ridx >= self.hs {
                self.make_grain(&read, cur, step);
            }
            let n = (frames - o).min(self.hs - self.ridx);
            out[2 * o..2 * (o + n)].copy_from_slice(&self.acc[2 * self.ridx..2 * (self.ridx + n)]);
            self.ridx += n;
            o += n;
            cur += n as f64 * step * tempo;
        }
        *pos = cur;
        self.last_pos = cur;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn sine_read(freq: f64) -> impl Fn(f64) -> (f32, f32) {
        move |p: f64| {
            if p < 0.0 {
                return (0.0, 0.0);
            }
            let s = (0.5 * (2.0 * PI * freq * p / SR as f64).sin()) as f32;
            (s, s)
        }
    }

    fn crossings_hz(out: &[f32]) -> f64 {
        let frames = out.len() / 2;
        let start = frames / 10;
        let mut n = 0;
        for i in start + 1..frames {
            if out[2 * (i - 1)] < 0.0 && out[2 * i] >= 0.0 {
                n += 1;
            }
        }
        n as f64 / ((frames - start) as f64 / SR as f64)
    }

    #[test]
    fn intonazione_invariata_e_avanzamento() {
        for &tempo in &[1.25f64, 0.8, 1.0] {
            let mut w = Wsola::new(SR);
            let mut pos = 1000.0;
            let mut out = vec![0.0f32; 2 * 48_000];
            w.render(sine_read(440.0), &mut pos, 1.0, tempo, &mut out);
            let f = crossings_hz(&out);
            assert!((f - 440.0).abs() < 4.4, "tempo {tempo}: {f} Hz");
            let adv = pos - 1000.0;
            assert!((adv - 48_000.0 * tempo).abs() < 1920.0, "avanzamento {adv}");
            assert!(out.iter().all(|x| x.is_finite()));
        }
    }

    #[test]
    fn tempo_1_mantiene_il_livello() {
        let mut w = Wsola::new(SR);
        let mut pos = 0.0;
        let mut out = vec![0.0f32; 2 * 48_000];
        w.render(sine_read(440.0), &mut pos, 1.0, 1.0, &mut out);
        let input: Vec<f32> = (0..48_000)
            .flat_map(|i| {
                let (l, r) = sine_read(440.0)(i as f64);
                [l, r]
            })
            .collect();
        assert!((rms_db(&out) - rms_db(&input)).abs() < 1.0);
    }

    #[test]
    fn blocchi_diversi_stesso_avanzamento() {
        let mut ends = Vec::new();
        for &blk in &[1usize, 64, 1000] {
            let mut w = Wsola::new(SR);
            let mut pos = 0.0;
            let mut buf = vec![0.0f32; 2 * blk];
            let mut done = 0;
            let mut all = Vec::new();
            while done < 20_000 {
                w.render(sine_read(440.0), &mut pos, 1.0, 1.3, &mut buf);
                all.extend_from_slice(&buf);
                done += blk;
            }
            assert!(all.iter().all(|x| x.is_finite()));
            ends.push((pos, done));
        }
        for (p, d) in &ends {
            assert!((p - *d as f64 * 1.3).abs() < 1e-6 * *d as f64 + 1e-6, "{p} {d}");
        }
    }

    #[test]
    fn tempo_variabile_e_step_diverso() {
        let mut w = Wsola::new(SR);
        let mut pos = 0.0;
        let mut out = vec![0.0f32; 2 * 500];
        for i in 0..200 {
            let tempo = 0.5 + 1.5 * (i % 7) as f64 / 6.0;
            w.render(sine_read(300.0), &mut pos, 44_100.0 / 48_000.0, tempo, &mut out);
            assert!(out.iter().all(|x| x.is_finite() && x.abs() < 1.5));
        }
        w.reset();
        pos = 5000.0;
        w.render(sine_read(300.0), &mut pos, 1.0, 1.0, &mut out);
        assert!((out[0] - sine_read(300.0)(5000.0).0).abs() < 1e-5); // riparte esattamente da pos
    }
}
