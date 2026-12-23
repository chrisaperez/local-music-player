//! The Duplicate Files screen (`renderDuplicates`, `trashDuplicateFiles`).
//! Files are only ever moved to the Trash, after the user says so, on a job
//! thread.

use egui::{Align2, Color32, FontFamily, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};
use mp_core::Duplicate;
use mp_library::duplicates::{system_trash, trash_duplicates};

use super::tagedit::rescan_when_free;
use crate::actions::Modal;
use crate::fonts::font;
use crate::state::AppState;
use crate::widgets::{self, elided, elided_spaced, put};

const ROW_H: f32 = 32.0;
const HEAD_H: f32 = 34.0;

/// `fmtBytes`.
pub(super) fn fmt_bytes(n: u64) -> String {
    let n = n as f64;
    if n >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB", n / (1024.0 * 1024.0 * 1024.0))
    } else if n >= 1024.0 * 1024.0 {
        format!("{:.1} MB", n / (1024.0 * 1024.0))
    } else {
        format!("{} KB", (n / 1024.0).round())
    }
}

struct Row {
    song: String,
    copy: String,
    size: String,
    kept: String,
}

#[derive(Default)]
pub struct State {
    /// The library the rows were made for.
    rev: Option<u64>,
    sub: String,
    rows: Vec<Row>,
}

impl State {
    fn update(&mut self, app: &AppState) {
        if self.rev == Some(app.revs.library) {
            return;
        }
        self.rev = Some(app.revs.library);
        let duplicates = &app.library.duplicates;
        self.sub = if duplicates.is_empty() {
            "Same song, same artist, same length — only the best copy is kept in your library."
                .into()
        } else {
            format!(
                "{} unused copies · {} reclaimable",
                duplicates.len(),
                fmt_bytes(duplicates.iter().map(|d| d.size).sum())
            )
        };
        self.rows = duplicates
            .iter()
            .map(|d| {
                let mut song = if d.title.is_empty() {
                    d.path
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                } else {
                    d.title.clone()
                };
                if !d.artist.is_empty() {
                    song = format!("{song} — {}", d.artist);
                }
                let mut kept = d.linked_to.display().to_string();
                if app.library.get_by_path(&d.linked_to).is_none() {
                    kept += "  (missing!)";
                }
                Row {
                    song,
                    copy: d.path.display().to_string(),
                    size: fmt_bytes(d.size),
                    kept,
                }
            })
            .collect();
    }
}

/// Asks, then moves the redundant files to the Trash.
fn confirm(app: &mut AppState) {
    let duplicates = app.library.duplicates.clone();
    if duplicates.is_empty() {
        return;
    }
    let bytes = duplicates.iter().map(|d| d.size).sum();
    // The dialog shows six lines.
    app.modal = Some(Modal::Confirm {
        message: format!(
            "Move {} duplicate file(s) ({}) to the Trash?\n\nOnly the redundant files are removed — every song stays in your library, on all of its albums and playlists, and keeps playing from the kept copy. A file is only removed if its kept copy still exists, and you can restore anything from the Trash.",
            duplicates.len(),
            fmt_bytes(bytes)
        ),
        ok: "OK".to_string(),
        action: Box::new(move |app| trash(app, duplicates)),
    });
}

fn trash(app: &mut AppState, duplicates: Vec<Duplicate>) {
    let data_dir = app.data_dir.clone();
    app.spawn_job(move || {
        let result = trash_duplicates(&data_dir, &duplicates, &system_trash);
        move |app: &mut AppState| {
            match result {
                Ok(trashed) => {
                    let skipped = duplicates.len() - trashed.len();
                    let mut message = format!("{} file(s) moved to Trash", trashed.len());
                    if skipped > 0 {
                        message += &format!(" · {skipped} skipped");
                    }
                    app.toast(message);
                }
                Err(error) => app.toast(format!("Could not clean up: {error}")),
            }
            rescan_when_free(app, true, |_| {});
        }
    });
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    state.update(app);
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        widgets::view_head(ui, app, "Duplicate Files", Some(&state.sub), |ui, app| {
            if !state.rows.is_empty()
                && widgets::button(ui, &p, "Move all to Trash…", true).clicked()
            {
                confirm(app);
            }
        });
        if state.rows.is_empty() {
            widgets::empty_state(
                ui,
                &p,
                "No duplicates found",
                "When two files share a title, artist and duration, the smaller copy shows up here.",
            );
            return;
        }
        explain(ui, app);
        table(ui, app, &state.rows);
    });
}

