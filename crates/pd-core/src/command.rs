//! Comandi UI → thread audio.
//!
//! La UI non tocca mai direttamente lo stato del motore: invia un `Command`
//! in un ring buffer lock-free (`rtrb`), e il thread audio li legge all'inizio
//! di ogni callback. Così non servono mutex (che potrebbero bloccare il thread
//! audio mentre la UI li tiene, causando "buchi" nel suono).
//!
//! L'enum cresce milestone dopo milestone (EQ, loop, FX…).

use crate::{DeckId, Track};

#[derive(Debug)]
pub enum Command {
    /// Carica un brano sul deck (il deck si ferma e torna all'inizio).
    Load(DeckId, Track),
    /// Svuota il deck.
    Unload(DeckId),
    Play(DeckId),
    Pause(DeckId),
    TogglePlay(DeckId),
    /// Sposta la testina alla posizione indicata, in secondi del brano.
    Seek(DeckId, f64),
    /// Volume master lineare, 0.0..=1.5 (1.0 = unità).
    SetMasterVolume(f32),
}
