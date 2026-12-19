# PulseDeck — Architettura (Rust)

App DJ nativa per Windows: workspace Cargo con 7 crate.

```
crates/
  pd-core      tipi condivisi (contratti): Command, Track, Analysis, SharedStatus, DeckId, PdError
  pd-engine    thread audio cpal (WASAPI): deck, canali, sampler, cuffia, registrazione   [Opus]
  pd-dsp       biquad, isolatore LR4, filtro DJ, limiter, WSOLA, 7 effetti, suoni dei pad
  pd-analysis  decodifica (symphonia), BPM, waveform 3 bande, tonalità, cache .pda
  pd-library   SQLite (WAL): scansione, tag (lofty), ricerca, playlist, cronologia
  pd-midi      midir, parsing, mapping TOML, MIDI learn
  pd-app       GUI eframe/egui, binario `pulsedeck`
```

## Thread e flussi

```
 UI (egui) ──Command──▶ rtrb ring ──▶ EngineCore::process (callback cpal) ──▶ master 1/2
    ▲  ▲                                   │   │                          └─▶ cuffia 3/4
    │  │◀── SharedStatus (atomici) ────────┤   └─▶ ring cuffia ──▶ 2° stream cpal (opz.)
    │  │◀── ring "garbage" (Track vecchie)─┤
    │  │                                   └─▶ ring registrazione ──▶ thread pd-recorder ──▶ WAV
    │  └── loader (decodifica + analisi, cache) ── crossbeam
    ├── library_jobs (scansione/analisi in background, SQLite WAL)
    └── midir (thread suo) ── crossbeam ── midi_ctl::poll ──▶ Command
```

- Il thread audio non alloca, non prende lock, non fa I/O; la memoria viene liberata nel thread UI (`Engine::collect_garbage`).
- Ogni parametro audio passa da `Smoothed` (rampa lineare) per evitare click.
- Catena per canale: trim → isolatore 3 bande → filtro DJ → 3 FX → (PFL) → fader → crossfader. Master: somma + sampler → volume → limiter.

## Contratti principali

| Crate | API |
|---|---|
| pd-core | `Command` (≈45 varianti UI→audio), `SharedStatus`/`DeckStatus`, `Track`, `Analysis`, `FxKind` |
| pd-engine | `Engine::start(device, &HeadphoneOut)`, `send`, `status`, `collect_garbage`, `start_recording`/`stop_recording`, `list_output_devices` |
| pd-analysis | `decode_file`, `analyze`, `cache::{load, save}` |
| pd-library | `Library::{open, scan_folder, search, set_analysis, mark_played, playlist…}` |
| pd-midi | `MidiInput::connect`, `Mapping::{load, save}`, `translate`, `Learn` |

## File di pd-app

`app.rs` (stato, ciclo, scorciatoie), `ui_deck.rs`, `ui_mixer.rs`, `ui_extras.rs` (FX, sampler), `ui_library.rs` + `library_jobs.rs`, `midi_ctl.rs`, `settings.rs`, `knob.rs`, `waveform_view.rs`, `widgets.rs`, `theme.rs`.

## Lavoratori

Opus: pd-core, pd-engine, integrazione e review. Task semplici → Ollama `qwen2.5-coder:14b` (knob, waveform_view); medi/complessi → subagenti Sonnet (pd-dsp, pd-analysis, pd-library, pd-midi, suoni, UI libreria). fableai escluso su richiesta.
