//! Canale del mixer: la catena che ogni deck attraversa prima del master.
//!
//! ```text
//! deck → trim → EQ (isolatore 3 bande) → filtro → FX ×3 → fader → [crossfader] → master
//!                                                         └──→ (PFL) cuffia
//! ```
//! L'ordine è quello dei mixer DJ veri: il trim regola il livello d'ingresso,
//! l'EQ "scolpisce" il suono, il fader decide quanto va in sala.

use pd_core::{EqBand, FX_SLOTS, FxKind, XfCurve, XfSide};
use pd_dsp::{DjFilter, FxSlot, Isolator3, StereoProcessor, eq_knob_to_gain};

use crate::smooth::Smoothed;

pub struct Channel {
    trim: Smoothed,
    eq: Isolator3,
    eq_knobs: [f32; 3],
    eq_kill: [bool; 3],
    filter: DjFilter,
    fx: [FxSlot; FX_SLOTS],
    fader: Smoothed,
    xf_gain: Smoothed,
    pub xf_side: XfSide,
    pub pfl: bool,
}

impl Channel {
    pub fn new(sr: u32) -> Self {
        let srf = sr as f32;
        let ramp = sr / 100; // 10 ms
        Self {
            trim: Smoothed::new(1.0, ramp),
            eq: Isolator3::new(srf),
            eq_knobs: [0.5; 3],
            eq_kill: [false; 3],
            filter: DjFilter::new(srf),
            fx: std::array::from_fn(|_| FxSlot::new(srf)),
            fader: Smoothed::new(1.0, ramp),
            xf_gain: Smoothed::new(1.0, ramp),
            xf_side: XfSide::Thru,
            pfl: false,
        }
    }

    pub fn set_trim(&mut self, v: f32) {
        self.trim.set_target(v.clamp(0.0, 4.0));
    }

    pub fn set_eq(&mut self, band: EqBand, knob: f32) {
        self.eq_knobs[band as usize] = knob.clamp(0.0, 1.0);
        self.update_eq();
    }

    pub fn set_eq_kill(&mut self, band: EqBand, on: bool) {
        self.eq_kill[band as usize] = on;
        self.update_eq();
    }

    fn update_eq(&mut self) {
        let g = |i: usize| if self.eq_kill[i] { 0.0 } else { eq_knob_to_gain(self.eq_knobs[i]) };
        self.eq.set_gains(g(0), g(1), g(2));
    }

    pub fn set_filter(&mut self, knob: f32) {
        self.filter.set_knob(knob.clamp(0.0, 1.0));
    }

    pub fn fx(&mut self, slot: usize) -> Option<&mut FxSlot> {
        self.fx.get_mut(slot)
    }

    pub fn set_fx_kind(&mut self, slot: usize, kind: FxKind) {
        if let Some(fx) = self.fx.get_mut(slot) {
            fx.set_kind(kind);
        }
    }

    /// BPM effettivi del deck: echo, gate, flanger e phaser vanno a tempo.
    pub fn set_bpm(&mut self, bpm: f32) {
        for fx in &mut self.fx {
            fx.set_bpm(bpm);
        }
    }

    /// Fader con curva "audio": a metà corsa circa -12 dB, come i mixer reali,
    /// così la parte alta del fader ha più risoluzione dove serve.
    pub fn set_fader(&mut self, v: f32) {
        let v = v.clamp(0.0, 1.0);
        self.fader.set_target(v * v);
    }

    /// Imposta il guadagno del crossfader per questo canale.
    pub fn set_crossfader(&mut self, x: f32, curve: XfCurve) {
        self.xf_gain.set_target(crossfader_gain(x, curve, self.xf_side));
    }

    /// Elabora il buffer del deck. Al ritorno `buf` contiene il segnale
    /// post-fader (pre-crossfader, è quello che misura il VU di canale) e
    /// `pfl_buf` il segnale pre-fader per la cuffia. Restituisce il picco.
    pub fn process(&mut self, buf: &mut [f32], pfl_buf: &mut [f32]) -> f32 {
        for frame in buf.as_chunks_mut::<2>().0 {
            let g = self.trim.next_value();
            frame[0] *= g;
            frame[1] *= g;
        }
        self.eq.process(buf);
        self.filter.process(buf);
        for fx in &mut self.fx {
            fx.process(buf);
        }
        // La cuffia ascolta prima del fader: il DJ prepara il brano a fader chiuso.
        pfl_buf.copy_from_slice(buf);

        let mut peak = 0.0f32;
        for frame in buf.as_chunks_mut::<2>().0 {
            let g = self.fader.next_value();
            frame[0] *= g;
            frame[1] *= g;
            peak = peak.max(frame[0].abs()).max(frame[1].abs());
        }
        peak
    }

    /// Somma il canale (già processato) nel master applicando il crossfader.
    pub fn mix_into(&mut self, buf: &[f32], master: &mut [f32]) {
        for (m, s) in master.as_chunks_mut::<2>().0.iter_mut().zip(buf.as_chunks::<2>().0) {
            let g = self.xf_gain.next_value();
            m[0] += s[0] * g;
            m[1] += s[1] * g;
        }
    }
}

/// Guadagno del crossfader per un lato. `x` in -1 (tutto A) .. +1 (tutto B).
///
/// Curva "Smooth" a potenza costante: gA = cos(θ), gB = sin(θ) con θ da 0 a
/// π/2. Poiché cos² + sin² = 1, la potenza totale resta costante e al centro
/// non c'è il "buco" di volume (-6 dB) che darebbe una dissolvenza lineare.
/// Curva "Cut": il lato resta pieno finché il cursore non arriva quasi in
/// fondo dall'altra parte (ultimo 5 %), utile per lo scratch.
pub fn crossfader_gain(x: f32, curve: XfCurve, side: XfSide) -> f32 {
    let x = x.clamp(-1.0, 1.0);
    // Distanza "verso l'altro lato": 0 = cursore tutto dalla nostra parte.
    let toward_other = match side {
        XfSide::Thru => return 1.0,
        XfSide::A => (x + 1.0) * 0.5,
        XfSide::B => (1.0 - x) * 0.5,
    };
    match curve {
        XfCurve::Smooth => (toward_other * std::f32::consts::FRAC_PI_2).cos(),
        XfCurve::Cut => ((1.0 - toward_other) / 0.05).clamp(0.0, 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfader_potenza_costante() {
        for i in 0..=20 {
            let x = -1.0 + i as f32 * 0.1;
            let a = crossfader_gain(x, XfCurve::Smooth, XfSide::A);
            let b = crossfader_gain(x, XfCurve::Smooth, XfSide::B);
            assert!((a * a + b * b - 1.0).abs() < 1e-5);
        }
        assert!((crossfader_gain(-1.0, XfCurve::Smooth, XfSide::A) - 1.0).abs() < 1e-6);
        assert!(crossfader_gain(1.0, XfCurve::Smooth, XfSide::A).abs() < 1e-6);
    }

    #[test]
    fn crossfader_cut_e_thru() {
        assert_eq!(crossfader_gain(0.5, XfCurve::Cut, XfSide::A), 1.0);
        assert_eq!(crossfader_gain(1.0, XfCurve::Cut, XfSide::A), 0.0);
        assert_eq!(crossfader_gain(1.0, XfCurve::Cut, XfSide::Thru), 1.0);
    }
}
