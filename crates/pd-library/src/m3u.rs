//! Esportazione delle playlist in formato M3U8.

/// Rappresenta una voce in un file M3U.
pub struct M3uEntry {
    /// Percorso del file multimediale.
    pub path: std::path::PathBuf,
    /// Titolo della traccia.
    pub title: String,
    /// Artista della traccia.
    pub artist: String,
    /// Durata in secondi.
    pub duration_secs: f64,
}

/// Toglie gli a capo, che spezzerebbero la riga del file.
fn one_line(s: &str) -> String {
    s.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

/// Converte una lista di voci M3U in una stringa nel formato M3U8.
pub fn to_m3u8(entries: &[M3uEntry]) -> String {
    let mut result = String::new();
    result.push_str("#EXTM3U\r\n");

    for entry in entries {
        // Prepara il titolo e l'artista
        let artist = entry.artist.trim();
        let title = entry.title.trim();

        // Se il titolo è vuoto, usa il nome del file senza estensione
        let final_title = if title.is_empty() {
            entry
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string()
        } else {
            title.to_string()
        };

        // Sostituisci caratteri di nuova riga con spazio
        let final_title = one_line(&final_title);
        let final_artist = one_line(artist);

        // Determina il testo da mostrare per l'informazione
        let info_text = if final_artist.is_empty() {
            final_title.clone()
        } else {
            format!("{} - {}", final_artist, final_title)
        };

        // Calcola i secondi arrotondati
        let seconds = if !entry.duration_secs.is_finite() || entry.duration_secs <= 0.0 {
            -1
        } else {
            entry.duration_secs.round() as i64
        };

        // Aggiungi la riga di informazioni
        result.push_str(&format!("#EXTINF:{},{}\r\n", seconds, info_text));

        // Aggiungi il percorso del file
        result.push_str(&format!("{}\r\n", entry.path.display()));
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_empty_list() {
        let entries: Vec<M3uEntry> = vec![];
        let result = to_m3u8(&entries);
        assert_eq!(result, "#EXTM3U\r\n");
    }

    #[test]
    fn test_normal_case() {
        let entries = vec![M3uEntry {
            path: std::path::PathBuf::from("track1.mp3"),
            title: "Song Title".to_string(),
            artist: "Artist Name".to_string(),
            duration_secs: 180.7,
        }];
        let result = to_m3u8(&entries);
        assert_eq!(
            result,
            "#EXTM3U\r\n#EXTINF:181,Artist Name - Song Title\r\ntrack1.mp3\r\n"
        );
    }

    #[test]
    fn test_empty_artist() {
        let entries = vec![M3uEntry {
            path: std::path::PathBuf::from("track2.mp3"),
            title: "Song Title".to_string(),
            artist: "".to_string(),
            duration_secs: 120.0,
        }];
        let result = to_m3u8(&entries);
        assert_eq!(
            result,
            "#EXTM3U\r\n#EXTINF:120,Song Title\r\ntrack2.mp3\r\n"
        );
    }

    #[test]
    fn test_empty_title() {
        let entries = vec![M3uEntry {
            path: std::path::PathBuf::from("track3.mp3"),
            title: "".to_string(),
            artist: "Artist Name".to_string(),
            duration_secs: 90.0,
        }];
        let result = to_m3u8(&entries);
        assert_eq!(
            result,
            "#EXTM3U\r\n#EXTINF:90,Artist Name - track3\r\ntrack3.mp3\r\n"
        );
    }

    #[test]
    fn test_invalid_duration() {
        let entries = vec![M3uEntry {
            path: std::path::PathBuf::from("track4.mp3"),
            title: "Song Title".to_string(),
            artist: "Artist Name".to_string(),
            duration_secs: -1.0,
        }];
        let result = to_m3u8(&entries);
        assert_eq!(
            result,
            "#EXTM3U\r\n#EXTINF:-1,Artist Name - Song Title\r\ntrack4.mp3\r\n"
        );
    }

    #[test]
    fn test_newlines_in_title() {
        let entries = vec![M3uEntry {
            path: std::path::PathBuf::from("track5.mp3"),
            title: "Song\r\nTitle".to_string(),
            artist: "Artist\r\nName".to_string(),
            duration_secs: 240.0,
        }];
        let result = to_m3u8(&entries);
        assert_eq!(
            result,
            "#EXTM3U\r\n#EXTINF:240,Artist Name - Song Title\r\ntrack5.mp3\r\n"
        );
    }
}
