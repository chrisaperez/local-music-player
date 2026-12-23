//! The Playlist screen (`renderPlaylist`), with its unavailable and missing
//! songs.

use std::path::PathBuf;

use egui::{Align, Align2, Layout, Rect, Stroke, Ui, UiBuilder, Vec2, pos2, vec2};
use mp_core::metadata::clean_title_from_filename;
use mp_core::store::PlRef;

use crate::art::ArtSize;
use crate::fonts::font;
use crate::menu::confirm_delete;
use crate::nav::Route;
use crate::state::AppState;
use crate::table::{LIST_COLUMNS, Table, fmt_total};
use crate::widgets::{self, Cover, DetailHead, put};

/// A match offered for a missing song.
struct Match {
    path: PathBuf,
    title: String,
    /// Artist and album.
    sub: String,
    art: Option<PathBuf>,
}

/// One box under the table, or a heading above some.
enum Block {
    Heading {
        /// What is left of the section's 28 px margin after the one before.
        gap: f32,
        title: &'static str,
        sub: String,
    },
    Unavailable {
        entry: PlRef,
        title: String,
        path: Option<String>,
    },
    Missing {
        id: String,
        title: String,
        meta: String,
        matches: Vec<Match>,
    },
}

/// `.sug-head`, and a `.btn.tiny`.
const TINY_H: f32 = 28.0;
const MATCH_H: f32 = 52.0;

impl Block {
    fn height(&self) -> f32 {
        match self {
            // The margin above, title, subtitle, margin-bottom 12.
            Self::Heading { gap, .. } => gap + 24.0 + 2.0 + 17.0 + 12.0,
            Self::Unavailable { path, .. } => {
                let meta = if path.is_some() { 2.0 + 17.0 } else { 0.0 };
                30.0 + 20.0 + meta + 10.0 + 11.0 + TINY_H + 12.0
            }
            Self::Missing { meta, matches, .. } => {
                let meta = if meta.is_empty() { 0.0 } else { 2.0 + 17.0 };
                let below = if matches.is_empty() {
                    11.0 + TINY_H
                } else {
                    let n = matches.len() as f32;
                    11.0 + TINY_H + 8.0 + n * MATCH_H + (n - 1.0)
                };
                30.0 + 20.0 + meta + 10.0 + below + 12.0
            }
        }
    }
}

#[derive(Default)]
struct Page {
    name: String,
    description: String,
    meta: String,
    cover: Option<PathBuf>,
    /// No songs and no custom cover: a plain accent square.
    solid: bool,
    rows: Vec<usize>,
    /// Neither songs nor missing entries.
    empty: bool,
    blocks: Vec<Block>,
}

#[derive(Default)]
pub struct State {
    key: Option<(String, u64, u64)>,
    page: Option<Page>,
}

