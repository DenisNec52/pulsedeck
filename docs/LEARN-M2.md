# LEARN M2 — Due deck e mixer

## 1. Catena di un canale
`pd-engine/src/channel.rs`: trim → EQ a 3 bande → filtro → effetti → (copia per la cuffia) → fader. L'ordine conta: il PFL (pre-fader listen) si prende **prima** del fader, così il DJ sente il brano in cuffia anche col fader abbassato.

## 2. Biquad RBJ
`pd-dsp/src/biquad.rs`: un filtro di 2° ordine con 5 coefficienti presi dal "Audio EQ Cookbook" di Robert Bristow-Johnson. Calcoliamo in `f64` (forma Transposed Direct Form II) perché a frequenze basse i coefficienti sono vicinissimi a 1 e in `f32` si perderebbe precisione.

## 3. Isolatore Linkwitz-Riley
`eq.rs`: per dividere bassi/medi/alti senza "buchi" usiamo filtri LR4 (due Butterworth in cascata) a 300 Hz e 4 kHz. La loro proprietà: le bande sommate tornano piatte in ampiezza. Il kill di una banda è guadagno 0 su quella banda.

## 4. Filtro DJ a una manopola
`filter.rs`: sotto il centro è un passa-basso, sopra un passa-alto; vicino al centro (0,47–0,53) c'è una zona morta in cui il filtro è spento, così è facile "tornare a zero".

## 5. Crossfader a potenza costante
`channel.rs::crossfader_gain`: con curva "Smooth" usiamo coseno/seno, così `gA² + gB² = 1` e al centro il volume percepito non cala. Con "Cut" il taglio avviene solo nell'ultimo 5% della corsa (stile scratch).

## 6. Limiter lookahead
`limiter.rs`: guarda 72 campioni avanti; se un picco supererebbe 0,97 abbassa il guadagno **prima** che il picco arrivi, poi risale lentamente. Così il master non va mai in clip.

## Esercizi
1. Porta le frequenze dell'isolatore a 200 Hz / 2,5 kHz e ascolta la differenza.
2. Disattiva il limiter, alza master e fader al massimo e guarda i VU.
