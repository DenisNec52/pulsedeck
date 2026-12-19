//! Slot effetto per i deck: contiene tutti e 7 gli effetti già allocati, uno attivo.
//!
//! Mixaggio (dry/wet), con `a` = rampa on/off e `w` = wet:
//! - effetti "a coda" (Echo, Reverb): l'ingresso dell'effetto è `in * a`; l'uscita è
//!   `in*(1 - w*a) + fx*w`. Quando si spegne, `a` scende a 0 (il dry torna pieno)
//!   ma l'effetto continua a girare finché la coda si esaurisce;
//! - gli altri: uscita `in*(1 - w*a) + fx*w*a`.
//!
//! Il cambio di effetto è un crossfade di ~10 ms tra il vecchio (che continua a
//! ricevere l'ingresso) e il nuovo (azzerato, con ingresso in dissolvenza).
//! Da spento il costo è praticamente nullo: il buffer non viene toccato.

use crate::StereoProcessor;
use crate::biquad::{Biquad, FilterKind};
use pd_core::FxKind;
use std::f64::consts::PI;

#[inline]
fn flush32(x: f32) -> f32 {
    if x.abs() < 1e-20 { 0.0 } else { x }
}

/// Valori comuni passati a ogni effetto.
struct Ctx {
    beat: f64, // frame per beat
    p: f32,    // parametro smussato 0..1
    raw: f32,  // parametro target (per le scelte a scatti)
}

/// Linea di ritardo circolare con lettura frazionaria (interpolazione lineare).
struct DelayLine {
    buf: Vec<f32>,
    w: usize,
}

impl DelayLine {
    fn new(max_frames: usize) -> Self {
        DelayLine { buf: vec![0.0; max_frames + 4], w: 0 }
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.w = 0;
    }

    /// Campione scritto `d` frame fa (d >= 1), da leggere PRIMA del `push` corrente.
    #[inline]
    fn tap(&self, d: f32) -> f32 {
        let n = self.buf.len();
        let mut p = self.w as f32 - d;
        if p < 0.0 {
            p += n as f32;
        }
        let i = (p as usize).min(n - 1);
        let fr = p - i as f32;
        let j = if i + 1 == n { 0 } else { i + 1 };
        self.buf[i] * (1.0 - fr) + self.buf[j] * fr
    }

    #[inline]
    fn push(&mut self, x: f32) {
        self.buf[self.w] = x;
        self.w += 1;
        if self.w == self.buf.len() {
            self.w = 0;
        }
    }
}

// ---------------------------------------------------------------- Echo

const ECHO_DIV: [f64; 5] = [0.125, 0.25, 0.5, 0.75, 1.0];
const ECHO_FB: f32 = 0.55;

struct Echo {
    l: DelayLine,
    r: DelayLine,
    delay_s: f32,
    snap: bool,
    max_d: f32,
    coef: f32,
}

impl Echo {
    fn new(sr: f32) -> Self {
        let max = (2.0 * sr) as usize;
        Echo {
            l: DelayLine::new(max),
            r: DelayLine::new(max),
            delay_s: 1.0,
            snap: true,
            max_d: max as f32 - 2.0,
            coef: 1.0 - (-1.0 / (0.05 * sr)).exp(),
        }
    }

    fn reset(&mut self) {
        self.l.clear();
        self.r.clear();
        self.snap = true;
    }

    fn target_delay(&self, c: &Ctx) -> f32 {
        let idx = ((c.raw * 5.0) as usize).min(4);
        ((c.beat * ECHO_DIV[idx]) as f32).clamp(1.0, self.max_d)
    }

    #[inline]
    fn process(&mut self, inl: f32, inr: f32, c: &Ctx) -> (f32, f32) {
        let target = self.target_delay(c);
        if self.snap {
            self.delay_s = target;
            self.snap = false;
        } else {
            // Il tempo d'eco scivola (stile nastro) invece di saltare: niente click.
            self.delay_s += (target - self.delay_s) * self.coef;
        }
        let tl = self.l.tap(self.delay_s);
        let tr = self.r.tap(self.delay_s);
        // Ping-pong: l'ingresso (mono) entra a sinistra, l'eco sinistro rimbalza a
        // destra e quello destro rientra a sinistra con il feedback.
        self.l.push(flush32(0.5 * (inl + inr) + ECHO_FB * tr));
        self.r.push(flush32(tl));
        (tl, tr)
    }
}

