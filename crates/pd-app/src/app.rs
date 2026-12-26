//! Stato dell'applicazione e ciclo della UI.
//!
//! Thread in gioco:
//! - **UI** (questo file): disegna ~60 volte al secondo, invia `Command`.
//! - **caricamento**: un thread per ogni file aperto (decodifica + analisi).
//! - **libreria**: scansione e analisi in background (library_jobs.rs).
//! - **MIDI**: il thread di midir inoltra i messaggi su un canale.
//! - **audio**: gestito da pd-engine, non lo tocchiamo mai direttamente.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use eframe::egui::{self, RichText};
use pd_core::{Analysis, Command, DeckId, EqBand, FX_SLOTS, FxKind, PdResult, SAMPLER_PADS, Track, XfCurve, XfSide};
use pd_engine::{Engine, HeadphoneOut};
use pd_library::Library;

use crate::settings::Settings;
use crate::ui_library::{LibraryAction, LibraryPanel};
use crate::{midi_ctl, theme, ui_deck, ui_extras, ui_mixer};

pub const AUDIO_EXTS: &[&str] = &["mp3", "flac", "wav", "ogg", "m4a", "aac", "aiff", "aif"];
/// Deck visibili (il motore ne supporta fino a 4).
pub const DECKS: usize = 2;

/// Messaggi dal thread di caricamento alla UI: prima arriva l'audio (così
/// si può già suonare), poi l'analisi (BPM, waveform, tonalità).
pub enum LoadMsg {
    Track(DeckId, PathBuf, PdResult<Track>),
    Analysis(DeckId, PathBuf, Analysis),
    Sample(usize, PathBuf, PdResult<Track>),
}

/// Stato UI di un deck (quello audio vive nel motore).
pub struct DeckUi {
    pub id: DeckId,
    pub track: Option<Track>,
    pub path: Option<PathBuf>,
    pub library_id: Option<i64>,
    pub loading: Option<PathBuf>,
    pub seek_preview: Option<f32>,
    pub analysis: Option<Analysis>,
    /// Escursione del pitch: 0.08, 0.16 o 0.50.
    pub tempo_range: f32,
    pub tempo: f32,
    pub keylock: bool,
    pub loop_beats: f32,
    pub scratching: bool,
    /// Zoom della waveform: secondi visibili.
    pub zoom: f64,
    pub fx: [FxUi; FX_SLOTS],
}

#[derive(Clone, Copy)]
pub struct FxUi {
    pub kind: FxKind,
    pub on: bool,
    pub wet: f32,
    pub param: f32,
}

impl DeckUi {
    fn new(i: usize, s: &Settings) -> Self {
        let defaults = [FxKind::Echo, FxKind::Reverb, FxKind::Flanger];
        Self {
            id: DeckId(i as u8),
            track: None,
            path: None,
            library_id: None,
            loading: None,
            seek_preview: None,
            analysis: None,
            tempo_range: s.tempo_range[i],
            tempo: 0.0,
            keylock: s.keylock[i],
            loop_beats: 4.0,
            scratching: false,
            zoom: 8.0,
            fx: std::array::from_fn(|k| FxUi { kind: defaults[k], on: false, wet: 0.5, param: 0.5 }),
        }
    }
}

/// Stato dei controlli del mixer per un canale: la UI ne è la "fonte di
/// verità" e lo rimanda al motore quando cambia (o quando si riavvia l'audio).
pub struct ChannelUi {
    pub trim: f32,
    pub eq: [f32; 3],
    pub kill: [bool; 3],
    pub filter: f32,
    pub fader: f32,
    pub xf_side: XfSide,
    pub pfl: bool,
    pub vu: f32,
}

impl ChannelUi {
    fn new(side: XfSide) -> Self {
        Self { trim: 0.5, eq: [0.5; 3], kill: [false; 3], filter: 0.5, fader: 0.8, xf_side: side, pfl: false, vu: 0.0 }
    }
    /// Knob del trim 0..1 → guadagno lineare con 0.5 = 1 (0 dB), ±12 dB.
    /// Usiamo una scala in dB perché è quella che sente l'orecchio.
    pub fn trim_gain(&self) -> f32 {
        if self.trim <= 0.0 { 0.0 } else { 10f32.powf(((self.trim - 0.5) * 24.0) / 20.0) }
    }
}

