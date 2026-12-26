//! Impostazioni salvate tra una sessione e l'altra (TOML leggibile in
//! `%APPDATA%\PulseDeck\settings.toml`).

use std::path::PathBuf;

use chrono::{DateTime, Local, TimeZone};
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

/// Formatta un istante nel fuso locale relativo alla sua data.
fn format_timestamp_local<Tz: TimeZone>(at: DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    at.format("%Y%m%d_%H%M%S").to_string()
}

pub fn timestamp_name() -> String {
    format_timestamp_local(Local::now())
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
        use chrono::{FixedOffset, Utc};
        let zone = FixedOffset::east_opt(5 * 3600 + 30 * 60).unwrap();
        let at = Utc.with_ymd_and_hms(2024, 3, 31, 1, 30, 45).unwrap().with_timezone(&zone);
        assert_eq!(format_timestamp_local(at), "20240331_070045");
    }
}
