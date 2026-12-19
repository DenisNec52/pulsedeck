//! Cache delle analisi su disco: evita di rianalizzare un brano a ogni avvio.
//!
//! Chiave = hash FNV-1a 64 bit di (percorso assoluto, dimensione, data di modifica):
//! se il file cambia, cambia la chiave e la vecchia analisi viene ignorata.
//! FNV-1a è scritto a mano (e non `DefaultHasher`) perché deve restare identico
//! tra versioni di Rust: altrimenti la cache si "perderebbe" a ogni aggiornamento.
//!
//! Formato file `.pda` (tutto little-endian):
//! `"PDA1"` | versione u32 | bpm f32 | first_beat f64 | pps u32 | has_key u8
//! | [len_key u8 + byte UTF-8] | n u32 | low[n] f32 | mid[n] f32 | high[n] f32

use pd_core::{Analysis, Waveform};
use std::io;
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"PDA1";
const VERSION: u32 = 1;

/// Cartella della cache: `<cache di sistema>/PulseDeck/analysis`.
pub fn cache_dir() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("PulseDeck").join("analysis")
}

/// Hash FNV-1a a 64 bit: per ogni byte XOR e moltiplicazione per un primo grande.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Percorso del file di cache per `audio_path` dentro `dir`.
fn cache_path(dir: &Path, audio_path: &Path) -> PathBuf {
    let abs = std::path::absolute(audio_path).unwrap_or_else(|_| audio_path.to_path_buf());
    let (size, mtime_ns) = match std::fs::metadata(&abs) {
        Ok(m) => {
            let ns = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            (m.len(), ns)
        }
        Err(_) => (0, 0),
    };
    let mut data = abs.to_string_lossy().into_owned().into_bytes();
    data.push(0);
    data.extend_from_slice(&size.to_le_bytes());
    data.extend_from_slice(&mtime_ns.to_le_bytes());
    dir.join(format!("{:016x}.pda", fnv1a(&data)))
}

fn encode(a: &Analysis) -> Vec<u8> {
    let w = &a.waveform;
    let n = w.low.len().min(w.mid.len()).min(w.high.len());
    let mut v = Vec::with_capacity(40 + n * 12);
    v.extend_from_slice(MAGIC);
    v.extend_from_slice(&VERSION.to_le_bytes());
    v.extend_from_slice(&a.bpm.to_le_bytes());
    v.extend_from_slice(&a.first_beat.to_le_bytes());
    v.extend_from_slice(&w.points_per_sec.to_le_bytes());
    match &a.key {
        Some(k) => {
            let kb = &k.as_bytes()[..k.len().min(255)];
            v.push(1);
            v.push(kb.len() as u8);
            v.extend_from_slice(kb);
        }
        None => v.push(0),
    }
    v.extend_from_slice(&(n as u32).to_le_bytes());
    for band in [&w.low, &w.mid, &w.high] {
        for x in &band[..n] {
            v.extend_from_slice(&x.to_le_bytes());
        }
    }
    v
}

/// Piccolo lettore con controllo dei limiti: qualunque troncamento dà `None`.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    }
    fn f32(&mut self) -> Option<f32> {
        self.take(4).map(|b| f32::from_le_bytes(b.try_into().unwrap()))
    }
    fn f64(&mut self) -> Option<f64> {
        self.take(8).map(|b| f64::from_le_bytes(b.try_into().unwrap()))
    }
    fn floats(&mut self, n: usize) -> Option<Vec<f32>> {
        let b = self.take(n.checked_mul(4)?)?;
        Some(b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect())
    }
}

