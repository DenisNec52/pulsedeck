//! Pannello di un deck: waveform, informazioni, trasporto e controlli
//! da performance (pitch, keylock, jog, CUE, hot cue, loop, sync).

use std::sync::atomic::Ordering::Relaxed;

use eframe::egui::{self, Color32, RichText, Sense, Stroke, pos2, vec2};
use pd_core::{Command, DeckId, HOT_CUES};

use crate::app::PulseDeckApp;
use crate::ui_library::LibraryDrag;
use crate::waveform_view::{self, Marker};
use crate::{theme, widgets};

/// Colori degli 8 hot cue (palette originale PulseDeck).
pub const HOT_CUE_COLORS: [Color32; HOT_CUES] = [
    Color32::from_rgb(255, 82, 82),
    Color32::from_rgb(255, 160, 50),
    Color32::from_rgb(250, 230, 70),
    Color32::from_rgb(120, 230, 90),
    Color32::from_rgb(60, 210, 200),
    Color32::from_rgb(70, 150, 255),
    Color32::from_rgb(170, 110, 255),
    Color32::from_rgb(255, 100, 200),
];
const HOT_CUE_LABELS: [&str; HOT_CUES] = ["1", "2", "3", "4", "5", "6", "7", "8"];
const LOOP_SIZES: [(f32, &str); 9] =
    [(0.125, "1/8"), (0.25, "1/4"), (0.5, "1/2"), (1.0, "1"), (2.0, "2"), (4.0, "4"), (8.0, "8"), (16.0, "16"), (32.0, "32")];

/// Altezza della colonna deck + effetti con le misure compatte.
const DECK_MIN_H: f32 = 470.0;

/// Istantanea dello stato audio del deck, letta una volta per frame.
struct Snap {
    loaded: bool,
    playing: bool,
    pos: f64,
    dur: f64,
    bpm: f32,
    cue: f64,
    hot: [f64; HOT_CUES],
    loop_region: Option<(f64, f64)>,
    loop_active: bool,
}

fn snapshot(app: &PulseDeckApp, id: DeckId) -> Snap {
    let Some(e) = &app.engine else {
        return Snap { loaded: false, playing: false, pos: 0.0, dur: 0.0, bpm: 0.0, cue: 0.0, hot: [f64::NAN; HOT_CUES], loop_region: None, loop_active: false };
    };
    let st = e.status().deck(id);
    let (ls, le) = (st.loop_start.get(), st.loop_end.get());
    Snap {
        loaded: st.loaded.load(Relaxed),
        playing: st.playing.load(Relaxed),
        pos: st.position.get(),
        dur: st.duration.get(),
        bpm: st.bpm.get(),
        cue: st.cue_point.get(),
        hot: std::array::from_fn(|i| st.hot_cues[i].get()),
        loop_region: (ls.is_finite() && le.is_finite()).then_some((ls, le)),
        loop_active: st.loop_active.load(Relaxed),
    }
}

pub fn deck_panel(app: &mut PulseDeckApp, ui: &mut egui::Ui, idx: usize) {
    let id = app.decks[idx].id;
    let s = snapshot(app, id);
    let mut cmds: Vec<Command> = Vec::new();
    // Spazio oltre il minimo: waveform e pitch crescono solo se ce n'è.
    let extra = (ui.available_height() - DECK_MIN_H).max(0.0);
    let wave_h = 84.0 + (extra * 0.5).min(26.0);
    let pitch_h = 72.0 + (extra * 0.5).min(48.0);

    let frame = egui::Frame::new().fill(theme::BG).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        header(app, ui, idx, &s);
        ui.add_space(4.0);
        waveforms(app, ui, idx, &s, wave_h, &mut cmds);
        ui.add_space(4.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                transport(app, ui, idx, &s, &mut cmds);
                ui.add_space(4.0);
                hot_cues(ui, id, &s, &mut cmds);
                ui.add_space(4.0);
                loops(app, ui, idx, &s, &mut cmds);
            });
            ui.add_space(6.0);
            jog(app, ui, idx, &s, &mut cmds);
            ui.add_space(6.0);
            pitch(app, ui, idx, &s, pitch_h, &mut cmds);
        });
    });
    // Drag & drop dalla libreria: rilasciare un brano sul deck lo carica.
    let drop = ui.interact(frame.response.rect, ui.scope_id().with(("deck_drop", idx)), Sense::hover());
    if drop.dnd_hover_payload::<LibraryDrag>().is_some() {
        ui.painter().rect_stroke(frame.response.rect, 8.0, Stroke::new(2.0, theme::ACCENT), egui::StrokeKind::Inside);
    }
    if let Some(p) = drop.dnd_release_payload::<LibraryDrag>() {
        let ctx = ui.ctx().clone();
        app.load_path(idx, p.path.clone(), Some(p.track_id), &ctx);
    }
    for c in cmds {
        app.send(c);
    }
}

