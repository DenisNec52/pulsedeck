//! Lettore di un singolo deck: legge il `Track` in RAM e produce audio stereo.
//!
//! La testina (`pos`) è un numero **frazionario** di frame. Serve perché il
//! brano e la scheda audio possono avere frequenze diverse (44,1 vs 48 kHz),
//! perché il pitch cambia la velocità e perché lo scratch va anche
//! all'indietro: a ogni frame d'uscita avanziamo di `step × velocità` frame
//! del brano, che quasi mai è un intero. Il valore "tra due campioni" si
//! ricava per interpolazione (vedi `read_hermite`).
//!
//! Tre modi di lettura:
//! 1. **normale**: velocità = 1 + tempo + nudge; cambiare velocità cambia
//!    anche l'intonazione, come un giradischi;
//! 2. **keylock**: la velocità cambia ma l'intonazione no, grazie al
//!    time-stretch WSOLA (pd-dsp);
//! 3. **scratch**: la jog impone la velocità istantanea (anche negativa).

use pd_core::{HOT_CUES, Track};
use pd_dsp::Wsola;

use crate::smooth::Smoothed;

/// Durata delle micro-dissolvenze di play/pausa/seek, in secondi.
const FADE_SECS: f32 = 0.005;

pub struct DeckPlayer {
    track: Option<Track>,
    /// Posizione della testina in frame del brano (frazionaria).
    pos: f64,
    /// Lo stato voluto dall'utente.
    playing: bool,
    /// Volume di "trasporto": 1 in play, 0 in pausa. Rampa = niente click.
    transport: Smoothed,
    /// Seek in attesa: prima sfumiamo a zero, poi saltiamo, poi rientriamo.
    pending_seek: Option<f64>,
    device_sr: u32,

    // --- tempo ---
    tempo: f32,
    nudge: f32,
    keylock: bool,
    wsola: Wsola,
    /// Il WSOLA va riallineato (dopo seek, loop, uscita dallo scratch).
    wsola_dirty: bool,

    // --- scratch ---
    scratching: bool,
    scratch_target: f32,
    scratch_speed: f32,
    playing_before_scratch: bool,

    // --- cue e hot cue (posizioni in frame del brano) ---
    cue_point: f64,
    cue_held: bool,
    hot_cues: [Option<f64>; HOT_CUES],

    // --- beatgrid e loop ---
    bpm: f32,
    first_beat: f64,
    loop_start: Option<f64>,
    loop_end: Option<f64>,
    loop_active: bool,
}

impl DeckPlayer {
    pub fn new(device_sample_rate: u32) -> Self {
        let ramp = (FADE_SECS * device_sample_rate as f32) as u32;
        Self {
            track: None,
            pos: 0.0,
            playing: false,
            transport: Smoothed::new(0.0, ramp),
            pending_seek: None,
            device_sr: device_sample_rate,
            tempo: 0.0,
            nudge: 0.0,
            keylock: false,
            wsola: Wsola::new(device_sample_rate as f32),
            wsola_dirty: true,
            scratching: false,
            scratch_target: 0.0,
            scratch_speed: 0.0,
            playing_before_scratch: false,
            cue_point: 0.0,
            cue_held: false,
            hot_cues: [None; HOT_CUES],
            bpm: 0.0,
            first_beat: 0.0,
            loop_start: None,
            loop_end: None,
            loop_active: false,
        }
    }

    /// Sostituisce il brano. Restituisce il vecchio: il chiamante (thread
    /// audio) NON deve distruggerlo, ma rimandarlo alla UI (vedi core.rs).
    pub fn load(&mut self, track: Option<Track>) -> Option<Track> {
        self.playing = false;
        self.transport.reset(0.0);
        self.pending_seek = None;
        self.pos = 0.0;
        self.cue_point = 0.0;
        self.cue_held = false;
        self.hot_cues = [None; HOT_CUES];
        self.bpm = 0.0;
        self.first_beat = 0.0;
        self.loop_start = None;
        self.loop_end = None;
        self.loop_active = false;
        self.scratching = false;
        self.wsola_dirty = true;
        std::mem::replace(&mut self.track, track)
    }

    // ------------------------------------------------------------------
    // Trasporto
    // ------------------------------------------------------------------

    pub fn set_playing(&mut self, playing: bool) {
        // Non si parte se non c'è un brano o se siamo già in fondo.
        let can_play = self.track.as_ref().is_some_and(|t| self.pos < t.frames() as f64);
        self.playing = playing && can_play;
        if playing {
            self.cue_held = false; // Play durante il CUE tenuto = continua a suonare
        }
        if self.pending_seek.is_none() {
            self.transport.set_target(if self.playing { 1.0 } else { 0.0 });
        }
    }

