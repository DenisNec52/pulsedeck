
use eframe::egui::{self, Color32, Rect, Sense, Stroke, pos2, vec2};
use pd_core::Waveform;

/// Un segnaposto sulla waveform (cue, hot cue).
pub struct Marker {
    pub time: f64,
    pub color: Color32,
    pub label: &'static str,
}

pub const LOW: Color32 = Color32::from_rgb(255, 61, 110);
pub const MID: Color32 = Color32::from_rgb(255, 176, 59);
pub const HIGH: Color32 = Color32::from_rgb(59, 232, 255);

#[allow(clippy::too_many_arguments)] // widget immediate-mode: i parametri sono lo stato da disegnare
pub fn scrolling(
    ui: &mut egui::Ui,
    wf: &Waveform,
    position: f64,
    window_secs: f64,
    bpm: f32,
    first_beat: f64,
    markers: &[Marker],
    loop_region: Option<(f64, f64)>,
    height: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(10, 12, 18));

    if let Some((start, end)) = loop_region {
        let x_start = rect.center().x + ((start - position) / window_secs) as f32 * rect.width();
        let x_end = rect.center().x + ((end - position) / window_secs) as f32 * rect.width();
        painter.rect_filled(
            Rect::from_two_pos(pos2(x_start, rect.top()), pos2(x_end, rect.bottom())),
            4.0,
            Color32::from_rgba_unmultiplied(170, 255, 80, 40),
        );
    }

    let half = rect.height() / 2.0;
    let cy = rect.center().y;

    let mut x = rect.left();
    while x < rect.right() {
        let t = position + ((x - rect.center().x) / rect.width()) as f64 * window_secs;
        if t < 0.0 {
            x += 1.0;
            continue;
        }
        let idx = (t * wf.points_per_sec as f64) as usize;
        if idx >= wf.low.len() {
            x += 1.0;
            continue;
        }

        let draw_line = |h: f32, color: Color32| {
            painter.line_segment([pos2(x, cy - h), pos2(x, cy + h)], Stroke::new(1.0, color));
        };

        draw_line(wf.high[idx] * half * 0.6, HIGH);
        draw_line(wf.mid[idx] * half * 0.8, MID);
        draw_line(wf.low[idx] * half, LOW);

        x += 1.0;
    }

    if bpm > 0.0 {
        let beat = 60.0 / bpm as f64;
        let t_left = position + ((rect.left() - rect.center().x) / rect.width()) as f64 * window_secs;
        let t_right = position + ((rect.right() - rect.center().x) / rect.width()) as f64 * window_secs;
        let k0 = ((t_left - first_beat) / beat).floor() as i64;

        let mut k = k0;
        while t_left + k as f64 * beat <= t_right {
            let tk = first_beat + k as f64 * beat;
            let x = rect.center().x + ((tk - position) / window_secs) as f32 * rect.width();
            let color = if k.rem_euclid(4) == 0 {
                Color32::from_rgba_unmultiplied(255, 255, 255, 110)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 40)
            };
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, color));
            k += 1;
        }
    }

    for m in markers {
        let x = rect.center().x + ((m.time - position) / window_secs) as f32 * rect.width();
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(2.0, m.color));
        painter.text(pos2(x + 3.0, rect.top() + 2.0), egui::Align2::LEFT_TOP, m.label, egui::FontId::monospace(10.0), m.color);
    }

    painter.line_segment([pos2(rect.center().x, rect.top()), pos2(rect.center().x, rect.bottom())], Stroke::new(2.0, Color32::WHITE));

    response
}

pub fn overview(
    ui: &mut egui::Ui,
    wf: &Waveform,
    duration: f64,
    position: f64,
    markers: &[Marker],
    loop_region: Option<(f64, f64)>,
    height: f32,
) -> Option<f64> {
    if duration <= 0.0 || wf.low.is_empty() {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, Color32::from_rgb(10, 12, 18));
        return None;
    }

    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(10, 12, 18));

    if let Some((start, end)) = loop_region {
        let x_start = rect.left() + (start / duration) as f32 * rect.width();
        let x_end = rect.left() + (end / duration) as f32 * rect.width();
        painter.rect_filled(
            Rect::from_two_pos(pos2(x_start, rect.top()), pos2(x_end, rect.bottom())),
            4.0,
            Color32::from_rgba_unmultiplied(170, 255, 80, 40),
        );
    }

    let half = rect.height() / 2.0;
    let cy = rect.center().y;

    let mut x = rect.left();
    while x < rect.right() {
        let t0 = duration * (x - rect.left()) as f64 / rect.width() as f64;
        let t1 = duration * (x + 1.0 - rect.left()) as f64 / rect.width() as f64;
        let idx0 = (t0 * wf.points_per_sec as f64) as usize;
        let idx1 = (t1 * wf.points_per_sec as f64) as usize;
        let idx1 = idx1.min(wf.low.len());

        let low_max = wf.low[idx0..idx1].iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        let mid_max = wf.mid[idx0..idx1].iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        let high_max = wf.high[idx0..idx1].iter().cloned().fold(f32::NEG_INFINITY, f32::max);

        let draw_line = |h: f32, color: Color32| {
            painter.line_segment([pos2(x, cy - h), pos2(x, cy + h)], Stroke::new(1.0, color));
        };

        draw_line(high_max * half * 0.6, HIGH);
        draw_line(mid_max * half * 0.8, MID);
        draw_line(low_max * half, LOW);

        x += 1.0;
    }

    let playhead_x = rect.left() + (position / duration) as f32 * rect.width();
    painter.rect_filled(Rect::from_two_pos(pos2(rect.left(), rect.top()), pos2(playhead_x, rect.bottom())), 4.0, Color32::from_rgba_unmultiplied(0, 0, 0, 120));

    for m in markers {
        let x = rect.left() + (m.time / duration) as f32 * rect.width();
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(2.0, m.color));
    }

    painter.line_segment([pos2(playhead_x, rect.top()), pos2(playhead_x, rect.bottom())], Stroke::new(2.0, Color32::WHITE));

    if (response.clicked() || response.dragged())
        && let Some(p) = response.interact_pointer_pos()
    {
            return Some(((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64 * duration);
    }

    None
}
