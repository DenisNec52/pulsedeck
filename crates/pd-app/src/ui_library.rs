//! Pannello libreria: ricerca, playlist, cronologia e tabella brani.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone};
use eframe::egui::{self, Align2, Color32, FontId, Id, Rect, Sense, Stroke, Vec2};
use pd_library::{Library, SortBy, TrackRow};

use crate::library_jobs::{JobMsg, Jobs};

const ACCENT: Color32 = Color32::from_rgb(170, 255, 80);
const TEXT_DIM: Color32 = Color32::from_rgb(140, 150, 170);
const BG: Color32 = Color32::from_rgb(14, 17, 26);
const ERR: Color32 = Color32::from_rgb(255, 90, 90);

const ROW_H: f32 = 22.0;
const SIDEBAR_W: f32 = 160.0;
/// Limite di righe caricate in memoria (la tabella le virtualizza).
const MAX_ROWS: usize = 50_000;

/// Payload del drag & drop di un brano dalla libreria a un deck.
#[derive(Clone, Debug)]
pub struct LibraryDrag {
    pub track_id: i64,
    pub path: PathBuf,
}

pub enum LibraryAction {
    Load { deck: usize, track_id: i64, path: PathBuf },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    All,
    History,
    Playlist(i64),
}

/// Riga già pronta per essere disegnata (caricata dal DB solo quando serve).
struct Row {
    track: TrackRow,
    /// Posizione originale nella playlist (serve a rimuovere la riga giusta
    /// anche se la tabella è filtrata o riordinata).
    pos: usize,
    played_at: Option<i64>,
}

/// Modifiche al DB richieste dalla UI, applicate dopo il disegno
/// (durante il disegno le righe sono prese in prestito).
enum Op {
    Select(i64),
    AddToPlaylist(i64, i64),
    RemoveFromPlaylist(i64, usize),
}

pub struct LibraryPanel {
    jobs: Jobs,
    view: View,
    query: String,
    sort: SortBy,
    ascending: bool,
    /// Vero se l'utente ha scelto un ordinamento (per cronologia/playlist).
    sort_user: bool,
    rows: Vec<Row>,
    playlists: Vec<(i64, String, usize)>,
    total: usize,
    selected: Option<i64>,
    renaming: Option<(i64, String)>,
    dirty: bool,
    /// Aggiornamento "morbido" richiesto dai messaggi di analisi.
    soft_dirty: bool,
    last_reload: Instant,
    scan_progress: Option<(usize, usize)>,
    analysis_progress: Option<(usize, usize)>,
    analysis_restart_pending: bool,
    error: Option<String>,
    status: Option<String>,
}

impl Default for LibraryPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl LibraryPanel {
    pub fn new() -> Self {
        Self {
            jobs: Jobs::new(),
            view: View::All,
            query: String::new(),
            sort: SortBy::Title,
            ascending: true,
            sort_user: false,
            rows: Vec::new(),
            playlists: Vec::new(),
            total: 0,
            selected: None,
            renaming: None,
            dirty: true,
            soft_dirty: false,
            last_reload: Instant::now(),
            scan_progress: None,
            analysis_progress: None,
            analysis_restart_pending: false,
            error: None,
            status: None,
        }
    }

