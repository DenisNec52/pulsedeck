//! Controller MIDI: connessione, MIDI learn e traduzione in comandi.
//!
//! Ogni controllo dell'app ha un nome di "azione" (es. `A.play`, `B.eq_low`,
//! `crossfader`). Il mapping (salvato in TOML) collega un controllo fisico
//! (canale + nota/CC) a un'azione. Con il MIDI learn basta cliccare "Learn"
//! accanto a un'azione e muovere il controllo sul controller.

use crossbeam_channel::Receiver;
use eframe::egui::{self, RichText};
use pd_core::{Command, DeckId, EqBand};
use pd_midi::{ControlKind, Learn, Mapping, MidiEvent, MidiInput, MidiMessage};

use crate::app::{DECKS, PulseDeckApp};
use crate::settings::Settings;
use crate::theme;

pub struct MidiState {
    input: Option<MidiInput>,
    rx: Option<Receiver<MidiMessage>>,
    pub mapping: Mapping,
    learn: Learn,
    ports: Vec<String>,
    last: Option<String>,
    error: Option<String>,
}

impl MidiState {
    pub fn new(s: &Settings) -> Self {
        let path = mapping_path(&s.midi_mapping);
        let mapping = Mapping::load(&path).unwrap_or_else(|_| Mapping { name: s.midi_mapping.clone(), bindings: Vec::new() });
        let mut st = Self { input: None, rx: None, mapping, learn: Learn::new(), ports: MidiInput::list_ports(), last: None, error: None };
        if let Some(port) = &s.midi_port {
            st.connect(port);
        }
        st
    }

    fn connect(&mut self, port: &str) {
        self.input = None;
        self.rx = None;
        match MidiInput::connect(port) {
            Ok((input, rx)) => {
                self.input = Some(input);
                self.rx = Some(rx);
                self.error = None;
            }
            Err(e) => self.error = Some(format!("Connessione a '{port}' fallita: {e}")),
        }
    }

    fn save(&mut self) {
        if let Err(e) = self.mapping.save(&mapping_path(&self.mapping.name)) {
            self.error = Some(format!("Mapping non salvato: {e}"));
        }
    }
}

fn mapping_path(name: &str) -> std::path::PathBuf {
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    pd_midi::mappings_dir().join(format!("{safe}.toml"))
}

/// Tutte le azioni mappabili, con il tipo di controllo suggerito.
pub fn actions() -> Vec<(String, ControlKind)> {
    let mut v = Vec::new();
    for d in ["A", "B"] {
        for (a, k) in [
            ("play", ControlKind::Button),
            ("cue", ControlKind::Button),
            ("sync", ControlKind::Button),
            ("keylock", ControlKind::Button),
            ("pfl", ControlKind::Button),
            ("loop", ControlKind::Button),
            ("hotcue1", ControlKind::Button),
            ("hotcue2", ControlKind::Button),
            ("hotcue3", ControlKind::Button),
            ("hotcue4", ControlKind::Button),
            ("tempo", ControlKind::Knob),
            ("volume", ControlKind::Knob),
            ("eq_high", ControlKind::Knob),
            ("eq_mid", ControlKind::Knob),
            ("eq_low", ControlKind::Knob),
            ("filter", ControlKind::Knob),
            ("jog", ControlKind::Encoder),
        ] {
            v.push((format!("{d}.{a}"), k));
        }
    }
    v.push(("crossfader".into(), ControlKind::Knob));
    v.push(("master".into(), ControlKind::Knob));
    for p in 1..=8 {
        v.push((format!("pad{p}"), ControlKind::Button));
    }
    v
}

/// Legge i messaggi MIDI arrivati e li esegue (o li usa per il learn).
pub fn poll(app: &mut PulseDeckApp) {
    let Some(rx) = &app.midi.rx else { return };
    let msgs: Vec<MidiMessage> = rx.try_iter().collect();
    for msg in msgs {
        app.midi.last = Some(format!("{:?} ch{} #{} = {}", msg.key.kind, msg.key.channel + 1, msg.key.number, msg.value));
        if app.midi.learn.armed().is_some() {
            let st = &mut app.midi;
            if st.learn.feed(&msg, &mut st.mapping) {
                st.save();
            }
            continue;
        }
        if let Some(ev) = pd_midi::translate(&msg, &app.midi.mapping) {
            dispatch(app, ev);
        }
    }
}

