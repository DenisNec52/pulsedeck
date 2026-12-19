# CHECKPOINT — PulseDeck

## Stato: M1 completata (2026-12-19)

### Fatto (M1 — Player base)
- Workspace con 7 crate (pd-dsp, pd-library, pd-midi ancora vuoti).
- pd-core: `Command`, `Track`, `SharedStatus` (atomici con `raise`/`take` per i picchi), `DeckId`, `PdError`.
- pd-engine (Opus): cpal 0.18/WASAPI, formati f32/i32/i16/u16, uscite multicanale (L/R sui primi due canali), deck con testina frazionaria + Hermite, fade di 5 ms su play/pausa/seek, master smussato, brani liberati fuori dal thread audio.
- pd-analysis (subagente Sonnet, rivisto): `decode_file` con symphonia 0.6 (mono→stereo, pacchetti corrotti saltati).
- pd-app: un deck, apri file / drag & drop, play/pausa (anche con Spazio), seek con barra cliccabile, scelta del dispositivo con ricaricamento del brano, VU master in dB, volume master, avviso se il dispositivo si scollega.
- Verifiche: `cargo clippy --workspace --all-targets -D warnings` pulito, 14 test verdi, avvio reale ok (Logitech G733, 44100 Hz f32).

### Da provare a orecchio (non automatizzabile)
- Riproduzione di MP3/FLAC reali, seek e cambio dispositivo.

### Decisioni
- Cartella: `Desktop\Nuova cartella` (non quella di PROMPT.md).
- Lavoratori: qwen2.5-coder:14b per i task semplici, subagenti Sonnet per quelli medi; **niente fableai**; Morphy era spento (bridge non disponibile).
- Clamp ±1 sul master in attesa del limiter (M2).
- Versioni: cpal 0.18, symphonia 0.6, eframe 0.38 (`App::ui`, `egui::Panel`), rtrb 0.4.

### Prossimo: M2 — Due deck + mixer
1. pd-dsp: trait `AudioProcessor`, biquad (low-shelf/peak/high-shelf, LP/HP) con test della risposta → lavoratore.
2. pd-engine: canali per deck (trim, EQ+kill, filtro, fader), crossfader con curve, limiter master → Opus.
3. pd-app: due deck affiancati, mixer centrale, VU per canale.