    pub fn toggle(&mut self) {
        self.set_playing(!self.playing);
    }

    fn frames_per_sec(&self) -> f64 {
        self.track.as_ref().map_or(44_100.0, |t| t.sample_rate as f64)
    }

    pub fn seek_secs(&mut self, secs: f64) {
        let frame = secs * self.frames_per_sec();
        self.seek_frame(frame);
    }

    /// Salto con micro-dissolvenza (o immediato se il deck è muto).
    fn seek_frame(&mut self, frame: f64) {
        let Some(t) = &self.track else { return };
        let frame = frame.clamp(0.0, t.frames() as f64);
        if self.transport.current() == 0.0 && self.transport.target() == 0.0 {
            // Deck muto: si può saltare subito, non si sentirebbe nessun click.
            self.pos = frame;
            self.wsola_dirty = true;
        } else {
            self.pending_seek = Some(frame);
            self.transport.set_target(0.0);
        }
    }

    // ------------------------------------------------------------------
    // Tempo, keylock, nudge, scratch
    // ------------------------------------------------------------------

    pub fn set_tempo(&mut self, tempo: f32) {
        self.tempo = tempo.clamp(-0.9, 1.0);
    }
    pub fn set_keylock(&mut self, on: bool) {
        self.keylock = on;
        self.wsola_dirty = true;
    }
    pub fn set_nudge(&mut self, nudge: f32) {
        self.nudge = nudge.clamp(-0.5, 0.5);
    }

    /// Velocità di lettura (1.0 = originale).
    pub fn speed(&self) -> f32 {
        (1.0 + self.tempo + self.nudge).max(0.05)
    }

    pub fn set_scratch(&mut self, active: bool) {
        if active == self.scratching {
            return;
        }
        self.scratching = active;
        if active {
            // La jog "afferra" il disco: parte dalla velocità attuale.
            self.playing_before_scratch = self.playing;
            self.scratch_speed = if self.playing { self.speed() } else { 0.0 };
            self.scratch_target = 0.0;
        } else {
            self.playing = self.playing_before_scratch;
            self.transport.reset(if self.playing { 1.0 } else { 0.0 });
            self.wsola_dirty = true;
        }
    }
    pub fn set_scratch_velocity(&mut self, v: f32) {
        self.scratch_target = v.clamp(-8.0, 8.0);
    }

    // ------------------------------------------------------------------
    // CUE stile CDJ e hot cue
    // ------------------------------------------------------------------

    /// CUE premuto/rilasciato:
    /// - in play: torna al punto di cue e si ferma;
    /// - fermo fuori dal cue: il cue diventa la posizione attuale;
    /// - fermo sul cue: finché è premuto suona (anteprima), al rilascio torna
    ///   al cue e si ferma.
    pub fn cue(&mut self, pressed: bool) {
        if self.track.is_none() {
            return;
        }
        if pressed {
            if self.playing {
                self.playing = false;
                self.seek_frame(self.cue_point);
                self.transport.set_target(0.0);
            } else {
                if (self.pos - self.cue_point).abs() > 1.0 {
                    self.cue_point = self.pos;
                }
                self.cue_held = true;
                self.set_playing(true);
                self.cue_held = true; // set_playing lo azzera
            }
        } else if self.cue_held {
            self.cue_held = false;
            self.playing = false;
            self.seek_frame(self.cue_point);
            self.transport.set_target(0.0);
        }
    }

    pub fn set_hot_cue(&mut self, slot: usize) {
        if slot < HOT_CUES && self.track.is_some() {
            self.hot_cues[slot] = Some(self.pos);
        }
    }
    pub fn delete_hot_cue(&mut self, slot: usize) {
        if slot < HOT_CUES {
            self.hot_cues[slot] = None;
        }
    }
    /// Salta all'hot cue; se vuoto lo imposta. Se il deck era fermo parte.
    pub fn jump_hot_cue(&mut self, slot: usize) {
        match self.hot_cues.get(slot).copied().flatten() {
            Some(p) => {
                self.seek_frame(p);
                if !self.playing {
                    self.set_playing(true);
                }
            }
            None => self.set_hot_cue(slot),
        }
    }

    // ------------------------------------------------------------------
    // Beatgrid, loop, beat jump
    // ------------------------------------------------------------------

