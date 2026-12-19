//! Rilevamento della tonalità (Camelot) tramite cromagramma + profili Krumhansl-Kessler.
//!
//! Idea: ogni nota appartiene a una delle 12 "classi di altezza" (Do, Do#, Re…).
//! Sommiamo l'energia spettrale di tutte le ottave nella stessa classe: il
//! **cromagramma** (12 valori) dice quanto pesa ogni nota nel brano. Poi lo
//! confrontiamo (correlazione di Pearson) con i profili medi di una tonalità
//! maggiore/minore misurati da Krumhansl e Kessler, ruotati nelle 12 toniche.

use crate::util::{fill_mono, hann};
use pd_core::Track;
use realfft::RealFftPlanner;

const FFT_N: usize = 16384; // risoluzione ~2.7 Hz a 44.1 kHz: separa i semitoni anche a ~100 Hz
const HOP: usize = 8192;

/// Profili Krumhansl-Kessler (tonica = indice 0).
const MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

/// Camelot: numero della ruota per ogni tonica maggiore (indice 0 = Do).
/// Do=8B, Sol=9B, Re=10B… (quinte ascendenti = +1 sulla ruota).
const CAMELOT_MAJOR: [u8; 12] = [8, 3, 10, 5, 12, 7, 2, 9, 4, 11, 6, 1];

fn camelot(tonic: usize, minor: bool) -> String {
    if minor {
        // La relativa minore ha lo stesso numero della maggiore 3 semitoni sopra (La min = Do magg = 8A).
        format!("{}A", CAMELOT_MAJOR[(tonic + 3) % 12])
    } else {
        format!("{}B", CAMELOT_MAJOR[tonic])
    }
}

fn pearson(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let ma = a.iter().sum::<f64>() / 12.0;
    let mb = b.iter().sum::<f64>() / 12.0;
    let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
    for i in 0..12 {
        num += (a[i] - ma) * (b[i] - mb);
        da += (a[i] - ma).powi(2);
        db += (b[i] - mb).powi(2);
    }
    if da <= 0.0 || db <= 0.0 { 0.0 } else { num / (da * db).sqrt() }
}

/// Tonalità in notazione Camelot, `None` se il brano è silenzioso o troppo corto.
pub fn detect_key(track: &Track) -> Option<String> {
    let frames = track.frames();
    if track.sample_rate == 0 || frames < FFT_N {
        return None;
    }
    let sr = track.sample_rate as f64;
    let bin_hz = sr / FFT_N as f64;
    let k_lo = (55.0 / bin_hz).ceil() as usize;
    let k_hi = ((2000.0 / bin_hz).floor() as usize).min(FFT_N / 2 - 1);

    // Classe di altezza di ogni bin, calcolata una volta sola:
    // nota MIDI = 69 + 12*log2(f/440); la classe è la nota modulo 12 (0 = Do).
    let classes: Vec<usize> = (k_lo..=k_hi)
        .map(|k| {
            let midi = 69.0 + 12.0 * (k as f64 * bin_hz / 440.0).log2();
            (midi.round() as i64).rem_euclid(12) as usize
        })
        .collect();

    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_N);
    let mut input = fft.make_input_vec();
    let mut output = fft.make_output_vec();
    let mut scratch = fft.make_scratch_vec();
    let win = hann(FFT_N);

    let mut chroma = [0.0f64; 12];
    let mut start = 0usize;
    while start + FFT_N <= frames {
        fill_mono(track, start, &mut input);
        for (x, w) in input.iter_mut().zip(&win) {
            *x *= *w;
        }
        fft.process_with_scratch(&mut input, &mut output, &mut scratch).ok()?;
        let mut frame_chroma = [0.0f64; 12];
        for (i, &c) in classes.iter().enumerate() {
            let b = output[k_lo + i];
            // radice dell'ampiezza: comprime la dinamica così una nota forte non copre le altre
            frame_chroma[c] += ((b.re * b.re + b.im * b.im) as f64).sqrt().sqrt();
        }
        // Ogni frame pesa uguale (normalizzato), saltando i frame quasi silenziosi.
        let tot: f64 = frame_chroma.iter().sum();
        if tot > 1e-3 {
            for i in 0..12 {
                chroma[i] += frame_chroma[i] / tot;
            }
        }
        start += HOP;
    }
    if chroma.iter().sum::<f64>() <= 0.0 {
        return None;
    }

    // Correlazione con le 24 tonalità: profilo ruotato in modo che la tonica cada in `t`.
    let mut best = (f64::MIN, 0usize, false);
    for t in 0..12 {
        for (minor, prof) in [(false, &MAJOR), (true, &MINOR)] {
            let mut rotated = [0.0f64; 12];
            for i in 0..12 {
                rotated[(i + t) % 12] = prof[i];
            }
            let c = pearson(&chroma, &rotated);
            if c > best.0 {
                best = (c, t, minor);
            }
        }
    }
    Some(camelot(best.1, best.2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::testsig::tones;

    const C2: f64 = 65.406;
    const A2: f64 = 110.0;

    #[test]
    fn do_maggiore_e_8b() {
        // C3 + C4 E4 G4
        let t = tones(&[(2.0 * C2, 0.2), (261.626, 0.2), (329.628, 0.2), (391.995, 0.2)], 10.0, 44100);
        assert_eq!(detect_key(&t).as_deref(), Some("8B"));
    }

    #[test]
    fn la_minore_e_8a() {
        // A2 + A3 C4 E4
        let t = tones(&[(A2, 0.2), (220.0, 0.2), (261.626, 0.2), (329.628, 0.2)], 10.0, 44100);
        assert_eq!(detect_key(&t).as_deref(), Some("8A"));
    }

    #[test]
    fn silenzio_senza_tonalita() {
        let t = tones(&[(440.0, 0.0)], 5.0, 44100);
        assert!(detect_key(&t).is_none());
    }

    #[test]
    fn mappa_camelot() {
        assert_eq!(camelot(0, false), "8B");
        assert_eq!(camelot(9, true), "8A");
        assert_eq!(camelot(7, false), "9B");
        assert_eq!(camelot(11, true), "10A");
    }
}
