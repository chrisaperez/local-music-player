//! The Spotify Import screen (`renderSpotImport`, `importSpotifyCSVs`). The
//! files are read and matched on a job thread; dropped files arrive in
//! `app.pending_csv`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Align, Align2, Color32, CursorIcon, Layout, Rect, Sense, Shape, Stroke, Ui, UiBuilder, pos2,
    vec2,
};
use mp_core::spotify::{self, CsvFile, ImportReport};
use mp_core::store::{Playlist, Refs};
use mp_core::{Clock, SystemClock, SystemRandom};

use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::widgets::{self, elided, link, put};

const CARD_W: f32 = 540.0;
const RESULTS_W: f32 = 620.0;
const MISSING_ROW: f32 = 18.0;

#[derive(Default)]
pub struct State {
    /// The last import's report, set by its job.
    report: Arc<Mutex<Option<ImportReport>>>,
    /// The results whose list of missing songs is open.
    open: HashSet<usize>,
}

/// Adds what an import made of `before` to the playlists as they are now.
fn merge(playlists: &mut Vec<Playlist>, before: &[Playlist], after: Vec<Playlist>) {
    for list in after {
        let old = before.iter().find(|p| p.id == list.id);
        match old {
            None => playlists.push(list),
            // Only Missing Songs gains anything.
            Some(old) if list.is_missing_songs() => {
                let known: HashSet<&str> = old
                    .missing
                    .iter()
                    .flatten()
                    .map(|m| m.id.as_str())
                    .collect();
                let new: Vec<_> = list
                    .missing
                    .iter()
                    .flatten()
                    .filter(|m| !known.contains(m.id.as_str()))
                    .cloned()
                    .collect();
                if new.is_empty() {
                    continue;
                }
                match playlists.iter_mut().find(|p| p.id == list.id) {
                    Some(now) => now.missing.get_or_insert_default().extend(new),
                    None => playlists.push(list),
                }
            }
            Some(_) => {}
        }
    }
}

fn import(app: &mut AppState, state: &State, paths: Vec<PathBuf>) {
    let library = app.library.clone();
    let aliases = app.settings.path_aliases.clone();
    let before = app.playlists.clone();
    let slot = state.report.clone();
    app.spawn_job(move || {
        let files: Vec<CsvFile> = paths
            .iter()
            .map(|path| CsvFile {
                name: path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                // An unreadable file is reported like an empty one.
                text: std::fs::read(path)
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default(),
            })
            .collect();
        let mut after = before.clone();
        let refs = Refs {
            library: &library,
            path_aliases: &aliases,
        };
        let report = spotify::import(
            &files,
            &mut after,
            &refs,
            SystemClock.now_ms(),
            &mut SystemRandom,
        );
        move |app: &mut AppState| {
            merge(&mut app.playlists, &before, after);
            app.save_playlists();
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(report);
        }
    });
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    // Matching needs the library.
    if !app.pending_csv.is_empty() && app.loaded {
        let paths = std::mem::take(&mut app.pending_csv);
        state.open.clear();
        import(app, state, paths);
    }
    let report = state.report.clone();
    let open = &mut state.open;
    widgets::page(ui, app, |ui, app| {
        widgets::view_head(
            ui,
            app,
            "Import from Spotify",
            Some("Recreate your Spotify playlists from songs you already have."),
            |_, _| {},
        );
        how_to(ui, app);
        let report = report.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(report) = report.as_ref() {
            results(ui, app, report, open);
        }
    });
}

/// The steps, with the key words in bold.
fn steps(ui: &Ui, app: &AppState, width: f32) -> Arc<egui::Galley> {
    let p = app.theme;
    let mut job = LayoutJob {
        wrap: TextWrapping {
            max_width: width,
            ..TextWrapping::default()
        },
        ..LayoutJob::default()
    };
    let parts = [
        "1. Go to ",
        "exportify.net",
        ", sign in with Spotify, and export each playlist (or “Export All”) as ",
        "CSV",
        ".\n2. Click below and choose the downloaded ",
        ".csv",
        " files (or drag them onto the window).\n3. Each becomes a playlist here, matched to your library by title + artist. Songs you don’t have are listed as missing.",
    ];
    for (i, part) in parts.into_iter().enumerate() {
        let bold = i % 2 == 1;
        let (weight, color) = if bold { (700, p.text) } else { (400, p.dim) };
        let mut format = TextFormat::simple(font(weight, 13.5), color);
        format.line_height = Some(23.0);
        job.append(part, 0.0, format);
    }
    ui.painter().layout_job(job)
}

