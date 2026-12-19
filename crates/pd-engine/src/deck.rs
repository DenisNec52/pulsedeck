//! Lettore di un singolo deck: legge il `Track` in RAM e produce audio stereo.
//!
//! La testina (`pos`) è un numero **frazionario** di frame. Serve perché il
//! brano e la scheda audio possono avere frequenze diverse (44,1 vs 48 kHz) e,
//! dalla M4, il pitch cambierà la velocità: a ogni frame d'uscita avanziamo di
//! `rate` frame del brano, che quasi mai è un intero. Il valore "tra due
//! campioni" si ricava per interpolazione (vedi `hermite`).

use pd_core::Track;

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
}

impl DeckPlayer {
    pub fn new(device_sample_rate: u32) -> Self {
        let ramp = (FADE_SECS * device_sample_rate as f32) as u32;
        Self { track: None, pos: 0.0, playing: false, transport: Smoothed::new(0.0, ramp), pending_seek: None }
    }

    /// Sostituisce il brano. Restituisce il vecchio: il chiamante (thread
    /// audio) NON deve distruggerlo, ma rimandarlo alla UI (vedi engine.rs).
    pub fn load(&mut self, track: Option<Track>) -> Option<Track> {
        self.playing = false;
        self.transport.reset(0.0);
        self.pending_seek = None;
        self.pos = 0.0;
        std::mem::replace(&mut self.track, track)
    }

    pub fn set_playing(&mut self, playing: bool) {
        // Non si parte se non c'è un brano o se siamo già in fondo.
        let can_play = self.track.as_ref().is_some_and(|t| self.pos < t.frames() as f64);
        self.playing = playing && can_play;
        if self.pending_seek.is_none() {
            self.transport.set_target(if self.playing { 1.0 } else { 0.0 });
        }
    }

    pub fn toggle(&mut self) {
        self.set_playing(!self.playing);
    }

    pub fn seek_secs(&mut self, secs: f64) {
        let Some(t) = &self.track else { return };
        let frame = (secs.max(0.0) * t.sample_rate as f64).min(t.frames() as f64);
        if self.transport.current() == 0.0 && self.transport.target() == 0.0 {
            // Deck muto: si può saltare subito, non si sentirebbe nessun click.
            self.pos = frame;
        } else {
            self.pending_seek = Some(frame);
            self.transport.set_target(0.0);
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }
    pub fn is_loaded(&self) -> bool {
        self.track.is_some()
    }
    pub fn position_secs(&self) -> f64 {
        self.track.as_ref().map_or(0.0, |t| self.pos / t.sample_rate as f64)
    }
    pub fn duration_secs(&self) -> f64 {
        self.track.as_ref().map_or(0.0, Track::duration_secs)
    }

    /// Somma (mixa) l'audio del deck dentro `out` (stereo interleaved) e
    /// restituisce il picco prodotto. `device_sr` = frequenza dell'uscita.
    ///
    /// Thread audio: niente allocazioni qui dentro, solo aritmetica.
    pub fn render_add(&mut self, out: &mut [f32], device_sr: u32) -> f32 {
        let Some(track) = &self.track else { return 0.0 };
        let samples: &[f32] = &track.samples;
        let frames = track.frames() as f64;
        // Quanti frame del brano consumare per ogni frame d'uscita.
        let rate = track.sample_rate as f64 / device_sr as f64;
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
            if self.pos >= frames {
                self.pos = frames;
                self.playing = false;
                self.pending_seek = None;
                self.transport.reset(0.0);
            }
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
fn read_hermite(samples: &[f32], pos: f64) -> (f32, f32) {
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

    fn track(frames: usize, sr: u32, value: f32) -> Track {
        Track { samples: Arc::from(vec![value; frames * 2]), sample_rate: sr, title: "t".into() }
    }

    #[test]
    fn hermite_sui_campioni_interi_restituisce_il_campione() {
        let s: Vec<f32> = (0..20).flat_map(|i| [i as f32, -(i as f32)]).collect();
        assert_eq!(read_hermite(&s, 5.0), (5.0, -5.0));
        // Su una rampa lineare Hermite è esatto anche a metà.
        let (l, _) = read_hermite(&s, 5.5);
        assert!((l - 5.5).abs() < 1e-5);
    }

    #[test]
    fn play_con_fade_in_e_stop_a_fine_brano() {
        let mut d = DeckPlayer::new(48_000);
        d.load(Some(track(1000, 48_000, 0.5)));
        d.set_playing(true);
        let mut out = vec![0.0; 2 * 2000];
        d.render_add(&mut out, 48_000);
        // Primo campione: dentro la rampa, quindi più basso del pieno volume.
        assert!(out[2] < 0.5 && out[2] > 0.0);
        // Dopo la rampa (240 frame) il volume è pieno.
        assert!((out[2 * 500] - 0.5).abs() < 1e-6);
        // Oltre la fine del brano: silenzio e deck fermo.
        assert_eq!(out[2 * 1500], 0.0);
        assert!(!d.is_playing());
    }

    #[test]
    fn velocita_corretta_con_sample_rate_diversi() {
        let mut d = DeckPlayer::new(48_000);
        d.load(Some(track(441_000, 44_100, 0.1)));
        d.set_playing(true);
        let mut out = vec![0.0; 2 * 48_000]; // 1 secondo d'uscita
        d.render_add(&mut out, 48_000);
        assert!((d.position_secs() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn seek_durante_play_sfuma_senza_salti_grandi() {
        let mut d = DeckPlayer::new(48_000);
        let s: Vec<f32> = (0..96_000).flat_map(|i| { let v = if i < 48_000 { 0.8 } else { -0.8 }; [v, v] }).collect();
        d.load(Some(Track { samples: Arc::from(s), sample_rate: 48_000, title: "t".into() }));
        d.set_playing(true);
        let mut out = vec![0.0; 2 * 1000];
        d.render_add(&mut out, 48_000);
        d.seek_secs(1.5); // salto da +0.8 a -0.8: senza fade sarebbe un click
        let mut out = vec![0.0; 2 * 1000];
        d.render_add(&mut out, 48_000);
        let max_jump = out.chunks(2).zip(out.chunks(2).skip(1)).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max);
        assert!(max_jump < 0.01, "salto massimo {max_jump}");
        assert!(d.position_secs() > 1.5);
    }
}