// ---------------------------------------------------------------- Reverb (Freeverb)

const COMB_TUNING: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_TUNING: [usize; 4] = [556, 441, 341, 225];
const STEREO_SPREAD: usize = 23;

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    store: f32,
}

impl Comb {
    fn new(n: usize) -> Self {
        Comb { buf: vec![0.0; n.max(1)], idx: 0, store: 0.0 }
    }
    #[inline]
    fn process(&mut self, x: f32, fb: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        // Filtro passa-basso nel feedback: le alte frequenze decadono prima (aria).
        self.store = flush32(out * (1.0 - damp) + self.store * damp);
        self.buf[self.idx] = flush32(x + self.store * fb);
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    idx: usize,
}

impl Allpass {
    fn new(n: usize) -> Self {
        Allpass { buf: vec![0.0; n.max(1)], idx: 0 }
    }
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let b = self.buf[self.idx];
        self.buf[self.idx] = flush32(x + b * 0.5);
        self.idx += 1;
        if self.idx == self.buf.len() {
            self.idx = 0;
        }
        b - x
    }
}

struct Reverb {
    cl: Vec<Comb>,
    cr: Vec<Comb>,
    al: Vec<Allpass>,
    ar: Vec<Allpass>,
}

impl Reverb {
    fn new(sr: f32) -> Self {
        let sc = |n: usize| ((n as f64 * sr as f64 / 44_100.0).round() as usize).max(1);
        Reverb {
            cl: COMB_TUNING.iter().map(|&n| Comb::new(sc(n))).collect(),
            cr: COMB_TUNING.iter().map(|&n| Comb::new(sc(n + STEREO_SPREAD))).collect(),
            al: ALLPASS_TUNING.iter().map(|&n| Allpass::new(sc(n))).collect(),
            ar: ALLPASS_TUNING.iter().map(|&n| Allpass::new(sc(n + STEREO_SPREAD))).collect(),
        }
    }

    fn reset(&mut self) {
        for c in self.cl.iter_mut().chain(self.cr.iter_mut()) {
            c.buf.fill(0.0);
            c.store = 0.0;
        }
        for a in self.al.iter_mut().chain(self.ar.iter_mut()) {
            a.buf.fill(0.0);
        }
    }

    #[inline]
    fn process(&mut self, inl: f32, inr: f32, c: &Ctx) -> (f32, f32) {
        let fb = 0.7 + 0.26 * c.p; // room size
        let x = (inl + inr) * 0.5 * 0.015;
        let (mut l, mut r) = (0.0, 0.0);
        for k in 0..8 {
            l += self.cl[k].process(x, fb, 0.25);
            r += self.cr[k].process(x, fb, 0.25);
        }
        for k in 0..4 {
            l = self.al[k].process(l);
            r = self.ar[k].process(r);
        }
        (l * 3.0, r * 3.0)
    }
}

// ---------------------------------------------------------------- Flanger

struct Flanger {
    l: DelayLine,
    r: DelayLine,
    phase: f64,
    sr: f32,
}

impl Flanger {
    fn new(sr: f32) -> Self {
        let n = (0.006 * sr as f64) as usize + 2;
        Flanger { l: DelayLine::new(n), r: DelayLine::new(n), phase: 0.0, sr }
    }
    fn reset(&mut self) {
        self.l.clear();
        self.r.clear();
        self.phase = 0.0;
    }
    #[inline]
    fn process(&mut self, inl: f32, inr: f32, c: &Ctx) -> (f32, f32) {
        // LFO lungo 4 beat; il canale destro è sfasato di un quarto per l'ampiezza stereo.
        self.phase += 1.0 / (4.0 * c.beat);
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        let fb = c.p * 0.85;
        let lfo = |ph: f64| 0.5 + 0.5 * (2.0 * PI * ph).sin() as f32;
        let dl = (1.0 + 4.0 * lfo(self.phase)) * 1e-3 * self.sr; // 1..5 ms
        let dr = (1.0 + 4.0 * lfo(self.phase + 0.25)) * 1e-3 * self.sr;
        let (tl, tr) = (self.l.tap(dl), self.r.tap(dr));
        self.l.push(flush32(inl + fb * tl));
        self.r.push(flush32(inr + fb * tr));
        // Somma dry + ritardato: crea i "pettini" (notch) che si spostano.
        (0.5 * (inl + tl), 0.5 * (inr + tr))
    }
}

