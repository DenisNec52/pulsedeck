
use eframe::egui::{self, Color32, Sense, Stroke, pos2, vec2};

/// Un widget di rotore.
///
/// # Argomenti
///
/// * `ui` - Il contesto UI di egui.
/// * `value` - Il valore modificabile del rotore, nell'intervallo 0.0..=1.0.
/// * `default` - Il valore di default del rotore.
/// * `label` - Il testo del'etichetta sotto il rotore.
/// * `color` - Il colore dell'arco del valore.
///
/// # Restituisce
///
/// La risposta egui del rotore.
pub fn knob(ui: &mut egui::Ui, value: &mut f32, default: f32, label: &str, color: egui::Color32) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(48.0, 62.0), Sense::click_and_drag());

    if response.double_clicked() {
        *value = default;
        response.mark_changed();
    }

    let old = *value;

    if response.hovered() {
        let delta = ui.input(|i| i.smooth_scroll_delta.y);
        if delta != 0.0 {
            *value += delta * 0.001;
            *value = value.clamp(0.0, 1.0);
        }
    }

    if response.dragged() {
        let delta = response.drag_delta().y;
        let factor = if ui.input(|i| i.modifiers.shift) { 0.001 } else { 0.005 };
        *value -= delta * factor;
        *value = value.clamp(0.0, 1.0);
    }

    if *value != old {
        response.mark_changed();
    }

    let painter = ui.painter();
    let center = pos2(rect.center().x, rect.top() + 24.0);
    let radius = 18.0;

    // Cerchio di sfondo
    painter.circle_filled(center, radius, Color32::from_rgb(32, 39, 56));

    // Traccia dell'arco
    for i in 0..40 {
        let angle = (-135.0 + i as f32 * 7.5).to_radians();
        let p1 = pos2(center.x + 20.0 * angle.sin(), center.y - 20.0 * angle.cos());
        let p2 = pos2(center.x + 20.0 * (angle + 7.5_f32.to_radians()).sin(), center.y - 20.0 * (angle + 7.5_f32.to_radians()).cos());
        painter.line_segment([p1, p2], Stroke::new(3.0, Color32::from_rgb(55, 64, 86)));
    }

    // Arco del valore
    let default_angle = (-135.0 + 270.0 * default).to_radians();
    let value_angle = (-135.0 + 270.0 * *value).to_radians();
    for i in 0..40 {
        let angle = default_angle + (value_angle - default_angle) * (i as f32 / 40.0);
        let p1 = pos2(center.x + 20.0 * angle.sin(), center.y - 20.0 * angle.cos());
        let p2 = pos2(center.x + 20.0 * (angle + 7.5_f32.to_radians()).sin(), center.y - 20.0 * (angle + 7.5_f32.to_radians()).cos());
        painter.line_segment([p1, p2], Stroke::new(3.0, color));
    }

    // Puntatore
    let pointer_angle = (-135.0 + 270.0 * *value).to_radians();
    let pointer_end = pos2(center.x + 14.0 * pointer_angle.sin(), center.y - 14.0 * pointer_angle.cos());
    painter.line_segment([center, pointer_end], Stroke::new(2.5, Color32::WHITE));

    // Etichetta
    painter.text(pos2(rect.center().x, rect.bottom() - 6.0), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(11.0), Color32::from_rgb(140, 150, 170));

    response = response.on_hover_text(format!("{label}: {:.0}%", *value * 100.0));

    response
}
