# LEARN M5 — Effetti e sampler

## 1. Slot effetto
Ogni deck ha 3 `FxSlot` (`pd-dsp/src/fx.rs`) con tipo, acceso/spento, wet (miscela) e un parametro. Passare da spento ad acceso usa uno `Smoothed` sul wet: niente click.

## 2. Gli effetti
- **Echo**: linea di ritardo con feedback; il tempo è una frazione del beat (sincronizzato al BPM).
- **Reverb**: Freeverb (8 filtri comb + 4 all-pass per canale).
- **Flanger / Phaser**: ritardo modulato da un LFO / catena di all-pass modulati.
- **Gate**: taglia il volume a ritmo.
- **Bitcrusher**: riduce bit e frequenza di campionamento.
- **Filtro risonante**: passa-basso con risonanza alta, frequenza dal parametro.

Tutti i buffer (ritardi, comb) sono allocati alla creazione dello slot, mai nel thread audio.

## 3. Sampler
`pd-engine/src/sampler.rs`: 8 pad, una voce per pad. I suoni di default sono **sintetizzati** in `pd-dsp/src/sounds.rs` (air horn, sirena, laser, cassa, rullante, clap, riser, sub drop): niente campioni presi da altri prodotti. Clic destro su un pad carica un file proprio; il vecchio campione torna alla UI tramite il ring "garbage".
