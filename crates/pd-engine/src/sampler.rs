//! Sampler a 8 pad: ogni pad è un suono "one-shot" tenuto in RAM.
//!
//! Ogni pad ha una sola voce: premerlo di nuovo lo fa ripartire dall'inizio
//! (come i pad delle drum machine). Il suono viene letto con la stessa
//! testina frazionaria dei deck, così funziona anche se il campione ha una
//! frequenza diversa da quella della scheda.

use pd_core::{SAMPLER_PADS, Track};

use crate::deck::read_hermite;
use crate::smooth::Smoothed;

struct Voice {
    pos: f64,
    playing: bool,
}

pub struct Sampler {
    pads: [Option<Track>; SAMPLER_PADS],
    voices: [Voice; SAMPLER_PADS],
    volume: Smoothed,
    device_sr: u32,
}

impl Sampler {
    pub fn new(device_sr: u32) -> Self {
        Self {
            pads: std::array::from_fn(|_| None),
            voices: std::array::from_fn(|_| Voice { pos: 0.0, playing: false }),
            volume: Smoothed::new(0.8, device_sr / 100),
            device_sr,
        }
    }

    /// Sostituisce il campione del pad; restituisce il vecchio, da liberare
    /// fuori dal thread audio.
    pub fn load(&mut self, pad: usize, sample: Track) -> Option<Track> {
        if pad >= SAMPLER_PADS {
            return Some(sample);
        }
        self.voices[pad].playing = false;
        self.pads[pad].replace(sample)
    }

    pub fn trigger(&mut self, pad: usize) {
        if pad < SAMPLER_PADS && self.pads[pad].is_some() {
            self.voices[pad] = Voice { pos: 0.0, playing: true };
        }
    }

    pub fn set_volume(&mut self, v: f32) {
        self.volume.set_target(v.clamp(0.0, 1.5));
    }

    /// Somma le voci attive in `out` (stereo interleaved).
    pub fn render_add(&mut self, out: &mut [f32]) {
        let n = out.len() / 2;
        let vol_start = self.volume.current();
        for _ in 0..n {
            self.volume.next_value();
        }
        let vol_end = self.volume.current();
        for (pad, voice) in self.pads.iter().zip(self.voices.iter_mut()) {
            let (Some(track), true) = (pad, voice.playing) else { continue };
            let rate = track.sample_rate as f64 / self.device_sr as f64;
            let frames = track.frames() as f64;
            for (k, frame) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                // Volume interpolato linearmente lungo il blocco (anti-click).
                let g = vol_start + (vol_end - vol_start) * k as f32 / n as f32;
                let (l, r) = read_hermite(&track.samples, voice.pos);
                frame[0] += l * g;
                frame[1] += r * g;
                voice.pos += rate;
                if voice.pos >= frames {
                    voice.playing = false;
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn trigger_suona_e_si_ferma_a_fine_campione() {
        let mut s = Sampler::new(48_000);
        s.set_volume(1.0);
        s.load(0, Track { samples: Arc::from(vec![0.5; 200]), sample_rate: 48_000, title: "p".into() });
        let mut out = vec![0.0; 512];
        s.render_add(&mut out);
        assert!(out.iter().all(|&x| x == 0.0), "senza trigger è muto");
        s.trigger(0);
        let mut out = vec![0.0; 512];
        s.render_add(&mut out);
        assert!(out[10] > 0.3);
        assert_eq!(out[400], 0.0, "dopo 100 frame il campione è finito");
    }
}
