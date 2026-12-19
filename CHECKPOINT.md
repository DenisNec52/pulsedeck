# CHECKPOINT — PulseDeck

## Stato: M1–M8 completate (2026-12-19)

### Fatto
- **M1** player base (vedi commit 8b7fd6b).
- **M2** due deck + mixer: trim, isolatore LR4 a 3 bande con kill, filtro DJ, fader, crossfader Smooth/Cut con assegnazione A/THRU/B, limiter lookahead sul master.
- **M3** analisi: BPM (spectral flux + autocorrelazione), waveform 3 bande, tonalità Krumhansl in Camelot, cache `.pda`; waveform scorrevole con zoom + panoramica cliccabile.
- **M4** pitch ±8/16/50%, keylock (WSOLA), nudge, jog/scratch, CUE stile CDJ, 8 hot cue, autoloop quantizzato, loop in/out, ÷2/×2, beat jump, sync di tempo e fase.
- **M5** 3 slot FX per deck (Echo, Reverb, Flanger, Phaser, Gate, Bitcrusher, Filtro risonante), sampler a 8 pad con suoni sintetizzati originali, carico file con clic destro.
- **M6** libreria SQLite: scansione cartelle, tag, ricerca, ordinamento, playlist, cronologia, analisi in background, drag & drop su deck.
- **M7** cuffia (PFL, CUE/MST, volume) su canali 3/4 o secondo dispositivo, registrazione WAV float in thread separato con conteggio frame persi, MIDI (porte, learn, mapping TOML, encoder per jog).
- **M8** impostazioni persistenti (TOML, salvataggio automatico), riavvio audio con ripristino completo dello stato, scorciatoie da tastiera, README, LEARN-M2…M8, build release.

### Verifiche
- `cargo clippy --workspace --all-targets -- -D warnings`: pulito.
- `cargo test --workspace`: 91 test verdi in tutto il workspace.
- Avvio reale: finestra, audio su Logitech G733 44100 Hz, creazione di settings.toml e library.db; screenshot del layout controllato.

### NON verificato (va provato a mano)
- Ascolto di brani reali: qualità di EQ, effetti, keylock, scratch.
- BPM su musica reale (`FLUX_DELAY` tarato solo su click sintetici).
- Controller MIDI fisico; cuffia su secondo dispositivo (drift); scansione di librerie grandi.

### Problemi noti
- **rustc va in crash a caso** (STATUS_ACCESS_VIOLATION, 0xc0000005) su crate diversi, anche con un solo job e senza incrementale. Rilanciando compila. Il codice non c'entra: sospetti antivirus sulla cartella `target` o instabilità di memoria. Soluzione pratica: ritentare; eventualmente escludere `target\` da Windows Defender.
- A 1440×880 il crossfader e il sampler sono sotto la piega (si scorre). Migliorabile con un layout più compatto.
- L'ora nella cronologia e nel nome delle registrazioni è UTC (niente crate per il fuso orario).
- `LibraryPanel`: se un'analisi è in corso a fine scansione, la nuova analisi va avviata a mano con "Analizza".

### Prossimi passi possibili
1. Prova d'ascolto con brani veri e ritaratura di `FLUX_DELAY`.
2. Layout compatto (crossfader sempre visibile), 4 deck.
3. Ora locale (crate `time` o `chrono`), esportazione playlist M3U.
