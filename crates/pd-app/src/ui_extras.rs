//! Pannelli secondari: effetti di ogni deck e sampler.

use eframe::egui::{self, RichText, vec2};
use pd_core::{Command, FX_SLOTS, FxKind, SAMPLER_PADS};

use crate::app::PulseDeckApp;
use crate::knob::knob;
use crate::theme;

/// I 3 slot effetto di un deck: tipo, acceso/spento, wet/dry e parametro.
pub fn fx_panel(app: &mut PulseDeckApp, ui: &mut egui::Ui, idx: usize) {
    let id = app.decks[idx].id;
    let mut cmds = Vec::new();
    ui.add_space(6.0);
    egui::Frame::new().fill(theme::BG).corner_radius(8.0).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            for (slot, fx) in app.decks[idx].fx.iter_mut().enumerate() {
                let s = slot as u8;
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width().min(150.0) / 1.0);
                    ui.horizontal(|ui| {
                        let mut kind = fx.kind;
                        egui::ComboBox::from_id_salt(("fx", idx, slot)).width(88.0).selected_text(kind.name()).show_ui(ui, |ui| {
                            for k in FxKind::ALL {
                                ui.selectable_value(&mut kind, k, k.name());
                            }
                        });
                        if kind != fx.kind {
                            fx.kind = kind;
                            cmds.push(Command::SetFx { deck: id, slot: s, kind });
                        }
                        let on = egui::Button::new(RichText::new("ON").strong()).selected(fx.on).min_size(vec2(32.0, 20.0));
                        if ui.add(on).clicked() {
                            fx.on = !fx.on;
                            cmds.push(Command::SetFxOn { deck: id, slot: s, on: fx.on });
                        }
                    });
                    ui.horizontal(|ui| {
                        let color = if fx.on { theme::ACCENT } else { theme::TEXT_DIM };
                        if knob(ui, &mut fx.wet, 0.5, "WET", color).changed() {
                            cmds.push(Command::SetFxWet { deck: id, slot: s, value: fx.wet });
                        }
                        if knob(ui, &mut fx.param, 0.5, param_label(fx.kind), color).changed() {
                            cmds.push(Command::SetFxParam { deck: id, slot: s, value: fx.param });
                        }
                    });
                });
                if slot + 1 < FX_SLOTS {
                    ui.separator();
                }
            }
        });
    });
    for c in cmds {
        app.send(c);
    }
}

/// Etichetta del parametro principale, diversa per ogni effetto.
fn param_label(kind: FxKind) -> &'static str {
    match kind {
        FxKind::Echo => "BEAT",
        FxKind::Reverb => "ROOM",
        FxKind::Flanger => "FDBK",
        FxKind::Phaser => "DEPTH",
        FxKind::Gate => "RATE",
        FxKind::Bitcrusher => "CRUSH",
        FxKind::ResonantFilter => "FREQ",
    }
}

/// Sampler: 8 pad (clic = suona, clic destro = carica un file), volume.
pub fn sampler_panel(app: &mut PulseDeckApp, ui: &mut egui::Ui) {
    ui.add_space(6.0);
    egui::Frame::new().fill(theme::BG).corner_radius(8.0).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("SAMPLER").strong().color(theme::TEXT_DIM));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let resp = ui.add(egui::Slider::new(&mut app.settings.sampler_volume, 0.0..=1.5).show_value(false));
                if resp.changed() {
                    let v = app.settings.sampler_volume;
                    app.send(Command::SetSamplerVolume(v));
                }
                ui.label(RichText::new("vol").color(theme::TEXT_DIM));
            });
        });
        egui::Grid::new("pads").spacing(vec2(4.0, 4.0)).show(ui, |ui| {
            for p in 0..SAMPLER_PADS {
                let name = &app.pad_names[p];
                let short: String = name.chars().take(9).collect();
                let text = RichText::new(format!("{}\n{short}", p + 1)).size(11.0);
                let resp = ui
                    .add(egui::Button::new(text).min_size(vec2(64.0, 40.0)).fill(theme::TRACK_BG))
                    .on_hover_text(format!("{name}\nClic: suona (tasto {}) · Clic destro: carica un file", p + 1));
                if resp.is_pointer_button_down_on() && resp.drag_started_by(egui::PointerButton::Primary) || resp.clicked() {
                    app.send(Command::TriggerPad(p as u8));
                }
                if resp.secondary_clicked() {
                    let ctx = ui.ctx().clone();
                    app.load_pad_dialog(p, &ctx);
                }
                if p % 4 == 3 {
                    ui.end_row();
                }
            }
        });
    });
}