pub struct PulseDeckApp {
    pub settings: Settings,
    saved_settings: Settings,
    last_settings_check: Instant,
    pub engine: Option<Engine>,
    pub devices: Vec<String>,
    load_tx: Sender<LoadMsg>,
    load_rx: Receiver<LoadMsg>,
    pub decks: Vec<DeckUi>,
    pub channels: Vec<ChannelUi>,
    pub crossfader: f32,
    pub master_vu: [f32; 2],
    pub limiter_vu: f32,
    pub pad_names: [String; SAMPLER_PADS],
    pub message: Option<String>,
    // libreria
    pub library: Option<Library>,
    pub db_path: PathBuf,
    pub library_panel: LibraryPanel,
    // MIDI
    pub midi: midi_ctl::MidiState,
    pub show_midi: bool,
}

impl PulseDeckApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let settings = Settings::load();
        let (load_tx, load_rx) = crossbeam_channel::unbounded();
        let db_path = Library::default_path();
        let (library, lib_msg) = match Library::open(&db_path) {
            Ok(l) => (Some(l), None),
            Err(e) => (None, Some(format!("Libreria non disponibile: {e}"))),
        };
        let midi = midi_ctl::MidiState::new(&settings);
        let mut app = Self {
            saved_settings: settings.clone(),
            last_settings_check: Instant::now(),
            decks: (0..DECKS).map(|i| DeckUi::new(i, &settings)).collect(),
            settings,
            engine: None,
            devices: pd_engine::list_output_devices(),
            load_tx,
            load_rx,
            channels: vec![ChannelUi::new(XfSide::A), ChannelUi::new(XfSide::B)],
            crossfader: 0.0,
            master_vu: [0.0; 2],
            limiter_vu: 0.0,
            pad_names: std::array::from_fn(|i| pd_dsp::sounds::PAD_NAMES[i].to_string()),
            message: lib_msg,
            library,
            db_path,
            library_panel: LibraryPanel::new(),
            midi,
            show_midi: false,
        };
        app.restart_engine();
        app
    }

    pub fn headphone_out(&self) -> HeadphoneOut {
        match self.settings.headphones.as_str() {
            "none" | "" => HeadphoneOut::None,
            "ch34" => HeadphoneOut::Channels34,
            name => HeadphoneOut::Device(name.to_string()),
        }
    }

    /// (Ri)apre il dispositivo selezionato e rimanda al motore tutto lo
    /// stato: brani, posizioni, analisi, mixer, effetti e sampler.
    pub fn restart_engine(&mut self) {
        let snapshot: Vec<(f64, bool)> = self
            .decks
            .iter()
            .map(|d| {
                self.engine.as_ref().map_or((0.0, false), |e| {
                    let st = e.status().deck(d.id);
                    (st.position.get(), st.playing.load(Relaxed))
                })
            })
            .collect();
        if let Some(e) = &mut self.engine
            && let Err(err) = e.stop_recording()
        {
            log::warn!("registrazione interrotta male: {err}");
        }
        self.engine = None; // chiude prima il vecchio stream
        match Engine::start(self.settings.device.as_deref(), &self.headphone_out()) {
            Ok(e) => {
                self.settings.device = Some(e.device_name().to_string());
                self.message = e.headphone_warning().map(str::to_string);
                let sr = e.sample_rate();
                self.engine = Some(e);
                self.push_mixer_state();
                self.load_default_pads(sr);
                for (i, (pos, playing)) in snapshot.into_iter().enumerate() {
                    let id = self.decks[i].id;
                    if let Some(t) = self.decks[i].track.clone() {
                        self.send(Command::Load(id, t));
                        if let Some(a) = &self.decks[i].analysis {
                            let (bpm, first_beat) = (a.bpm, a.first_beat);
                            self.send(Command::SetBeatgrid { deck: id, bpm, first_beat });
                        }
                        self.send(Command::Seek(id, pos));
                        if playing {
                            self.send(Command::Play(id));
                        }
                    }
                }
            }
            Err(err) => self.message = Some(format!("Audio non disponibile: {err}")),
        }
    }

    /// Suoni sintetizzati originali sugli 8 pad.
    fn load_default_pads(&mut self, sr: u32) {
        for i in 0..SAMPLER_PADS {
            let samples = pd_dsp::sounds::synth_pad(i, sr);
            let track = Track { samples: samples.into(), sample_rate: sr, title: self.pad_names[i].clone() };
            self.send(Command::LoadSample { pad: i as u8, sample: track });
        }
    }

    /// Invia al motore lo stato completo dei controlli (dopo un riavvio).
    fn push_mixer_state(&mut self) {
        let s = &self.settings;
        let mut cmds = vec![
            Command::SetMasterVolume(s.master_volume),
            Command::SetLimiter(s.limiter),
            Command::SetXfCurve(if s.xf_curve_cut { XfCurve::Cut } else { XfCurve::Smooth }),
            Command::SetCrossfader(self.crossfader),
            Command::SetCueMix(s.cue_mix),
            Command::SetHeadphoneVolume(s.headphone_volume),
            Command::SetSamplerVolume(s.sampler_volume),
        ];
        for (i, c) in self.channels.iter().enumerate() {
            let id = DeckId(i as u8);
            cmds.extend([
                Command::SetTrim(id, c.trim_gain()),
                Command::SetEq(id, EqBand::Low, c.eq[0]),
                Command::SetEq(id, EqBand::Mid, c.eq[1]),
                Command::SetEq(id, EqBand::High, c.eq[2]),
                Command::SetEqKill(id, EqBand::Low, c.kill[0]),
                Command::SetEqKill(id, EqBand::Mid, c.kill[1]),
                Command::SetEqKill(id, EqBand::High, c.kill[2]),
                Command::SetFilter(id, c.filter),
                Command::SetFader(id, c.fader),
                Command::SetXfSide(id, c.xf_side),
                Command::SetHeadphoneCue(id, c.pfl),
            ]);
        }
        for d in &self.decks {
            cmds.push(Command::SetTempo(d.id, d.tempo));
            cmds.push(Command::SetKeylock(d.id, d.keylock));
            for (k, fx) in d.fx.iter().enumerate() {
                let slot = k as u8;
                cmds.extend([
                    Command::SetFx { deck: d.id, slot, kind: fx.kind },
                    Command::SetFxWet { deck: d.id, slot, value: fx.wet },
                    Command::SetFxParam { deck: d.id, slot, value: fx.param },
                    Command::SetFxOn { deck: d.id, slot, on: fx.on },
                ]);
            }
        }
        for c in cmds {
            self.send(c);
        }
    }

    pub fn send(&mut self, cmd: Command) {
        if let Some(e) = &mut self.engine
            && e.send(cmd).is_err()
        {
            log::warn!("coda comandi piena");
        }
    }

    pub fn open_file_dialog(&mut self, deck: usize, ctx: &egui::Context) {
        let picked = rfd::FileDialog::new().add_filter("Audio", AUDIO_EXTS).add_filter("Tutti i file", &["*"]).pick_file();
        if let Some(path) = picked {
            self.load_path(deck, path, None, ctx);
        }
    }

    /// Decodifica in un thread separato: un MP3 di 6 minuti richiede
    /// qualche centinaio di ms, la UI non deve bloccarsi.
    pub fn load_path(&mut self, deck: usize, path: PathBuf, library_id: Option<i64>, ctx: &egui::Context) {
        let id = self.decks[deck].id;
        self.decks[deck].loading = Some(path.clone());
        self.decks[deck].library_id = library_id;
        let tx = self.load_tx.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("pd-loader".into())
            .spawn(move || {
                let result = pd_analysis::decode_file(&path);
                let track = result.as_ref().ok().cloned();
                let _ = tx.send(LoadMsg::Track(id, path.clone(), result));
                ctx.request_repaint(); // sveglia la UI
                // Analisi: dalla cache se il file non è cambiato, altrimenti
                // la calcoliamo (~1 s) e la salviamo per la prossima volta.
                if let Some(track) = track {
                    let analysis = pd_analysis::cache::load(&path).unwrap_or_else(|| {
                        let a = pd_analysis::analyze(&track);
                        if let Err(e) = pd_analysis::cache::save(&path, &a) {
                            log::warn!("cache analisi non salvata: {e}");
                        }
                        a
                    });
                    let _ = tx.send(LoadMsg::Analysis(id, path, analysis));
                    ctx.request_repaint();
                }
            })
            .expect("impossibile creare il thread di caricamento");
    }

    /// Carica un file audio dell'utente su un pad del sampler.
    pub fn load_pad_dialog(&mut self, pad: usize, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new().add_filter("Audio", AUDIO_EXTS).pick_file() else { return };
        let tx = self.load_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = pd_analysis::decode_file(&path);
            let _ = tx.send(LoadMsg::Sample(pad, path, r));
            ctx.request_repaint();
        });
    }

    fn poll_loads(&mut self) {
        while let Ok(msg) = self.load_rx.try_recv() {
            match msg {
                LoadMsg::Track(id, path, Ok(track)) => {
                    log::info!("caricato {} ({:.1} s, {} Hz)", path.display(), track.duration_secs(), track.sample_rate);
                    let d = &mut self.decks[id.index()];
                    d.loading = None;
                    d.track = Some(track.clone());
                    d.path = Some(path.clone());
                    d.analysis = None;
                    let tempo = d.tempo;
                    let keylock = d.keylock;
                    self.send(Command::Load(id, track));
                    self.send(Command::SetTempo(id, tempo));
                    self.send(Command::SetKeylock(id, keylock));
                    self.message = None;
                    self.on_track_loaded(id, &path);
                }
                LoadMsg::Track(id, path, Err(e)) => {
                    self.decks[id.index()].loading = None;
                    self.message = Some(format!("Impossibile aprire {}: {e}", path.display()));
                }
                LoadMsg::Analysis(id, path, analysis) => {
                    // L'utente potrebbe aver già caricato un altro brano.
                    if self.decks[id.index()].path.as_ref() != Some(&path) {
                        continue;
                    }
                    self.send(Command::SetBeatgrid { deck: id, bpm: analysis.bpm, first_beat: analysis.first_beat });
                    self.on_analysis(id, &analysis);
                    self.decks[id.index()].analysis = Some(analysis);
                }
                LoadMsg::Sample(pad, path, Ok(track)) => {
                    self.pad_names[pad] = track.title.clone();
                    self.send(Command::LoadSample { pad: pad as u8, sample: track });
                    log::info!("pad {} ← {}", pad + 1, path.display());
                }
                LoadMsg::Sample(_, path, Err(e)) => self.message = Some(format!("Campione non valido {}: {e}", path.display())),
            }
        }
    }

    /// Brano caricato: se viene dalla libreria (o ci si trova) lo segniamo
    /// nella cronologia; se è nuovo lo aggiungiamo.
    fn on_track_loaded(&mut self, id: DeckId, path: &Path) {
        let Some(lib) = &mut self.library else { return };
        let track_id = match self.decks[id.index()].library_id {
            Some(t) => Some(t),
            None => lib.add_file(path).ok(),
        };
        if let Some(t) = track_id {
            self.decks[id.index()].library_id = Some(t);
            if let Err(e) = lib.mark_played(t) {
                log::warn!("cronologia non aggiornata: {e}");
            }
            self.library_panel.mark_dirty();
        }
    }

    fn on_analysis(&mut self, id: DeckId, a: &Analysis) {
        if let (Some(lib), Some(t)) = (&mut self.library, self.decks[id.index()].library_id)
            && lib.set_analysis(t, a.bpm, a.key.as_deref()).is_ok()
        {
            self.library_panel.mark_dirty();
        }
    }

    fn update_meters(&mut self) {
        // Ballistica dei VU: salgono subito, scendono lentamente (~20 dB/s),
        // come i VU veri. `take()` azzera il picco accumulato dall'audio.
        let Some(e) = &self.engine else { return };
        let st = e.status();
        let peaks = [st.master_peak_l.take(), st.master_peak_r.take()];
        for (vu, p) in self.master_vu.iter_mut().zip(peaks) {
            *vu = p.max(*vu * 0.93);
        }
        self.limiter_vu = st.limiter_reduction.take().max(self.limiter_vu * 0.9);
        for (i, ch) in self.channels.iter_mut().enumerate() {
            ch.vu = st.decks[i].peak.take().max(ch.vu * 0.93);
        }
    }

    /// Salva le impostazioni se sono cambiate (controllo ogni 2 secondi).
    fn autosave_settings(&mut self) {
        if self.last_settings_check.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.last_settings_check = Instant::now();
        for (i, d) in self.decks.iter().enumerate() {
            self.settings.tempo_range[i] = d.tempo_range;
            self.settings.keylock[i] = d.keylock;
        }
        if self.settings != self.saved_settings {
            match self.settings.save() {
                Ok(()) => self.saved_settings = self.settings.clone(),
                Err(e) => log::warn!("impostazioni non salvate: {e}"),
            }
        }
    }

    pub fn toggle_recording(&mut self) {
        let Some(e) = &mut self.engine else { return };
        if e.is_recording() {
            match e.stop_recording() {
                Ok(Some(p)) => self.message = Some(format!("Registrazione salvata: {}", p.display())),
                Ok(None) => {}
                Err(err) => self.message = Some(format!("Errore registrazione: {err}")),
            }
        } else {
            let dir = self.settings.recordings_dir();
            if let Err(err) = std::fs::create_dir_all(&dir) {
                self.message = Some(format!("Cartella registrazioni non creabile: {err}"));
                return;
            }
            let path = dir.join(format!("PulseDeck_{}.wav", crate::settings::timestamp_name()));
            if let Err(err) = e.start_recording(&path) {
                self.message = Some(format!("Errore registrazione: {err}"));
            }
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("PULSEDECK").strong().size(18.0).color(theme::ACCENT));
            ui.separator();
            ui.label("Uscita:");
            let current = self.settings.device.clone().unwrap_or_else(|| "predefinita".into());
            let mut chosen = None;
            egui::ComboBox::from_id_salt("device").selected_text(current.clone()).width(220.0).show_ui(ui, |ui| {
                for d in &self.devices {
                    if ui.selectable_label(*d == current, d).clicked() {
                        chosen = Some(d.clone());
                    }
                }
            });
            ui.label("Cuffia:");
            let hp_label = match self.settings.headphones.as_str() {
                "none" => "nessuna".to_string(),
                "ch34" => "canali 3/4".to_string(),
                other => other.to_string(),
            };
            let mut hp = self.settings.headphones.clone();
            egui::ComboBox::from_id_salt("hp").selected_text(hp_label).width(180.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut hp, "none".to_string(), "nessuna");
                ui.selectable_value(&mut hp, "ch34".to_string(), "canali 3/4 della scheda");
                for d in &self.devices {
                    ui.selectable_value(&mut hp, d.clone(), d);
                }
            });
            if ui.button("⟳").on_hover_text("Aggiorna l'elenco dei dispositivi").clicked() {
                self.devices = pd_engine::list_output_devices();
            }
            let mut restart = false;
            if let Some(d) = chosen
                && Some(&d) != self.settings.device.as_ref()
            {
                self.settings.device = Some(d);
                restart = true;
            }
            if hp != self.settings.headphones {
                self.settings.headphones = hp;
                restart = true;
            }
            if restart {
                self.restart_engine();
            }
            if let Some(e) = &self.engine {
                ui.label(RichText::new(format!("{} Hz · {} ch", e.sample_rate(), e.channels())).color(theme::TEXT_DIM));
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new("MIDI").selected(self.show_midi)).on_hover_text("Controller MIDI e MIDI learn").clicked() {
                    self.show_midi = !self.show_midi;
                }
                let rec = self.engine.as_ref().is_some_and(Engine::is_recording);
                let label = RichText::new(if rec { "■ STOP REC" } else { "● REC" }).color(if rec { theme::CLIP } else { theme::TEXT_DIM });
                if ui.add(egui::Button::new(label).selected(rec)).on_hover_text("Registra il master in WAV (tasto R)").clicked() {
                    self.toggle_recording();
                }
                if let Some(e) = &self.engine {
                    let lost = e.status().recording_dropped.load(Relaxed);
                    if lost > 0 {
                        ui.colored_label(theme::WARN, format!("{lost} frame persi"));
                    }
                }
            });
        });
    }

    fn handle_input(&mut self, ui: &mut egui::Ui) {
        // Trascinare un file sulla finestra lo carica sul deck sotto il mouse.
        let (dropped, pointer_x) = ui.input(|i| {
            (i.raw.dropped_files.first().map(|f| f.path().to_path_buf()), i.pointer.hover_pos().map(|p| p.x))
        });
        if let Some(path) = dropped {
            let width = ui.ctx().content_rect().width();
            let deck = if pointer_x.unwrap_or(0.0) > width / 2.0 { 1 } else { 0 };
            let ctx = ui.ctx().clone();
            self.load_path(deck, path, None, &ctx);
        }
        if ui.ctx().text_edit_focused() {
            return; // mentre si scrive nella ricerca, le scorciatoie tacciono
        }
        // Scorciatoie da tastiera (vedi README):
        // Q/P play A/B · W/O cue A/B (tenuto) · S/L sync · 1-8 pad · R rec · ←/→ crossfader
        let keys = ui.input(|i| {
            use egui::Key::*;
            (
                [i.key_pressed(Q), i.key_pressed(P)],
                [i.key_down(W), i.key_down(O)],
                [i.key_pressed(S), i.key_pressed(L)],
                [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8].map(|k| i.key_pressed(k)),
                i.key_pressed(R),
                [i.key_pressed(ArrowLeft), i.key_pressed(ArrowRight)],
            )
        });
        let (play, cue, sync, pads, rec, xf) = keys;
        for i in 0..DECKS {
            let id = DeckId(i as u8);
            if play[i] {
                self.send(Command::TogglePlay(id));
            }
            let key = ui.scope_id().with(("cue_key", i));
            let was = ui.memory(|m| m.data.get_temp::<bool>(key).unwrap_or(false));
            if cue[i] != was {
                ui.memory_mut(|m| m.data.insert_temp(key, cue[i]));
                self.send(Command::Cue(id, cue[i]));
            }
            if sync[i] {
                self.send(Command::Sync(id));
            }
        }
        for (p, hit) in pads.iter().enumerate() {
            if *hit {
                self.send(Command::TriggerPad(p as u8));
            }
        }
        if rec {
            self.toggle_recording();
        }
        if xf[0] || xf[1] {
            self.crossfader = (self.crossfader + if xf[0] { -0.1 } else { 0.1 }).clamp(-1.0, 1.0);
            let x = self.crossfader;
            self.send(Command::SetCrossfader(x));
        }
    }

    fn library_actions(&mut self, actions: Vec<LibraryAction>, ctx: &egui::Context) {
        for a in actions {
            match a {
                LibraryAction::Load { deck, track_id, path } => {
                    if deck < DECKS {
                        self.load_path(deck, path, Some(track_id), ctx);
                    }
                }
            }
        }
    }
}

