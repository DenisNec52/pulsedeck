# PulseDeck

App DJ nativa per Windows scritta in Rust: 2 deck, mixer con EQ/filtro/limiter, BPM e tonalità automatici, sync, loop, hot cue, keylock, 3 effetti per deck, sampler a 8 pad, libreria con ricerca e playlist, cuffia (PFL), registrazione WAV, controller MIDI con MIDI learn.

## Compilare ed eseguire

Serve Rust (stable, MSVC) con i Build Tools di Visual Studio.

```
cargo run -p pd-app --release
```

L'eseguibile finisce in `target/release/pulsedeck.exe`.

## Uso rapido
- **Caricare un brano**: trascina un file su metà sinistra (deck A) o destra (deck B), oppure 📂 sul deck, oppure trascina una riga della libreria su un deck (doppio clic = deck A; clic destro → "Carica su A/B").
- **Libreria**: "＋ Cartella…" scansiona una cartella; "Analizza" calcola BPM e tonalità dei brani nuovi.
- **Cuffia**: in alto scegli "canali 3/4" (schede DJ) o un secondo dispositivo; poi accendi 🎧 CUE sul canale e regola CUE/MST.
- **Sampler**: clic su un pad per suonarlo, clic destro per caricare un file tuo.
- **MIDI**: pulsante MIDI → scegli la porta → "Learn" accanto all'azione → muovi il controllo.

## Scorciatoie
| Tasto | Azione |
|---|---|
| Q / P | play/pausa deck A / B |
| W / O (tenuti) | CUE deck A / B |
| S / L | sync deck A / B |
| 1 … 8 | pad del sampler |
| ← / → | crossfader |
| R | avvia/ferma registrazione |
| Maiusc + clic su hot cue | cancella l'hot cue |

## Dove salva i dati
- Impostazioni e libreria: `%APPDATA%\PulseDeck\` (`settings.toml`, `library.db`).
- Mapping MIDI: `%APPDATA%\PulseDeck\midi\`.
- Registrazioni: `Musica\PulseDeck\PulseDeck_AAAAMMGG_HHMMSS.wav` (ora UTC).

## Per imparare
`docs/LEARN-M1.md` … `LEARN-M8.md` spiegano gli algoritmi (audio in tempo reale, filtri, BPM, WSOLA, effetti, SQLite, MIDI). Architettura in `ARCHITECTURE.md`.