fn build(app: &AppState, id: &str) -> Option<Page> {
    let pl = app.playlist(id)?;
    let refs = app.refs();
    let tracks = pl.tracks(&refs);
    let unavailable = pl.unavailable(&refs);
    let missing = pl.missing.as_deref().unwrap_or_default();
    let total: f64 = tracks.iter().map(|t| f64::from(t.duration)).sum();
    let mut meta = format!("{} songs, {}", tracks.len(), fmt_total(total));
    if !unavailable.is_empty() {
        meta += &format!(" · {} unavailable", unavailable.len());
    }
    if !missing.is_empty() {
        meta += &format!(" · {} missing", missing.len());
    }

    let mut blocks = Vec::new();
    // Under the table nothing has taken any of the margin yet; the buttons
    // already leave 22 of it.
    let first = if tracks.is_empty() { 6.0 } else { 28.0 };
    if !unavailable.is_empty() {
        blocks.push(Block::Heading {
            gap: first,
            title: "Unavailable songs",
            sub: format!("{} not in your library right now", unavailable.len()),
        });
        blocks.extend(unavailable.into_iter().map(|entry| {
            let path = entry.legacy_path().map(str::to_string);
            let title = path
                .as_deref()
                .map(clean_title_from_filename)
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Unknown track".to_string());
            Block::Unavailable { entry, title, path }
        }));
    }
    if !missing.is_empty() {
        blocks.push(Block::Heading {
            // The last box's 12 px are part of the margin.
            gap: if blocks.is_empty() { first } else { 16.0 },
            title: "Missing songs",
            sub: format!("{} not found in your library", missing.len()),
        });
        blocks.extend(missing.iter().map(|m| {
            let matches = m
                .suggestions
                .iter()
                .filter_map(|path| {
                    let t = refs.get(path)?;
                    let sub = if t.album.is_empty() {
                        t.artist.clone()
                    } else {
                        format!("{} · {}", t.artist, t.album)
                    };
                    Some(Match {
                        path: PathBuf::from(path),
                        title: t.title.clone(),
                        sub,
                        art: t.art_path.clone(),
                    })
                })
                .collect();
            let title = if m.title.is_empty() {
                "Unknown title".to_string()
            } else {
                m.title.clone()
            };
            let meta: Vec<&str> = [m.artist.as_str(), m.album.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect();
            Block::Missing {
                id: m.id.clone(),
                title,
                meta: meta.join(" · "),
                matches,
            }
        }));
    }

    Some(Page {
        name: pl.name.clone(),
        description: pl.description.clone(),
        meta,
        cover: pl
            .cover_path
            .clone()
            .or_else(|| tracks.iter().find_map(|t| t.art_path.clone())),
        solid: tracks.is_empty() && pl.cover_path.is_none(),
        rows: tracks
            .iter()
            .filter_map(|t| app.library.index_of(&t.id))
            .collect(),
        empty: tracks.is_empty() && missing.is_empty(),
        blocks,
    })
}

/// What a button under the table asks for.
#[derive(Clone, Debug)]
enum Change {
    RemoveUnavailable(PlRef),
    Accept { entry: String, path: String },
    Dismiss { entry: String, path: String },
    DismissAll(String),
    RemoveMissing(String),
}

fn apply(app: &mut AppState, id: &str, change: Change) {
    let library = app.library.clone();
    let aliases = app.settings.path_aliases.clone();
    let mut linked = None;
    app.update_playlist(id, |pl| {
        let refs = mp_core::store::Refs {
            library: &library,
            path_aliases: &aliases,
        };
        match change {
            Change::RemoveUnavailable(entry) => {
                let entries = pl.refs_mut(&refs);
                if let Some(i) = entries.iter().position(|r| *r == entry) {
                    entries.remove(i);
                }
            }
            Change::Accept { entry, path } => {
                if !pl.missing.iter().flatten().any(|m| m.id == entry) {
                    return;
                }
                let track = refs.get(&path);
                if let Some(track) = track {
                    pl.add(std::slice::from_ref(&track.id), &refs);
                }
                if let Some(missing) = &mut pl.missing {
                    missing.retain(|m| m.id != entry);
                }
                linked = Some(track.map_or_else(|| "song".to_string(), |t| t.title.clone()));
            }
            Change::Dismiss { entry, path } => {
                for m in pl.missing.iter_mut().flatten().filter(|m| m.id == entry) {
                    m.suggestions.retain(|s| *s != path);
                }
            }
            Change::DismissAll(entry) => {
                for m in pl.missing.iter_mut().flatten().filter(|m| m.id == entry) {
                    m.suggestions.clear();
                }
            }
            Change::RemoveMissing(entry) => {
                if let Some(missing) = &mut pl.missing {
                    missing.retain(|m| m.id != entry);
                }
            }
        }
    });
    if let Some(title) = linked {
        app.toast(format!("Linked “{title}”"));
    }
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State, id: &str) {
    let key = (id.to_string(), app.revs.library, app.revs.playlists);
    if state.key.as_ref() != Some(&key) {
        state.key = Some(key);
        state.page = build(app, id);
    }
    let Some(page) = &state.page else {
        // It was deleted.
        app.replace_route(Route::Songs);
        app.ctx.request_repaint();
        return;
    };
    let mut change = None;
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        let cover = if page.solid {
            Cover::Solid
        } else {
            Cover::Art(page.cover.as_deref())
        };
        widgets::detail_header(
            ui,
            app,
            DetailHead {
                kind: "Playlist",
                title: &page.name,
                description: &page.description,
                meta: &page.meta,
                cover,
                round: false,
            },
        );
        // Without the round play button the row is only as high as the others.
        let high = if page.rows.is_empty() { 38.0 } else { 62.0 };
        let area = widgets::take(ui, high + 22.0);
        let row = Rect::from_min_size(area.min, vec2(area.width(), high));
        let mut actions = ui.new_child(
            UiBuilder::new()
                .max_rect(row)
                .layout(Layout::left_to_right(Align::Center)),
        );
        actions.spacing_mut().item_spacing.x = 12.0;
        {
            let ui = &mut actions;
            if !page.rows.is_empty() {
                if widgets::play_big(ui, &p).clicked() {
                    app.play_rows(&page.rows, 0, Some(id));
                }
                if widgets::button(ui, &p, "Add to queue", false).clicked() {
                    let ids = app.catalog.ids(&page.rows);
                    let n = ids.len();
                    app.add_to_queue(ids);
                    app.toast(format!("{n} added to queue"));
                }
            }
            if widgets::button(ui, &p, "Edit details", false).clicked() {
                app.modal = Some(crate::actions::Modal::EditPlaylist { id: id.to_string() });
            }
            if widgets::button(ui, &p, "Delete", false).clicked() {
                confirm_delete(app, id);
            }
        }
        if page.empty {
            widgets::empty_state(
                ui,
                &p,
                "This playlist is empty",
                "Right-click any song and choose “Add to playlist”.",
            );
            return;
        }
        if !page.rows.is_empty() {
            let table = Table::new(&page.rows, &LIST_COLUMNS)
                .playlist(id)
                .reorderable()
                .show(ui, app);
            if let Some((from, to)) = table.reorder {
                app.move_in_playlist(id, from, to);
            }
        }
        blocks(ui, app, &page.blocks, &mut change);
    });
    if let Some(change) = change {
        apply(app, id, change);
    }
}

