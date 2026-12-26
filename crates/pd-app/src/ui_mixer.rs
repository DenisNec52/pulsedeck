//! Mixer centrale: trim, EQ con kill, filtro, fader, master; il crossfader
//! sta nella barra fissa in basso (vedi app.rs).

use eframe::egui::{self, RichText, vec2};
use pd_core::{Command, DeckId, EqBand, XfCurve, XfSide};

use crate::app::PulseDeckApp;
use crate::knob::knob;
use crate::{theme, widgets};

const BANDS: [(EqBand, &str); 3] = [(EqBand::High, "ALTI"), (EqBand::Mid, "MEDI"), (EqBand::Low, "BASSI")];

/// Altezza del canale senza il fader (etichetta, manopole, CUE, A/T/B, margini).
const FIXED_H: f32 = 304.0;

pub fn mixer_panel(app: &mut PulseDeckApp, ui: &mut egui::Ui) {
    // Il fader si accorcia quando lo spazio verticale manca.
    let fader_h = (ui.available_height() - FIXED_H).clamp(60.0, 160.0);
    egui::Frame::new().fill(theme::BG).corner_radius(8.0).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            channel_strip(app, ui, 0, fader_h);
            ui.separator();
            master_strip(app, ui, fader_h);
            ui.separator();
            channel_strip(app, ui, 1, fader_h);
        });
    });
}

fn channel_strip(app: &mut PulseDeckApp, ui: &mut egui::Ui, idx: usize, fader_h: f32) {
    let id = DeckId(idx as u8);
    ui.vertical(|ui| {
        ui.set_width(86.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(id.letter().to_string()).strong().color(theme::ACCENT));

            let ch = &mut app.channels[idx];
            let mut cmds = Vec::new();
            // TRIM e FILTRO affiancati per risparmiare altezza.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if knob(ui, &mut ch.trim, 0.5, "TRIM", theme::TEXT_DIM).changed() {
                    cmds.push(Command::SetTrim(id, ch.trim_gain()));
                }
                if knob(ui, &mut ch.filter, 0.5, "FILTRO", theme::WARN).changed() {
                    cmds.push(Command::SetFilter(id, ch.filter));
                }
            });
            for (band, name) in BANDS {
                let b = band as usize;
                let color = if ch.kill[b] { theme::CLIP } else { theme::ACCENT };
                ui.horizontal(|ui| {
                    if knob(ui, &mut ch.eq[b], 0.5, name, color).changed() {
                        cmds.push(Command::SetEq(id, band, ch.eq[b]));
                    }
                    // Kill accanto alla manopola: un clic spegne/riaccende la banda.
                    let kill = egui::Button::new(RichText::new("KILL").size(9.0)).selected(ch.kill[b]).min_size(vec2(36.0, 22.0));
                    if ui.add(kill).clicked() {
                        ch.kill[b] = !ch.kill[b];
                        cmds.push(Command::SetEqKill(id, band, ch.kill[b]));
                    }
                });
            }

            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.spacing_mut().slider_width = fader_h;
                widgets::vu_meter(ui, ch.vu, fader_h);
                let fader = egui::Slider::new(&mut ch.fader, 0.0..=1.0).vertical().show_value(false);
                if ui.add_sized(vec2(30.0, fader_h), fader).changed() {
                    cmds.push(Command::SetFader(id, ch.fader));
                }
            });

            // Pre-ascolto in cuffia (PFL) del canale.
            if ui.add(egui::Button::new("🎧 CUE").selected(ch.pfl).min_size(vec2(56.0, 18.0))).clicked() {
                ch.pfl = !ch.pfl;
                cmds.push(Command::SetHeadphoneCue(id, ch.pfl));
            }
            // Assegnazione al crossfader: A / THRU / B
            let mut side = ch.xf_side;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (s, l) in [(XfSide::A, "A"), (XfSide::Thru, "T"), (XfSide::B, "B")] {
                    if ui.selectable_label(side == s, l).clicked() {
                        side = s;
                    }
                }
            });
            if side != ch.xf_side {
                ch.xf_side = side;
                cmds.push(Command::SetXfSide(id, side));
            }
            for c in cmds {
                app.send(c);
            }
        });
    });
}

