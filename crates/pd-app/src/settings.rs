//! Impostazioni salvate tra una sessione e l'altra (TOML leggibile in
//! `%APPDATA%\PulseDeck\settings.toml`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub device: Option<String>,
    /// "none", "ch34" oppure il nome di un dispositivo.
    pub headphones: String,
    pub master_volume: f32,
    pub limiter: bool,
    pub xf_curve_cut: bool,
    pub tempo_range: [f32; 2],
    pub keylock: [bool; 2],
    pub cue_mix: f32,
    pub headphone_volume: f32,
    pub sampler_volume: f32,
    pub midi_port: Option<String>,
    pub midi_mapping: String,
    pub recordings_dir: Option<PathBuf>,
    pub library_height: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            device: None,
            headphones: "none".into(),
            master_volume: 1.0,
            limiter: true,
            xf_curve_cut: false,
            tempo_range: [0.08; 2],
            keylock: [false; 2],
            cue_mix: 0.0,
            headphone_volume: 0.8,
            sampler_volume: 0.8,
            midi_port: None,
            midi_mapping: "predefinito".into(),
            recordings_dir: None,
            library_height: 300.0,
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("PulseDeck").join("settings.toml")
    }

    /// Carica le impostazioni; un file mancante o rovinato non è un errore
    /// grave: si riparte dai valori predefiniti (e lo si scrive nel log).
    pub fn load() -> Self {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                log::warn!("impostazioni illeggibili ({}), uso i valori predefiniti: {e}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }

    /// Cartella delle registrazioni (predefinita: Musica\PulseDeck).
    pub fn recordings_dir(&self) -> PathBuf {
        self.recordings_dir
            .clone()
            .unwrap_or_else(|| dirs::audio_dir().unwrap_or_else(std::env::temp_dir).join("PulseDeck"))
    }
}

/// Data e ora locali approssimate (UTC) per i nomi dei file, senza
/// dipendenze esterne: algoritmo "days from civil" di Howard Hinnant.
pub fn timestamp_name() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}_{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_toml() {
        let s = Settings { device: Some("X".into()), keylock: [true, false], ..Default::default() };
        let text = toml::to_string_pretty(&s).unwrap();
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), s);
        // Campi mancanti → valori predefiniti (compatibilità con versioni vecchie).
        let partial: Settings = toml::from_str("limiter = false").unwrap();
        assert!(!partial.limiter && partial.master_volume == 1.0);
    }

    #[test]
    fn timestamp_ha_il_formato_giusto() {
        let t = timestamp_name();
        assert_eq!(t.len(), 15);
        assert!(t.starts_with("20"));
    }
}
