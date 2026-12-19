//! `EngineCore`: tutto ciò che gira DENTRO il thread audio.
//!
//! ## Le regole del thread audio (real-time)
//! La scheda audio chiede un buffer ogni pochi millisecondi (es. 480 frame
//! a 48 kHz = 10 ms). Se la callback non lo riempie in tempo si sente un
//! "click" o un buco. Per questo qui dentro è VIETATO:
//! - **allocare/liberare memoria** (`Vec::push`, `Box::new`, drop di un
//!   `Arc` che arriva a zero…): l'allocatore può prendere un lock interno o
//!   chiedere memoria al sistema operativo, con tempi imprevedibili;
//! - **prendere lock** (`Mutex`): se la UI lo tiene, l'audio aspetta;
//! - **I/O** (file, `println!`, log): chiamate di sistema lente e bloccanti.
//!
//! Tutto è quindi preallocato prima, i comandi arrivano da un ring buffer
//! lock-free e i brani vecchi vengono rimandati alla UI per essere liberati
//! là (vedi `retire`).

use std::sync::Arc;

use pd_core::{Command, MAX_DECKS, SharedStatus, Track};

use crate::deck::DeckPlayer;
use crate::smooth::Smoothed;

pub struct EngineCore {
    decks: [DeckPlayer; MAX_DECKS],
    master: Smoothed,
    commands: rtrb::Consumer<Command>,
    /// Brani da restituire alla UI perché li liberi fuori dal thread audio.
    garbage: rtrb::Producer<Track>,
    status: Arc<SharedStatus>,
    sample_rate: u32,
}

impl EngineCore {
    pub fn new(
        sample_rate: u32,
        commands: rtrb::Consumer<Command>,
        garbage: rtrb::Producer<Track>,
        status: Arc<SharedStatus>,
    ) -> Self {
        status.device_sample_rate.store(sample_rate, std::sync::atomic::Ordering::Relaxed);
        Self {
            decks: std::array::from_fn(|_| DeckPlayer::new(sample_rate)),
            master: Smoothed::new(1.0, sample_rate / 50), // rampa di 20 ms
            commands,
            garbage,
            status,
            sample_rate,
        }
    }

    /// Riempie `out` (stereo interleaved, f32) con il mix di tutti i deck.
    pub fn process(&mut self, out: &mut [f32]) {
        self.handle_commands();

        out.fill(0.0);
        for (deck, st) in self.decks.iter_mut().zip(&self.status.decks) {
            let peak = deck.render_add(out, self.sample_rate);
            st.peak.raise(peak);
        }

        let (mut pl, mut pr) = (0.0f32, 0.0f32);
        for frame in out.as_chunks_mut::<2>().0 {
            let g = self.master.next_value();
            // Clamp di sicurezza: oltre ±1 la scheda distorcerebbe in modo
            // brutale. In M2 qui ci sarà un vero limiter.
            frame[0] = (frame[0] * g).clamp(-1.0, 1.0);
            frame[1] = (frame[1] * g).clamp(-1.0, 1.0);
            pl = pl.max(frame[0].abs());
            pr = pr.max(frame[1].abs());
        }
        self.status.master_peak_l.raise(pl);
        self.status.master_peak_r.raise(pr);

        for (deck, st) in self.decks.iter().zip(&self.status.decks) {
            use std::sync::atomic::Ordering::Relaxed;
            st.loaded.store(deck.is_loaded(), Relaxed);
            st.playing.store(deck.is_playing(), Relaxed);
            st.position.set(deck.position_secs());
            st.duration.set(deck.duration_secs());
        }
    }

    fn handle_commands(&mut self) {
        // `pop` non blocca mai: se la coda è vuota restituisce subito Err.
        while let Ok(cmd) = self.commands.pop() {
            match cmd {
                Command::Load(id, track) => {
                    let old = self.decks[id.index()].load(Some(track));
                    self.retire(old);
                }
                Command::Unload(id) => {
                    let old = self.decks[id.index()].load(None);
                    self.retire(old);
                }
                Command::Play(id) => self.decks[id.index()].set_playing(true),
                Command::Pause(id) => self.decks[id.index()].set_playing(false),
                Command::TogglePlay(id) => self.decks[id.index()].toggle(),
                Command::Seek(id, secs) => self.decks[id.index()].seek_secs(secs),
                Command::SetMasterVolume(v) => self.master.set_target(v.clamp(0.0, 1.5)),
            }
        }
    }

    /// Rimanda un brano non più usato alla UI, che lo libererà.
    /// Se la coda fosse piena (UI bloccata) preferiamo "perdere" la memoria
    /// con `mem::forget` piuttosto che liberarla qui: un leak raro è
    /// innocuo, un buco nell'audio no.
    fn retire(&mut self, track: Option<Track>) {
        if let Some(t) = track
            && let Err(rtrb::PushError::Full(t)) = self.garbage.push(t)
        {
            std::mem::forget(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pd_core::DeckId;

    fn setup() -> (EngineCore, rtrb::Producer<Command>, rtrb::Consumer<Track>, Arc<SharedStatus>) {
        let (ctx, crx) = rtrb::RingBuffer::new(64);
        let (gtx, grx) = rtrb::RingBuffer::new(8);
        let status = Arc::new(SharedStatus::default());
        (EngineCore::new(48_000, crx, gtx, status.clone()), ctx, grx, status)
    }

    fn track(v: f32) -> Track {
        Track { samples: Arc::from(vec![v; 96_000]), sample_rate: 48_000, title: "x".into() }
    }

    #[test]
    fn load_play_e_stato_condiviso() {
        let (mut core, mut tx, _g, status) = setup();
        tx.push(Command::Load(DeckId::A, track(0.25))).unwrap();
        tx.push(Command::Play(DeckId::A)).unwrap();
        let mut buf = vec![0.0; 2 * 4800];
        core.process(&mut buf);
        assert!((buf[2 * 4000] - 0.25).abs() < 1e-6);
        let st = status.deck(DeckId::A);
        assert!(st.playing.load(std::sync::atomic::Ordering::Relaxed));
        assert!((st.position.get() - 0.1).abs() < 1e-9);
        assert!((status.master_peak_l.take() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn brano_sostituito_torna_alla_ui() {
        let (mut core, mut tx, mut garbage, _s) = setup();
        let mut buf = vec![0.0; 256];
        tx.push(Command::Load(DeckId::A, track(0.1))).unwrap();
        core.process(&mut buf);
        assert!(garbage.pop().is_err());
        tx.push(Command::Load(DeckId::A, track(0.2))).unwrap();
        core.process(&mut buf);
        assert!(garbage.pop().is_ok(), "il vecchio brano deve tornare alla UI");
    }

    #[test]
    fn due_deck_si_sommano_e_il_master_clampa() {
        let (mut core, mut tx, _g, _s) = setup();
        for id in [DeckId::A, DeckId::B] {
            tx.push(Command::Load(id, track(0.7))).unwrap();
            tx.push(Command::Play(id)).unwrap();
        }
        let mut buf = vec![0.0; 2 * 1000];
        core.process(&mut buf);
        assert_eq!(buf[2 * 900], 1.0); // 0.7 + 0.7 = 1.4 → limitato a 1.0
    }
}
