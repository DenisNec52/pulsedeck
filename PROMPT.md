Costruisci da zero **PulseDeck**, un'applicazione DJ desktop nativa in **Rust** per Windows, con le funzionalità di un software DJ professionale (tipo VirtualDJ/Mixxx). Deve essere un prodotto ORIGINALE: nome, grafica, layout, colori e asset propri. Non copiare l'interfaccia, i loghi o le risorse di VirtualDJ o di altri software. Lo scopo è anche didattico: voglio imparare a sviluppare app audio in tempo reale, quindi il codice dev'essere leggibile e commentato in italiano dove c'è un concetto non ovvio (DSP, thread audio, lock-free).

Cartella di lavoro: `C:\Users\denis\Downloads\pulsedeck` (cancella l'`ARCHITECTURE.md` della vecchia versione web e riscrivilo per Rust).

## 0. Setup ambiente
Verifica e, se mancano, installa con winget (chiedimi conferma prima):
- `Rustlang.Rustup` (toolchain stable, target `x86_64-pc-windows-msvc`)
- `Microsoft.VisualStudio.2022.BuildTools` con workload `Microsoft.VisualStudio.Workload.VCTools`
- `git init` del progetto, `.gitignore` per `target/`
Verifica con `cargo --version` e un `cargo new` di prova che compili.

## 1. Organizzazione del lavoro (direttore + lavoratori)
- **Tu (Opus) sei il direttore**: definisci l'architettura, i trait e i tipi condivisi (i "contratti") PRIMA di delegare, scrivi tu il motore audio real-time (la parte più delicata), fai review di ogni modulo consegnato, integri, esegui `cargo build`, `cargo clippy -- -D warnings`, `cargo test`.
- **Lavoratori**, nell'ordine del mio CLAUDE.md: Ollama `qwen2.5-coder:14b` → `qwen3-coder:30b` → Gemini → subagenti Claude Sonnet. Delega moduli isolati con contratto chiaro (firma delle funzioni, tipi, test attesi): analisi BPM, waveform, effetti DSP, libreria/database, MIDI, widget UI.
- Ogni consegna di un lavoratore va revisionata e compilata da te prima di passare oltre. Se un lavoratore fallisce 2 volte, scala al livello successivo.
- Salva lo stato in `CHECKPOINT.md` alla fine di ogni milestone (cosa è fatto, cosa manca, decisioni prese).

## 2. Architettura (Cargo workspace)
```
pulsedeck/
  crates/
    pd-core/      tipi condivisi: comandi, stato deck, ids, errori
    pd-engine/    thread audio cpal, mixer, deck player, routing master/cuffie
    pd-dsp/       EQ biquad, filtri, effetti, time-stretch (keylock), limiter
    pd-analysis/  decodifica, BPM + beatgrid, waveform a 3 bande, tonalità (key)
    pd-library/   scansione cartelle, tag, database SQLite, playlist
    pd-midi/      input MIDI, MIDI learn, mapping salvati
    pd-app/       GUI eframe/egui, binario principale
```
Crate consigliati (verifica le versioni attuali su crates.io): `cpal`, `symphonia` (feature all), `eframe`/`egui`, `rtrb` (ring buffer lock-free), `crossbeam-channel`, `realfft`, `rubato`, `midir`, `rusqlite` (bundled), `lofty` (tag), `rfd` (dialog file), `walkdir`, `hound` (scrittura WAV), `serde` + `toml`, `anyhow`/`thiserror`, `log` + `env_logger`.

### Regole real-time (obbligatorie, spiegale nei commenti)
- Nella callback audio di cpal: **niente allocazioni, niente lock, niente I/O, niente println**.
- UI → audio: comandi tramite `rtrb` (es. `Command::Play(DeckId)`, `SetEq{..}`).
- Audio → UI: stato (posizione, livelli VU) tramite atomici o un secondo ring buffer.
- I brani vengono decodificati interamente in RAM (Vec<f32> stereo) in un thread di caricamento, poi passati al motore come `Arc<[f32]>`.
- Parametri smussati (smoothing) per evitare click su volume/EQ/crossfader.

## 3. Funzionalità per milestone
Ogni milestone deve compilare, funzionare ed essere provata prima della successiva.

**M1 – Player base**: un deck, apri file (MP3/FLAC/WAV/OGG/M4A dove symphonia lo supporta), play/pausa, seek, uscita audio WASAPI, scelta del device audio.
**M2 – Due deck + mixer**: 2 deck (estendibile a 4), gain/trim, EQ 3 bande con kill, filtro a un knob (LP/HP), fader canale, crossfader con curve (smooth/cut), master volume, VU meter, limiter sul master.
**M3 – Analisi + waveform**: BPM detection (onset detection + autocorrelazione/istogramma degli intervalli) con beatgrid, waveform scorrevole colorata per bande con playhead centrale e beatgrid, overview completa cliccabile per seek, cache delle analisi su disco.
**M4 – Controllo performance**: pitch/tempo con range ±8/16/50%, **keylock** (time-stretch, WSOLA o phase vocoder in pd-dsp), nudge/pitch bend, jog wheel con scratch (lettura avanti/indietro con interpolazione), CUE stile CDJ, 8 hot cue, loop automatici (1/8–32 beat), loop manuale in/out, loop ×2/÷2, beat jump, **SYNC** di tempo e fase al deck master.
**M5 – Effetti + sampler**: 3 slot FX per deck con wet/dry e parametro: echo sincronizzato al BPM, reverb, flanger, phaser, gate, bitcrusher, filtro risonante; sampler a 8 pad (suoni sintetizzati originali + caricabili dall'utente).
**M6 – Libreria**: scansione cartelle, tag (artista, titolo, BPM, key, durata), database SQLite, ricerca istantanea, ordinamento, playlist, cronologia, drag & drop sui deck, analisi in background con barra di progresso.
**M7 – Cuffie, registrazione, MIDI**: pre-ascolto in cuffia (secondo device o canali 3/4 di una scheda multicanale), mix cue/master per la cuffia, registrazione del master in WAV, MIDI learn per controller generici con mapping salvati in TOML.
**M8 – Rifinitura**: scorciatoie da tastiera, skin scura originale, salvataggio impostazioni, gestione errori (file corrotti, device scollegato), build release `cargo build --release`, README con istruzioni.

## 4. Didattica
- Per ogni milestone crea `docs/LEARN-Mx.md` breve: concetti chiave (es. cos'è un biquad, perché il thread audio non può allocare, come funziona l'autocorrelazione per il BPM) con riferimenti ai file e alle righe.
- Test unitari per le parti DSP/analisi (es. BPM corretto su un click-track sintetico a 128 BPM, EQ con risposta attesa).

## 5. Come procedere
1. Mostrami un piano breve (architettura + contratti di pd-core + ordine delle milestone) e aspetta il mio ok.
2. Poi esegui milestone per milestone. Alla fine di ognuna: build pulita, breve riepilogo in italiano, `CHECKPOINT.md` aggiornato, commit git.
3. Rispondimi in italiano, conciso.
