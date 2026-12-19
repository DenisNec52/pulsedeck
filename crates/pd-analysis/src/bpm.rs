//! Rilevamento di BPM e posizione del primo beat.
//!
//! Pipeline:
//! 1. **Spectral flux**: a ogni "hop" (~5 ms) calcoliamo lo spettro (FFT 1024) e
//!    sommiamo gli *aumenti* di ampiezza rispetto al frame precedente. Un colpo
//!    di batteria fa salire di colpo molte frequenze: il flusso ha un picco.
//!    Otteniamo un "inviluppo di onset" con un picco per ogni attacco.
//! 2. **Autocorrelazione**: confrontiamo l'inviluppo con se stesso spostato di
//!    un ritardo (lag). Se il brano ha un beat ogni T secondi, la somiglianza è
//!    massima proprio per lag = T (e multipli). Cerchiamo il massimo tra i lag
//!    che corrispondono a 70..180 BPM.
//! 3. **Raffinamento**: i lag interi (5 ms) darebbero un errore di ~0.5 BPM.
//!    Cerchiamo T frazionario su una griglia fine, sommando la correlazione ai
//!    multipli 1T..4T (un errore piccolo su T si moltiplica: più sensibile), e
//!    rifiniamo con interpolazione parabolica.
//! 4. **Pettine di fase**: fissato T, proviamo tutte le fasi 0..T e teniamo
//!    quella per cui la somma dell'inviluppo sulle posizioni φ, φ+T, φ+2T… è
//!    massima ("pettine" di denti equidistanti sovrapposto agli onset).

use crate::util::{fill_mono, hann};
use pd_core::Track;
use realfft::RealFftPlanner;

const FFT_N: usize = 1024;
/// Ritardo (in campioni) tra l'inizio della finestra FFT e l'istante a cui
/// attribuiamo il picco di flusso. Calibrato sperimentalmente sui click-track:
/// il flusso con compressione logaritmica scatta quando l'attacco entra nella
/// parte destra della finestra di Hann.
const FLUX_DELAY: f64 = 300.0;

