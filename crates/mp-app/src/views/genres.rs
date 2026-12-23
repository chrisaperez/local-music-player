//! The Genres screen (`renderGenres`): a grid of tiles. A long name wraps, and
//! its row grows with it, as a CSS grid row does.

use egui::{Align2, CursorIcon, Rect, Sense, Stroke, Ui, pos2, vec2};
use mp_core::metadata::display_genre;

use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::theme::Skin;
use crate::widgets::{self, put};

/// `.genre-grid`: minimum width and gap.
const TILE_MIN: f32 = 180.0;
const GAP: f32 = 14.0;
/// Border and padding, left and right.
const PAD_X: f32 = 19.0;
/// Border and padding, above and below.
const PAD_Y: f32 = 23.0;
const NAME_LINE: f32 = 22.4;
const COUNT_LINE: f32 = 16.5;

#[derive(Default)]
pub struct State {
    /// What `tiles` was built for.
    key: Option<u64>,
    tiles: Vec<Tile>,
    /// The width and theme `rows` was measured in: a theme changes the font.
    measured: Option<(f32, Skin)>,
    /// Top and height of each row.
    rows: Vec<(f32, f32)>,
}

struct Tile {
    id: String,
    name: String,
    count: String,
}

fn columns(total: f32) -> usize {
    (((total + GAP) / (TILE_MIN + GAP)).floor() as usize).max(1)
}

fn measure(ui: &Ui, tiles: &[Tile], total: f32) -> Vec<(f32, f32)> {
    let n = columns(total);
    let inner = (total - GAP * (n - 1) as f32) / n as f32 - 2.0 * PAD_X;
    let mut top = 0.0;
    tiles
        .chunks(n)
        .map(|row| {
            let lines = row
                .iter()
                .map(|tile| {
                    widgets::paragraph(
                        ui,
                        &tile.name,
                        font(800, 17.0),
                        egui::Color32::PLACEHOLDER,
                        inner,
                        NAME_LINE,
                        usize::MAX,
                    )
                    .rows
                    .len()
                })
                .max()
                .unwrap_or(1);
            let height = 2.0 * PAD_Y + lines as f32 * NAME_LINE + 4.0 + COUNT_LINE;
            let out = (top, height);
            top += height + GAP;
            out
        })
        .collect()
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    if state.key != Some(app.revs.library) {
        state.tiles = app
            .catalog
            .genres()
            .iter()
            .map(|g| Tile {
                id: g.id.clone(),
                name: display_genre(&g.id).to_string(),
                count: format!("{} song{}", g.count, if g.count == 1 { "" } else { "s" }),
            })
            .collect();
        state.key = Some(app.revs.library);
        state.measured = None;
    }
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        let sub = format!("{} genres in your library", state.tiles.len());
        widgets::view_head(ui, app, "Genres", Some(&sub), |_, _| {});
        if state.tiles.is_empty() {
            if app.scanning {
                widgets::empty_state(ui, &p, "Scanning your library…", "");
            } else if app.loaded {
                widgets::empty_state(ui, &p, "No genre tags found", "");
            }
            return;
        }
        let total = ui.available_width();
        if state.measured != Some((total, p.skin)) {
            state.rows = measure(ui, &state.tiles, total);
            state.measured = Some((total, p.skin));
        }
        grid(ui, app, &state.tiles, &state.rows, total);
    });
}

fn grid(ui: &mut Ui, app: &mut AppState, tiles: &[Tile], rows: &[(f32, f32)], total: f32) {
    let n = columns(total);
    let width = (total - GAP * (n - 1) as f32) / n as f32;
    let height = rows.last().map_or(0.0, |(top, h)| top + h);
    let area = widgets::take(ui, height);
    let clip = ui.clip_rect();
    let first = rows.partition_point(|(top, h)| area.top() + top + h < clip.top());
    for (r, &(top, tall)) in rows.iter().enumerate().skip(first) {
        if area.top() + top > clip.bottom() {
            break;
        }
        for (c, tile) in tiles.iter().skip(r * n).take(n).enumerate() {
            let min = pos2(area.left() + c as f32 * (width + GAP), area.top() + top);
            draw(ui, app, tile, Rect::from_min_size(min, vec2(width, tall)));
        }
    }
}

fn draw(ui: &mut Ui, app: &mut AppState, tile: &Tile, rect: Rect) {
    let p = app.theme;
    let id = ui.scope_id().with(("genre", &tile.id));
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let hovered = response.hovered();
    let lift = ui.ctx().animate_bool_with_time(id, hovered, 0.12);
    let rect = rect.translate(vec2(0.0, -2.0 * lift));
    widgets::bordered(
        ui.painter(),
        rect,
        p.corner(12.0),
        if hovered { p.panel_hover } else { p.panel },
        Stroke::new(1.0, p.border),
    );
    let inner = rect.width() - 2.0 * PAD_X;
    let name = widgets::paragraph(
        ui,
        &tile.name,
        font(800, 17.0),
        p.text,
        inner,
        NAME_LINE,
        usize::MAX,
    );
    let at = rect.min + vec2(PAD_X, PAD_Y);
    let bottom = put(ui.painter(), at, Align2::LEFT_TOP, name).bottom();
    let count = widgets::elided(ui, &tile.count, font(400, 12.5), p.faint, inner);
    put(
        ui.painter(),
        pos2(at.x, bottom + 4.0 + COUNT_LINE / 2.0),
        Align2::LEFT_CENTER,
        count,
    );
    if response.clicked() {
        app.navigate(Route::Genre(tile.id.clone()));
    }
}