fn header(app: &mut PulseDeckApp, ui: &mut egui::Ui, idx: usize, s: &Snap) {
    let d = &app.decks[idx];
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("DECK {}", d.id.letter())).strong().size(16.0).color(theme::ACCENT));
        let title = d.track.as_ref().map_or("— nessun brano —", |t| t.title.as_str());
        ui.add(egui::Label::new(RichText::new(title).size(15.0)).truncate());
    });
    ui.horizontal(|ui| {
        let bpm = if s.bpm > 0.0 { format!("{:.2}", s.bpm) } else { "---.--".into() };
        ui.label(RichText::new(bpm).monospace().size(22.0).strong());
        ui.label(RichText::new("BPM").color(theme::TEXT_DIM));
        if let Some(a) = &d.analysis {
            if let Some(k) = &a.key {
                ui.label(RichText::new(k).monospace().size(16.0).color(theme::WARN));
            }
        } else if d.track.is_some() {
            ui.spinner();
            ui.label(RichText::new("analisi…").color(theme::TEXT_DIM));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(format!("−{}", widgets::fmt_time(s.dur - s.pos))).monospace().color(theme::TEXT_DIM));
            ui.label(RichText::new(widgets::fmt_time(s.pos)).monospace().size(18.0));
        });
    });
}

fn markers(s: &Snap) -> Vec<Marker> {
    let mut m = vec![Marker { time: s.cue, color: theme::WARN, label: "C" }];
    for (i, &t) in s.hot.iter().enumerate() {
        if t.is_finite() {
            m.push(Marker { time: t, color: HOT_CUE_COLORS[i], label: HOT_CUE_LABELS[i] });
        }
    }
    m
}

fn waveforms(app: &mut PulseDeckApp, ui: &mut egui::Ui, idx: usize, s: &Snap, wave_h: f32, cmds: &mut Vec<Command>) {
    let id = app.decks[idx].id;
    let markers = markers(s);
    let loop_region = s.loop_region.filter(|_| s.loop_active);
    let d = &mut app.decks[idx];
    match &d.analysis {
        Some(a) if !a.waveform.is_empty() => {
            let resp = waveform_view::scrolling(ui, &a.waveform, s.pos, d.zoom, a.bpm, a.first_beat, &markers, loop_region, wave_h);
            // Rotella sulla waveform = zoom.
            if resp.hovered() {
                let wheel = ui.input(|i| i.smooth_scroll_delta.y);
                if wheel != 0.0 {
                    d.zoom = (d.zoom * (1.0 - wheel as f64 * 0.002)).clamp(2.0, 32.0);
                }
            }
            if let Some(t) = waveform_view::overview(ui, &a.waveform, s.dur, s.pos, &markers, loop_region, 30.0)
                && s.loaded
            {
                cmds.push(Command::Seek(id, t));
            }
        }
        _ => {
            // Senza analisi: barra di avanzamento semplice.
            ui.add_space(wave_h - 26.0);
            let frac = if s.dur > 0.0 { (s.pos / s.dur) as f32 } else { 0.0 };
            if let Some(f) = widgets::seek_bar(ui, frac, &mut d.seek_preview)
                && s.loaded
            {
                cmds.push(Command::Seek(id, f as f64 * s.dur));
            }
            // Stessa altezza di waveform + panoramica: il layout non salta a brano caricato.
            ui.add_space(30.0);
        }
    }
}

fn big_button(text: &str, size: f32, selected: bool) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(size).strong()).min_size(vec2(48.0, 34.0)).selected(selected)
}