    pub fn set_beatgrid(&mut self, bpm: f32, first_beat_secs: f64) {
        self.bpm = bpm.max(0.0);
        self.first_beat = first_beat_secs * self.frames_per_sec();
    }

    pub fn bpm(&self) -> f32 {
        self.bpm
    }

    /// Lunghezza di un beat in frame del brano (0 se BPM ignoti).
    fn beat_frames(&self) -> f64 {
        if self.bpm > 0.0 { 60.0 / self.bpm as f64 * self.frames_per_sec() } else { 0.0 }
    }

    /// Fase nel beat (0..1) della posizione corrente.
    pub fn beat_phase(&self) -> Option<f64> {
        let bf = self.beat_frames();
        (bf > 0.0).then(|| ((self.pos - self.first_beat) / bf).rem_euclid(1.0))
    }

    /// Loop automatico di `beats` beat, agganciato alla griglia: inizia
    /// sull'ultima suddivisione già passata, così il loop "suona a tempo".
    /// Se lo stesso loop è già attivo, lo spegne (pulsante a levetta).
    pub fn auto_loop(&mut self, beats: f32) {
        let bf = self.beat_frames();
        let len = if bf > 0.0 { bf * beats as f64 } else { beats as f64 * 0.5 * self.frames_per_sec() };
        if len <= 1.0 || self.track.is_none() {
            return;
        }
        if self.loop_active
            && let (Some(s), Some(e)) = (self.loop_start, self.loop_end)
            && ((e - s) - len).abs() < 1.0
        {
            self.loop_active = false;
            return;
        }
        let grid = if bf > 0.0 { bf * (beats as f64).min(1.0) } else { 1.0 };
        let start = if bf > 0.0 {
            self.first_beat + ((self.pos - self.first_beat) / grid).floor() * grid
        } else {
            self.pos
        };
        self.loop_start = Some(start.max(0.0));
        self.loop_end = Some(start.max(0.0) + len);
        self.loop_active = true;
    }

    pub fn loop_in(&mut self) {
        if self.track.is_some() {
            self.loop_start = Some(self.pos);
            self.loop_end = None;
            self.loop_active = false;
        }
    }

    pub fn loop_out(&mut self) {
        if let Some(s) = self.loop_start
            && self.pos > s + 100.0
        {
            self.loop_end = Some(self.pos);
            self.loop_active = true;
            self.seek_frame(s);
        }
    }

    pub fn loop_exit(&mut self) {
        self.loop_active = false;
    }

    /// Raddoppia (2.0) o dimezza (0.5) il loop attivo.
    pub fn loop_scale(&mut self, factor: f32) {
        if let (Some(s), Some(e)) = (self.loop_start, self.loop_end) {
            let len = ((e - s) * factor as f64).max(64.0);
            self.loop_end = Some(s + len);
            if self.loop_active && self.pos >= s + len {
                self.pos = s + (self.pos - s) % len;
                self.wsola_dirty = true;
            }
        }
    }

    /// Salta avanti/indietro di `beats` beat; se c'è un loop attivo lo sposta.
    pub fn beat_jump(&mut self, beats: f32) {
        let bf = self.beat_frames();
        let delta = if bf > 0.0 { bf * beats as f64 } else { beats as f64 * 0.5 * self.frames_per_sec() };
        if self.loop_active
            && let (Some(s), Some(e)) = (self.loop_start, self.loop_end)
        {
            self.loop_start = Some(s + delta);
            self.loop_end = Some(e + delta);
        }
        self.seek_frame(self.pos + delta);
    }

    /// Sposta la testina per allineare la fase (usato dal SYNC).
    pub fn shift_phase(&mut self, beats: f64) {
        let bf = self.beat_frames();
        if bf > 0.0 {
            self.seek_frame(self.pos + beats * bf);
        }
    }

    // ------------------------------------------------------------------
    // Lettura dello stato
    // ------------------------------------------------------------------

