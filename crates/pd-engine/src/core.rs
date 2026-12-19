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
use std::sync::atomic::Ordering::Relaxed;

use pd_core::{Command, MAX_DECKS, SharedStatus, Track, XfCurve};
use pd_dsp::{Limiter, StereoProcessor};

use crate::channel::Channel;
use crate::deck::DeckPlayer;
use crate::sampler::Sampler;
use crate::smooth::Smoothed;

/// Massimo numero di frame per chiamata a `process` (i buffer interni sono
/// dimensionati su questo valore una volta sola, in `new`).
pub const MAX_BLOCK: usize = 1024;

pub struct EngineCore {
    decks: [DeckPlayer; MAX_DECKS],
    channels: [Channel; MAX_DECKS],
    /// Un buffer di lavoro per deck + uno per la cuffia, preallocati.
    deck_bufs: [Vec<f32>; MAX_DECKS],
    pfl_buf: Vec<f32>,
    /// Somma dei canali in ascolto (PFL) e uscita cuffia dell'ultimo blocco.
    cue_buf: Vec<f32>,
    hp_buf: Vec<f32>,
    pfl: [bool; MAX_DECKS],
    cue_mix: f32,
    hp_volume: Smoothed,
    sampler: Sampler,
    /// Verso il thread che scrive il WAV della registrazione.
    recorder: Option<rtrb::Producer<f32>>,
    crossfader: f32,
    xf_curve: XfCurve,
    master: Smoothed,
    limiter: Limiter,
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
        status.device_sample_rate.store(sample_rate, Relaxed);
        let mut core = Self {
            decks: std::array::from_fn(|_| DeckPlayer::new(sample_rate)),
            channels: std::array::from_fn(|_| Channel::new(sample_rate)),
            deck_bufs: std::array::from_fn(|_| vec![0.0; MAX_BLOCK * 2]),
            pfl_buf: vec![0.0; MAX_BLOCK * 2],
            cue_buf: vec![0.0; MAX_BLOCK * 2],
            hp_buf: vec![0.0; MAX_BLOCK * 2],
            pfl: [false; MAX_DECKS],
            cue_mix: 0.0,
            hp_volume: Smoothed::new(0.8, sample_rate / 100),
            sampler: Sampler::new(sample_rate),
            recorder: None,
            crossfader: 0.0,
            xf_curve: XfCurve::Smooth,
            master: Smoothed::new(1.0, sample_rate / 50), // rampa di 20 ms
            limiter: Limiter::new(sample_rate as f32),
            commands,
            garbage,
            status,
            sample_rate,
        };
        core.limiter.set_enabled(true);
        core
    }

    /// Collega il ring buffer della registrazione (chiamato prima di avviare
    /// lo stream: il produttore vive poi nel thread audio).
    pub fn set_recorder(&mut self, producer: rtrb::Producer<f32>) {
        self.recorder = Some(producer);
    }

    /// Uscita cuffia calcolata nell'ultimo `process` (stessi frame di `out`).
    pub fn headphones(&self, frames: usize) -> &[f32] {
        &self.hp_buf[..frames * 2]
    }

    /// Riempie `out` (stereo interleaved, f32, al massimo `MAX_BLOCK` frame)
    /// con il mix di tutti i deck.
    pub fn process(&mut self, out: &mut [f32]) {
        debug_assert!(out.len() <= MAX_BLOCK * 2);
        self.handle_commands();
        let n = out.len();
        out.fill(0.0);
        self.cue_buf[..n].fill(0.0);

        for i in 0..MAX_DECKS {
            let st = &self.status.decks[i];
            if !self.decks[i].is_loaded() {
                continue;
            }
            let buf = &mut self.deck_bufs[i][..n];
            buf.fill(0.0);
            self.decks[i].render_add(buf, self.sample_rate);
            self.channels[i].set_bpm(self.decks[i].bpm() * self.decks[i].speed());
            let peak = self.channels[i].process(buf, &mut self.pfl_buf[..n]);
            if self.pfl[i] {
                for (c, p) in self.cue_buf[..n].iter_mut().zip(&self.pfl_buf[..n]) {
                    *c += *p;
                }
            }
            self.channels[i].mix_into(buf, out);
            st.peak.raise(peak);
        }

        self.sampler.render_add(out);

        // Volume master, poi limiter: il limiter è l'ultimo anello, così
        // nessuna combinazione di fader/EQ può mandare in saturazione l'uscita.
        for frame in out.as_chunks_mut::<2>().0 {
            let g = self.master.next_value();
            frame[0] *= g;
            frame[1] *= g;
        }
        self.limiter.process(out);

        let (mut pl, mut pr) = (0.0f32, 0.0f32);
        for frame in out.as_chunks_mut::<2>().0 {
            // Rete di sicurezza: col limiter spento non superiamo comunque ±1.
            frame[0] = frame[0].clamp(-1.0, 1.0);
            frame[1] = frame[1].clamp(-1.0, 1.0);
            pl = pl.max(frame[0].abs());
            pr = pr.max(frame[1].abs());
        }
        // Cuffia: miscela tra il bus del cue (pre-fader) e il master.
        let mix = self.cue_mix;
        for ((h, c), m) in self.hp_buf[..n].as_chunks_mut::<2>().0.iter_mut().zip(self.cue_buf[..n].as_chunks::<2>().0).zip(out.as_chunks::<2>().0) {
            let g = self.hp_volume.next_value();
            h[0] = ((c[0] * (1.0 - mix) + m[0] * mix) * g).clamp(-1.0, 1.0);
            h[1] = ((c[1] * (1.0 - mix) + m[1] * mix) * g).clamp(-1.0, 1.0);
        }

        // Registrazione: copiamo il master nel ring buffer; il thread di
        // scrittura lo salva su disco. Se il disco è lento e il ring si
        // riempie, contiamo i campioni persi invece di aspettare.
        if self.status.recording.load(Relaxed)
            && let Some(rec) = &mut self.recorder
        {
            if rec.slots() >= n {
                for &s in out.iter() {
                    let _ = rec.push(s);
                }
            } else {
                self.status.recording_dropped.fetch_add((n / 2) as u64, Relaxed);
            }
        }

        self.status.master_peak_l.raise(pl);
        self.status.master_peak_r.raise(pr);
        self.status.limiter_reduction.raise(self.limiter.gain_reduction());

        for (i, (deck, st)) in self.decks.iter().zip(&self.status.decks).enumerate() {
            st.loaded.store(deck.is_loaded(), Relaxed);
            st.playing.store(deck.is_playing(), Relaxed);
            st.position.set(deck.position_secs());
            st.duration.set(deck.duration_secs());
            st.tempo.set(deck.tempo());
            st.bpm.set(deck.bpm() * deck.speed());
            st.keylock.store(deck.keylock(), Relaxed);
            st.cue_point.set(deck.cue_secs());
            for (h, slot) in st.hot_cues.iter().enumerate() {
                slot.set(deck.hot_cue_secs(h));
            }
            let (ls, le, la) = deck.loop_secs();
            st.loop_start.set(ls);
            st.loop_end.set(le);
            st.loop_active.store(la, Relaxed);
            st.pfl.store(self.pfl[i], Relaxed);
        }
    }

    /// SYNC: porta il deck `i` allo stesso tempo e alla stessa fase del
    /// "master", cioè l'altro deck che sta suonando (o, in mancanza, che ha
    /// i BPM noti).
    ///
    /// Tempo: velocità = BPM_master_effettivi / BPM_originali_del_deck.
    /// Fase: confrontiamo la posizione dentro il beat (0..1) dei due deck e
    /// spostiamo la testina della differenza, scegliendo la via più corta
    /// (al massimo mezzo beat avanti o indietro).
    fn sync(&mut self, i: usize) {
        let my_bpm = self.decks[i].bpm();
        if my_bpm <= 0.0 {
            return;
        }
        let master = (0..MAX_DECKS)
            .filter(|&j| j != i && self.decks[j].bpm() > 0.0)
            .max_by_key(|&j| self.decks[j].is_playing());
        let Some(m) = master else { return };
        let target_bpm = self.decks[m].bpm() * self.decks[m].speed();
        self.decks[i].set_tempo(target_bpm / my_bpm - 1.0);
        if let (Some(pm), Some(pi)) = (self.decks[m].beat_phase(), self.decks[i].beat_phase()) {
            let mut diff = pm - pi;
            if diff > 0.5 {
                diff -= 1.0;
            } else if diff < -0.5 {
                diff += 1.0;
            }
            if diff.abs() > 0.002 {
                self.decks[i].shift_phase(diff);
            }
        }
    }

    fn update_crossfader(&mut self) {
        for ch in &mut self.channels {
            ch.set_crossfader(self.crossfader, self.xf_curve);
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

                Command::SetTrim(id, v) => self.channels[id.index()].set_trim(v),
                Command::SetEq(id, band, v) => self.channels[id.index()].set_eq(band, v),
                Command::SetEqKill(id, band, on) => self.channels[id.index()].set_eq_kill(band, on),
                Command::SetFilter(id, v) => self.channels[id.index()].set_filter(v),
                Command::SetFader(id, v) => self.channels[id.index()].set_fader(v),
                Command::SetCrossfader(x) => {
                    self.crossfader = x.clamp(-1.0, 1.0);
                    self.update_crossfader();
                }
                Command::SetXfCurve(c) => {
                    self.xf_curve = c;
                    self.update_crossfader();
                }
                Command::SetXfSide(id, side) => {
                    self.channels[id.index()].xf_side = side;
                    self.update_crossfader();
                }
                Command::SetLimiter(on) => self.limiter.set_enabled(on),
                Command::SetTempo(id, t) => self.decks[id.index()].set_tempo(t),
                Command::SetKeylock(id, on) => self.decks[id.index()].set_keylock(on),
                Command::SetNudge(id, n) => self.decks[id.index()].set_nudge(n),
                Command::ScratchActive(id, on) => self.decks[id.index()].set_scratch(on),
                Command::ScratchVelocity(id, v) => self.decks[id.index()].set_scratch_velocity(v),
                Command::Cue(id, pressed) => self.decks[id.index()].cue(pressed),
                Command::SetHotCue(id, s) => self.decks[id.index()].set_hot_cue(s as usize),
                Command::JumpHotCue(id, s) => self.decks[id.index()].jump_hot_cue(s as usize),
                Command::DeleteHotCue(id, s) => self.decks[id.index()].delete_hot_cue(s as usize),
                Command::SetBeatgrid { deck, bpm, first_beat } => self.decks[deck.index()].set_beatgrid(bpm, first_beat),
                Command::AutoLoop(id, beats) => self.decks[id.index()].auto_loop(beats),
                Command::LoopIn(id) => self.decks[id.index()].loop_in(),
                Command::LoopOut(id) => self.decks[id.index()].loop_out(),
                Command::LoopExit(id) => self.decks[id.index()].loop_exit(),
                Command::LoopScale(id, f) => self.decks[id.index()].loop_scale(f),
                Command::BeatJump(id, b) => self.decks[id.index()].beat_jump(b),
                Command::Sync(id) => self.sync(id.index()),
                Command::SetFx { deck, slot, kind } => self.channels[deck.index()].set_fx_kind(slot as usize, kind),
                Command::SetFxOn { deck, slot, on } => {
                    if let Some(fx) = self.channels[deck.index()].fx(slot as usize) {
                        fx.set_on(on);
                    }
                }
                Command::SetFxWet { deck, slot, value } => {
                    if let Some(fx) = self.channels[deck.index()].fx(slot as usize) {
                        fx.set_wet(value);
                    }
                }
                Command::SetFxParam { deck, slot, value } => {
                    if let Some(fx) = self.channels[deck.index()].fx(slot as usize) {
                        fx.set_param(value);
                    }
                }
                Command::LoadSample { pad, sample } => {
                    let old = self.sampler.load(pad as usize, sample);
                    self.retire(old);
                }
                Command::TriggerPad(p) => self.sampler.trigger(p as usize),
                Command::SetSamplerVolume(v) => self.sampler.set_volume(v),
                Command::SetHeadphoneCue(id, on) => self.pfl[id.index()] = on,
                Command::SetCueMix(m) => self.cue_mix = m.clamp(0.0, 1.0),
                Command::SetHeadphoneVolume(v) => self.hp_volume.set_target(v.clamp(0.0, 1.5)),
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
    use pd_core::{DeckId, EqBand, XfSide};

    fn setup() -> (EngineCore, rtrb::Producer<Command>, rtrb::Consumer<Track>, Arc<SharedStatus>) {
        let (ctx, crx) = rtrb::RingBuffer::new(64);
        let (gtx, grx) = rtrb::RingBuffer::new(8);
        let status = Arc::new(SharedStatus::default());
        (EngineCore::new(48_000, crx, gtx, status.clone()), ctx, grx, status)
    }

    fn track(v: f32) -> Track {
        Track { samples: Arc::from(vec![v; 96_000]), sample_rate: 48_000, title: "x".into() }
    }

    /// Sinusoide stereo a frequenza `f`, 2 secondi a 48 kHz.
    fn sine(f: f32, amp: f32) -> Track {
        let s: Vec<f32> = (0..96_000)
            .flat_map(|i| {
                let v = amp * (i as f32 * f * std::f32::consts::TAU / 48_000.0).sin();
                [v, v]
            })
            .collect();
        Track { samples: Arc::from(s), sample_rate: 48_000, title: "sine".into() }
    }

    fn run(core: &mut EngineCore, frames: usize) -> Vec<f32> {
        let mut all = Vec::new();
        let mut buf = vec![0.0; MAX_BLOCK * 2];
        for _ in 0..frames / MAX_BLOCK {
            core.process(&mut buf);
            all.extend_from_slice(&buf);
        }
        all
    }

    fn peak_tail(v: &[f32]) -> f32 {
        v[v.len() / 2..].iter().fold(0.0f32, |m, x| m.max(x.abs()))
    }

    #[test]
    fn load_play_e_stato_condiviso() {
        let (mut core, mut tx, _g, status) = setup();
        tx.push(Command::Load(DeckId::A, track(0.25))).unwrap();
        tx.push(Command::Play(DeckId::A)).unwrap();
        let out = run(&mut core, 4 * MAX_BLOCK);
        assert!((out[2 * 3000] - 0.25).abs() < 1e-3, "{}", out[2 * 3000]);
        let st = status.deck(DeckId::A);
        assert!(st.playing.load(Relaxed));
        assert!((st.position.get() - 4.0 * MAX_BLOCK as f64 / 48_000.0).abs() < 1e-9);
        assert!(status.master_peak_l.take() > 0.2);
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
    fn il_limiter_tiene_sotto_lo_zero_db() {
        let (mut core, mut tx, _g, status) = setup();
        for id in [DeckId::A, DeckId::B] {
            tx.push(Command::Load(id, sine(200.0, 0.9))).unwrap();
            tx.push(Command::SetTrim(id, 2.0)).unwrap();
            tx.push(Command::Play(id)).unwrap();
        }
        let out = run(&mut core, 40 * MAX_BLOCK);
        assert!(peak_tail(&out) <= 0.971, "picco {}", peak_tail(&out));
        assert!(status.limiter_reduction.take() > 0.3);
    }

    #[test]
    fn pfl_in_cuffia_a_fader_chiuso_e_registrazione() {
        let (mut core, mut tx, _g, status) = setup();
        let (rec_tx, rec_rx) = rtrb::RingBuffer::new(48_000);
        core.set_recorder(rec_tx);
        tx.push(Command::Load(DeckId::A, track(0.3))).unwrap();
        tx.push(Command::Play(DeckId::A)).unwrap();
        tx.push(Command::SetFader(DeckId::A, 0.0)).unwrap();
        tx.push(Command::SetHeadphoneCue(DeckId::A, true)).unwrap();
        tx.push(Command::SetCueMix(0.0)).unwrap();
        tx.push(Command::SetHeadphoneVolume(1.0)).unwrap();
        status.recording.store(true, Relaxed);
        let out = run(&mut core, 8 * MAX_BLOCK);
        assert!(peak_tail(&out) < 1e-3, "fader chiuso: master muto");
        let hp = core.headphones(MAX_BLOCK);
        assert!(hp.iter().any(|x| (x - 0.3).abs() < 1e-3), "la cuffia sente il deck");
        assert_eq!(rec_rx.slots(), 8 * MAX_BLOCK * 2, "tutto il master finisce nel registratore");
    }

    #[test]
    fn sync_allinea_il_tempo() {
        let (mut core, mut tx, _g, status) = setup();
        tx.push(Command::Load(DeckId::A, track(0.1))).unwrap();
        tx.push(Command::Load(DeckId::B, track(0.1))).unwrap();
        tx.push(Command::SetBeatgrid { deck: DeckId::A, bpm: 128.0, first_beat: 0.0 }).unwrap();
        tx.push(Command::SetBeatgrid { deck: DeckId::B, bpm: 120.0, first_beat: 0.0 }).unwrap();
        tx.push(Command::Play(DeckId::A)).unwrap();
        tx.push(Command::Sync(DeckId::B)).unwrap();
        run(&mut core, 2 * MAX_BLOCK);
        assert!((status.deck(DeckId::B).bpm.get() - 128.0).abs() < 0.01);
    }

    #[test]
    fn kill_dei_bassi_e_crossfader() {
        let (mut core, mut tx, _g, _s) = setup();
        tx.push(Command::Load(DeckId::A, sine(60.0, 0.5))).unwrap();
        tx.push(Command::Play(DeckId::A)).unwrap();
        tx.push(Command::SetEqKill(DeckId::A, EqBand::Low, true)).unwrap();
        let out = run(&mut core, 40 * MAX_BLOCK);
        assert!(peak_tail(&out) < 0.02, "60 Hz con kill dei bassi: {}", peak_tail(&out));

        tx.push(Command::SetEqKill(DeckId::A, EqBand::Low, false)).unwrap();
        tx.push(Command::SetXfSide(DeckId::A, XfSide::A)).unwrap();
        tx.push(Command::SetCrossfader(1.0)).unwrap(); // tutto su B
        let out = run(&mut core, 20 * MAX_BLOCK);
        assert!(peak_tail(&out) < 1e-3, "deck A col crossfader tutto su B: {}", peak_tail(&out));
    }
}