    /// Da chiamare quando l'app cambia i dati (es. dopo mark_played o set_analysis fatti altrove).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Disegna il pannello (occupa lo spazio disponibile) e restituisce le azioni per l'app.
    pub fn show(&mut self, ui: &mut egui::Ui, lib: &mut Library, db_path: &Path) -> Vec<LibraryAction> {
        let mut actions = Vec::new();
        let ctx = ui.ctx().clone();

        self.handle_jobs(lib, db_path, &ctx);
        if self.soft_dirty && self.last_reload.elapsed() >= Duration::from_secs(1) {
            self.dirty = true;
        }
        if self.dirty {
            self.reload(lib);
        } else if self.soft_dirty {
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        self.top_bar(ui, lib, db_path, &ctx);
        if let Some(e) = &self.error {
            ui.colored_label(ERR, format!("Errore: {e}"));
        } else if let Some(s) = &self.status {
            ui.colored_label(TEXT_DIM, s);
        }
        ui.add_space(4.0);

        let avail = ui.available_size();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(SIDEBAR_W, avail.y),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| self.sidebar(ui, lib),
            );
            ui.separator();
            let w = ui.available_width();
            ui.allocate_ui_with_layout(
                Vec2::new(w, avail.y),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| self.table(ui, lib, &mut actions),
            );
        });

        // Anteprima accanto al puntatore durante il trascinamento.
        if egui::DragAndDrop::has_payload_of_type::<LibraryDrag>(&ctx)
            && let (Some(p), Some(pos)) = (egui::DragAndDrop::payload::<LibraryDrag>(&ctx), ctx.pointer_interact_pos()) {
                let name = self
                    .rows
                    .iter()
                    .find(|r| r.track.id == p.track_id)
                    .map(|r| r.track.title.clone())
                    .unwrap_or_default();
                let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("pd_lib_drag")));
                let galley = painter.layout_no_wrap(name, FontId::proportional(13.0), Color32::WHITE);
                let rect = Rect::from_min_size(pos + Vec2::new(12.0, 8.0), galley.size() + Vec2::new(12.0, 6.0));
                painter.rect_filled(rect, 4.0, BG);
                painter.rect_stroke(rect, 4.0, Stroke::new(1.0, ACCENT), egui::StrokeKind::Inside);
                painter.galley(rect.min + Vec2::new(6.0, 3.0), galley, Color32::WHITE);
            }
        actions
    }

    // ---------------------------------------------------------------- job

    fn handle_jobs(&mut self, lib: &Library, db_path: &Path, ctx: &egui::Context) {
        for m in self.jobs.poll() {
            match m {
                JobMsg::ScanProgress { done, total } => self.scan_progress = Some((done, total)),
                JobMsg::ScanDone(res) => {
                    self.scan_progress = None;
                    self.dirty = true;
                    match res {
                        Ok(r) => {
                            self.status = Some(format!(
                                "Scansione: {} trovati, {} nuovi, {} aggiornati, {} falliti",
                                r.found, r.added, r.updated, r.failed
                            ));
                            // Dopo "Annulla" l'analisi non deve partire da sola.
                            self.analysis_restart_pending = !self.jobs.scan_cancelled();
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                JobMsg::AnalysisProgress { done, total } => self.analysis_progress = Some((done, total)),
                JobMsg::Analyzed { .. } => self.soft_dirty = true,
                JobMsg::AnalysisDone => {
                    self.analysis_progress = None;
                    self.dirty = true;
                }
            }
        }
        // Fuori dal ciclo: AnalysisDone arriva un attimo prima che il thread risulti fermo,
        // quindi si riprova a ogni fotogramma finché non è libero.
        if take_analysis_restart(&mut self.analysis_restart_pending, self.jobs.is_analyzing()) {
            self.start_analysis_of_unanalyzed(lib, db_path, ctx);
        }
    }

    fn start_analysis_of_unanalyzed(&mut self, lib: &Library, db_path: &Path, ctx: &egui::Context) {
        match lib.unanalyzed(10_000) {
            Ok(v) => {
                let tracks = v.into_iter().map(|t| (t.id, t.path)).collect();
                self.jobs.start_analysis(db_path.to_path_buf(), tracks, ctx.clone());
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    // ---------------------------------------------------------------- dati

    /// Ricarica righe, playlist e conteggio dal DB. Chiamata solo quando
    /// qualcosa cambia (mai a ogni frame).
    fn reload(&mut self, lib: &Library) {
        self.dirty = false;
        self.soft_dirty = false;
        self.last_reload = Instant::now();
        let mut err = None;

        match lib.playlists() {
            Ok(p) => {
                // La vista su una playlist cancellata torna a "Tutti".
                if let View::Playlist(id) = self.view
                    && !p.iter().any(|x| x.0 == id) {
                        self.view = View::All;
                    }
                self.playlists = p;
            }
            Err(e) => err = Some(e.to_string()),
        }
        match lib.count() {
            Ok(n) => self.total = n,
            Err(e) => err = Some(e.to_string()),
        }

        let rows: Result<Vec<Row>, String> = match self.view {
            View::All => lib
                .search(&self.query, self.sort, self.ascending, MAX_ROWS)
                .map(|v| v.into_iter().enumerate().map(|(pos, track)| Row { track, pos, played_at: None }).collect())
                .map_err(|e| e.to_string()),
            View::History => lib
                .history(2000)
                .map(|v| {
                    v.into_iter()
                        .enumerate()
                        .map(|(pos, (track, t))| Row { track, pos, played_at: Some(t) })
                        .collect()
                })
                .map_err(|e| e.to_string()),
            View::Playlist(id) => lib
                .playlist_tracks(id)
                .map(|v| v.into_iter().enumerate().map(|(pos, track)| Row { track, pos, played_at: None }).collect())
                .map_err(|e| e.to_string()),
        };
        match rows {
            Ok(mut rows) => {
                if self.view != View::All {
                    self.filter_and_sort_local(&mut rows);
                }
                self.rows = rows;
            }
            Err(e) => err = Some(e),
        }
        self.error = err;
    }

    /// Cronologia e playlist non passano da `search`: filtro e ordino qui.
    fn filter_and_sort_local(&self, rows: &mut Vec<Row>) {
        let words: Vec<String> = self.query.split_whitespace().map(|w| w.to_lowercase()).collect();
        if !words.is_empty() {
            rows.retain(|r| {
                let t = &r.track;
                let hay = format!(
                    "{} {} {} {} {} {}",
                    t.title,
                    t.artist,
                    t.album,
                    t.genre,
                    t.key.as_deref().unwrap_or(""),
                    t.bpm.round()
                )
                .to_lowercase();
                words.iter().all(|w| hay.contains(w))
            });
        }
        if self.sort_user {
            use std::cmp::Ordering;
            let s = self.sort;
            rows.sort_by(|a, b| {
                let (x, y) = (&a.track, &b.track);
                let o = match s {
                    SortBy::Title => x.title.to_lowercase().cmp(&y.title.to_lowercase()),
                    SortBy::Artist => x.artist.to_lowercase().cmp(&y.artist.to_lowercase()),
                    SortBy::Bpm => x.bpm.partial_cmp(&y.bpm).unwrap_or(Ordering::Equal),
                    SortBy::Key => x.key.cmp(&y.key),
                    SortBy::Duration => x.duration.partial_cmp(&y.duration).unwrap_or(Ordering::Equal),
                    SortBy::Added => x.added_at.cmp(&y.added_at),
                    SortBy::PlayCount => x.play_count.cmp(&y.play_count),
                };
                if self.ascending { o } else { o.reverse() }
            });
        }
    }

    // ---------------------------------------------------------------- UI

    fn top_bar(&mut self, ui: &mut egui::Ui, lib: &Library, db_path: &Path, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            let busy = self.jobs.is_scanning() || self.jobs.is_analyzing();
            if ui.add_enabled(!self.jobs.is_scanning(), egui::Button::new("＋ Cartella…")).clicked()
                && let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    self.error = None;
                    self.jobs.start_scan(db_path.to_path_buf(), folder, ctx.clone());
                }
            if ui.add_enabled(!self.jobs.is_analyzing(), egui::Button::new("Analizza")).clicked() {
                self.start_analysis_of_unanalyzed(lib, db_path, ctx);
            }
            if let Some((d, t)) = self.scan_progress.filter(|_| self.jobs.is_scanning()) {
                Self::progress(ui, "Scansione", d, t);
            }
            if let Some((d, t)) = self.analysis_progress.filter(|_| self.jobs.is_analyzing()) {
                Self::progress(ui, "Analisi", d, t);
            }
            if busy && ui.button("Annulla").clicked() {
                self.jobs.cancel();
                self.analysis_restart_pending = false;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.colored_label(TEXT_DIM, format!("{} brani", self.total));
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("Cerca titolo, artista, BPM, key…")
                        .desired_width(220.0),
                );
                // Ricerca istantanea: a ogni modifica si ricarica.
                if r.changed() {
                    self.dirty = true;
                }
            });
        });
    }

    fn progress(ui: &mut egui::Ui, label: &str, done: usize, total: usize) {
        let frac = if total == 0 { 0.0 } else { done as f32 / total as f32 };
        ui.add(
            egui::ProgressBar::new(frac)
                .desired_width(180.0)
                .fill(ACCENT)
                .text(format!("{label} {done}/{total}")),
        );
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, lib: &mut Library) {
        let mut view = self.view;
        if ui.selectable_label(view == View::All, "Tutti i brani").clicked() {
            view = View::All;
        }
        if ui.selectable_label(view == View::History, "Cronologia").clicked() {
            view = View::History;
        }
        ui.add_space(6.0);
        ui.colored_label(TEXT_DIM, "PLAYLIST");

        let mut rename_commit: Option<(i64, String)> = None;
        let mut delete: Option<i64> = None;
        let mut start_rename: Option<(i64, String)> = None;
        egui::ScrollArea::vertical().id_salt("pd_lib_playlists").max_height(ui.available_height() - 34.0).show(ui, |ui| {
            for (id, name, n) in &self.playlists {
                if let Some((rid, text)) = self.renaming.as_mut().filter(|(rid, _)| rid == id) {
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(SIDEBAR_W - 10.0));
                    r.request_focus();
                    if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        rename_commit = Some((*rid, text.clone()));
                    } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        rename_commit = Some((*rid, name.clone()));
                    }
                    continue;
                }
                let r = ui.selectable_label(view == View::Playlist(*id), format!("{name}  ({n})"));
                if r.clicked() {
                    view = View::Playlist(*id);
                }
                r.context_menu(|ui| {
                    if ui.button("Rinomina").clicked() {
                        start_rename = Some((*id, name.clone()));
                        ui.close();
                    }
                    if ui.button("Elimina").clicked() {
                        delete = Some(*id);
                        ui.close();
                    }
                });
            }
        });
        if ui.button("＋ Playlist").clicked() {
            let name = format!("Nuova playlist {}", self.playlists.len() + 1);
            match lib.create_playlist(&name) {
                Ok(id) => {
                    view = View::Playlist(id);
                    self.dirty = true;
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }

        if let Some(s) = start_rename {
            self.renaming = Some(s);
        }
        if let Some((id, name)) = rename_commit {
            self.renaming = None;
            let name = name.trim();
            if !name.is_empty()
                && let Err(e) = lib.rename_playlist(id, name) {
                    self.error = Some(e.to_string());
                }
            self.dirty = true;
        }
        if let Some(id) = delete {
            if let Err(e) = lib.delete_playlist(id) {
                self.error = Some(e.to_string());
            }
            if view == View::Playlist(id) {
                view = View::All;
            }
            self.dirty = true;
        }
        if view != self.view {
            self.view = view;
            self.sort_user = false;
            if view == View::All {
                self.sort = SortBy::Title;
                self.ascending = true;
            }
            self.dirty = true;
        }
    }

    fn table(&mut self, ui: &mut egui::Ui, lib: &mut Library, actions: &mut Vec<LibraryAction>) {
        let history = self.view == View::History;
        let in_playlist = if let View::Playlist(id) = self.view { Some(id) } else { None };
        let width = ui.available_width();
        let btn_w = 2.0 * 24.0 + 4.0;
        // Colonne fisse a destra, Titolo e Artista si dividono il resto.
        let (w_bpm, w_key, w_dur, w_cnt) = (50.0, 44.0, 52.0, 56.0);
        let fixed = w_bpm + w_key + w_dur + w_cnt + btn_w + 8.0;
        let w_title = ((width - fixed) * 0.58).max(80.0);
        let w_artist = ((width - fixed) * 0.42).max(60.0);
        let cols: [(&str, f32, Option<SortBy>); 6] = [
            ("Titolo", w_title, Some(SortBy::Title)),
            ("Artista", w_artist, Some(SortBy::Artist)),
            ("BPM", w_bpm, Some(SortBy::Bpm)),
            ("Key", w_key, Some(SortBy::Key)),
            ("Durata", w_dur, Some(SortBy::Duration)),
            (if history { "Ora" } else { "Ascolti" }, w_cnt, if history { None } else { Some(SortBy::PlayCount) }),
        ];

        // Intestazioni cliccabili
        let (hr, _) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::hover());
        let mut x = hr.min.x;
        for (i, (name, w, sort)) in cols.iter().enumerate() {
            let cell = Rect::from_min_size(egui::pos2(x, hr.min.y), Vec2::new(*w, ROW_H));
            x += w;
            let mut label = name.to_string();
            let active = sort.is_some() && *sort == Some(self.sort) && (self.sort_user || self.view == View::All);
            if active {
                label.push_str(if self.ascending { " ▲" } else { " ▼" });
            }
            let color = if active { ACCENT } else { TEXT_DIM };
            ui.painter().text(
                cell.left_center() + Vec2::new(4.0, 0.0),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(13.0),
                color,
            );
            if let Some(s) = sort {
                let r = ui.interact(cell, Id::unique(("pd_lib_hdr", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                if r.clicked() {
                    if active {
                        self.ascending = !self.ascending;
                    } else {
                        self.sort = *s;
                        self.ascending = true;
                    }
                    self.sort_user = true;
                    self.dirty = true;
                }
            }
        }
        ui.painter().hline(hr.x_range(), hr.max.y, Stroke::new(1.0, Color32::from_rgb(40, 46, 62)));

        // Righe virtualizzate: show_rows costruisce solo quelle visibili,
        // quindi il costo per frame non dipende dal numero di brani.
        let mut ops: Vec<Op> = Vec::new();
        let rows = &self.rows;
        let playlists = &self.playlists;
        let selected = self.selected;
        // Il messaggio va PRIMA della scroll area: dopo di essa non c'è più
        // spazio e il pannello crescerebbe a ogni frame.
        if self.rows.is_empty() {
            ui.colored_label(TEXT_DIM, "Nessun brano. Aggiungi una cartella con “＋ Cartella…”.");
        }
        egui::ScrollArea::vertical().id_salt("pd_lib_rows").auto_shrink([false, false]).show_rows(
            ui,
            ROW_H,
            rows.len(),
            |ui, range| {
                for idx in range {
                    let row = &rows[idx];
                    let t = &row.track;
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width - 12.0, ROW_H), Sense::click_and_drag());
                    let bg = if selected == Some(t.id) {
                        Color32::from_rgb(40, 70, 30)
                    } else if resp.hovered() {
                        Color32::from_rgb(34, 40, 58)
                    } else if idx % 2 == 0 {
                        Color32::from_rgb(20, 24, 36)
                    } else {
                        BG
                    };
                    ui.painter().rect_filled(rect, 0.0, bg);

                    let dur = format_dur(t.duration);
                    let bpm = if t.bpm > 0.0 { format!("{:.1}", t.bpm) } else if t.analyzed { "–".into() } else { "…".to_string() };
                    let last = match (history, row.played_at) {
                        (true, Some(at)) => format_hhmm(at),
                        _ => t.play_count.to_string(),
                    };
                    let key = t.key.clone().unwrap_or_default();
                    let cells = [t.title.as_str(), t.artist.as_str(), &bpm, &key, &dur, &last];
                    let mut cx = rect.min.x;
                    for (c, (text, (_, w, _))) in cells.iter().zip(cols.iter()).enumerate() {
                        let clip = Rect::from_min_size(egui::pos2(cx, rect.min.y), Vec2::new(*w - 4.0, ROW_H));
                        let color = if c == 0 { Color32::WHITE } else { Color32::from_rgb(200, 206, 220) };
                        ui.painter().with_clip_rect(clip).text(
                            clip.left_center() + Vec2::new(4.0, 0.0),
                            Align2::LEFT_CENTER,
                            text,
                            FontId::proportional(13.0),
                            color,
                        );
                        cx += w;
                    }

                    // Pulsanti A/B messi sopra la riga (vincono sul clic della riga).
                    let bx = rect.max.x - btn_w;
                    for (d, label) in ["A", "B"].iter().enumerate() {
                        let br = Rect::from_min_size(egui::pos2(bx + d as f32 * 26.0, rect.min.y + 1.0), Vec2::new(24.0, ROW_H - 2.0));
                        if ui.put(br, egui::Button::new(*label).small()).clicked() {
                            actions.push(LibraryAction::Load { deck: d, track_id: t.id, path: t.path.clone() });
                            ops.push(Op::Select(t.id));
                        }
                    }

                    if resp.clicked() {
                        ops.push(Op::Select(t.id));
                    }
                    if resp.double_clicked() {
                        actions.push(LibraryAction::Load { deck: 0, track_id: t.id, path: t.path.clone() });
                    }
                    resp.dnd_set_drag_payload(LibraryDrag { track_id: t.id, path: t.path.clone() });
                    resp.context_menu(|ui| {
                        if ui.button("Carica su A").clicked() {
                            actions.push(LibraryAction::Load { deck: 0, track_id: t.id, path: t.path.clone() });
                            ui.close();
                        }
                        if ui.button("Carica su B").clicked() {
                            actions.push(LibraryAction::Load { deck: 1, track_id: t.id, path: t.path.clone() });
                            ui.close();
                        }
                        ui.menu_button("Aggiungi a playlist ▸", |ui| {
                            if playlists.is_empty() {
                                ui.colored_label(TEXT_DIM, "Nessuna playlist");
                            }
                            for (pid, name, _) in playlists {
                                if ui.button(name).clicked() {
                                    ops.push(Op::AddToPlaylist(*pid, t.id));
                                    ui.close();
                                }
                            }
                        });
                        if let Some(pid) = in_playlist
                            && ui.button("Rimuovi dalla playlist").clicked() {
                                ops.push(Op::RemoveFromPlaylist(pid, row.pos));
                                ui.close();
                            }
                    });
                }
            },
        );

        for op in ops {
            match op {
                Op::Select(id) => self.selected = Some(id),
                Op::AddToPlaylist(p, t) => {
                    if let Err(e) = lib.add_to_playlist(p, t) {
                        self.error = Some(e.to_string());
                    }
                    self.dirty = true;
                }
                Op::RemoveFromPlaylist(p, pos) => {
                    if let Err(e) = lib.remove_from_playlist(p, pos) {
                        self.error = Some(e.to_string());
                    }
                    self.dirty = true;
                }
            }
        }
    }
}