fn dispatch(app: &mut PulseDeckApp, ev: MidiEvent) {
    let action = match &ev {
        MidiEvent::Button { action, .. } | MidiEvent::Value { action, .. } | MidiEvent::Delta { action, .. } => action.clone(),
    };
    // Azioni globali
    match (&ev, action.as_str()) {
        (MidiEvent::Value { value, .. }, "crossfader") => {
            app.crossfader = value * 2.0 - 1.0;
            let x = app.crossfader;
            app.send(Command::SetCrossfader(x));
            return;
        }
        (MidiEvent::Value { value, .. }, "master") => {
            app.settings.master_volume = value * 1.25;
            let v = app.settings.master_volume;
            app.send(Command::SetMasterVolume(v));
            return;
        }
        (MidiEvent::Button { pressed: true, .. }, a) if a.starts_with("pad") => {
            if let Ok(n) = a[3..].parse::<u8>() {
                app.send(Command::TriggerPad(n.saturating_sub(1)));
            }
            return;
        }
        _ => {}
    }
    // Azioni di deck: "A.xxx" / "B.xxx"
    let Some((d, what)) = action.split_once('.') else { return };
    let idx = match d {
        "A" => 0,
        "B" => 1,
        _ => return,
    };
    if idx >= DECKS {
        return;
    }
    let id = DeckId(idx as u8);
    match ev {
        MidiEvent::Button { pressed, .. } => match what {
            "cue" => app.send(Command::Cue(id, pressed)),
            _ if !pressed => {}
            "play" => app.send(Command::TogglePlay(id)),
            "sync" => app.send(Command::Sync(id)),
            "keylock" => {
                app.decks[idx].keylock = !app.decks[idx].keylock;
                let on = app.decks[idx].keylock;
                app.send(Command::SetKeylock(id, on));
            }
            "pfl" => {
                app.channels[idx].pfl = !app.channels[idx].pfl;
                let on = app.channels[idx].pfl;
                app.send(Command::SetHeadphoneCue(id, on));
            }
            "loop" => {
                let beats = app.decks[idx].loop_beats;
                app.send(Command::AutoLoop(id, beats));
            }
            h if h.starts_with("hotcue") => {
                if let Ok(n) = h[6..].parse::<u8>() {
                    app.send(Command::JumpHotCue(id, n.saturating_sub(1)));
                }
            }
            _ => {}
        },
        MidiEvent::Value { value, .. } => match what {
            "tempo" => {
                let d = &mut app.decks[idx];
                d.tempo = (value * 2.0 - 1.0) * d.tempo_range;
                let t = d.tempo;
                app.send(Command::SetTempo(id, t));
            }
            "volume" => {
                app.channels[idx].fader = value;
                app.send(Command::SetFader(id, value));
            }
            "filter" => {
                app.channels[idx].filter = value;
                app.send(Command::SetFilter(id, value));
            }
            "eq_high" | "eq_mid" | "eq_low" => {
                let (band, b) = match what {
                    "eq_high" => (EqBand::High, 2),
                    "eq_mid" => (EqBand::Mid, 1),
                    _ => (EqBand::Low, 0),
                };
                app.channels[idx].eq[b] = value;
                app.send(Command::SetEq(id, band, value));
            }
            _ => {}
        },
        MidiEvent::Delta { delta, .. } => {
            // Jog: ogni "passo" dell'encoder sposta la testina di 5 ms.
            if what == "jog"
                && let Some(e) = &app.engine
            {
                let pos = e.status().deck(id).position.get();
                app.send(Command::Seek(id, (pos + delta as f64 * 0.005).max(0.0)));
            }
        }
    }
}

/// Finestra MIDI: porta, mapping, elenco azioni con MIDI learn.
pub fn window(app: &mut PulseDeckApp, ctx: &egui::Context) {
    let mut open = app.show_midi;
    egui::Window::new("Controller MIDI").open(&mut open).default_size([420.0, 520.0]).show(ctx, |ui| {
        let st = &mut app.midi;
        ui.horizontal(|ui| {
            ui.label("Porta:");
            let current = st.input.as_ref().map_or("— nessuna —".to_string(), |i| i.port_name().to_string());
            let mut chosen = None;
            egui::ComboBox::from_id_salt("midi_port").selected_text(current).width(220.0).show_ui(ui, |ui| {
                for p in &st.ports {
                    if ui.selectable_label(false, p).clicked() {
                        chosen = Some(p.clone());
                    }
                }
            });
            if ui.button("⟳").on_hover_text("Aggiorna le porte").clicked() {
                st.ports = MidiInput::list_ports();
            }
            if let Some(p) = chosen {
                st.connect(&p);
                if st.input.is_some() {
                    app.settings.midi_port = Some(p);
                }
            }
        });
        if st.ports.is_empty() {
            ui.colored_label(theme::TEXT_DIM, "Nessun controller MIDI trovato. Collegalo e premi ⟳.");
        }
        if let Some(err) = &st.error {
            ui.colored_label(theme::CLIP, err);
        }
        ui.horizontal(|ui| {
            ui.label("Mapping:");
            ui.text_edit_singleline(&mut st.mapping.name);
            if ui.button("Salva").clicked() {
                st.save();
                app.settings.midi_mapping = st.mapping.name.clone();
            }
        });
        if let Some(last) = &st.last {
            ui.label(RichText::new(format!("Ultimo messaggio: {last}")).monospace().color(theme::TEXT_DIM));
        }
        if let Some(a) = st.learn.armed() {
            ui.colored_label(theme::ACCENT, format!("LEARN: muovi il controllo per «{a}»…"));
        }
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("midi_map").striped(true).num_columns(3).show(ui, |ui| {
                for (action, kind) in actions() {
                    ui.label(&action);
                    let bound = st.mapping.bindings.iter().find(|b| b.action == action).map(|b| b.key);
                    ui.label(
                        RichText::new(bound.map_or("—".to_string(), |k| format!("{:?} ch{} #{}", k.kind, k.channel + 1, k.number)))
                            .monospace(),
                    );
                    ui.horizontal(|ui| {
                        let armed = st.learn.armed() == Some(action.as_str());
                        if ui.add(egui::Button::new("Learn").selected(armed)).clicked() {
                            if armed {
                                st.learn.disarm();
                            } else {
                                st.learn.arm(&action, kind);
                            }
                        }
                        if bound.is_some() && ui.small_button("✕").clicked() {
                            st.mapping.unbind_action(&action);
                            st.save();
                        }
                    });
                    ui.end_row();
                }
            });
        });
    });
    app.show_midi = open;
}
