//! Skin scura originale di PulseDeck: fondo blu-notte, accento "lime pulse".

use eframe::egui::{self, Color32};

pub const BG: Color32 = Color32::from_rgb(14, 17, 26);
pub const PANEL: Color32 = Color32::from_rgb(22, 27, 40);
pub const TRACK_BG: Color32 = Color32::from_rgb(32, 39, 56);
pub const ACCENT: Color32 = Color32::from_rgb(170, 255, 80);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(90, 140, 50);
pub const WARN: Color32 = Color32::from_rgb(255, 170, 60);
pub const CLIP: Color32 = Color32::from_rgb(255, 70, 90);
pub const TEXT_DIM: Color32 = Color32::from_rgb(140, 150, 170);

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = BG;
    visuals.selection.bg_fill = ACCENT_DIM;
    visuals.hyperlink_color = ACCENT;
    visuals.widgets.hovered.bg_stroke.color = ACCENT_DIM;
    ctx.set_visuals_of(egui::Theme::Dark, visuals);
}
