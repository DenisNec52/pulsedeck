# LEARN M6 — Libreria musicale

## 1. SQLite con WAL
`pd-library`: il database (rusqlite, compilato dentro l'eseguibile) usa il journal **WAL**, che permette a un thread di leggere mentre un altro scrive: la UI legge, la scansione/analisi in background scrive. `busy_timeout` di 2 s evita errori "database is locked" nei momenti di contesa.

## 2. Migrazioni
`schema.rs` legge `PRAGMA user_version` e applica solo i passi mancanti: un utente con un DB vecchio non perde nulla.

## 3. Scansione
`walkdir` percorre le cartelle, `lofty` legge i tag (titolo, artista, durata). Un `AtomicBool` permette di annullare. I lavori lunghi girano in thread separati (`pd-app/src/library_jobs.rs`) e mandano messaggi di avanzamento alla UI.

## 4. Tabella virtualizzata
`ui_library.rs` usa `show_rows`: anche con 50 000 brani si disegnano solo le righe visibili. Si trascina un brano su un deck (drag & drop di egui) per caricarlo.

## 5. Cronologia e playlist
Ogni brano caricato viene segnato in `history` (`mark_played`) e i risultati dell'analisi (BPM, tonalità) vengono scritti nel DB.