fn transport(app: &mut PulseDeckApp, ui: &mut egui::Ui, idx: usize, s: &Snap, cmds: &mut Vec<Command>) {
    let id = app.decks[idx].id;
    ui.horizontal(|ui| {
        // CUE: conta sia la pressione sia il rilascio (anteprima stile CDJ).
        let cue = ui.add_enabled(s.loaded, big_button("CUE", 14.0, false).sense(Sense::click_and_drag()));
        if cue.is_pointer_button_down_on() && !ui.memory(|m| m.data.get_temp::<bool>(cue.id).unwrap_or(false)) {
            ui.memory_mut(|m| m.data.insert_temp(cue.id, true));
            cmds.push(Command::Cue(id, true));
        } else if !cue.is_pointer_button_down_on() && ui.memory(|m| m.data.get_temp::<bool>(cue.id).unwrap_or(false)) {
            ui.memory_mut(|m| m.data.insert_temp(cue.id, false));
            cmds.push(Command::Cue(id, false));
        }
        let play = if s.playing { "⏸" } else { "▶" };
        if ui.add_enabled(s.loaded, big_button(play, 18.0, s.playing)).clicked() {
            cmds.push(Command::TogglePlay(id));
        }
        if ui.add_enabled(s.loaded, big_button("SYNC", 12.0, false)).on_hover_text("Allinea tempo e fase all'altro deck").clicked() {
            cmds.push(Command::Sync(id));
        }
        let can_open = app.decks[idx].loading.is_none();
        if ui.add_enabled(can_open, egui::Button::new("📂").min_size(vec2(34.0, 34.0))).on_hover_text("Apri un file…").clicked() {
            let ctx = ui.ctx().clone();
            app.open_file_dialog(idx, &ctx);
        }
        if app.decks[idx].loading.is_some() {
            ui.spinner();
        }
    });
}

fn hot_cues(ui: &mut egui::Ui, id: DeckId, s: &Snap, cmds: &mut Vec<Command>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for i in 0..HOT_CUES {
            let set = s.hot[i].is_finite();
            let fill = if set { HOT_CUE_COLORS[i] } else { theme::TRACK_BG };
            let text = RichText::new(HOT_CUE_LABELS[i]).strong().color(if set { Color32::BLACK } else { theme::TEXT_DIM });
            let resp = ui
                .add_enabled(s.loaded, egui::Button::new(text).fill(fill).min_size(vec2(26.0, 24.0)))
                .on_hover_text("Clic: salta (o imposta se vuoto) · Shift+clic: cancella");
            if resp.clicked() {
                let shift = ui.input(|i| i.modifiers.shift);
                cmds.push(if shift { Command::DeleteHotCue(id, i as u8) } else { Command::JumpHotCue(id, i as u8) });
            }
        }
    });
}

fn loops(app: &mut PulseDeckApp, ui: &mut egui::Ui, idx: usize, s: &Snap, cmds: &mut Vec<Command>) {
    let d = &mut app.decks[idx];
    let id = d.id;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let label = LOOP_SIZES.iter().find(|(b, _)| *b == d.loop_beats).map_or("4", |(_, l)| l);
        if ui.add_enabled(s.loaded, egui::Button::new(format!("LOOP {label}")).selected(s.loop_active).min_size(vec2(70.0, 22.0))).clicked() {
            cmds.push(Command::AutoLoop(id, d.loop_beats));
        }
        if ui.small_button("÷2").clicked() {
            d.loop_beats = (d.loop_beats / 2.0).max(0.125);
            if s.loop_active {
                cmds.push(Command::LoopScale(id, 0.5));
            }
        }
        if ui.small_button("×2").clicked() {
            d.loop_beats = (d.loop_beats * 2.0).min(32.0);
            if s.loop_active {
                cmds.push(Command::LoopScale(id, 2.0));
            }
        }
        if ui.small_button("IN").clicked() {
            cmds.push(Command::LoopIn(id));
        }
        if ui.small_button("OUT").clicked() {
            cmds.push(Command::LoopOut(id));
        }
        if ui.add_enabled(s.loop_active, egui::Button::new("EXIT").small()).clicked() {
            cmds.push(Command::LoopExit(id));
        }
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.label(RichText::new("JUMP").color(theme::TEXT_DIM).size(11.0));
        for (b, l) in [(-16.0, "◀16"), (-4.0, "◀4"), (-1.0, "◀1"), (1.0, "1▶"), (4.0, "4▶"), (16.0, "16▶")] {
            if ui.add_enabled(s.loaded, egui::Button::new(l).small()).clicked() {
                cmds.push(Command::BeatJump(id, b));
            }
        }
    });
}

