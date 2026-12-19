//! Schema del database e migrazioni.
//!
//! Le migrazioni usano `PRAGMA user_version`: un intero salvato nell'header del
//! file SQLite (parte da 0 in un DB nuovo). Ogni passo della lista MIGRATIONS
//! porta il DB dalla versione N alla N+1; all'apertura applichiamo solo i passi
//! mancanti, dentro una transazione. Così aprire il file due volte è idempotente
//! e le versioni future dell'app possono aggiungere colonne senza perdere dati.

use rusqlite::Connection;

const MIGRATIONS: &[&str] = &[
    // v1: schema iniziale
    "
    CREATE TABLE tracks (
        id          INTEGER PRIMARY KEY,
        path        TEXT NOT NULL UNIQUE,      -- UNIQUE crea già un indice per find_by_path/upsert
        title       TEXT NOT NULL,
        artist      TEXT NOT NULL DEFAULT '',
        album       TEXT NOT NULL DEFAULT '',
        genre       TEXT NOT NULL DEFAULT '',
        duration    REAL NOT NULL DEFAULT 0,   -- secondi
        bpm         REAL NOT NULL DEFAULT 0,   -- 0 = ignoto
        key         TEXT,                      -- notazione Camelot (es. '8A')
        analyzed    INTEGER NOT NULL DEFAULT 0,
        added_at    INTEGER NOT NULL,          -- secondi Unix
        mtime       INTEGER NOT NULL DEFAULT 0,-- mtime del file: serve a capire se riscansionarlo
        play_count  INTEGER NOT NULL DEFAULT 0,
        last_played INTEGER,
        -- Testo minuscolo 'titolo artista album genere key' precalcolato:
        -- la ricerca diventa un instr() per parola su una sola colonna.
        search      TEXT NOT NULL DEFAULT ''
    );
    -- Indici sulle colonne usate per ordinare (evitano un sort completo con limit).
    CREATE INDEX idx_tracks_title    ON tracks(title COLLATE NOCASE);
    CREATE INDEX idx_tracks_artist   ON tracks(artist COLLATE NOCASE);
    CREATE INDEX idx_tracks_bpm      ON tracks(bpm);
    CREATE INDEX idx_tracks_added    ON tracks(added_at);
    CREATE INDEX idx_tracks_unanalyzed ON tracks(analyzed) WHERE analyzed = 0; -- indice parziale

    CREATE TABLE playlists (
        id   INTEGER PRIMARY KEY,
        name TEXT NOT NULL
    );
    -- Una riga per ogni occorrenza di un brano in una playlist (duplicati ammessi).
    -- ON DELETE CASCADE: cancellando playlist o brano spariscono le righe collegate
    -- (richiede PRAGMA foreign_keys = ON, che SQLite lascia spento di default!).
    CREATE TABLE playlist_items (
        id          INTEGER PRIMARY KEY,
        playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
        track_id    INTEGER NOT NULL REFERENCES tracks(id)    ON DELETE CASCADE,
        position    INTEGER NOT NULL
    );
    CREATE INDEX idx_pitems_playlist ON playlist_items(playlist_id, position);
    CREATE INDEX idx_pitems_track    ON playlist_items(track_id);

    CREATE TABLE history (
        id        INTEGER PRIMARY KEY,
        track_id  INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
        played_at INTEGER NOT NULL
    );
    CREATE INDEX idx_history_time ON history(played_at);
    ",
];

/// Applica i pragma di connessione e le migrazioni mancanti.
pub fn init(conn: &mut Connection, wal: bool) -> rusqlite::Result<()> {
    // Attende fino a 2 s se un'altra connessione (thread di scansione) sta scrivendo.
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    if wal {
        // WAL: i lettori non bloccano lo scrittore e viceversa; ideale con UI + thread di scansione.
        let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        // Con WAL, NORMAL è sicuro contro i crash dell'app e molto più veloce di FULL.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
    }
    let current = version(conn)?;
    if current < MIGRATIONS.len() {
        let tx = conn.transaction()?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
            tx.execute_batch(sql)?;
            // PRAGMA non accetta parametri: il numero è nostro, quindi format! è sicuro.
            tx.execute_batch(&format!("PRAGMA user_version = {}", i + 1))?;
        }
        tx.commit()?;
    }
    Ok(())
}

pub fn version(conn: &Connection) -> rusqlite::Result<usize> {
    conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).map(|v| v as usize)
}
