# LEARN M4 — Comandi da performance

## 1. Pitch = velocità di lettura
Il tempo è un fattore sulla velocità della testina (`deck.rs::speed`). +8% significa avanzare di 1,08 frame per frame: cambia anche l'altezza del suono, come su un giradischi.

## 2. Keylock con WSOLA
`pd-dsp/src/stretch.rs`: per cambiare tempo **senza** cambiare tonalità prendiamo blocchi brevi (~40 ms) del brano e li sovrapponiamo con dissolvenza, scegliendo per ognuno lo scostamento che "combacia" meglio col precedente (correlazione). Il motore elabora in sotto-blocchi da 64 frame con buffer sullo stack: niente allocazioni nel thread audio.

## 3. Scratch
Durante lo scratch la velocità della testina viene dal mouse (jog). Un filtro one-pole di 8 ms la ammorbidisce, altrimenti ogni evento del mouse creerebbe un gradino udibile.

## 4. Cue stile CDJ
Fermo: premere CUE imposta il punto cue e ascolti finché tieni premuto; rilasciando torna al cue. In play: CUE torna al punto e si ferma.

## 5. Loop quantizzati e beatgrid
Con il BPM e il primo beat conosciamo la griglia. L'autoloop parte dal beat più vicino e dura N battute; la testina, raggiunta la fine, salta all'inizio (con l'interpolazione il salto è pulito perché cade su un multiplo del beat).

## 6. Sync
`core.rs::sync`: tempo = BPM master / BPM proprio; poi calcoliamo la differenza di fase tra i due deck (portata in ±½ beat) e spostiamo la testina di quella quantità.
