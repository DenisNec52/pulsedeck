# PulseDeck

App DJ nativa per Windows, scritta in Rust: due deck, mixer, effetti e libreria musicale, con un motore audio in tempo reale.

*Native Windows DJ app written in Rust, with a real-time audio engine.*

## Cosa fa

- **Deck:** sync, loop, hot cue, cambio di velocità senza cambiare tonalità
- **Mixer:** equalizzatore a 3 bande, filtro, limiter, 3 effetti per deck
- **Analisi:** BPM, tonalità e forma d'onda calcolati in automatico
- **Libreria:** scansione delle cartelle, ricerca, playlist e cronologia su SQLite
- **Altro:** sampler a 8 pad, preascolto in cuffia, registrazione WAV, controller MIDI configurabili

## Scelte tecniche

- **Audio senza attese.** Il thread audio non alloca memoria, non usa lock e non legge file: riceve i comandi dall'interfaccia tramite una coda senza lock.
- **Niente click.** Ogni parametro audio cambia con una rampa graduale.
- **Sette moduli separati.** Motore, elaborazione del suono, analisi, libreria, MIDI, tipi condivisi e interfaccia sono crate indipendenti.

| Crate | Compito |
|---|---|
| `pd-core` | tipi condivisi |
| `pd-engine` | thread audio, deck, registrazione |
| `pd-dsp` | filtri, effetti, limiter, time-stretch |
| `pd-analysis` | decodifica, BPM, tonalità, forma d'onda |
| `pd-library` | libreria SQLite |
| `pd-midi` | controller MIDI |
| `pd-app` | interfaccia (egui) |

Dettagli in [ARCHITECTURE.md](ARCHITECTURE.md). Gli algoritmi sono spiegati passo per passo in [`docs/`](docs), da `LEARN-M1.md` a `LEARN-M8.md`.

## Compilare ed eseguire

Serve Rust stable (MSVC) con i Build Tools di Visual Studio.

```bash
cargo run -p pd-app --release
cargo test --workspace      # 91 test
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
- Registrazioni: `Musica\PulseDeck\PulseDeck_AAAAMMGG_HHMMSS.wav` (ora locale).

## Stato

Prima versione completa, circa 9.900 righe di Rust. Restano da provare a fondo con brani e hardware reali: precisione dei BPM, resa degli effetti, controller MIDI e cuffia su una seconda scheda audio.

## Come è stato sviluppato

Progetto personale realizzato con agenti AI: ho definito requisiti e criteri di accettazione, diviso il lavoro tra i modelli e verificato i risultati con revisioni e test automatici.