fn decode(bytes: &[u8]) -> Option<Analysis> {
    let mut r = Reader(bytes);
    if r.take(4)? != MAGIC || r.u32()? != VERSION {
        return None;
    }
    let bpm = r.f32()?;
    let first_beat = r.f64()?;
    let points_per_sec = r.u32()?;
    let key = match r.u8()? {
        0 => None,
        1 => {
            let len = r.u8()? as usize;
            Some(String::from_utf8(r.take(len)?.to_vec()).ok()?)
        }
        _ => return None,
    };
    let n = r.u32()? as usize;
    let low = r.floats(n)?;
    let mid = r.floats(n)?;
    let high = r.floats(n)?;
    if !r.0.is_empty() {
        return None; // byte in più: file non nostro
    }
    Some(Analysis { bpm, first_beat, waveform: Waveform { points_per_sec, low, mid, high }, key })
}

/// Legge l'analisi dalla cartella `dir`. `None` se manca, è corrotta o di altra versione.
pub fn load_from(dir: &Path, audio_path: &Path) -> Option<Analysis> {
    decode(&std::fs::read(cache_path(dir, audio_path)).ok()?)
}

/// Salva l'analisi in `dir` in modo atomico: scrive un `.tmp` e poi lo rinomina,
/// così un crash a metà non lascia mai un file `.pda` mezzo scritto.
pub fn save_to(dir: &Path, audio_path: &Path, a: &Analysis) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let dest = cache_path(dir, audio_path);
    let tmp = dest.with_extension("tmp");
    std::fs::write(&tmp, encode(a))?;
    std::fs::rename(&tmp, &dest).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Come [`load_from`] con la cartella di cache predefinita.
pub fn load(audio_path: &Path) -> Option<Analysis> {
    load_from(&cache_dir(), audio_path)
}

/// Come [`save_to`] con la cartella di cache predefinita.
pub fn save(audio_path: &Path, a: &Analysis) -> io::Result<()> {
    save_to(&cache_dir(), audio_path, a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Analysis {
        Analysis {
            bpm: 127.99,
            first_beat: 0.2503,
            waveform: Waveform {
                points_per_sec: 150,
                low: vec![0.0, 0.5, 1.0],
                mid: vec![0.1, 0.2, 0.3],
                high: vec![0.9, 0.8, 0.7],
            },
            key: Some("8B".into()),
        }
    }

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pd_analysis_{}_{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn round_trip() {
        let d = tempdir("rt");
        let audio = d.join("brano.wav");
        std::fs::write(&audio, b"finto audio").unwrap();
        let a = sample();
        save_to(&d.join("cache"), &audio, &a).unwrap();
        assert_eq!(load_from(&d.join("cache"), &audio), Some(a.clone()));
        // senza chiave
        let b = Analysis { key: None, ..a };
        save_to(&d.join("cache"), &audio, &b).unwrap();
        assert_eq!(load_from(&d.join("cache"), &audio), Some(b));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn file_troncato_o_corrotto_da_none() {
        let d = tempdir("trunc");
        let audio = d.join("brano.wav");
        std::fs::write(&audio, b"finto audio").unwrap();
        let cache = d.join("cache");
        save_to(&cache, &audio, &sample()).unwrap();
        let p = cache_path(&cache, &audio);
        let full = std::fs::read(&p).unwrap();
        for cut in [0, 3, 10, full.len() - 1] {
            std::fs::write(&p, &full[..cut]).unwrap();
            assert!(load_from(&cache, &audio).is_none(), "taglio a {cut}");
        }
        // versione diversa
        let mut bad = full.clone();
        bad[4] = 99;
        std::fs::write(&p, &bad).unwrap();
        assert!(load_from(&cache, &audio).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn la_chiave_cambia_se_il_file_cambia() {
        let d = tempdir("key");
        let audio = d.join("x.wav");
        std::fs::write(&audio, b"uno").unwrap();
        let k1 = cache_path(&d, &audio);
        std::fs::write(&audio, b"due piu lungo").unwrap();
        assert_ne!(k1, cache_path(&d, &audio));
        assert_eq!(fnv1a(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a(b"a"), 0xaf63dc4c8601ec8c); // vettore noto FNV-1a 64
        let _ = std::fs::remove_dir_all(&d);
    }
}