/// `.dup-note`.
fn explain(ui: &mut Ui, app: &AppState) {
    let p = app.theme;
    let text = widgets::paragraph(
        ui,
        "Each of these songs exists as two (or more) files. Every copy keeps its own entry — on its own album, in playlists and in search — but they all play the same kept file. Cleaning up moves only the redundant files to the macOS Trash (recoverable); no song disappears from your library.",
        font(400, 13.0),
        p.dim,
        ui.available_width() - 30.0,
        19.5,
        12,
    );
    let height = text.size().y + 26.0;
    let area = widgets::take(ui, height + 18.0);
    let rect = Rect::from_min_size(area.min, vec2(area.width(), height));
    widgets::bordered(
        ui.painter(),
        rect,
        p.corner(10.0),
        p.panel,
        Stroke::new(1.0, p.border),
    );
    put(
        ui.painter(),
        rect.min + vec2(15.0, 13.0),
        Align2::LEFT_TOP,
        text,
    );
}

fn mono(text: &str) -> FontId {
    // The monospaced font has no fallbacks for other scripts.
    if text.is_ascii() {
        FontId::new(11.5, FontFamily::Monospace)
    } else {
        font(400, 11.5)
    }
}

fn cell(ui: &Ui, rect: Rect, column: usize, text: &str, font: FontId, color: Color32) {
    let width = rect.width() / 4.0;
    let x = rect.left() + column as f32 * width + 12.0;
    let galley = elided(ui, text, font, color, width - 24.0);
    put(
        ui.painter(),
        pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        galley,
    );
}

/// `.dup-table`: four equal columns under a header that stays in sight.
fn table(ui: &mut Ui, app: &AppState, rows: &[Row]) {
    let p = app.theme;
    let area = widgets::take(ui, HEAD_H + rows.len() as f32 * ROW_H);
    let clip = ui.clip_rect();
    let head_top = area.top().max(clip.top());
    let body_top = area.top() + HEAD_H;
    for i in widgets::visible_rows(clip, body_top, ROW_H, rows.len()) {
        let rect = Rect::from_min_size(
            pos2(area.left(), body_top + i as f32 * ROW_H),
            vec2(area.width(), ROW_H),
        );
        if ui
            .interact(rect, ui.scope_id().with(("duplicate", i)), Sense::hover())
            .contains_pointer()
        {
            ui.painter().rect_filled(rect, 0.0, p.row_hover);
        }
        let row = &rows[i];
        cell(ui, rect, 0, &row.song, font(600, 13.0), p.dim);
        cell(ui, rect, 1, &row.copy, mono(&row.copy), p.faint);
        cell(ui, rect, 2, &row.size, font(400, 13.0), p.dim);
        cell(ui, rect, 3, &row.kept, mono(&row.kept), p.faint);
    }
    let head = Rect::from_min_size(pos2(area.left(), head_top), vec2(area.width(), HEAD_H));
    let window = ui.ctx().content_rect();
    p.fill_bg(ui.painter(), head, window);
    for (i, label) in ["SONG", "UNUSED COPY", "SIZE", "KEPT COPY"]
        .into_iter()
        .enumerate()
    {
        let x = head.left() + i as f32 * head.width() / 4.0 + 12.0;
        let galley = elided_spaced(ui, label, font(600, 11.5), p.faint, head.width() / 4.0, 0.5);
        put(
            ui.painter(),
            pos2(x, head.top() + 17.0),
            Align2::LEFT_CENTER,
            galley,
        );
    }
    ui.painter().hline(
        head.x_range(),
        head.bottom() - 0.5,
        Stroke::new(1.0, p.border),
    );
}