fn format_dur(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Ora HH:MM nel fuso locale relativo alla data dell'evento.
fn format_hhmm(unix: i64) -> String {
    Local.timestamp_opt(unix, 0).single().map_or_else(|| "--:--".into(), format_hhmm_at)
}

fn format_hhmm_at<Tz: chrono::TimeZone>(at: chrono::DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    at.format("%H:%M").to_string()
}

/// Vero una sola volta, quando c'è un'analisi in coda e nessuna in corso.
fn take_analysis_restart(pending: &mut bool, analyzing: bool) -> bool {
    let restart = *pending && !analyzing;
    if restart {
        *pending = false;
    }
    restart
}

#[cfg(test)]
mod tests {
    use super::{format_hhmm_at, take_analysis_restart};
    use chrono::{FixedOffset, TimeZone, Utc};

    #[test]
    fn ora_evento_formattata_nel_fuso_passato() {
        let zone = FixedOffset::west_opt(4 * 3600).unwrap();
        let at = Utc.with_ymd_and_hms(2024, 11, 3, 6, 15, 0).unwrap().with_timezone(&zone);
        assert_eq!(format_hhmm_at(at), "02:15");
    }

    #[test]
    fn ripartenza_una_volta_sola_e_mai_persa() {
        let mut pending = true;
        // Analisi ancora in corso: la richiesta resta in coda.
        assert!(!take_analysis_restart(&mut pending, true));
        assert!(pending);
        assert!(take_analysis_restart(&mut pending, false));
        assert!(!take_analysis_restart(&mut pending, false));
    }
}
