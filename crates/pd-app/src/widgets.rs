//! Widget disegnati a mano: barra di avanzamento cliccabile e VU meter.

use eframe::egui::{self, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::theme;

/// Barra di avanzamento. Restituisce `Some(frazione 0..1)` quando l'utente
/// rilascia il mouse (clic o fine trascinamento): solo allora facciamo il seek,
/// così non inondiamo il motore di comandi durante il trascinamento.
/// `preview` tiene la posizione "fantasma" mentre si trascina.
pub fn seek_bar(ui: &mut egui::Ui, fraction: f32, preview: &mut Option<f32>) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click_and_drag());
    let to_frac = |x: f32| ((x - rect.left()) / rect.width()).clamp(0.0, 1.0);

    let mut result = None;
    if let Some(p) = resp.interact_pointer_pos() {
        *preview = Some(to_frac(p.x));
    }
    if (resp.drag_stopped() || resp.clicked())
        && let Some(f) = preview.take()
    {
        result = Some(f);
    }

    let shown = preview.unwrap_or(fraction).clamp(0.0, 1.0);
    let p = ui.painter();
    p.rect_filled(rect, 4.0, theme::TRACK_BG);
    let filled = Rect::from_min_max(rect.min, pos2(rect.left() + rect.width() * shown, rect.bottom()));
    p.rect_filled(filled, 4.0, theme::ACCENT_DIM);
    let x = rect.left() + rect.width() * shown;
    p.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(2.0, theme::ACCENT));
    if resp.hovered() {
        p.rect_stroke(rect, 4.0, Stroke::new(1.0, theme::ACCENT_DIM), StrokeKind::Inside);
    }
    result
}

/// VU meter verticale con caduta lenta (ballistica): `level` viene già
/// smussato dal chiamante, qui si disegna solo.
pub fn vu_meter(ui: &mut egui::Ui, level: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, height), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 2.0, theme::BG);
    // Scala in dB: -48 dB in fondo, 0 dB in cima. L'orecchio percepisce il
    // volume in modo logaritmico, quindi una scala lineare sembrerebbe "ferma".
    let db = 20.0 * level.max(1e-5).log10();
    let norm = ((db + 48.0) / 48.0).clamp(0.0, 1.0);
    let segments = 24;
    for i in 0..segments {
        let f0 = i as f32 / segments as f32;
        if f0 >= norm {
            break;
        }
        let color: Color32 = if f0 > 0.92 {
            theme::CLIP
        } else if f0 > 0.75 {
            theme::WARN
        } else {
            theme::ACCENT
        };
        let h = rect.height() / segments as f32;
        let y = rect.bottom() - (i as f32 + 1.0) * h;
        p.rect_filled(Rect::from_min_size(pos2(rect.left() + 1.0, y + 1.0), vec2(rect.width() - 2.0, h - 2.0)), 1.0, color);
    }
}

pub fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0);
    format!("{:02}:{:04.1}", (s / 60.0) as u32, s % 60.0)
}