/// Restituisce `(bpm, first_beat_secs)` oppure `None` se brano troppo corto
/// (< 5 s) o silenzioso.
pub fn detect_bpm(track: &Track) -> Option<(f32, f64)> {
    if track.sample_rate == 0 || track.duration_secs() < 5.0 {
        return None;
    }
    let sr = track.sample_rate as f64;
    let hop = ((sr / 200.0).round() as usize).max(1);
    let fps = sr / hop as f64; // frame di inviluppo al secondo
    let env = onset_envelope(track, hop)?;
    let n = env.len();

    // --- 2. autocorrelazione sui lag di 70..180 BPM ---
    let lo = ((60.0 * fps / 180.0).floor() as usize).saturating_sub(1).max(2);
    let hi = ((60.0 * fps / 70.0).ceil() as usize + 1).min(n / 2);
    if hi <= lo + 2 {
        return None;
    }
    // r[l - lo]: autocorrelazione "non polarizzata" (divisa per i campioni sovrapposti)
    let r: Vec<f64> = (lo..=hi).map(|l| autocorr_int(&env, l)).collect();
    let (mut best_i, mut best_v) = (0usize, f64::MIN);
    for (i, &v) in r.iter().enumerate() {
        if v > best_v {
            best_v = v;
            best_i = i;
        }
    }
    if best_v <= 0.0 {
        return None;
    }

    // Ambiguità doppio/metà: valutiamo anche il lag doppio (BPM/2) e metà (BPM*2).
    // Se il loro punteggio è comparabile, preferiamo il tempo nella zona 90..150
    // BPM; a parità di zona, quello più veloce (a un click-track il lag doppio
    // somiglia sempre al singolo).
    let local = |lag: usize| -> Option<f64> {
        if lag < lo + 1 || lag + 1 > hi {
            return None;
        }
        (lag - 1..=lag + 1).map(|l| r[l - lo]).fold(None, |a: Option<f64>, v| Some(a.map_or(v, |x| x.max(v))))
    };
    let pref = |lag: f64| -> i32 {
        let bpm = 60.0 * fps / lag;
        if (90.0..=150.0).contains(&bpm) { 2 } else { 1 }
    };
    let mut chosen_lag = (best_i + lo) as f64;
    let mut chosen_score = best_v;
    for alt in [(best_i + lo) * 2, (best_i + lo) / 2] {
        if let Some(sc) = local(alt)
            && sc >= 0.8 * best_v
        {
            let a = alt as f64;
            let better = pref(a) > pref(chosen_lag) || (pref(a) == pref(chosen_lag) && a < chosen_lag);
            if better {
                chosen_lag = a;
                chosen_score = sc;
            }
        }
    }
    let _ = chosen_score;

    // Il lag scelto è intero: rifiniamolo con il picco locale dell'autocorrelazione.
    let lc = chosen_lag as usize;
    let lc = (lc.max(lo + 1)..=lc.min(hi - 1))
        .max_by(|&a, &b| r[a - lo].total_cmp(&r[b - lo]))
        .unwrap_or(lc);

    // --- 3. raffinamento sub-campione ---
    let step = 0.02;
    let center = lc as f64;
    let grid: Vec<f64> = (0..=100).map(|i| center - 1.0 + i as f64 * step).collect();
    // Per il raffinamento usiamo un inviluppo lisciato (triangolo di 5 frame): un picco
    // largo permette all'interpolazione di "sentire" posizioni sub-frame invece di
    // scattare da un frame intero all'altro.
    let fine = triangle_smooth(&env);
    let max_k = |t: f64| -> usize { (1..=8).take_while(|&k| (k as f64) * t < n as f64 * 0.5).count().max(1) };
    let scores: Vec<f64> = grid
        .iter()
        .map(|&t| (1..=max_k(t)).map(|k| autocorr_frac(&fine, k as f64 * t)).sum::<f64>())
        .collect();
    let gi = scores.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, _)| i)?;
    let mut t_best = grid[gi];
    if gi > 0 && gi + 1 < grid.len() {
        // interpolazione parabolica: il vertice della parabola per tre punti
        let (y0, y1, y2) = (scores[gi - 1], scores[gi], scores[gi + 1]);
        let den = y0 - 2.0 * y1 + y2;
        if den.abs() > 1e-12 {
            t_best += (0.5 * (y0 - y2) / den).clamp(-1.0, 1.0) * step;
        }
    }
    let bpm = 60.0 * fps / t_best;
    let bpm = (bpm * 100.0).round() / 100.0;

    // --- 4. pettine di fase ---
    let smooth: Vec<f64> = (0..n)
        .map(|i| {
            let a = env[i.saturating_sub(1)] as f64;
            let b = env[i] as f64;
            let c = env[(i + 1).min(n - 1)] as f64;
            0.25 * a + 0.5 * b + 0.25 * c
        })
        .collect();
    let mut best_phase = 0.0;
    let mut best_sum = f64::MIN;
    let mut phi = 0.0;
    while phi < t_best {
        let mut sum = 0.0;
        let mut pos = phi;
        while pos < (n - 1) as f64 {
            let i = pos as usize;
            let f = pos - i as f64;
            sum += smooth[i] * (1.0 - f) + smooth[i + 1] * f;
            pos += t_best;
        }
        if sum > best_sum {
            best_sum = sum;
            best_phase = phi;
        }
        phi += 0.25;
    }
    let first_beat = (best_phase * hop as f64 + FLUX_DELAY) / sr;
    // Il ritardo può spingere il beat oltre il primo periodo: lo riportiamo in [0, T).
    let period = 60.0 / bpm;
    let first_beat = first_beat.rem_euclid(period);
    Some((bpm as f32, first_beat))
}