impl eframe::App for PulseDeckApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_loads();
        midi_ctl::poll(self);
        self.handle_input(ui);
        self.update_meters();
        self.autosave_settings();
        if let Some(e) = &mut self.engine {
            e.collect_garbage();
            if e.has_failed() && self.message.is_none() {
                self.message = Some("Il dispositivo audio ha smesso di rispondere (scollegato?).".into());
            }
        }

        self.layout(ui);

        if self.show_midi {
            midi_ctl::window(self, ui.ctx());
        }

        // Ridisegna regolarmente per far muovere tempo e VU (~60 fps).
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
}

impl PulseDeckApp {
    /// Disposizione dei pannelli (separata da `ui` per poterla provare senza finestra).
    fn layout(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));

        // La tabella riempie lo spazio disponibile: senza un limite il pannello
        // si allargherebbe fino a coprire i deck.
        let max_h = (ui.ctx().content_rect().height() * 0.55).max(140.0);
        let lib_h = self.settings.library_height.clamp(120.0, max_h);
        let resp = egui::Panel::bottom("library").resizable(true).default_size(lib_h).size_range(120.0..=max_h).show(ui, |ui| {
            let ctx = ui.ctx().clone();
            let actions = match &mut self.library {
                Some(lib) => self.library_panel.show(ui, lib, &self.db_path),
                None => {
                    ui.colored_label(theme::WARN, "Libreria non disponibile.");
                    ui.allocate_space(ui.available_size());
                    Vec::new()
                }
            };
            self.library_actions(actions, &ctx);
        });
        self.settings.library_height = resp.response.rect.height().round();

        // Crossfader e sampler in una barra fissa: sempre visibili, senza scorrere.
        egui::Panel::bottom("mixbar").resizable(false).show(ui, |ui| {
            if ui.available_width() >= 1200.0 {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(780.0);
                        ui_extras::sampler_panel(self, ui);
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.add_space(6.0);
                        ui_mixer::crossfader_row(self, ui);
                    });
                });
            } else {
                ui_mixer::crossfader_row(self, ui);
                ui_extras::sampler_panel(self, ui);
            }
        });

        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(msg) = self.message.clone() {
                ui.horizontal(|ui| {
                    ui.colored_label(theme::WARN, msg);
                    if ui.small_button("✕").clicked() {
                        self.message = None;
                    }
                    if self.engine.as_ref().is_none_or(Engine::has_failed) && ui.button("Riavvia audio").clicked() {
                        self.restart_engine();
                    }
                });
                ui.add_space(4.0);
            }
            let scroll = egui::ScrollArea::both().show(ui, |ui| {
                // Layout: deck A | mixer | deck B
                let mixer_w = 320.0;
                // 80 px = margini interni dei riquadri (2×10 per pannello) + spaziature.
                let deck_w = ((ui.available_width() - mixer_w - 80.0) / 2.0).max(300.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(deck_w);
                        ui_deck::deck_panel(self, ui, 0);
                        ui_extras::fx_panel(self, ui, 0);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(mixer_w);
                        ui_mixer::mixer_panel(self, ui);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(deck_w);
                        ui_deck::deck_panel(self, ui, 1);
                        ui_extras::fx_panel(self, ui, 1);
                    });
                });
            });
            // Misure per il test di layout: contenuto e area visibile.
            let sizes = (scroll.content_size, scroll.inner_rect.size());
            ui.data_mut(|d| d.insert_temp(egui::Id::unique("scroll_sizes"), sizes));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// App senza motore audio né libreria; non legge né salva le impostazioni.
    fn finta() -> PulseDeckApp {
        let settings = Settings::default();
        let (load_tx, load_rx) = crossbeam_channel::unbounded();
        PulseDeckApp {
            saved_settings: settings.clone(),
            last_settings_check: Instant::now(),
            decks: (0..DECKS).map(|i| DeckUi::new(i, &settings)).collect(),
            midi: midi_ctl::MidiState::new(&settings),
            settings,
            engine: None,
            devices: Vec::new(),
            load_tx,
            load_rx,
            channels: vec![ChannelUi::new(XfSide::A), ChannelUi::new(XfSide::B)],
            crossfader: 0.0,
            master_vu: [0.0; 2],
            limiter_vu: 0.0,
            pad_names: std::array::from_fn(|i| pd_dsp::sounds::PAD_NAMES[i].to_string()),
            message: None,
            library: None,
            db_path: PathBuf::new(),
            library_panel: LibraryPanel::new(),
            show_midi: false,
        }
    }

    /// Disegna il layout in una finestra finta; restituisce crossfader, contenuto e area visibile.
    fn misura(larghezza: f32, altezza: f32) -> (egui::Rect, egui::Rect, egui::Vec2, egui::Vec2) {
        let mut app = finta();
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(larghezza, altezza));
        // Più passaggi: i pannelli si assestano dopo il primo.
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            ctx.run_ui(input, |ui| app.layout(ui)).textures_delta.clear();
        }
        let xf = ctx.data(|d| d.get_temp(egui::Id::unique("crossfader_rect"))).expect("crossfader");
        let (content, view) = ctx.data(|d| d.get_temp(egui::Id::unique("scroll_sizes"))).expect("misure");
        (screen, xf, content, view)
    }

    #[test]
    fn a_1440x880_niente_scorrimento() {
        let (screen, xf, content, view) = misura(1440.0, 880.0);
        assert!(screen.contains_rect(xf), "crossfader fuori schermo: {xf:?}");
        assert!(content.y <= view.y + 0.5, "serve scorrere in verticale: {content:?} > {view:?}");
        assert!(content.x <= view.x + 0.5, "serve scorrere in orizzontale: {content:?} > {view:?}");
    }

    #[test]
    fn crossfader_visibile_anche_in_finestre_piccole() {
        for (w, h) in [(1440.0, 600.0), (1200.0, 700.0), (1000.0, 600.0), (720.0, 420.0)] {
            let (screen, xf, ..) = misura(w, h);
            assert!(screen.contains_rect(xf), "{w}x{h}: crossfader fuori schermo: {xf:?}");
        }
    }
}