// ---------------------------------------------------------------- Phaser

const PHASER_STAGES: usize = 6;
const PHASER_FB: f32 = 0.5;
const PHASER_UPDATE: u32 = 16;

struct Phaser {
    zl: [f32; PHASER_STAGES],
    zr: [f32; PHASER_STAGES],
    last_l: f32,
    last_r: f32,
    phase: f64,
    a: f32,
    cnt: u32,
    sr: f32,
}

impl Phaser {
    fn new(sr: f32) -> Self {
        Phaser {
            zl: [0.0; PHASER_STAGES],
            zr: [0.0; PHASER_STAGES],
            last_l: 0.0,
            last_r: 0.0,
            phase: 0.0,
            a: 0.0,
            cnt: 0,
            sr,
        }
    }
    fn reset(&mut self) {
        self.zl = [0.0; PHASER_STAGES];
        self.zr = [0.0; PHASER_STAGES];
        self.last_l = 0.0;
        self.last_r = 0.0;
        self.phase = 0.0;
        self.cnt = 0;
    }
    #[inline]
    fn chain(z: &mut [f32; PHASER_STAGES], a: f32, mut x: f32) -> f32 {
        // Allpass del 1° ordine: y = a*x + z; z = x - a*y.
        for s in z.iter_mut() {
            let y = a * x + *s;
            *s = flush32(x - a * y);
            x = y;
        }
        x
    }
    #[inline]
    fn process(&mut self, inl: f32, inr: f32, c: &Ctx) -> (f32, f32) {
        self.phase += 1.0 / (2.0 * c.beat);
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        if self.cnt == 0 {
            // La frequenza centrale degli allpass oscilla (in scala log) tra 250 Hz e 4 kHz;
            // `p` regola quanto ampia è l'oscillazione.
            let depth = 0.1 + 0.9 * c.p as f64;
            let t = 0.5 + 0.5 * (2.0 * PI * self.phase).sin() * depth;
            let f = 250.0 * 16f64.powf(t);
            let tn = (PI * f / self.sr as f64).tan();
            self.a = ((tn - 1.0) / (tn + 1.0)) as f32;
        }
        self.cnt = (self.cnt + 1) % PHASER_UPDATE;
        self.last_l = Self::chain(&mut self.zl, self.a, inl + PHASER_FB * self.last_l);
        self.last_r = Self::chain(&mut self.zr, self.a, inr + PHASER_FB * self.last_r);
        (0.5 * (inl + self.last_l), 0.5 * (inr + self.last_r))
    }
}

// ---------------------------------------------------------------- Gate ritmico

const GATE_DIV: [f64; 5] = [0.0625, 0.125, 0.25, 0.375, 0.5];

struct Gate {
    phase: f64,
    g: f32,
    step: f32,
}

impl Gate {
    fn new(sr: f32) -> Self {
        Gate { phase: 0.0, g: 1.0, step: 1.0 / (0.002 * sr) }
    }
    fn reset(&mut self) {
        self.phase = 0.0;
        self.g = 1.0;
    }
    #[inline]
    fn process(&mut self, inl: f32, inr: f32, c: &Ctx) -> (f32, f32) {
        let idx = ((c.raw * 5.0) as usize).min(4);
        self.phase += 1.0 / (c.beat * GATE_DIV[idx]);
        if self.phase >= 1.0 {
            self.phase -= self.phase.floor();
        }
        // Aperto per la prima metà del periodo, chiuso per la seconda; fronti di 2 ms.
        let target = if self.phase < 0.5 { 1.0 } else { 0.0 };
        self.g = if self.g < target {
            (self.g + self.step).min(target)
        } else {
            (self.g - self.step).max(target)
        };
        (inl * self.g, inr * self.g)
    }
}

// ---------------------------------------------------------------- Bitcrusher

struct Crusher {
    cnt: f32,
    hl: f32,
    hr: f32,
}

impl Crusher {
    fn reset(&mut self) {
        self.cnt = 0.0;
        self.hl = 0.0;
        self.hr = 0.0;
    }
    #[inline]
    fn process(&mut self, inl: f32, inr: f32, c: &Ctx) -> (f32, f32) {
        let bits = 16.0 - 12.0 * c.p; // 16 -> 4 bit
        let levels = (bits - 1.0).exp2();
        let hold = 1.0 + 7.0 * c.p; // riduzione di frequenza fino a 1/8
        self.cnt += 1.0;
        if self.cnt >= hold {
            self.cnt -= hold;
            self.hl = (inl * levels).round() / levels;
            self.hr = (inr * levels).round() / levels;
        }
        (self.hl, self.hr)
    }
}

