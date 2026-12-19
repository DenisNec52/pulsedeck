# PulseDeck — Architettura (Rust)

App DJ nativa per Windows: workspace Cargo con 7 crate.

```
crates/
  pd-core      tipi condivisi (contratti): Command, Track, SharedStatus, DeckId, PdError
  pd-engine    thread audio cpal (WASAPI), deck, mixer, smoothing         [Opus]
  pd-dsp       EQ/filtri/effetti/time-stretch (implementano AudioProcessor) [M2+]
  pd-analysis  decodifica symphonia; poi BPM, waveform, tonalità
  pd-library   scansione, tag, SQLite, playlist                            [M6]
  pd-midi      midir, MIDI learn, mapping TOML                             [M7]
  pd-app       GUI eframe/egui, binario `pulsedeck`
```

## Thread e flussi

```
 UI (egui, ~60 fps) ──Command──▶ rtrb ring (1024) ──▶ EngineCore::process  (callback cpal)
        ▲                                                   │
        │◀──────── SharedStatus (atomici: posizione, VU) ───┤
        │◀──────── rtrb ring "spazzatura" (Track vecchie) ──┘
 Loader (thread per file) ──crossbeam──▶ UI ──Command::Load──▶ motore
```

- I brani sono decodificati interamente in RAM: `Track { samples: Arc<[f32]> stereo interleaved, sample_rate }`.
- Il motore converte la frequenza al volo (testina frazionaria + interpolazione Hermite).
- Il thread audio non alloca, non prende lock, non fa I/O; la memoria viene liberata nel thread UI (`Engine::collect_garbage`).
- Ogni parametro audio passa da `Smoothed` (rampa lineare) per evitare click.

## Contratti principali

| Crate | API |
|---|---|
| pd-core | `Command` (enum UI→audio), `SharedStatus`/`DeckStatus` (atomici), `Track`, `MAX_DECKS = 4` |
| pd-engine | `Engine::start(Option<&str>)`, `send(Command)`, `status()`, `collect_garbage()`, `has_failed()`, `list_output_devices()` |
| pd-analysis | `decode_file(&Path) -> PdResult<Track>` |

Il contratto cresce per milestone: nuovi `Command` (EQ, loop, FX…), `AudioProcessor` in pd-dsp (M2), `Analysis` (M3).

## Lavoratori

Opus: pd-core, pd-engine, integrazione e review. Task semplici → Ollama `qwen2.5-coder:14b`; medi/complessi → subagenti Sonnet (fableai escluso su richiesta).