/// Jog wheel: trascinando si "afferra" il disco e lo si muove (scratch).
/// Un giro completo corrisponde a 1,8 s di audio, come un vinile a 33 giri.
fn jog(app: &mut PulseDeckApp, ui: &mut egui::Ui, idx: usize, s: &Snap, cmds: &mut Vec<Command>) {
    let d = &mut app.decks[idx];
    let id = d.id;
    let (rect, resp) = ui.allocate_exact_size(vec2(130.0, 130.0), Sense::click_and_drag());
    let c = rect.center();
    let r = 60.0;
    let p = ui.painter();
    p.circle_filled(c, r, theme::TRACK_BG);
    p.circle_stroke(c, r, Stroke::new(2.0, if d.scratching { theme::ACCENT } else { theme::ACCENT_DIM }));
    p.circle_filled(c, 18.0, theme::BG);
    // Il segno sul piatto ruota con la posizione nel brano.
    let angle = (s.pos / 1.8 * std::f64::consts::TAU) as f32;
    let tip = pos2(c.x + angle.sin() * (r - 6.0), c.y - angle.cos() * (r - 6.0));
    p.line_segment([pos2(c.x + angle.sin() * 20.0, c.y - angle.cos() * 20.0), tip], Stroke::new(3.0, Color32::WHITE));

    if !s.loaded {
        return;
    }
    if resp.drag_started() {
        d.scratching = true;
        cmds.push(Command::ScratchActive(id, true));
    }
    if d.scratching {
        // Velocità angolare della mano → velocità di lettura.
        let dt = ui.input(|i| i.stable_dt).max(1e-3);
        let mut dang = 0.0f32;
        if let Some(pp) = resp.interact_pointer_pos() {
            let delta = resp.drag_delta();
            let prev = pp - delta;
            let a0 = (prev.x - c.x).atan2(-(prev.y - c.y));
            let a1 = (pp.x - c.x).atan2(-(pp.y - c.y));
            dang = a1 - a0;
            if dang > std::f32::consts::PI {
                dang -= std::f32::consts::TAU;
            } else if dang < -std::f32::consts::PI {
                dang += std::f32::consts::TAU;
            }
        }
        let secs = dang / std::f32::consts::TAU * 1.8;
        cmds.push(Command::ScratchVelocity(id, secs / dt));
    }
    if resp.drag_stopped() {
        d.scratching = false;
        cmds.push(Command::ScratchActive(id, false));
    }
}

fn pitch(app: &mut PulseDeckApp, ui: &mut egui::Ui, idx: usize, s: &Snap, pitch_h: f32, cmds: &mut Vec<Command>) {
    let d = &mut app.decks[idx];
    let id = d.id;
    ui.vertical_centered(|ui| {
        ui.set_width(70.0);
        // Il deck può cambiare tempo da solo (SYNC): riallineiamo lo slider.
        if let Some(e) = &app.engine {
            d.tempo = e.status().deck(id).tempo.get();
        }
        ui.label(RichText::new(format!("{:+.2}%", d.tempo * 100.0)).monospace().size(12.0));
        let range = d.tempo_range;
        // Slider invertito come sui giradischi: in basso = più veloce.
        let mut v = -d.tempo / range;
        let slider = egui::Slider::new(&mut v, -1.0..=1.0).vertical().show_value(false);
        ui.spacing_mut().slider_width = pitch_h;
        let resp = ui.add_sized(vec2(28.0, pitch_h), slider);
        if resp.double_clicked() {
            v = 0.0;
        }
        if resp.changed() || resp.double_clicked() {
            d.tempo = -v * range;
            cmds.push(Command::SetTempo(id, d.tempo));
        }
        let mut new_range = d.tempo_range;
        egui::ComboBox::from_id_salt(("range", idx)).width(52.0).selected_text(format!("±{:.0}", range * 100.0)).show_ui(ui, |ui| {
            for r in [0.08, 0.16, 0.50] {
                ui.selectable_value(&mut new_range, r, format!("±{:.0}%", r * 100.0));
            }
        });
        if new_range != d.tempo_range {
            d.tempo_range = new_range;
            d.tempo = d.tempo.clamp(-new_range, new_range);
            cmds.push(Command::SetTempo(id, d.tempo));
        }
        if ui.add(egui::Button::new("KEYLOCK").small().selected(d.keylock)).on_hover_text("Cambia il tempo senza cambiare l'intonazione").clicked() {
            d.keylock = !d.keylock;
            cmds.push(Command::SetKeylock(id, d.keylock));
        }
        // Nudge: finché premuto, il deck accelera/rallenta del 4 %.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (label, amount) in [("◀", -0.04f32), ("▶", 0.04)] {
                let b = ui.add_enabled(s.loaded, egui::Button::new(label).sense(Sense::click_and_drag()).min_size(vec2(30.0, 22.0)));
                let key = b.id.with("held");
                let held = ui.memory(|m| m.data.get_temp::<bool>(key).unwrap_or(false));
                let down = b.is_pointer_button_down_on();
                if down != held {
                    ui.memory_mut(|m| m.data.insert_temp(key, down));
                    cmds.push(Command::SetNudge(id, if down { amount } else { 0.0 }));
                }
            }
        });
    });
}
