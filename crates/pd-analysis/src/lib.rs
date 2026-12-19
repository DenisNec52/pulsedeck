//! Analisi audio di PulseDeck: decodifica dei file, BPM, waveform, tonalità e cache.

pub mod bpm;
pub mod cache;
pub mod decode;
pub mod key;
mod util;
pub mod waveform;

pub use bpm::detect_bpm;
pub use decode::decode_file;
pub use key::detect_key;
pub use waveform::compute_waveform;

use pd_core::{Analysis, Track};

/// Punti al secondo della waveform salvata.
pub const WAVEFORM_PPS: u32 = 150;

/// Analisi completa di un brano: BPM + primo beat, waveform a 3 bande, tonalità.
/// `bpm` vale 0.0 se non rilevato.
pub fn analyze(track: &Track) -> Analysis {
    let (bpm, first_beat) = detect_bpm(track).unwrap_or((0.0, 0.0));
    Analysis {
        bpm,
        first_beat,
        waveform: compute_waveform(track, WAVEFORM_PPS),
        key: detect_key(track),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::testsig::click_track;

    #[test]
    fn analyze_6_minuti_sotto_i_tempi() {
        let t = click_track(124.0, 360.0, 0.3, 44100);
        let start = std::time::Instant::now();
        let a = analyze(&t);
        let el = start.elapsed();
        println!("analyze 6 min: {el:?}, bpm {}", a.bpm);
        assert!((a.bpm - 124.0).abs() < 0.1);
        assert_eq!(a.waveform.len(), 360 * 150);
        assert!(el.as_secs_f64() < 6.0, "troppo lento: {el:?}");
    }
}
