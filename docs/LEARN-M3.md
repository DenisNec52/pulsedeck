# LEARN M3 — BPM e waveform

## 1. Onset (spectral flux)
`pd-analysis/src/bpm.rs`: dividiamo il brano in finestre, facciamo la FFT (realfft) e sommiamo solo gli **aumenti** di energia per banda rispetto alla finestra precedente. Dove la somma sale bruscamente c'è un colpo (cassa, rullante).

## 2. Autocorrelazione
La curva degli onset viene confrontata con se stessa spostata di N finestre: lo spostamento con la somiglianza massima, nell'intervallo 70–180 BPM, è il periodo del beat. Poi cerchiamo la fase (dove cade il primo beat) provando gli scostamenti possibili.

**Limite onesto**: la costante `FLUX_DELAY` è stata tarata solo su click sintetici; su musica reale può servire ritoccarla.

## 3. Waveform a 3 colori
`waveform.rs`: per 150 punti al secondo calcoliamo l'energia di bassi, medi e alti. La UI (`waveform_view.rs`) le disegna sovrapposte con colori diversi: si "vede" dove c'è la cassa.

## 4. Tonalità (Krumhansl) e Camelot
`key.rs`: si costruisce un cromagramma (energia di ognuna delle 12 note) e lo si confronta con i profili di Krumhansl-Kessler per 24 tonalità. Il risultato è mostrato in notazione Camelot (es. 8A), comoda per il mixaggio armonico.

## 5. Cache
`cache.rs`: l'analisi costa ~1 s; la salviamo in un file `.pda` identificato da un hash FNV-1a di percorso+dimensione+data. Se il file non cambia, al prossimo caricamento è istantanea.
