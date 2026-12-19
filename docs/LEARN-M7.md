# LEARN M7 — Cuffie, registrazione, MIDI

## 1. Cuffia (PFL)
Il motore somma in un buffer separato i canali con "CUE" acceso (prima del fader) e lo miscela col master secondo la manopola CUE/MST. Uscite possibili:
- canali 3/4 della stessa scheda (schede DJ a 4 uscite);
- un **secondo dispositivo**: un secondo stream cpal alla stessa frequenza, alimentato da un ring con ~50 ms di riserva. I due orologi non sono identici (*drift*): se il ring si riempie scartiamo, se si svuota mettiamo silenzio.

## 2. Registrazione senza bloccare l'audio
Il thread audio non scrive su disco: copia il master in un ring lock-free; un thread `pd-recorder` lo svuota ogni 20 ms e scrive un WAV float 32 bit con `hound`. Se il disco è troppo lento il ring si riempie e contiamo i frame persi (mostrati in rosso accanto a REC).

## 3. MIDI
`pd-midi`: `midir` consegna i messaggi su un thread suo; li inoltriamo alla UI con un canale. Il mapping (TOML) lega canale+nota/CC a un'azione (`A.play`, `crossfader`…).
**MIDI learn**: si clicca "Learn" su un'azione e si muove il controllo. Una manopola che manda 1/127 o 63/65 ripetuti è un *encoder* relativo (jog), non assoluta.

**Non verificato**: non avevamo un controller fisico; i test coprono parsing, mapping e learn.
