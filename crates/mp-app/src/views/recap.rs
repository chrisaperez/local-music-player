//! The Recap screen (`renderRecapDetail`).

use egui::{Align, Align2, CursorIcon, Layout, Rect, Sense, Ui, UiBuilder, Vec2, pos2, vec2};
use mp_core::recap::{self, Period, PeriodRange, RankEntry, Recap};
use mp_core::{SystemClock, SystemRandom};

use super::recaps::{gradient, ink, wash};
use crate::art::ArtSize;
use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::widgets::{self, elided, put};

const ROW_H: f32 = 56.0;
/// The `h3` and its margin.
const HEAD_H: f32 = 31.0;
const COLUMN_GAP: f32 = 26.0;
/// The media query of `.recap-cols`, on the window's width.
const ONE_COLUMN_BELOW: f32 = 760.0;

struct Page {
    range: PeriodRange,
    totals: Recap,
    stats: [(String, &'static str); 5],
    artists: Vec<RankEntry>,
    tracks: Vec<RankEntry>,
    albums: Vec<RankEntry>,
}

#[derive(Default)]
pub struct State {
    /// History, library and visit the page was counted for.
    key: Option<(u64, u64, u64)>,
    page: Option<Page>,
}

fn build(app: &AppState, period: Period) -> Page {
    let history = app.radio.history();
    let refs = app.refs();
    let range = recap::period_range(period, &chrono::Local::now());
    let totals = recap::aggregate(&app.catalog, &history, &refs, &range, &chrono::Local);
    Page {
        stats: [
            (totals.minutes().to_string(), "minutes listened"),
            (totals.plays.to_string(), "songs played"),
            (totals.by_track.len().to_string(), "unique tracks"),
            (totals.by_artist.len().to_string(), "artists"),
            (totals.days_active.to_string(), "days active"),
        ],
        artists: totals.top_artists(&app.catalog),
        tracks: totals.top_tracks(&refs),
        albums: totals.top_albums(&app.catalog),
        range,
        totals,
    }
}

/// "Save as playlist".
fn save(app: &mut AppState, page: &Page) {
    let made = page.totals.to_playlist(
        &page.range,
        &app.refs(),
        mp_core::Clock::now_ms(&SystemClock),
        &mut SystemRandom,
    );
    let Some((list, skipped)) = made else {
        app.toast("No tracks to save yet");
        return;
    };
    let n = list.ids.as_ref().map_or(list.paths.len(), Vec::len);
    let mut message = format!(
        "Created “{}” · {n} track{}",
        list.name,
        if n == 1 { "" } else { "s" }
    );
    if skipped > 0 {
        message += &format!(" · {skipped} skipped (not in library)");
    }
    let id = list.id.clone();
    app.playlists.push(list);
    app.save_playlists();
    app.toast(message);
    app.navigate(Route::Playlist(id));
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State, period: Period) {
    let key = (app.revs.history, app.revs.library, app.nav.uid());
    if state.key != Some(key) {
        state.key = Some(key);
        state.page = Some(build(app, period));
    }
    let Some(page) = &state.page else { return };
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        back(ui, app);
        hero(ui, app, page);

        // `.detail-actions` with `margin: 2px 0 20px`; the hero's 16 px win.
        let area = widgets::take(ui, 38.0 + 20.0);
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_size(area.min, vec2(area.width(), 38.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        row.spacing_mut().item_spacing.x = 12.0;
        if widgets::button(&mut row, &p, "Save as playlist", true).clicked() {
            save(app, page);
        }
        if widgets::button(&mut row, &p, "Play top tracks", false).clicked() {
            let (ids, _) = page.totals.playlist_tracks(&app.refs());
            if ids.is_empty() {
                app.toast("No tracks to play yet");
            } else {
                app.play_list(ids, 0, None);
            }
        }

        let width = ui.available_width();
        let one = ui.ctx().content_rect().width() <= ONE_COLUMN_BELOW;
        let column = if one {
            width
        } else {
            (width - COLUMN_GAP) / 2.0
        };
        let (left, right) = (height(&page.artists), height(&page.tracks));
        let area = widgets::take(
            ui,
            if one {
                left + COLUMN_GAP + right
            } else {
                left.max(right)
            },
        );
        let second = if one {
            area.min + vec2(0.0, left + COLUMN_GAP)
        } else {
            area.min + vec2(column + COLUMN_GAP, 0.0)
        };
        if let Some(entry) = rank_list(
            ui,
            app,
            Rect::from_min_size(area.min, vec2(column, left)),
            "Top artists",
            &page.artists,
            true,
        ) {
            app.navigate(Route::Artist(entry.key.clone()));
        }
        if let Some(entry) = rank_list(
            ui,
            app,
            Rect::from_min_size(second, vec2(column, right)),
            "Top tracks",
            &page.tracks,
            false,
        ) && let Some(id) = &entry.track
        {
            app.goto_album(id);
        }

        widgets::take(ui, 24.0);
        let area = widgets::take(ui, height(&page.albums));
        if let Some(entry) = rank_list(ui, app, area, "Top albums", &page.albums, false) {
            app.navigate(Route::Album(entry.key.clone()));
        }

        note(
            ui,
            app,
            26.0,
            "🔒",
            "Calculated on your device from your local play history.",
        );
    });
}

/// `.recap-note`: a small faint line with a symbol before it.
pub(super) fn note(ui: &mut Ui, app: &AppState, margin: f32, symbol: &str, text: &str) {
    let p = app.theme;
    let area = widgets::take(ui, margin + 16.0);
    let y = area.bottom() - 8.0;
    let symbol = elided(ui, symbol, font(400, 12.0), p.faint, 40.0);
    let at = put(
        ui.painter(),
        pos2(area.left(), y),
        Align2::LEFT_CENTER,
        symbol,
    );
    let x = at.right() + 6.0;
    let text = elided(ui, text, font(400, 12.0), p.faint, area.right() - x);
    put(ui.painter(), pos2(x, y), Align2::LEFT_CENTER, text);
}

/// `.recap-back`.
fn back(ui: &mut Ui, app: &mut AppState) {
    let p = app.theme;
    let area = widgets::take(ui, 21.0 + 10.0);
    let galley = elided(ui, "← Recaps", font(600, 13.5), p.dim, area.width());
    let rect = Rect::from_min_size(area.min + vec2(0.0, 3.0), galley.size());
    let response = ui
        .interact(rect, ui.scope_id().with("recap-back"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let color = if response.hovered() { p.text } else { p.dim };
    let galley = elided(ui, "← Recaps", font(600, 13.5), color, area.width());
    put(ui.painter(), rect.min, Align2::LEFT_TOP, galley);
    if response.clicked() {
        app.navigate(Route::Recaps);
    }
}

/// `.recap-hero` and its `.stat-grid`.
fn hero(ui: &mut Ui, app: &AppState, page: &Page) {
    let p = app.theme;
    let inner = ui.available_width() - 48.0;
    let columns = (((inner + 12.0) / 116.0) as usize).clamp(1, page.stats.len());
    let rows = page.stats.len().div_ceil(columns) as f32;
    // Padding, kind, title with its margins, stats.
    let height = 20.0 + 17.0 + 4.0 + 34.0 + 12.0 + rows * 50.0 + (rows - 1.0) * 12.0 + 20.0;
    let area = widgets::take(ui, height + 16.0);
    let rect = Rect::from_min_size(area.min, vec2(area.width(), height));
    let (a, b) = wash(page.range.period, true);
    gradient(ui.painter(), rect, 20.0, p.accent, a, b);
    let (x, top) = (rect.left() + 24.0, rect.top() + 20.0);
    let kind = page.range.kind.to_uppercase();
    ink(ui, pos2(x, top + 8.5), &kind, 700, 13.0, 0.85, 0.6);
    ink(
        ui,
        pos2(x, top + 38.0),
        &page.range.label,
        800,
        26.0,
        1.0,
        0.0,
    );
    let w = (inner - 12.0 * (columns - 1) as f32) / columns as f32;
    for (i, (number, label)) in page.stats.iter().enumerate() {
        let x = x + (i % columns) as f32 * (w + 12.0);
        let y = top + 67.0 + (i / columns) as f32 * 62.0;
        ink(ui, pos2(x, y + 14.5), number, 800, 22.0, 1.0, 0.0);
        ink(ui, pos2(x, y + 41.0), label, 400, 12.5, 0.9, 0.0);
    }
}

fn height(entries: &[RankEntry]) -> f32 {
    if entries.is_empty() {
        HEAD_H + 16.0
    } else {
        HEAD_H + entries.len() as f32 * ROW_H
    }
}

/// `.rank-list`. Returns the entry that was clicked. At most ten rows.
fn rank_list<'a>(
    ui: &mut Ui,
    app: &mut AppState,
    rect: Rect,
    title: &str,
    entries: &'a [RankEntry],
    round: bool,
) -> Option<&'a RankEntry> {
    let p = app.theme;
    let head = elided(ui, title, font(800, 16.0), p.text, rect.width());
    put(
        ui.painter(),
        pos2(rect.left(), rect.top() + 10.5),
        Align2::LEFT_CENTER,
        head,
    );
    let mut y = rect.top() + HEAD_H;
    if entries.is_empty() {
        let text = elided(
            ui,
            "Not enough data yet",
            font(400, 12.0),
            p.faint,
            rect.width(),
        );
        put(
            ui.painter(),
            pos2(rect.left(), y + 8.0),
            Align2::LEFT_CENTER,
            text,
        );
        return None;
    }
    let mut clicked = None;
    let clip = ui.clip_rect();
    for (i, entry) in entries.iter().enumerate() {
        let row = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), ROW_H));
        y += ROW_H;
        if !row.intersects(clip) {
            continue;
        }
        let response = ui.interact(row, ui.scope_id().with((title, i)), Sense::click());
        if response.on_hover_cursor(CursorIcon::PointingHand).hovered() {
            ui.painter().rect_filled(row, p.corner(7.0), p.row_hover);
        }
        if ui.rect_contains_pointer(row) && ui.input(|i| i.pointer.primary_clicked()) {
            clicked = Some(entry);
        }
        let middle = row.center().y;
        let number = elided(ui, &(i + 1).to_string(), font(700, 13.0), p.faint, 24.0);
        put(
            ui.painter(),
            pos2(row.left() + 26.0, middle),
            Align2::RIGHT_CENTER,
            number,
        );
        let art = Rect::from_min_size(pos2(row.left() + 38.0, middle - 21.0), Vec2::splat(42.0));
        let corner = if round {
            egui::CornerRadius::same(21)
        } else {
            p.corner(5.0)
        };
        widgets::art(
            ui.painter(),
            app,
            art,
            entry.art.as_deref(),
            ArtSize::Row,
            corner,
        );
        let plays = format!(
            "{} play{}",
            entry.count,
            if entry.count == 1 { "" } else { "s" }
        );
        let plays = elided(ui, &plays, font(400, 12.5), p.dim, 120.0);
        let right = put(
            ui.painter(),
            pos2(row.right() - 6.0, middle),
            Align2::RIGHT_CENTER,
            plays,
        );
        let x = art.right() + 12.0;
        let width = (right.left() - 12.0 - x).max(0.0);
        let name = elided(ui, &entry.title, font(400, 14.0), p.text, width);
        if entry.sub.is_empty() {
            put(ui.painter(), pos2(x, middle), Align2::LEFT_CENTER, name);
        } else {
            put(
                ui.painter(),
                pos2(x, middle - 8.0),
                Align2::LEFT_CENTER,
                name,
            );
            let sub = elided(ui, &entry.sub, font(400, 12.0), p.faint, width);
            put(
                ui.painter(),
                pos2(x, middle + 9.0),
                Align2::LEFT_CENTER,
                sub,
            );
        }
    }
    clicked
}