/// `.sync-card`.
fn how_to(ui: &mut Ui, app: &mut AppState) {
    let p = app.theme;
    let width = ui.available_width().min(CARD_W);
    let inner = width - 46.0;
    let text = steps(ui, app, inner);
    // Border, padding, title, steps, button.
    let height = 42.0 + 20.0 + 8.0 + text.size().y + 14.0 + 38.0;
    let area = widgets::take(ui, height);
    let rect = Rect::from_min_size(area.min, vec2(width, height));
    widgets::bordered(
        ui.painter(),
        rect,
        p.corner(14.0),
        p.panel,
        Stroke::new(1.0, p.border),
    );
    let x = rect.left() + 23.0;
    let title = elided(ui, "How it works", font(700, 15.0), p.text, inner);
    put(
        ui.painter(),
        pos2(x, rect.top() + 31.0),
        Align2::LEFT_CENTER,
        title,
    );
    let y = put(
        ui.painter(),
        pos2(x, rect.top() + 49.0),
        Align2::LEFT_TOP,
        text,
    )
    .bottom();
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt("choose-csv")
            .max_rect(Rect::from_min_size(pos2(x, y + 14.0), vec2(inner, 38.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    if widgets::button(&mut child, &p, "Choose CSV files…", true).clicked() {
        app.pick_files(
            "Choose Spotify playlist CSV files (from Exportify)",
            &["csv"],
            |app, files| app.pending_csv = files,
        );
    }
}

/// One line of text at `left_center`; returns where it ends.
fn say(ui: &Ui, at: egui::Pos2, text: &str, weight: u16, size: f32, color: Color32, w: f32) -> f32 {
    let galley = elided(ui, text, font(weight, size), color, w);
    put(ui.painter(), at, Align2::LEFT_CENTER, galley).right()
}

/// The triangle of `<summary>`, drawn: the fonts have no small triangles.
fn marker(ui: &Ui, centre: egui::Pos2, open: bool, color: Color32) {
    let corners = if open {
        [vec2(-4.0, -2.5), vec2(4.0, -2.5), vec2(0.0, 3.5)]
    } else {
        [vec2(-2.5, -4.0), vec2(3.5, 0.0), vec2(-2.5, 4.0)]
    };
    ui.painter().add(Shape::convex_polygon(
        corners.map(|c| centre + c).to_vec(),
        color,
        Stroke::NONE,
    ));
}

fn results(ui: &mut Ui, app: &mut AppState, report: &ImportReport, open: &mut HashSet<usize>) {
    let p = app.theme;
    let width = ui.available_width().min(RESULTS_W);
    let head = widgets::take(ui, 22.0 + 24.0 + 12.0);
    say(
        ui,
        pos2(head.left(), head.top() + 34.0),
        "Results",
        800,
        18.0,
        p.text,
        width,
    );

    if let Some(missing) = &report.missing
        && missing.added > 0
    {
        let area = widgets::take(ui, 40.0 + 14.0);
        let rect = Rect::from_min_size(area.min, vec2(width, 40.0));
        widgets::bordered(
            ui.painter(),
            rect,
            p.corner(8.0),
            p.panel,
            Stroke::new(1.0, p.border),
        );
        let y = rect.center().y;
        let lead = format!("{} unmatched song(s) added to ", missing.added);
        let x = say(
            ui,
            pos2(rect.left() + 15.0, y),
            &lead,
            400,
            13.5,
            p.text,
            width,
        );
        let name = link(
            ui,
            &p,
            ui.scope_id().with("missing-songs"),
            pos2(x, y),
            "Missing Songs",
            font(400, 13.5),
            p.text,
            width,
        );
        say(
            ui,
            pos2(name.rect.right(), y),
            " — open it to review suggested matches.",
            400,
            13.5,
            p.text,
            rect.right() - 8.0 - name.rect.right(),
        );
        if name.clicked() {
            app.navigate(Route::Playlist(missing.playlist_id.clone()));
        }
    }

    for (i, result) in report.results.iter().enumerate() {
        let missing = result
            .outcome
            .as_ref()
            .map_or(&[][..], |o| o.missing.as_slice());
        let shown = open.contains(&i);
        let list = if shown {
            (missing.len() as f32 * MISSING_ROW).min(240.0) + 10.0
        } else {
            0.0
        };
        let details = if missing.is_empty() {
            0.0
        } else {
            8.0 + 17.0 + list
        };
        // Border, padding and the head line.
        let height = 26.0 + 21.0 + details;
        let area = widgets::take(ui, height + 10.0);
        if !area.intersects(ui.clip_rect()) {
            continue;
        }
        let rect = Rect::from_min_size(area.min, vec2(width, height));
        widgets::bordered(
            ui.painter(),
            rect,
            p.corner(10.0),
            p.panel,
            Stroke::new(1.0, p.border),
        );
        let (x, right) = (rect.left() + 15.0, rect.right() - 15.0);
        let y = rect.top() + 23.5;
        let outcome = match &result.outcome {
            Err(why) => {
                let text = format!("{} — {why}", result.name);
                say(ui, pos2(x, y), &text, 700, 16.0, p.text, right - x);
                continue;
            }
            Ok(outcome) => outcome,
        };
        let stat = format!("{} of {} matched", outcome.matched, outcome.total);
        let stat = elided(ui, &stat, font(500, 12.5), p.dim, 200.0);
        let stat = put(ui.painter(), pos2(right, y), Align2::RIGHT_CENTER, stat);
        let name = link(
            ui,
            &p,
            ui.scope_id().with(("result", i)),
            pos2(x, y),
            &result.name,
            font(700, 16.0),
            p.text,
            stat.left() - 10.0 - x,
        );
        if name.clicked() {
            app.navigate(Route::Playlist(outcome.playlist_id.clone()));
        }
        if missing.is_empty() {
            continue;
        }
        let top = rect.top() + 13.0 + 21.0 + 8.0;
        let summary = format!("{} missing (not in your library)", missing.len());
        let summary = elided(ui, &summary, font(400, 12.5), p.dim, right - x - 14.0);
        let size = summary.size() + vec2(14.0, 0.0);
        let at = Rect::from_min_size(pos2(x, top), size);
        marker(ui, pos2(x + 4.0, at.center().y), shown, p.dim);
        put(
            ui.painter(),
            at.min + vec2(14.0, 0.0),
            Align2::LEFT_TOP,
            summary,
        );
        if ui
            .interact(at, ui.scope_id().with(("missing", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .clicked()
            && !open.remove(&i)
        {
            open.insert(i);
        }
        if shown {
            let body = Rect::from_min_max(pos2(x + 18.0, top + 25.0), pos2(right, rect.bottom()));
            let mut child = ui.new_child(UiBuilder::new().id_salt(("list", i)).max_rect(body));
            child.set_clip_rect(child.clip_rect().intersect(body));
            child.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical()
                .id_salt(("list", i))
                .max_height(240.0)
                .auto_shrink(false)
                .show_rows(&mut child, MISSING_ROW, missing.len(), |ui, rows| {
                    for row in rows {
                        let line = widgets::take(ui, MISSING_ROW);
                        ui.painter().circle_filled(
                            pos2(line.left() - 9.0, line.center().y),
                            2.0,
                            p.faint,
                        );
                        say(
                            ui,
                            pos2(line.left(), line.center().y),
                            &missing[row],
                            400,
                            12.5,
                            p.faint,
                            line.width(),
                        );
                    }
                });
        }
    }
}
