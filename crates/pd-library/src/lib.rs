//! pd-library: libreria musicale di PulseDeck su SQLite.
//!
//! Scelte documentate:
//! - `Library` possiede una `Connection`; il thread di scansione ne apre una propria
//!   sullo stesso file (WAL + busy_timeout permettono lettura/scrittura concorrente).
//! - `scan_folder`: `found` = file con estensione audio trovati; `added`/`updated` = inseriti
//!   o riletti perché l'mtime è cambiato; i file illeggibili da lofty (es. mp3 corrotto)
//!   vengono comunque inseriti con titolo di ripiego e durata 0, e contati anche in `failed`.

pub mod m3u;
mod schema;
mod tags;

use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter, types::Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const AUDIO_EXTS: &[&str] = &["mp3", "flac", "wav", "ogg", "m4a", "aac", "aiff", "aif"];

#[derive(Debug, Clone, PartialEq)]
pub struct TrackRow {
    pub id: i64,
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    /// secondi
    pub duration: f64,
    /// 0 = ignoto
    pub bpm: f32,
    /// notazione Camelot
    pub key: Option<String>,
    pub analyzed: bool,
    /// secondi Unix
    pub added_at: i64,
    pub play_count: u32,
    pub last_played: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Title,
    Artist,
    Bpm,
    Key,
    Duration,
    Added,
    PlayCount,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub found: usize,
    pub added: usize,
    pub updated: usize,
    pub failed: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum LibError {
    #[error("errore database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("errore I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

pub type LibResult<T> = Result<T, LibError>;

const COLS: &str = "id, path, title, artist, album, genre, duration, bpm, key, analyzed, added_at, play_count, last_played";
const CHUNK: usize = 200;

fn row_to_track(r: &Row) -> rusqlite::Result<TrackRow> {
    Ok(TrackRow {
        id: r.get(0)?,
        path: PathBuf::from(r.get::<_, String>(1)?),
        title: r.get(2)?,
        artist: r.get(3)?,
        album: r.get(4)?,
        genre: r.get(5)?,
        duration: r.get(6)?,
        bpm: r.get::<_, f64>(7)? as f32,
        key: r.get(8)?,
        analyzed: r.get::<_, i64>(9)? != 0,
        added_at: r.get(10)?,
        play_count: r.get::<_, i64>(11)? as u32,
        last_played: r.get(12)?,
    })
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn mtime_of(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Testo di ricerca precalcolato (minuscolo) salvato nella colonna `search`.
fn search_text(title: &str, artist: &str, album: &str, genre: &str, key: Option<&str>) -> String {
    format!("{title} {artist} {album} {genre} {}", key.unwrap_or("")).to_lowercase()
}

/// Legge i tag e fa l'upsert per percorso. Restituisce (id, nuovo?, lettura_fallita?).
fn upsert(conn: &Connection, path: &Path, mtime: i64) -> rusqlite::Result<(i64, bool, bool)> {
    let (meta, failed) = match tags::read(path) {
        Ok(m) => (m, false),
        Err(()) => (tags::Meta { title: tags::fallback_title(path), ..Default::default() }, true),
    };
    let p = path.to_string_lossy();
    let existing: Option<(i64, Option<String>)> = conn
        .query_row("SELECT id, key FROM tracks WHERE path = ?1", [&*p], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    match existing {
        Some((id, key)) => {
            let s = search_text(&meta.title, &meta.artist, &meta.album, &meta.genre, key.as_deref());
            conn.execute(
                "UPDATE tracks SET title=?1, artist=?2, album=?3, genre=?4, duration=?5, mtime=?6, search=?7 WHERE id=?8",
                params![meta.title, meta.artist, meta.album, meta.genre, meta.duration, mtime, s, id],
            )?;
            Ok((id, false, failed))
        }
        None => {
            let s = search_text(&meta.title, &meta.artist, &meta.album, &meta.genre, None);
            conn.execute(
                "INSERT INTO tracks (path, title, artist, album, genre, duration, added_at, mtime, search)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![p, meta.title, meta.artist, meta.album, meta.genre, meta.duration, now(), mtime, s],
            )?;
            Ok((conn.last_insert_rowid(), true, failed))
        }
    }
}

pub struct Library {
    conn: Connection,
}

impl Library {
    /// `<dati utente>/PulseDeck/library.db`
    pub fn default_path() -> PathBuf {
        dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("PulseDeck").join("library.db")
    }

    pub fn open(db_path: &Path) -> LibResult<Self> {
        if let Some(dir) = db_path.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir)?;
        }
        let mut conn = Connection::open(db_path)?;
        schema::init(&mut conn, true)?;
        Ok(Self { conn })
    }

    pub fn open_in_memory() -> LibResult<Self> {
        let mut conn = Connection::open_in_memory()?;
        schema::init(&mut conn, false)?;
        Ok(Self { conn })
    }

    /// Versione dello schema (PRAGMA user_version).
    pub fn schema_version(&self) -> LibResult<usize> {
        Ok(schema::version(&self.conn)?)
    }

    pub fn scan_folder(
        &mut self,
        root: &Path,
        progress: &mut dyn FnMut(usize, usize),
        cancel: &AtomicBool,
    ) -> LibResult<ScanReport> {
        // 1) elenco dei file audio (percorsi illeggibili vengono saltati)
        let files: Vec<PathBuf> = walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && is_audio(e.path()))
            .map(|e| e.path().to_path_buf())
            .collect();
        let total = files.len();
        let mut report = ScanReport { found: total, ..Default::default() };

        // 2) mtime già noti, caricati in un colpo solo (evita una query per file)
        let known: std::collections::HashMap<String, i64> = {
            let mut st = self.conn.prepare("SELECT path, mtime FROM tracks")?;
            st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                .filter_map(|r| r.ok())
                .collect()
        };

        let mut done = 0usize;
        progress(0, total);
        // 3) una transazione ogni CHUNK file: molto più veloce di un commit per riga
        'outer: for chunk in files.chunks(CHUNK) {
            let tx = self.conn.transaction()?;
            let mut cancelled = false;
            for path in chunk {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let mtime = mtime_of(path);
                let unchanged = known.get(&*path.to_string_lossy()) == Some(&mtime);
                if !unchanged {
                    let (_, is_new, failed) = upsert(&tx, path, mtime)?;
                    if is_new {
                        report.added += 1;
                    } else {
                        report.updated += 1;
                    }
                    if failed {
                        report.failed += 1;
                    }
                }
                done += 1;
                if done.is_multiple_of(20) {
                    progress(done, total);
                }
            }
            tx.commit()?;
            if cancelled {
                break 'outer;
            }
        }
        progress(done, total);
        Ok(report)
    }

    pub fn add_file(&mut self, path: &Path) -> LibResult<i64> {
        Ok(upsert(&self.conn, path, mtime_of(path))?.0)
    }

    pub fn get(&self, id: i64) -> LibResult<Option<TrackRow>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {COLS} FROM tracks WHERE id=?1"), [id], row_to_track)
            .optional()?)
    }

    pub fn find_by_path(&self, path: &Path) -> LibResult<Option<TrackRow>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM tracks WHERE path=?1"),
                [path.to_string_lossy().as_ref()],
                row_to_track,
            )
            .optional()?)
    }

    pub fn search(&self, query: &str, sort: SortBy, ascending: bool, limit: usize) -> LibResult<Vec<TrackRow>> {
        let mut sql = format!("SELECT {COLS} FROM tracks");
        let mut args: Vec<Value> = Vec::new();
        let mut conds: Vec<String> = Vec::new();
        for w in query.split_whitespace() {
            let w = w.to_lowercase();
            args.push(Value::Text(w.clone()));
            let i = args.len();
            // instr() è una ricerca di sottostringa senza bisogno di escape come in LIKE.
            let mut c = format!("instr(search, ?{i}) > 0");
            if let Ok(n) = w.parse::<i64>() {
                args.push(Value::Integer(n));
                c = format!("({c} OR (bpm > 0 AND CAST(ROUND(bpm) AS INTEGER) = ?{}))", args.len());
            }
            conds.push(c);
        }
        if !conds.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conds.join(" AND "));
        }
        let d = if ascending { "ASC" } else { "DESC" };
        let order = match sort {
            SortBy::Title => format!("title COLLATE NOCASE {d}"),
            SortBy::Artist => format!("artist COLLATE NOCASE {d}, title COLLATE NOCASE {d}"),
            SortBy::Bpm => format!("bpm {d}"),
            // Camelot "10A": ordina per numero poi lettera; i brani senza key vanno in fondo.
            SortBy::Key => format!("key IS NULL, CAST(key AS INTEGER) {d}, key {d}"),
            SortBy::Duration => format!("duration {d}"),
            SortBy::Added => format!("added_at {d}"),
            SortBy::PlayCount => format!("play_count {d}"),
        };
        sql.push_str(&format!(" ORDER BY {order}, id ASC LIMIT {}", limit.min(i64::MAX as usize)));
        let mut st = self.conn.prepare_cached(&sql)?;
        let rows = st.query_map(params_from_iter(args), row_to_track)?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn set_analysis(&mut self, id: i64, bpm: f32, key: Option<&str>) -> LibResult<()> {
        let tx = self.conn.transaction()?;
        let t: Option<(String, String, String, String)> = tx
            .query_row("SELECT title, artist, album, genre FROM tracks WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?;
        let Some((ti, ar, al, ge)) = t else {
            return Err(LibError::Other(format!("brano {id} inesistente")));
        };
        let s = search_text(&ti, &ar, &al, &ge, key);
        tx.execute(
            "UPDATE tracks SET bpm=?1, key=?2, analyzed=1, search=?3 WHERE id=?4",
            params![bpm as f64, key, s, id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn unanalyzed(&self, limit: usize) -> LibResult<Vec<TrackRow>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM tracks WHERE analyzed=0 ORDER BY id LIMIT ?1"))?;
        Ok(st.query_map([limit as i64], row_to_track)?.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn count(&self) -> LibResult<usize> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get::<_, i64>(0))? as usize)
    }

    pub fn remove_track(&mut self, id: i64) -> LibResult<()> {
        // le righe in playlist_items e history spariscono per ON DELETE CASCADE
        self.conn.execute("DELETE FROM tracks WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn remove_missing(&mut self) -> LibResult<usize> {
        let all: Vec<(i64, String)> = {
            let mut st = self.conn.prepare("SELECT id, path FROM tracks")?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        let tx = self.conn.transaction()?;
        let mut n = 0;
        for (id, p) in all {
            if !Path::new(&p).exists() {
                tx.execute("DELETE FROM tracks WHERE id=?1", [id])?;
                n += 1;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    // ---------- playlist ----------

    pub fn create_playlist(&mut self, name: &str) -> LibResult<i64> {
        self.conn.execute("INSERT INTO playlists (name) VALUES (?1)", [name])?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn rename_playlist(&mut self, id: i64, name: &str) -> LibResult<()> {
        self.conn.execute("UPDATE playlists SET name=?1 WHERE id=?2", params![name, id])?;
        Ok(())
    }

    pub fn delete_playlist(&mut self, id: i64) -> LibResult<()> {
        self.conn.execute("DELETE FROM playlists WHERE id=?1", [id])?;
        Ok(())
    }

    /// (id, nome, numero brani), ordinate per nome.
    pub fn playlists(&self) -> LibResult<Vec<(i64, String, usize)>> {
        let mut st = self.conn.prepare(
            "SELECT p.id, p.name, COUNT(i.id) FROM playlists p
             LEFT JOIN playlist_items i ON i.playlist_id = p.id
             GROUP BY p.id ORDER BY p.name COLLATE NOCASE, p.id",
        )?;
        Ok(st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as usize)))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn add_to_playlist(&mut self, playlist: i64, track: i64) -> LibResult<()> {
        self.conn.execute(
            "INSERT INTO playlist_items (playlist_id, track_id, position)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(position)+1, 0) FROM playlist_items WHERE playlist_id=?1))",
            params![playlist, track],
        )?;
        Ok(())
    }

    /// Ids delle righe di una playlist in ordine di posizione.
    fn item_ids(conn: &Connection, playlist: i64) -> rusqlite::Result<Vec<i64>> {
        let mut st = conn.prepare("SELECT id FROM playlist_items WHERE playlist_id=?1 ORDER BY position")?;
        st.query_map([playlist], |r| r.get(0))?.collect()
    }

    /// Riscrive le posizioni 0..n in una sola transazione (mantiene la numerazione contigua).
    fn renumber(&mut self, ids: &[i64]) -> LibResult<()> {
        let tx = self.conn.transaction()?;
        for (pos, id) in ids.iter().enumerate() {
            tx.execute("UPDATE playlist_items SET position=?1 WHERE id=?2", params![pos as i64, id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_from_playlist(&mut self, playlist: i64, index: usize) -> LibResult<()> {
        let mut ids = Self::item_ids(&self.conn, playlist)?;
        if index >= ids.len() {
            return Err(LibError::Other("indice playlist fuori range".into()));
        }
        let removed = ids.remove(index);
        self.conn.execute("DELETE FROM playlist_items WHERE id=?1", [removed])?;
        self.renumber(&ids)
    }

    pub fn move_in_playlist(&mut self, playlist: i64, from: usize, to: usize) -> LibResult<()> {
        let mut ids = Self::item_ids(&self.conn, playlist)?;
        if from >= ids.len() || to >= ids.len() {
            return Err(LibError::Other("indice playlist fuori range".into()));
        }
        let it = ids.remove(from);
        ids.insert(to, it);
        self.renumber(&ids)
    }

    pub fn playlist_tracks(&self, playlist: i64) -> LibResult<Vec<TrackRow>> {
        let cols = COLS.split(", ").map(|c| format!("t.{c}")).collect::<Vec<_>>().join(", ");
        let mut st = self.conn.prepare(&format!(
            "SELECT {cols} FROM playlist_items i JOIN tracks t ON t.id = i.track_id
             WHERE i.playlist_id=?1 ORDER BY i.position"
        ))?;
        Ok(st.query_map([playlist], row_to_track)?.collect::<Result<Vec<_>, _>>()?)
    }

    // ---------- cronologia ----------

    pub fn mark_played(&mut self, track: i64) -> LibResult<()> {
        let t = now();
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "UPDATE tracks SET play_count = play_count + 1, last_played = ?1 WHERE id = ?2",
            params![t, track],
        )?;
        if n == 0 {
            return Err(LibError::Other(format!("brano {track} inesistente")));
        }
        tx.execute("INSERT INTO history (track_id, played_at) VALUES (?1, ?2)", params![track, t])?;
        tx.commit()?;
        Ok(())
    }

    /// Più recenti prima (a parità di secondo conta l'ordine di inserimento).
    pub fn history(&self, limit: usize) -> LibResult<Vec<(TrackRow, i64)>> {
        let cols = COLS.split(", ").map(|c| format!("t.{c}")).collect::<Vec<_>>().join(", ");
        let mut st = self.conn.prepare(&format!(
            "SELECT {cols}, h.played_at FROM history h JOIN tracks t ON t.id = h.track_id
             ORDER BY h.played_at DESC, h.id DESC LIMIT ?1"
        ))?;
        Ok(st
            .query_map([limit as i64], |r| Ok((row_to_track(r)?, r.get::<_, i64>(13)?)))?
            .collect::<Result<Vec<_>, _>>()?)
    }
}

#[cfg(test)]
mod tests;