// ---------------------------------------------------------------- Filtro risonante

struct Reso {
    bq: Biquad,
    cnt: u32,
}

impl Reso {
    fn new(sr: f32) -> Self {
        Reso { bq: Biquad::new(FilterKind::LowPass, 1000.0, 4.0, 0.0, sr), cnt: 0 }
    }
    #[inline]
    fn process(&mut self, inl: f32, inr: f32, c: &Ctx) -> (f32, f32) {
        if self.cnt == 0 {
            let f = 100.0 * 180f32.powf(c.p); // 100 Hz .. 18 kHz, esponenziale
            self.bq.set(FilterKind::LowPass, f, 4.0, 0.0);
        }
        self.cnt = (self.cnt + 1) % 16;
        self.bq.process_frame(inl, inr)
    }
}

// ---------------------------------------------------------------- Slot

#[inline]
fn ramp(cur: f32, target: f32, step: f32) -> f32 {
    if cur < target {
        (cur + step).min(target)
    } else {
        (cur - step).max(target)
    }
}

#[inline]
fn has_tail(k: FxKind) -> bool {
    matches!(k, FxKind::Echo | FxKind::Reverb)
}

pub struct FxSlot {
    sr: f32,
    echo: Echo,
    reverb: Reverb,
    flanger: Flanger,
    phaser: Phaser,
    gate: Gate,
    crusher: Crusher,
    reso: Reso,
    kind: FxKind,
    old: FxKind,
    x: f32, // avanzamento del crossfade tra kind vecchio e nuovo (1 = finito)
    x_step: f32,
    act: f32,
    act_target: f32,
    act_step: f32,
    wet: f32,
    wet_s: f32,
    param: f32,
    param_s: f32,
    smooth: f32,
    beat: f64,
    tail_left: u64,
    live: bool,
}

impl FxSlot {
    pub fn new(sr: f32) -> Self {
        FxSlot {
            sr,
            echo: Echo::new(sr),
            reverb: Reverb::new(sr),
            flanger: Flanger::new(sr),
            phaser: Phaser::new(sr),
            gate: Gate::new(sr),
            crusher: Crusher { cnt: 0.0, hl: 0.0, hr: 0.0 },
            reso: Reso::new(sr),
            kind: FxKind::Echo,
            old: FxKind::Echo,
            x: 1.0,
            x_step: 1.0 / (0.010 * sr),
            act: 0.0,
            act_target: 0.0,
            act_step: 1.0 / (0.020 * sr),
            wet: 0.5,
            wet_s: 0.5,
            param: 0.5,
            param_s: 0.5,
            smooth: 1.0 - (-1.0 / (0.010 * sr)).exp(),
            beat: sr as f64 * 0.5,
            tail_left: 0,
            live: false,
        }
    }

    pub fn kind(&self) -> FxKind {
        self.kind
    }

    #[inline]
    fn inactive(&self) -> bool {
        self.act == 0.0 && self.act_target == 0.0 && self.tail_left == 0
    }

    /// Cambio effetto senza click: crossfade breve, effetto nuovo azzerato.
    pub fn set_kind(&mut self, kind: FxKind) {
        if kind == self.kind {
            return;
        }
        self.reset_kind(kind);
        if self.inactive() {
            self.x = 1.0;
        } else {
            self.old = self.kind;
            self.x = 0.0;
        }
        self.kind = kind;
    }

    pub fn set_on(&mut self, on: bool) {
        let target = if on { 1.0 } else { 0.0 };
        if target == self.act_target {
            return;
        }
        self.act_target = target;
        self.tail_left = if on { 0 } else { self.tail_frames(self.kind) };
    }

    pub fn set_wet(&mut self, v: f32) {
        self.wet = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    }

    pub fn set_param(&mut self, v: f32) {
        self.param = if v.is_nan() { 0.5 } else { v.clamp(0.0, 1.0) };
    }

    /// 0 = ignoto -> 120 BPM.
    pub fn set_bpm(&mut self, bpm: f32) {
        let b = if bpm.is_finite() && bpm > 0.0 { bpm } else { 120.0 };
        self.beat = self.sr as f64 * 60.0 / b.clamp(30.0, 300.0) as f64;
    }