    pub fn is_playing(&self) -> bool {
        self.playing || self.scratching
    }
    pub fn is_loaded(&self) -> bool {
        self.track.is_some()
    }
    pub fn tempo(&self) -> f32 {
        self.tempo
    }
    pub fn keylock(&self) -> bool {
        self.keylock
    }
    fn to_secs(&self, frames: f64) -> f64 {
        frames / self.frames_per_sec()
    }
    pub fn position_secs(&self) -> f64 {
        self.to_secs(self.pos)
    }
    pub fn duration_secs(&self) -> f64 {
        self.track.as_ref().map_or(0.0, Track::duration_secs)
    }
    pub fn cue_secs(&self) -> f64 {
        self.to_secs(self.cue_point)
    }
    pub fn hot_cue_secs(&self, i: usize) -> f64 {
        self.hot_cues[i].map_or(f64::NAN, |f| self.to_secs(f))
    }
    pub fn loop_secs(&self) -> (f64, f64, bool) {
        let s = self.loop_start.map_or(f64::NAN, |f| self.to_secs(f));
        let e = self.loop_end.map_or(f64::NAN, |f| self.to_secs(f));
        (s, e, self.loop_active)
    }

    // ------------------------------------------------------------------
    // Rendering (thread audio)
    // ------------------------------------------------------------------

    /// Somma l'audio del deck dentro `out` (stereo interleaved) e
    /// restituisce il picco prodotto. Niente allocazioni qui dentro.
    pub fn render_add(&mut self, out: &mut [f32], device_sr: u32) -> f32 {
        debug_assert_eq!(device_sr, self.device_sr);
        if self.track.is_none() {
            return 0.0;
        }
        if self.scratching {
            return self.render_scratch(out);
        }
        let use_wsola = self.keylock && (self.speed() - 1.0).abs() > 1e-4;
        if use_wsola { self.render_keylock(out) } else { self.render_direct(out) }
    }

    /// Modo normale: velocità e intonazione cambiano insieme.
    fn render_direct(&mut self, out: &mut [f32]) -> f32 {
        let Some(track) = &self.track else { return 0.0 };
        let samples: &[f32] = &track.samples;
        let frames = track.frames() as f64;
        let rate = track.sample_rate as f64 / self.device_sr as f64 * self.speed() as f64;
        let mut peak = 0.0f32;

        for frame in out.as_chunks_mut::<2>().0 {
            let g = self.transport.next_value();
            if g == 0.0 {
                // Fine di una dissolvenza: applichiamo il seek in attesa.
                if let Some(target) = self.pending_seek.take() {
                    self.pos = target;
                    self.transport.set_target(if self.playing { 1.0 } else { 0.0 });
                }
                if !self.playing {
                    continue; // muto e fermo: niente da fare
                }
            }

            let (l, r) = read_hermite(samples, self.pos);
            let (l, r) = (l * g, r * g);
            frame[0] += l;
            frame[1] += r;
            peak = peak.max(l.abs()).max(r.abs());

            // La testina avanza anche durante la sfumatura verso la pausa,
            // così il suono si spegne in modo naturale invece di "congelarsi".
            self.pos += rate;
            if self.loop_active
                && let (Some(s), Some(e)) = (self.loop_start, self.loop_end)
                && self.pos >= e
            {
                self.pos = s + (self.pos - e);
            }
            if self.pos >= frames {
                self.pos = frames;
                self.playing = false;
                self.pending_seek = None;
                self.transport.reset(0.0);
            }
        }
        self.wsola_dirty = true;
        peak
    }

    /// Keylock: il WSOLA produce l'audio a blocchi; tra un blocco e l'altro
    /// gestiamo seek, loop e fine brano.
    fn render_keylock(&mut self, out: &mut [f32]) -> f32 {
        const SUB: usize = 64; // frame per sotto-blocco
        let mut peak = 0.0f32;
        let speed = self.speed() as f64;
        for chunk in out.chunks_mut(SUB * 2) {
            if self.pending_seek.is_some() && self.transport.current() == 0.0 {
                self.pos = self.pending_seek.take().unwrap_or(self.pos);
                self.transport.set_target(if self.playing { 1.0 } else { 0.0 });
                self.wsola_dirty = true;
            }
            if !self.playing && self.transport.current() == 0.0 && self.transport.target() == 0.0 {
                continue;
            }
            let Some(track) = &self.track else { return peak };
            let samples: &[f32] = &track.samples;
            let step = track.sample_rate as f64 / self.device_sr as f64;
            let frames = track.frames() as f64;
            if self.wsola_dirty {
                self.wsola.reset();
                self.wsola_dirty = false;
            }
            // Il WSOLA scrive nel buffer: usiamo una copia locale piccola sullo
            // stack (niente allocazioni) e poi la sommiamo all'uscita.
            let mut tmp = [0.0f32; SUB * 2];
            let tmp = &mut tmp[..chunk.len()];
            self.wsola.render(|p| read_hermite(samples, p), &mut self.pos, step, speed, tmp);
            for (o, s) in chunk.as_chunks_mut::<2>().0.iter_mut().zip(tmp.as_chunks::<2>().0) {
                let g = self.transport.next_value();
                o[0] += s[0] * g;
                o[1] += s[1] * g;
                peak = peak.max((s[0] * g).abs()).max((s[1] * g).abs());
            }
            if self.loop_active
                && let (Some(s), Some(e)) = (self.loop_start, self.loop_end)
                && self.pos >= e
            {
                self.pos = s + (self.pos - e);
                self.wsola_dirty = true;
            }
            if self.pos >= frames {
                self.pos = frames;
                self.playing = false;
                self.transport.reset(0.0);
            }
        }
        peak
    }