/// The boxes under the table, only those in sight.
fn blocks(ui: &mut Ui, app: &mut AppState, blocks: &[Block], change: &mut Option<Change>) {
    if blocks.is_empty() {
        return;
    }
    let area = widgets::take(ui, blocks.iter().map(Block::height).sum());
    let clip = ui.clip_rect();
    let mut y = area.top();
    for (i, block) in blocks.iter().enumerate() {
        let rect = Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), block.height()));
        y = rect.bottom();
        if rect.bottom() < clip.top() {
            continue;
        }
        if rect.top() > clip.bottom() {
            break;
        }
        ui.push_id(("playlist-block", i), |ui| {
            draw(ui, app, block, rect, change);
        });
    }
}

fn line(ui: &Ui, text: &str, weight: u16, size: f32, color: egui::Color32, at: Rect) {
    let galley = widgets::elided(ui, text, font(weight, size), color, at.width());
    put(ui.painter(), at.left_center(), Align2::LEFT_CENTER, galley);
}

/// Tiny buttons against the right edge of `row`, the rightmost first. Returns
/// which was clicked and where they start.
fn buttons(
    ui: &mut Ui,
    app: &AppState,
    row: Rect,
    labels: &[(&str, bool)],
) -> (Option<usize>, f32) {
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(row)
            .layout(Layout::right_to_left(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 6.0;
    let mut clicked = None;
    for (i, &(label, primary)) in labels.iter().enumerate() {
        if widgets::tiny_button(&mut child, &app.theme, label, primary).clicked() {
            clicked = Some(i);
        }
    }
    (clicked, child.min_rect().left())
}

fn draw(ui: &mut Ui, app: &mut AppState, block: &Block, rect: Rect, change: &mut Option<Change>) {
    let p = app.theme;
    let span = |y: f32, h: f32| {
        Rect::from_min_size(pos2(rect.left() + 17.0, y), vec2(rect.width() - 34.0, h))
    };
    if let Block::Heading { gap, title, sub } = block {
        let at = Rect::from_min_size(rect.min + vec2(0.0, *gap), vec2(rect.width(), 24.0));
        line(ui, title, 800, 18.0, p.text, at);
        let at = Rect::from_min_size(
            pos2(rect.left(), at.bottom() + 2.0),
            vec2(rect.width(), 17.0),
        );
        line(ui, sub, 400, 13.0, p.dim, at);
        return;
    }
    let boxed = Rect::from_min_size(rect.min, vec2(rect.width(), rect.height() - 12.0));
    widgets::bordered(
        ui.painter(),
        boxed,
        p.corner(10.0),
        p.panel,
        Stroke::new(1.0, p.border),
    );
    let mut y = boxed.top() + 15.0;
    let (title, meta) = match block {
        Block::Unavailable { title, path, .. } => (title, path.as_deref().unwrap_or_default()),
        Block::Missing { title, meta, .. } => (title, meta.as_str()),
        Block::Heading { .. } => return,
    };
    line(ui, title, 700, 15.0, p.text, span(y, 20.0));
    y += 20.0;
    if !meta.is_empty() {
        line(ui, meta, 400, 13.0, p.dim, span(y + 2.0, 17.0));
        y += 19.0;
    }
    y += 10.0;
    ui.painter()
        .hline(span(y, 1.0).x_range(), y + 0.5, Stroke::new(1.0, p.border));
    y += 11.0;

    match block {
        Block::Unavailable { entry, .. } => {
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(span(y, TINY_H))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            if widgets::tiny_button(&mut child, &p, "Remove", false).clicked() {
                *change = Some(Change::RemoveUnavailable(entry.clone()));
            }
        }
        Block::Missing { id, matches, .. } if matches.is_empty() => {
            let row = span(y, TINY_H);
            line(
                ui,
                "No close matches in your library.",
                400,
                13.0,
                p.dim,
                row,
            );
            if buttons(ui, app, row, &[("Remove", false)]).0.is_some() {
                *change = Some(Change::RemoveMissing(id.clone()));
            }
        }
        Block::Missing { id, matches, .. } => {
            let row = span(y, TINY_H);
            let label = widgets::spaced(
                ui,
                "SUGGESTED MATCHES FROM YOUR LIBRARY",
                font(600, 12.0),
                p.dim,
                0.4,
            );
            put(ui.painter(), row.left_center(), Align2::LEFT_CENTER, label);
            if buttons(ui, app, row, &[("Dismiss all", false)]).0.is_some() {
                *change = Some(Change::DismissAll(id.clone()));
            }
            y += TINY_H + 8.0;
            for (n, m) in matches.iter().enumerate() {
                if n > 0 {
                    ui.painter()
                        .hline(span(y, 1.0).x_range(), y + 0.5, Stroke::new(1.0, p.border));
                    y += 1.0;
                }
                let row = span(y, MATCH_H);
                let art = Rect::from_min_size(row.min + vec2(0.0, 6.0), Vec2::splat(40.0));
                widgets::art(
                    ui.painter(),
                    app,
                    art,
                    m.art.as_deref(),
                    ArtSize::Row,
                    p.corner(4.0),
                );
                let (clicked, left) = ui
                    .push_id(n, |ui| {
                        buttons(ui, app, row, &[("Dismiss", false), ("Accept", true)])
                    })
                    .inner;
                if let Some(which) = clicked {
                    let entry = id.clone();
                    let path = m.path.to_string_lossy().into_owned();
                    *change = Some(if which == 1 {
                        Change::Accept { entry, path }
                    } else {
                        Change::Dismiss { entry, path }
                    });
                }
                let x = art.right() + 10.0;
                let width = (left - 10.0 - x).max(0.0);
                let at = Rect::from_min_size(pos2(x, row.top() + 9.0), vec2(width, 18.0));
                line(ui, &m.title, 600, 14.0, p.text, at);
                let at = Rect::from_min_size(pos2(x, row.top() + 27.0), vec2(width, 16.0));
                line(ui, &m.sub, 400, 12.5, p.dim, at);
                y += MATCH_H;
            }
        }
        Block::Heading { .. } => {}
    }
}