    fn tail_frames(&self, k: FxKind) -> u64 {
        match k {
            FxKind::Echo => (self.echo.delay_s as f64 * 24.0) as u64,
            FxKind::Reverb => (self.sr as f64 * 8.0) as u64,
            _ => 0,
        }
    }

    fn reset_kind(&mut self, k: FxKind) {
        match k {
            FxKind::Echo => self.echo.reset(),
            FxKind::Reverb => self.reverb.reset(),
            FxKind::Flanger => self.flanger.reset(),
            FxKind::Phaser => self.phaser.reset(),
            FxKind::Gate => self.gate.reset(),
            FxKind::Bitcrusher => self.crusher.reset(),
            FxKind::ResonantFilter => self.reso.bq.reset(),
        }
    }

    #[inline]
    fn run(&mut self, k: FxKind, l: f32, r: f32, c: &Ctx) -> (f32, f32) {
        match k {
            FxKind::Echo => self.echo.process(l, r, c),
            FxKind::Reverb => self.reverb.process(l, r, c),
            FxKind::Flanger => self.flanger.process(l, r, c),
            FxKind::Phaser => self.phaser.process(l, r, c),
            FxKind::Gate => self.gate.process(l, r, c),
            FxKind::Bitcrusher => self.crusher.process(l, r, c),
            FxKind::ResonantFilter => self.reso.process(l, r, c),
        }
    }
}

impl StereoProcessor for FxSlot {
    fn process(&mut self, buf: &mut [f32]) {
        for fr in buf.as_chunks_mut::<2>().0.iter_mut() {
            self.wet_s += (self.wet - self.wet_s) * self.smooth;
            self.param_s += (self.param - self.param_s) * self.smooth;

            if self.inactive() && self.x >= 1.0 {
                // Spento e senza coda: segnale invariato, nessun costo.
                if self.live {
                    self.live = false;
                    let k = self.kind;
                    self.reset_kind(k);
                }
                continue;
            }
            self.live = true;
            if self.act == 0.0 && self.act_target == 0.0 {
                self.tail_left -= 1; // la coda si consuma solo a effetto già spento
            }

            let c = Ctx { beat: self.beat, p: self.param_s, raw: self.param };
            let (l, r) = (fr[0], fr[1]);
            let (a, w) = (self.act, self.wet_s);

            // Contributo del kind corrente (ingresso in dissolvenza se appena scelto).
            let k = self.kind;
            let (g, m) = if has_tail(k) { (a, w) } else { (1.0, w * a) };
            let gi = g * self.x;
            let (fl, fr_) = self.run(k, l * gi, r * gi, &c);
            let (mut wl, mut wr) = (fl * m, fr_ * m);

            if self.x < 1.0 {
                let ko = self.old;
                let (g, m) = if has_tail(ko) { (a, w) } else { (1.0, w * a) };
                let (ol, or) = self.run(ko, l * g, r * g, &c);
                let x = self.x;
                wl = ol * m * (1.0 - x) + wl * x;
                wr = or * m * (1.0 - x) + wr * x;
                self.x = (x + self.x_step).min(1.0);
            }

            let dry = 1.0 - w * a;
            fr[0] = l * dry + wl;
            fr[1] = r * dry + wr;
            self.act = ramp(self.act, self.act_target, self.act_step);
        }
    }

