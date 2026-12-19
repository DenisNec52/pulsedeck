//! Comandi UI → thread audio.
//!
//! La UI non tocca mai direttamente lo stato del motore: invia un `Command`
//! in un ring buffer lock-free (`rtrb`), e il thread audio li legge all'inizio
//! di ogni callback. Così non servono mutex (che potrebbero bloccare il thread
//! audio mentre la UI li tiene, causando "buchi" nel suono).
//!
//! Convenzioni dei valori (tutti `f32`):
//! - knob "bipolari" (EQ, filtro): 0.0..=1.0 con 0.5 = neutro;
//! - fader e trim: lineari, 1.0 = guadagno unitario;
//! - crossfader: -1.0 (tutto A) ..= +1.0 (tutto B).

use crate::{DeckId, Track};

/// Banda dell'equalizzatore a 3 bande (isolatore DJ).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EqBand {
    Low = 0,
    Mid = 1,
    High = 2,
}

/// Curva del crossfader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum XfCurve {
    /// Dissolvenza a potenza costante: nessun "buco" di volume al centro.
    #[default]
    Smooth,
    /// Taglio quasi istantaneo ai bordi (scratch).
    Cut,
}

/// A quale lato del crossfader è assegnato un deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XfSide {
    A,
    Thru,
    B,
}

#[derive(Debug)]
pub enum Command {
    // --- trasporto (M1) ---
    Load(DeckId, Track),
    Unload(DeckId),
    Play(DeckId),
    Pause(DeckId),
    TogglePlay(DeckId),
    /// Posizione in secondi del brano.
    Seek(DeckId, f64),
    /// Volume master lineare, 0.0..=1.5.
    SetMasterVolume(f32),

    // --- mixer (M2) ---
    /// Guadagno d'ingresso lineare 0.0..=4.0 (≈ +12 dB).
    SetTrim(DeckId, f32),
    /// Knob EQ 0..1, 0.5 = 0 dB, 0 = banda spenta, 1 = +6 dB.
    SetEq(DeckId, EqBand, f32),
    SetEqKill(DeckId, EqBand, bool),
    /// Filtro a un knob 0..1: <0.5 passa-basso, >0.5 passa-alto, 0.5 neutro.
    SetFilter(DeckId, f32),
    /// Fader di canale 0..1 (curva applicata dal motore).
    SetFader(DeckId, f32),
    SetCrossfader(f32),
    SetXfCurve(XfCurve),
    SetXfSide(DeckId, XfSide),
    SetLimiter(bool),

    // --- performance (M4) ---
    /// Variazione di tempo relativa, es. +0.06 = +6 %.
    SetTempo(DeckId, f32),
    SetKeylock(DeckId, bool),
    /// Pitch bend temporaneo (nudge), relativo: es. +0.04 finché premuto.
    SetNudge(DeckId, f32),
    /// Inizio/fine dello scratch con la jog: quando attivo il deck segue
    /// la velocità indicata da `ScratchVelocity` (1.0 = velocità normale).
    ScratchActive(DeckId, bool),
    ScratchVelocity(DeckId, f32),
    /// Pulsante CUE premuto/rilasciato (comportamento stile CDJ).
    Cue(DeckId, bool),
    /// Imposta l'hot cue `slot` alla posizione corrente.
    SetHotCue(DeckId, u8),
    /// Salta all'hot cue (e parte se il deck era fermo, stile "hot cue play").
    JumpHotCue(DeckId, u8),
    DeleteHotCue(DeckId, u8),
    /// Informazioni di beatgrid del brano caricato, servono a loop/sync/FX.
    SetBeatgrid { deck: DeckId, bpm: f32, first_beat: f64 },
    /// Loop automatico di `beats` beat (1/8..32) a partire dal beat più vicino.
    AutoLoop(DeckId, f32),
    LoopIn(DeckId),
    LoopOut(DeckId),
    LoopExit(DeckId),
    /// Moltiplica la lunghezza del loop attivo (2.0 o 0.5).
    LoopScale(DeckId, f32),
    /// Salta di `beats` beat (negativo = indietro).
    BeatJump(DeckId, f32),
    /// Allinea tempo e fase del deck a quello dell'altro deck in play.
    Sync(DeckId),

    // --- effetti e sampler (M5) ---
    SetFx { deck: DeckId, slot: u8, kind: FxKind },
    SetFxOn { deck: DeckId, slot: u8, on: bool },
    /// Mix wet/dry 0..1.
    SetFxWet { deck: DeckId, slot: u8, value: f32 },
    /// Parametro principale dell'effetto 0..1.
    SetFxParam { deck: DeckId, slot: u8, value: f32 },
    /// Carica un campione (mono o stereo interleaved, già alla frequenza della scheda).
    LoadSample { pad: u8, sample: Track },
    TriggerPad(u8),
    SetSamplerVolume(f32),

    // --- cuffie e registrazione (M7) ---
    /// Ascolto in cuffia del deck (PFL).
    SetHeadphoneCue(DeckId, bool),
    /// 0 = solo cue, 1 = solo master.
    SetCueMix(f32),
    SetHeadphoneVolume(f32),
}

/// Tipi di effetto disponibili negli slot FX.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FxKind {
    Echo,
    Reverb,
    Flanger,
    Phaser,
    Gate,
    Bitcrusher,
    ResonantFilter,
}

impl FxKind {
    pub const ALL: [FxKind; 7] = [
        FxKind::Echo,
        FxKind::Reverb,
        FxKind::Flanger,
        FxKind::Phaser,
        FxKind::Gate,
        FxKind::Bitcrusher,
        FxKind::ResonantFilter,
    ];
    pub fn name(self) -> &'static str {
        match self {
            FxKind::Echo => "Echo",
            FxKind::Reverb => "Reverb",
            FxKind::Flanger => "Flanger",
            FxKind::Phaser => "Phaser",
            FxKind::Gate => "Gate",
            FxKind::Bitcrusher => "Bitcrusher",
            FxKind::ResonantFilter => "Filtro risonante",
        }
    }
}
