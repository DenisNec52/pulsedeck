//! # pd-core — i "contratti" condivisi di PulseDeck
//!
//! Questo crate non dipende da nessun altro crate del progetto: contiene solo
//! tipi. Tutti gli altri (engine, analysis, app…) parlano tra loro attraverso
//! questi tipi, così ogni modulo può essere scritto e testato da solo.
//!
//! Flusso dei dati:
//! ```text
//!   UI ──Command──▶ [ring buffer rtrb] ──▶ thread audio
//!   UI ◀──letture── [SharedStatus: atomici] ◀── thread audio
//!   UI ◀──Track vecchie── [ring buffer "spazzatura"] ◀── thread audio
//! ```

pub mod analysis;
pub mod command;
pub mod status;
pub mod track;

pub use analysis::{Analysis, Waveform};
pub use command::{Command, EqBand, FxKind, XfCurve, XfSide};
pub use status::{DeckStatus, SharedStatus};
pub use track::Track;

/// Numero massimo di deck che il motore gestisce (M2 ne usa 2, estendibile a 4).
pub const MAX_DECKS: usize = 4;
/// Hot cue per deck.
pub const HOT_CUES: usize = 8;
/// Slot effetto per deck.
pub const FX_SLOTS: usize = 3;
/// Pad del sampler.
pub const SAMPLER_PADS: usize = 8;

/// Identificatore di un deck: 0 = A, 1 = B, 2 = C, 3 = D.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeckId(pub u8);

impl DeckId {
    pub const A: DeckId = DeckId(0);
    pub const B: DeckId = DeckId(1);

    /// Indice da usare negli array `[_; MAX_DECKS]`.
    #[inline]
    pub fn index(self) -> usize {
        self.0 as usize
    }

    /// Lettera mostrata nell'interfaccia.
    pub fn letter(self) -> char {
        (b'A' + self.0) as char
    }
}

/// Errori comuni a tutto il progetto.
#[derive(Debug, thiserror::Error)]
pub enum PdError {
    #[error("file non trovato o illeggibile: {0}")]
    Io(#[from] std::io::Error),
    #[error("formato audio non supportato: {0}")]
    UnsupportedFormat(String),
    #[error("errore di decodifica: {0}")]
    Decode(String),
    #[error("errore del dispositivo audio: {0}")]
    Device(String),
}

pub type PdResult<T> = Result<T, PdError>;