    /// Scratch: la velocità segue la jog con un'inerzia di pochi ms, così
    /// i movimenti della mano (che arrivano a scatti, a ogni frame della UI)
    /// diventano una variazione continua: niente "gradini" udibili.
    fn render_scratch(&mut self, out: &mut [f32]) -> f32 {
        let Some(track) = &self.track else { return 0.0 };
        let samples: &[f32] = &track.samples;
        let frames = track.frames() as f64;
        let step = track.sample_rate as f64 / self.device_sr as f64;
        // Coefficiente di un filtro a un polo con costante di tempo ~8 ms.
        let k = 1.0 - (-1.0 / (0.008 * self.device_sr as f32)).exp();
        let mut peak = 0.0f32;
        for frame in out.as_chunks_mut::<2>().0 {
            self.scratch_speed += (self.scratch_target - self.scratch_speed) * k;
            let (l, r) = read_hermite(samples, self.pos);
            frame[0] += l;
            frame[1] += r;
            peak = peak.max(l.abs()).max(r.abs());
            self.pos = (self.pos + step * self.scratch_speed as f64).clamp(0.0, frames);
        }
        peak
    }
}

/// Legge il frame alla posizione frazionaria `pos` con interpolazione
/// cubica di Hermite (Catmull-Rom).
///
/// L'interpolazione lineare (una retta tra due campioni) "smussa" troppo le
/// alte frequenze e crea distorsione udibile quando si cambia velocità.
/// Hermite usa 4 punti (x[-1], x[0], x[1], x[2]) e fa passare una curva
/// morbida per x[0] e x[1]: costa poche moltiplicazioni ed è molto più pulita.
#[inline]
pub fn read_hermite(samples: &[f32], pos: f64) -> (f32, f32) {
    let i = pos.floor() as isize;
    let t = (pos - i as f64) as f32;
    let get = |frame: isize, ch: usize| -> f32 {
        if frame < 0 {
            return 0.0;
        }
        samples.get(frame as usize * 2 + ch).copied().unwrap_or(0.0)
    };
    let interp = |ch: usize| {
        let (xm1, x0, x1, x2) = (get(i - 1, ch), get(i, ch), get(i + 1, ch), get(i + 2, ch));
        let c1 = 0.5 * (x1 - xm1);
        let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
        ((c3 * t + c2) * t + c1) * t + x0
    };
    (interp(0), interp(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const SR: u32 = 48_000;

    fn track(frames: usize, sr: u32, value: f32) -> Track {
        Track { samples: Arc::from(vec![value; frames * 2]), sample_rate: sr, title: "t".into() }
    }

    fn render(d: &mut DeckPlayer, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        for c in out.chunks_mut(512 * 2) {
            d.render_add(c, SR);
        }
        out
    }

    #[test]
    fn hermite_sui_campioni_interi_restituisce_il_campione() {
        let s: Vec<f32> = (0..20).flat_map(|i| [i as f32, -(i as f32)]).collect();
        assert_eq!(read_hermite(&s, 5.0), (5.0, -5.0));
        let (l, _) = read_hermite(&s, 5.5);
        assert!((l - 5.5).abs() < 1e-5);
    }

    #[test]
    fn play_con_fade_in_e_stop_a_fine_brano() {
        let mut d = DeckPlayer::new(SR);
        d.load(Some(track(1000, SR, 0.5)));
        d.set_playing(true);
        let mut out = vec![0.0; 2 * 2000];
        d.render_add(&mut out, SR);
        assert!(out[2] < 0.5 && out[2] > 0.0);
        assert!((out[2 * 500] - 0.5).abs() < 1e-6);
        assert_eq!(out[2 * 1500], 0.0);
        assert!(!d.is_playing());
    }

    #[test]
    fn velocita_corretta_con_sample_rate_diversi_e_tempo() {
        let mut d = DeckPlayer::new(SR);
        d.load(Some(track(441_000, 44_100, 0.1)));
        d.set_playing(true);
        render(&mut d, 48_000);
        assert!((d.position_secs() - 1.0).abs() < 1e-6);
        d.set_tempo(0.08);
        render(&mut d, 48_000);
        assert!((d.position_secs() - 2.08).abs() < 1e-6, "{}", d.position_secs());
    }

    #[test]
    fn keylock_avanza_alla_velocita_giusta() {
        let mut d = DeckPlayer::new(SR);
        d.load(Some(track(SR as usize * 10, SR, 0.1)));
        d.set_keylock(true);
        d.set_tempo(0.25);
        d.set_playing(true);
        render(&mut d, SR as usize * 2);
        assert!((d.position_secs() - 2.5).abs() < 0.05, "{}", d.position_secs());
    }

    #[test]
    fn seek_durante_play_sfuma_senza_salti_grandi() {
        let mut d = DeckPlayer::new(SR);
        let s: Vec<f32> = (0..96_000)
            .flat_map(|i| {
                let v = if i < 48_000 { 0.8 } else { -0.8 };
                [v, v]
            })
            .collect();
        d.load(Some(Track { samples: Arc::from(s), sample_rate: SR, title: "t".into() }));
        d.set_playing(true);
        render(&mut d, 1000);
        d.seek_secs(1.5);
        let out = render(&mut d, 1000);
        let max_jump = out.chunks(2).zip(out.chunks(2).skip(1)).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max);
        assert!(max_jump < 0.01, "salto massimo {max_jump}");
        assert!(d.position_secs() > 1.5);
    }

    #[test]
    fn auto_loop_di_4_beat_si_ripete() {
        let mut d = DeckPlayer::new(SR);
        d.load(Some(track(SR as usize * 20, SR, 0.1)));
        d.set_beatgrid(120.0, 0.0); // beat = 0,5 s
        d.set_playing(true);
        render(&mut d, (SR as f64 * 1.2) as usize);
        d.auto_loop(4.0); // loop 1.0 s .. 3.0 s (beat già passato = 1.0 s)
        let (s, e, on) = d.loop_secs();
        assert!(on && (s - 1.0).abs() < 1e-9 && (e - 3.0).abs() < 1e-9, "{s} {e}");
        render(&mut d, SR as usize * 5);
        let p = d.position_secs();
        assert!((1.0..3.0).contains(&p), "posizione {p} fuori dal loop");
        d.loop_scale(0.5);
        let (_, e, _) = d.loop_secs();
        assert!((e - 2.0).abs() < 1e-9);
    }

    #[test]
    fn cue_stile_cdj() {
        let mut d = DeckPlayer::new(SR);
        d.load(Some(track(SR as usize * 20, SR, 0.1)));
        d.seek_secs(4.0);
        d.cue(true); // fermo fuori dal cue → nuovo cue a 4 s e anteprima
        assert!((d.cue_secs() - 4.0).abs() < 1e-9);
        assert!(d.is_playing());
        render(&mut d, SR as usize);
        d.cue(false); // rilascio → torna a 4 s e si ferma
        render(&mut d, 2048);
        assert!(!d.is_playing());
        assert!((d.position_secs() - 4.0).abs() < 1e-6);
    }

    #[test]
    fn hot_cue_e_beat_jump() {
        let mut d = DeckPlayer::new(SR);
        d.load(Some(track(SR as usize * 20, SR, 0.1)));
        d.set_beatgrid(120.0, 0.0);
        d.seek_secs(2.0);
        d.jump_hot_cue(3); // vuoto → lo imposta
        assert!((d.hot_cue_secs(3) - 2.0).abs() < 1e-9);
        d.beat_jump(4.0); // +2 s
        assert!((d.position_secs() - 4.0).abs() < 1e-9);
        d.jump_hot_cue(3); // salta e parte
        render(&mut d, 1024);
        assert!(d.is_playing());
        assert!((d.position_secs() - 2.0).abs() < 0.05);
    }

    #[test]
    fn scratch_all_indietro() {
        let mut d = DeckPlayer::new(SR);
        d.load(Some(track(SR as usize * 20, SR, 0.1)));
        d.seek_secs(5.0);
        d.set_scratch(true);
        d.set_scratch_velocity(-1.0);
        render(&mut d, SR as usize);
        assert!(d.position_secs() < 4.2, "{}", d.position_secs());
        d.set_scratch(false);
        assert!(!d.is_playing());
    }
}