    fn reset(&mut self) {
        for k in FxKind::ALL {
            self.reset_kind(k);
        }
        self.tail_left = 0;
        self.x = 1.0;
        self.act = self.act_target;
        self.live = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn noise(n: usize, amp: f32, seed: &mut u32) -> Vec<f32> {
        (0..2 * n)
            .map(|_| {
                *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                amp * ((*seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0)
            })
            .collect()
    }

    fn slot(kind: FxKind) -> FxSlot {
        let mut s = FxSlot::new(SR);
        s.set_kind(kind);
        s.set_wet(1.0);
        s.set_on(true);
        s.set_bpm(120.0);
        s
    }

    #[test]
    fn nessun_nan_ne_picchi() {
        let mut seed = 99;
        for kind in FxKind::ALL {
            for &p in &[0.0f32, 0.5, 1.0] {
                for noisy in [true, false] {
                    let mut s = slot(kind);
                    s.set_param(p);
                    let mut buf = if noisy { noise(96_000, 1.0, &mut seed) } else { sine(220.0, 0.8, 96_000) };
                    for chunk in buf.chunks_mut(1000) {
                        s.process(chunk);
                    }
                    let max = buf.iter().fold(0.0f32, |m, x| m.max(x.abs()));
                    assert!(buf.iter().all(|x| x.is_finite()) && max <= 4.0, "{kind:?} p={p} max={max}");
                }
            }
        }
    }

    #[test]
    fn spento_e_identita() {
        let mut s = FxSlot::new(SR);
        for kind in FxKind::ALL {
            s.set_kind(kind);
            let input = sine(300.0, 0.5, 4800);
            let mut out = input.clone();
            s.process(&mut out);
            assert_eq!(input, out);
        }
    }

    #[test]
    fn echo_ripete_dopo_125_ms() {
        let mut s = slot(FxKind::Echo);
        s.set_param(0.25); // 1/4 di beat = 125 ms a 120 BPM
        let mut warm = vec![0.0f32; 2 * 4800];
        s.process(&mut warm);
        let mut buf = vec![0.0f32; 2 * 20_000];
        buf[0] = 1.0;
        buf[1] = 1.0;
        s.process(&mut buf);
        let (mut best, mut idx) = (0.0f32, 0);
        for i in 1..20_000 {
            if buf[2 * i].abs() > best {
                best = buf[2 * i].abs();
                idx = i;
            }
        }
        assert!((idx as i64 - 6000).abs() <= 48, "ripetizione a frame {idx}");
        assert!(best > 0.5);
    }

    #[test]
    fn coda_eco_continua_dopo_lo_spegnimento() {
        let mut s = slot(FxKind::Echo);
        s.set_param(0.25);
        let mut sig = sine(440.0, 0.5, 24_000);
        s.process(&mut sig);
        s.set_on(false);
        let mut tail = vec![0.0f32; 2 * 6000];
        s.process(&mut tail);
        assert!(tail.iter().any(|x| x.abs() > 0.05));
        // dopo il tempo di coda l'uscita torna a essere solo il dry (silenzio qui)
        let mut later = vec![0.0f32; 2 * 48_000 * 5];
        for c in later.chunks_mut(4096) {
            s.process(c);
        }
        assert!(later[later.len() - 2000..].iter().all(|x| x.abs() < 1e-3));
    }

    #[test]
    fn gate_modula_con_il_periodo_atteso() {
        let mut s = slot(FxKind::Gate);
        s.set_param(0.5); // 1/4 di beat = 125 ms
        let mut seed = 5;
        let mut buf = noise(96_000, 0.5, &mut seed);
        s.process(&mut buf);
        let win = 240;
        let e: Vec<f32> = (0..96_000 / win)
            .map(|w| (0..win).map(|i| buf[2 * (w * win + i)].powi(2)).sum::<f32>())
            .collect();
        let thr = e.iter().sum::<f32>() / e.len() as f32 * 0.5;
        let mut rises = Vec::new();
        for w in 41..e.len() {
            if e[w - 1] < thr && e[w] >= thr {
                rises.push(w * win);
            }
        }
        assert!(rises.len() >= 12, "fronti: {}", rises.len());
        let period = (rises[rises.len() - 1] - rises[0]) as f64 / (rises.len() - 1) as f64;
        assert!((period - 6000.0).abs() < 300.0, "periodo {period}");
    }

    #[test]
    fn cambio_kind_senza_salti() {
        let mut s = slot(FxKind::Echo);
        s.set_param(0.5);
        let input = sine(100.0, 0.5, 48_000 * 3);
        let mut out = input.clone();
        let mut kinds = FxKind::ALL.iter().cycle();
        let mut prev = 0.0f32;
        let mut maxj = 0.0f32;
        for (i, ch) in out.chunks_mut(2 * 2400).enumerate() {
            if i > 0 && i % 2 == 0 {
                s.set_kind(*kinds.next().unwrap());
            }
            s.process(ch);
            for fr in ch.as_chunks::<2>().0 {
                maxj = maxj.max((fr[0] - prev).abs());
                prev = fr[0];
            }
        }
        assert!(maxj <= 0.1, "salto massimo {maxj}");
    }

    #[test]
    fn buffer_da_1_e_4096_frame() {
        for kind in FxKind::ALL {
            let mut s = slot(kind);
            for n in [1usize, 4096] {
                let mut buf = sine(440.0, 0.5, n);
                s.process(&mut buf);
                assert!(buf.iter().all(|x| x.is_finite()));
            }
        }
    }
}