/// Inviluppo di onset (spectral flux con compressione logaritmica, privato della
/// media locale e normalizzato a max = 1). `None` se il segnale è silenzioso.
fn onset_envelope(track: &Track, hop: usize) -> Option<Vec<f32>> {
    let frames = track.frames();
    if frames < FFT_N + hop {
        return None;
    }
    let n_frames = (frames - FFT_N) / hop + 1;
    let sr = track.sample_rate as f64;
    // Solo le frequenze fino a ~10 kHz: contengono gli attacchi utili e costano meno.
    let bin_max = ((10_000.0 * FFT_N as f64 / sr) as usize).clamp(8, FFT_N / 2);

    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_N);
    let mut input = fft.make_input_vec();
    let mut output = fft.make_output_vec();
    let mut scratch = fft.make_scratch_vec();
    let win = hann(FFT_N);

    let mut prev = vec![0.0f32; bin_max];
    let mut env = vec![0.0f32; n_frames];
    for (t, e) in env.iter_mut().enumerate() {
        fill_mono(track, t * hop, &mut input);
        for (x, w) in input.iter_mut().zip(&win) {
            *x *= *w;
        }
        fft.process_with_scratch(&mut input, &mut output, &mut scratch).ok()?;
        let mut flux = 0.0f32;
        for (k, p) in prev.iter_mut().enumerate().skip(1) {
            let c = output[k];
            let mag = (c.re * c.re + c.im * c.im).sqrt() / (FFT_N as f32 / 4.0);
            // Compressione log: un attacco debole conta quanto uno forte e
            // l'analisi non dipende dal volume del brano.
            let l = (1.0 + 100.0 * mag).ln();
            flux += (l - *p).max(0.0);
            *p = l;
        }
        // il primo frame non ha un "precedente" sensato
        *e = if t == 0 { 0.0 } else { flux };
    }
    let raw_max = env.iter().cloned().fold(0.0f32, f32::max);
    if raw_max < 1e-3 {
        return None;
    }

    // Sottrae la media mobile (~0.4 s) e rettifica: restano solo i picchi sopra il "fondo".
    let half = 40usize;
    let mut prefix = vec![0.0f64; n_frames + 1];
    for i in 0..n_frames {
        prefix[i + 1] = prefix[i] + env[i] as f64;
    }
    let mut out = vec![0.0f32; n_frames];
    for i in 0..n_frames {
        let a = i.saturating_sub(half);
        let b = (i + half + 1).min(n_frames);
        let mean = (prefix[b] - prefix[a]) / (b - a) as f64;
        out[i] = (env[i] as f64 - mean).max(0.0) as f32;
    }
    let m = out.iter().cloned().fold(0.0f32, f32::max);
    if m <= 0.0 {
        return None;
    }
    for v in out.iter_mut() {
        *v /= m;
    }
    Some(out)
}

/// Liscia con un filtro triangolare [1 2 3 2 1]/9.
fn triangle_smooth(env: &[f32]) -> Vec<f32> {
    let n = env.len();
    let at = |i: isize| env[i.clamp(0, n as isize - 1) as usize];
    (0..n as isize)
        .map(|i| (at(i - 2) + 2.0 * at(i - 1) + 3.0 * at(i) + 2.0 * at(i + 1) + at(i + 2)) / 9.0)
        .collect()
}

/// Autocorrelazione a lag intero, divisa per il numero di campioni sovrapposti.
fn autocorr_int(env: &[f32], lag: usize) -> f64 {
    let n = env.len() - lag;
    let s: f32 = env[..n].iter().zip(&env[lag..]).map(|(a, b)| a * b).sum();
    s as f64 / n as f64
}

/// Autocorrelazione a lag frazionario (interpolazione lineare dell'inviluppo).
fn autocorr_frac(env: &[f32], lag: f64) -> f64 {
    let i0 = lag.floor() as usize;
    let f = (lag - i0 as f64) as f32;
    if i0 + 1 >= env.len() {
        return 0.0;
    }
    let n = env.len() - i0 - 1;
    let s: f32 = env[..n]
        .iter()
        .zip(env[i0..].iter().zip(&env[i0 + 1..]))
        .map(|(a, (b0, b1))| a * (b0 * (1.0 - f) + b1 * f))
        .sum();
    s as f64 / n as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::testsig::{click_track, tones};

    /// Distanza tra due istanti modulo il periodo del beat.
    fn phase_err(a: f64, b: f64, period: f64) -> f64 {
        let d = (a - b).rem_euclid(period);
        d.min(period - d)
    }

    #[test]
    fn click_128_bpm() {
        let t = click_track(128.0, 30.0, 0.25, 44100);
        let (bpm, fb) = detect_bpm(&t).expect("bpm");
        println!("128: bpm {bpm} first_beat {fb}");
        assert!((bpm - 128.0).abs() <= 0.1, "bpm {bpm}");
        assert!(phase_err(fb, 0.25, 60.0 / 128.0) <= 0.012, "first_beat {fb}");
    }

    #[test]
    fn click_174_e_90_bpm() {
        for target in [174.0f32, 90.0] {
            let t = click_track(target as f64, 30.0, 0.25, 44100);
            let (bpm, fb) = detect_bpm(&t).expect("bpm");
            println!("{target}: bpm {bpm} first_beat {fb}");
            assert!((bpm - target).abs() <= 0.1, "atteso {target}, trovato {bpm}");
            assert!(phase_err(fb, 0.25, 60.0 / target as f64) <= 0.012, "first_beat {fb}");
        }
    }

    #[test]
    fn silenzio_e_brani_corti_non_hanno_bpm() {
        let silenzio = tones(&[(440.0, 0.0)], 20.0, 44100);
        assert!(detect_bpm(&silenzio).is_none());
        let corto = click_track(128.0, 3.0, 0.25, 44100);
        assert!(detect_bpm(&corto).is_none());
    }
}
