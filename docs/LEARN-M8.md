# LEARN M8 — Rifinitura

## 1. Impostazioni persistenti
`pd-app/src/settings.rs`: struttura `serde` salvata in TOML in `%APPDATA%\PulseDeck\settings.toml`. `#[serde(default)]` fa sì che un file vecchio (con campi mancanti) si carichi comunque. L'app confronta le impostazioni con l'ultima copia salvata ogni 2 s e scrive solo se sono cambiate.

## 2. Riavvio dell'audio
Cambiando uscita o cuffia il motore si chiude e riapre; `restart_engine` rimanda **tutto** lo stato: brani, posizione, play, beatgrid, mixer, effetti, pad.

## 3. Errori
Nessun `unwrap` sui percorsi d'errore utente: file non decodificabili, libreria non apribile, dispositivo scollegato mostrano un messaggio nella barra (con "Riavvia audio").

## 4. Release
`cargo build --release` attiva le ottimizzazioni e, su Windows, nasconde la console (`windows_subsystem = "windows"`).
