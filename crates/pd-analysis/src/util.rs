//! Piccole utilità condivise dai moduli di analisi (uso interno).

use pd_core::Track;

/// Riempie `buf` con il segnale mono `(L+R)/2` a partire dal frame `start`.
/// Oltre la fine del brano scrive zeri (zero-padding). Non alloca: il chiamante
/// riusa lo stesso buffer a ogni finestra, così i loop interni restano veloci.
pub(crate) fn fill_mono(track: &Track, start: usize, buf: &mut [f32]) {
    let s = &track.samples;
    let frames = track.frames();
    for (i, out) in buf.iter_mut().enumerate() {
        let f = start + i;
        *out = if f < frames { (s[2 * f] + s[2 * f + 1]) * 0.5 } else { 0.0 };
    }
}

/// Finestra di Hann di lunghezza `n`: riduce le "code" della FFT (leakage).
pub(crate) fn hann(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos() as f32)
        .collect()
}

/// Segnali sintetici per i test.
#[cfg(test)]
pub(crate) mod testsig {
    use pd_core::Track;
    use std::sync::Arc;

    pub fn track_from_mono(mono: &[f32], sr: u32) -> Track {
        let mut v = Vec::with_capacity(mono.len() * 2);
        for &x in mono {
            v.push(x);
            v.push(x);
        }
        Track { samples: Arc::from(v), sample_rate: sr, title: "test".into() }
    }

    /// Click-track: burst di rumore di 5 ms con decadimento esponenziale a ogni beat.
    pub fn click_track(bpm: f64, secs: f64, first: f64, sr: u32) -> Track {
        let n = (secs * sr as f64) as usize;
        let mut m = vec![0.0f32; n];
        let period = 60.0 / bpm;
        let burst = (0.005 * sr as f64) as usize;
        let mut seed = 12345u32;
        let mut t = first;
        while t < secs - 0.01 {
            let start = (t * sr as f64).round() as usize;
            for j in 0..burst {
                if start + j >= n {
                    break;
                }
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
                m[start + j] += 0.8 * noise * (-(j as f32) / (burst as f32 / 3.0)).exp();
            }
            t += period;
        }
        track_from_mono(&m, sr)
    }

    /// Somma di sinusoidi (frequenza, ampiezza).
    pub fn tones(parts: &[(f64, f32)], secs: f64, sr: u32) -> Track {
        let n = (secs * sr as f64) as usize;
        let m: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / sr as f64;
                parts.iter().map(|&(f, a)| a * (2.0 * std::f64::consts::PI * f * t).sin() as f32).sum()
            })
            .collect();
        track_from_mono(&m, sr)
    }
}
