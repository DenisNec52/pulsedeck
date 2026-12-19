# LEARN M1 — Il player base

## 1. Perché il thread audio è "speciale"
La scheda audio chiama la nostra callback ogni ~10 ms e vuole un buffer pieno **in tempo**. Se arriviamo tardi si sente un click o un buco (*underrun*). Per questo nella callback (`crates/pd-engine/src/lib.rs:133`) non si fa niente che abbia durata imprevedibile:
- **allocare/liberare memoria**: l'allocatore può bloccarsi; perfino il drop di un `Arc` che arriva a zero libera memoria;
- **mutex**: se la UI tiene il lock, l'audio aspetta;
- **I/O e log**: chiamate di sistema lente.

Soluzione adottata: il buffer di appoggio è allocato prima di avviare lo stream, i comandi arrivano da un ring buffer lock-free e i brani vecchi tornano alla UI per essere liberati là (`retire`, `core.rs:109`).

## 2. Ring buffer lock-free (rtrb)
Un array circolare con un indice di scrittura (UI) e uno di lettura (audio). Ogni lato modifica solo il proprio indice con un'operazione atomica, quindi non serve un lock: `push` e `pop` non bloccano mai. Lo svuotiamo all'inizio di ogni callback (`handle_commands`, `core.rs:84`).

## 3. Stato tramite atomici
Posizione e VU passano dall'audio alla UI con `AtomicU64`/`AtomicU32` che contengono i bit di un `f64`/`f32` (`pd-core/src/status.rs`). Il picco usa `raise` (l'audio tiene il massimo) e `take` (la UI legge e azzera), così un picco brevissimo non si perde tra un frame grafico e l'altro.

## 4. Testina frazionaria e interpolazione
Un brano a 44,1 kHz su una scheda a 48 kHz deve avanzare di 44100/48000 ≈ 0,919 frame per ogni frame d'uscita (`deck.rs:86`). La posizione finisce "tra due campioni": la ricaviamo con l'**interpolazione cubica di Hermite** (`read_hermite`, `deck.rs:135`), che usa 4 campioni ed è molto più pulita di quella lineare. Lo stesso meccanismo servirà in M4 per il pitch e lo scratch.

## 5. Smoothing anti-click
Un volume che salta da 1 a 0 crea un gradino nella forma d'onda, cioè un click. `Smoothed` (`smooth.rs:43`) arriva al valore nuovo con una rampa lineare (5 ms per play/pausa, 20 ms per il master). Il seek (`deck.rs:57`) fa: sfuma a zero → salta → risale. Il test `seek_durante_play_sfuma_senza_salti_grandi` lo verifica.

## 6. Decodifica
`pd-analysis/src/decode.rs`: symphonia legge il contenitore (MP3, FLAC…) a **pacchetti** compressi; il decoder li trasforma in campioni PCM, che convertiamo in stereo interleaved `[L0, R0, L1, R1…]`. Un pacchetto corrotto viene saltato invece di far fallire tutto il file.

## Esercizi
1. Cambia `FADE_SECS` in `deck.rs` a 0.0005 e ascolta il click su play/pausa.
2. Sostituisci `read_hermite` con un'interpolazione lineare e confronta l'audio di un brano a 44,1 kHz su un'uscita a 48 kHz.