fn master_strip(app: &mut PulseDeckApp, ui: &mut egui::Ui, fader_h: f32) {
    ui.vertical_centered(|ui| {
        ui.set_width(100.0);
        ui.label(RichText::new("MASTER").strong().color(theme::TEXT_DIM));
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.spacing_mut().slider_width = fader_h;
            widgets::vu_meter(ui, app.master_vu[0], fader_h);
            widgets::vu_meter(ui, app.master_vu[1], fader_h);
            let resp = ui.add_sized(vec2(30.0, fader_h), egui::Slider::new(&mut app.settings.master_volume, 0.0..=1.5).vertical().show_value(false));
            if resp.changed() {
                let v = app.settings.master_volume;
                app.send(Command::SetMasterVolume(v));
            }
        });
        ui.label(RichText::new(format!("{:+.1} dB", 20.0 * app.settings.master_volume.max(1e-4).log10())).monospace());
        ui.add_space(4.0);
        let lim = egui::Button::new("LIMITER").selected(app.settings.limiter);
        if ui.add(lim).on_hover_text("Limiter sul master: impedisce la saturazione").clicked() {
            app.settings.limiter = !app.settings.limiter;
            let on = app.settings.limiter;
            app.send(Command::SetLimiter(on));
        }
        ui.add_space(4.0);
        ui.label(RichText::new("CUFFIA").color(theme::TEXT_DIM).size(11.0));
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            if knob(ui, &mut app.settings.cue_mix, 0.0, "CUE/MST", theme::ACCENT).changed() {
                let v = app.settings.cue_mix;
                app.send(Command::SetCueMix(v));
            }
            if knob(ui, &mut app.settings.headphone_volume, 0.8, "VOL", theme::ACCENT).changed() {
                let v = app.settings.headphone_volume;
                app.send(Command::SetHeadphoneVolume(v));
            }
        });
        // Spia del limiter: si accende quando sta riducendo il volume.
        let gr = app.limiter_vu;
        let color = if gr > 0.25 { theme::CLIP } else if gr > 0.02 { theme::WARN } else { theme::TRACK_BG };
        let (r, _) = ui.allocate_exact_size(vec2(60.0, 6.0), egui::Sense::hover());
        ui.painter().rect_filled(r, 2.0, color);
    });
}

pub fn crossfader_row(app: &mut PulseDeckApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label("A");
        let w = (ui.available_width() - 110.0).max(100.0);
        ui.spacing_mut().slider_width = w;
        let resp = ui.add_sized(vec2(w, 20.0), egui::Slider::new(&mut app.crossfader, -1.0..=1.0).show_value(false));
        // Posizione ricordata per il test di layout.
        ui.data_mut(|d| d.insert_temp(egui::Id::unique("crossfader_rect"), resp.rect));
        if resp.double_clicked() {
            app.crossfader = 0.0;
        }
        if resp.changed() || resp.double_clicked() {
            let x = app.crossfader;
            app.send(Command::SetCrossfader(x));
        }
        ui.label("B");
        let mut curve = if app.settings.xf_curve_cut { XfCurve::Cut } else { XfCurve::Smooth };
        egui::ComboBox::from_id_salt("xfcurve").width(70.0).selected_text(match curve {
            XfCurve::Smooth => "Smooth",
            XfCurve::Cut => "Cut",
        }).show_ui(ui, |ui| {
            ui.selectable_value(&mut curve, XfCurve::Smooth, "Smooth");
            ui.selectable_value(&mut curve, XfCurve::Cut, "Cut");
        });
        if (curve == XfCurve::Cut) != app.settings.xf_curve_cut {
            app.settings.xf_curve_cut = curve == XfCurve::Cut;
            app.send(Command::SetXfCurve(curve));
        }
    });
}
