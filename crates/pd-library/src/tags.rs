//! Lettura dei metadati con lofty.

use lofty::prelude::*;
use lofty::probe::Probe;
use std::path::Path;

#[derive(Debug, Default, Clone)]
pub struct Meta {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub duration: f64,
}

/// Titolo di ripiego: nome del file senza estensione.
pub fn fallback_title(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Legge i tag; `Err(())` se il file non è decodificabile (i campi di ripiego
/// vanno comunque calcolati dal chiamante con [`fallback_title`]).
pub fn read(path: &Path) -> Result<Meta, ()> {
    let tagged = Probe::open(path)
        .map_err(|_| ())?
        .guess_file_type()
        .map_err(|_| ())?
        .read()
        .map_err(|_| ())?;
    let mut m = Meta {
        duration: tagged.properties().duration().as_secs_f64(),
        ..Default::default()
    };
    if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
        let s = |o: Option<std::borrow::Cow<'_, str>>| o.map(|c| c.trim().to_string()).unwrap_or_default();
        m.title = s(tag.title());
        m.artist = s(tag.artist());
        m.album = s(tag.album());
        m.genre = s(tag.genre());
    }
    if m.title.is_empty() {
        m.title = fallback_title(path);
    }
    Ok(m)
}
