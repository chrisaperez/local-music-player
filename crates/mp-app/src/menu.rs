//! Context menus and submenus.

use std::path::PathBuf;

use egui::{
    Align2, Color32, CursorIcon, Event, Id, Order, Pos2, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2,
};
use mp_core::TrackId;
use mp_core::grouping::collate;

use crate::actions::{MenuRequest, Modal};
use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::theme::{Palette, Skin};
use crate::widgets::{self, put};

pub const ITEM_H: f32 = 35.5;
const SEP_H: f32 = 13.0;
const HEADER_H: f32 = 26.5;
/// Border plus padding.
const EDGE: f32 = 7.0;
const MIN_W: f32 = 200.0;

/// What an item does.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Play(Vec<TrackId>),
    PlayNext(Vec<TrackId>),
    /// `count`: the toast names how many, as the album and playlist menus do.
    AddToQueue {
        ids: Vec<TrackId>,
        count: bool,
    },
    RemoveFromQueue(usize),
    ToggleFavorite(TrackId),
    NewPlaylist(Vec<TrackId>),
    AddTo(String, Vec<TrackId>),
    GoAlbum(TrackId),
    GoArtist(TrackId),
    EditTags(Vec<PathBuf>),
    RemoveFromPlaylist(String, usize),
    Rename(String),
    Delete(String),
    ChangePhoto(String),
    RemovePhoto(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Act(String, Act),
    Sub(String, Vec<Item>),
    /// `.cm-label`: a heading that does nothing.
    Header(String),
    Sep,
}

impl Item {
    fn height(&self) -> f32 {
        match self {
            Self::Sep => SEP_H,
            Self::Header(_) => HEADER_H,
            _ => ITEM_H,
        }
    }
}

fn act(label: &str, act: Act) -> Item {
    Item::Act(label.to_string(), act)
}

/// "New playlist…" then every playlist by name.
fn playlist_targets(app: &AppState, ids: &[TrackId]) -> Vec<Item> {
    let mut items = vec![act("＋ New playlist…", Act::NewPlaylist(ids.to_vec()))];
    let mut sorted: Vec<_> = app.playlists.iter().collect();
    sorted.sort_by(|a, b| collate(&a.name, &b.name));
    if !sorted.is_empty() {
        items.push(Item::Sep);
    }
    items.extend(
        sorted
            .into_iter()
            .map(|p| Item::Act(p.name.clone(), Act::AddTo(p.id.clone(), ids.to_vec()))),
    );
    items
}

fn add_to(app: &AppState, ids: &[TrackId]) -> Item {
    Item::Sub("Add to Playlist".to_string(), playlist_targets(app, ids))
}

/// The items of a menu, empty when its subject is gone.
pub fn items(app: &AppState, request: &MenuRequest) -> Vec<Item> {
    match request {
        MenuRequest::Track {
            id,
            playlist,
            queue_index,
        } => {
            let Some(track) = app.library.get(id) else {
                return Vec::new();
            };
            let ids = vec![id.clone()];
            let mut items = vec![
                act("Play", Act::Play(ids.clone())),
                act("Play next", Act::PlayNext(ids.clone())),
                act(
                    "Add to queue",
                    Act::AddToQueue {
                        ids: ids.clone(),
                        count: false,
                    },
                ),
            ];
            if let Some(i) = queue_index {
                items.push(act("Remove from Queue", Act::RemoveFromQueue(*i)));
            }
            let heart = if app.is_favorite(id) {
                "Remove from Favorites"
            } else {
                "Add to Favorites"
            };
            items.extend([
                Item::Sep,
                act(heart, Act::ToggleFavorite(id.clone())),
                add_to(app, &ids),
                Item::Sep,
                act("Go to album", Act::GoAlbum(id.clone())),
                act("Go to artist", Act::GoArtist(id.clone())),
                Item::Sep,
                act("Edit tags…", Act::EditTags(vec![track.path.clone()])),
            ]);
            if let Some((playlist, index)) = playlist {
                items.push(Item::Sep);
                items.push(act(
                    "Remove from this playlist",
                    Act::RemoveFromPlaylist(playlist.clone(), *index),
                ));
            }
            items
        }
        MenuRequest::Album(key) => {
            let Some(album) = app.catalog.album(key) else {
                return Vec::new();
            };
            let ids = app.catalog.ids(&album.tracks);
            let paths = app
                .catalog
                .tracks(&album.tracks)
                .iter()
                .map(|t| t.path.clone())
                .collect();
            vec![
                act("Play", Act::Play(ids.clone())),
                act("Play next", Act::PlayNext(ids.clone())),
                act(
                    "Add to queue",
                    Act::AddToQueue {
                        ids: ids.clone(),
                        count: true,
                    },
                ),
                Item::Sep,
                add_to(app, &ids),
                Item::Sep,
                act("Bulk edit tags…", Act::EditTags(paths)),
            ]
        }
        MenuRequest::Playlist(id) => {
            let Some(playlist) = app.playlist(id) else {
                return Vec::new();
            };
            let ids: Vec<TrackId> = playlist
                .tracks(&app.refs())
                .iter()
                .map(|t| t.id.clone())
                .collect();
            vec![
                act("Play", Act::Play(ids.clone())),
                act("Play next", Act::PlayNext(ids.clone())),
                act(
                    "Add to queue",
                    Act::AddToQueue {
                        ids: ids.clone(),
                        count: true,
                    },
                ),
                Item::Sep,
                add_to(app, &ids),
                Item::Sep,
                act("Rename…", Act::Rename(id.clone())),
                act("Delete", Act::Delete(id.clone())),
            ]
        }
        MenuRequest::AddToPlaylist { ids, header } => {
            let mut items = vec![Item::Header(header.clone())];
            items.extend(playlist_targets(app, ids));
            items
        }
        MenuRequest::PlaylistPhoto(id) => {
            let Some(playlist) = app.playlist(id) else {
                return Vec::new();
            };
            let mut items = vec![act("Change photo…", Act::ChangePhoto(id.clone()))];
            if playlist.cover_path.is_some() {
                items.push(act("Remove photo", Act::RemovePhoto(id.clone())));
            }
            items
        }
    }
}

/// Asks before deleting, as `window.confirm` did.
pub fn confirm_delete(app: &mut AppState, id: &str) {
    let Some(playlist) = app.playlist(id) else {
        return;
    };
    let id = id.to_string();
    app.modal = Some(Modal::Confirm {
        message: format!("Delete playlist “{}”?", playlist.name),
        ok: "OK".to_string(),
        action: Box::new(move |app| app.delete_playlist(&id)),
    });
}

pub fn run(app: &mut AppState, act: Act) {
    match act {
        Act::Play(ids) => app.play_list(ids, 0, None),
        Act::PlayNext(ids) => {
            if !ids.is_empty() {
                app.play_next(ids);
                app.toast("Playing next");
            }
        }
        Act::AddToQueue { ids, count } => {
            if !ids.is_empty() {
                let n = ids.len();
                app.add_to_queue(ids);
                app.toast(if count {
                    format!("{n} added to queue")
                } else {
                    "Added to queue".to_string()
                });
            }
        }
        Act::RemoveFromQueue(i) => app.remove_from_queue(i),
        Act::ToggleFavorite(id) => app.toggle_favorite(&id),
        Act::NewPlaylist(mut seed) => {
            // A seed, even an empty one, tells the dialog to add rather than
            // to open the new playlist.
            if seed.is_empty() {
                seed.push(TrackId::default());
            }
            app.modal = Some(Modal::NewPlaylist { seed });
        }
        Act::AddTo(playlist, ids) => app.add_to_playlist(&playlist, &ids),
        Act::GoAlbum(id) => app.goto_album(&id),
        Act::GoArtist(id) => app.goto_artist(&id),
        Act::EditTags(paths) => app.navigate(Route::TagEdit(paths)),
        Act::RemoveFromPlaylist(playlist, index) => app.remove_from_playlist(&playlist, index),
        Act::Rename(id) => app.modal = Some(Modal::EditPlaylist { id }),
        Act::Delete(id) => confirm_delete(app, &id),
        Act::ChangePhoto(id) => app.pick_file(
            "Choose a playlist photo",
            &["jpg", "jpeg", "png", "webp", "gif", "bmp"],
            move |app, path| {
                if path.is_some() {
                    app.set_playlist_cover(&id, path);
                }
            },
        ),
        Act::RemovePhoto(id) => app.set_playlist_cover(&id, None),
    }
}

struct Open {
    /// Tells one request from the next.
    key: (Pos2, String),
    at: Pos2,
    items: Vec<Item>,
    /// The item whose submenu is showing.
    sub: Option<usize>,
    /// Counts menus, so a new one starts unscrolled.
    serial: u64,
}

#[derive(Default)]
pub struct State {
    open: Option<Open>,
    serial: u64,
    /// Where the menu and the submenu were last drawn.
    pub(crate) rect: Option<Rect>,
    pub(crate) sub_rect: Option<Rect>,
}

impl State {
    fn close(&mut self, app: &mut AppState) {
        app.menu = None;
        self.open = None;
        self.rect = None;
        self.sub_rect = None;
    }
}

/// Draws `app.menu` (a position and a [`crate::actions::MenuRequest`]) in a
/// foreground layer, and clears it when it closes. Called every frame after the
/// views.
pub fn show(ctx: &egui::Context, app: &mut AppState, state: &mut State) {
    let Some((at, request)) = &app.menu else {
        state.open = None;
        state.rect = None;
        state.sub_rect = None;
        return;
    };
    let at = *at;
    let key = (at, format!("{request:?}"));
    // The click that opened the menu must not close it.
    let opening = state.open.as_ref().is_none_or(|o| o.key != key);
    if opening {
        let items = items(app, request);
        if items.is_empty() {
            state.close(app);
            return;
        }
        state.serial += 1;
        state.sub_rect = None;
        state.open = Some(Open {
            key,
            at,
            items,
            sub: None,
            serial: state.serial,
        });
    }
    let Some(open) = &mut state.open else { return };
    let p = app.theme;
    let screen = ctx.content_rect();

    let size = measure(ctx, &open.items, screen);
    let min = pos2(
        open.at.x.min(screen.right() - size.x - 8.0),
        open.at.y.min(screen.bottom() - size.y - 8.0),
    );
    let rect = Rect::from_min_size(min, size);
    state.rect = Some(rect);
    let root = list(
        ctx,
        &p,
        Id::unique("context-menu"),
        rect,
        &open.items,
        open.serial,
    );

    let mut chosen = None;
    let mut on_parent = false;
    // Pointing at another item closes the submenu; separators do not.
    if let Some(i) = root.hovered {
        open.sub = matches!(open.items[i], Item::Sub(..)).then_some(i);
    }
    if let Some(i) = root.clicked {
        match &open.items[i] {
            Item::Sub(..) => {
                open.sub = Some(i);
                on_parent = true;
            }
            Item::Act(_, a) => chosen = Some(a.clone()),
            Item::Header(_) | Item::Sep => {}
        }
    }

    state.sub_rect = None;
    if let Some(i) = open.sub
        && let Some(Item::Sub(_, items)) = open.items.get(i)
    {
        let anchor = item_rect(rect, &open.items, i, root.scroll);
        let size = measure(ctx, items, screen);
        let mut left = anchor.right() - 2.0;
        if left + size.x > screen.right() - 8.0 {
            left = (anchor.left() - size.x + 2.0).max(8.0);
        }
        let top = (anchor.top() - 6.0)
            .min(screen.bottom() - size.y - 8.0)
            .max(8.0);
        let sub_rect = Rect::from_min_size(pos2(left, top), size);
        state.sub_rect = Some(sub_rect);
        let id = Id::unique("context-submenu");
        let sub = list(ctx, &p, id, sub_rect, items, open.serial);
        ctx.move_to_top(egui::LayerId::new(Order::Tooltip, id));
        if let Some(i) = sub.clicked
            && let Item::Act(_, a) = &items[i]
        {
            chosen = Some(a.clone());
        }
    }

    if let Some(chosen) = chosen {
        state.close(app);
        run(app, chosen);
        ctx.request_repaint();
        return;
    }
    if opening {
        // One more frame: an area is invisible the first time it is shown.
        ctx.request_repaint();
        return;
    }
    // Any other click, or scrolling elsewhere, closes it.
    let inside = |at: Pos2| {
        state.rect.is_some_and(|r| r.contains(at)) || state.sub_rect.is_some_and(|r| r.contains(at))
    };
    let close = ctx.input(|i| {
        let clicked = i.pointer.primary_clicked() && !on_parent;
        let scrolled = i
            .events
            .iter()
            .any(|e| matches!(e, Event::MouseWheel { .. }))
            && !i.pointer.latest_pos().is_some_and(inside);
        clicked || scrolled
    });
    if close {
        state.close(app);
        ctx.request_repaint();
    }
}

/// The outer size: at least 200 wide, at most 60 % of the window high.
fn measure(ctx: &egui::Context, items: &[Item], screen: Rect) -> Vec2 {
    let mut width = MIN_W;
    for item in items {
        let (label, extra) = match item {
            Item::Act(label, _) => (label, 0.0),
            Item::Sub(label, _) => (label, 28.0),
            // Upper case and spaced, so a little wider than at its size.
            Item::Header(label) => (label, label.chars().count() as f32 * 0.5),
            Item::Sep => continue,
        };
        let (label, size) = match item {
            Item::Header(_) => (label.to_uppercase(), 11.0),
            _ => (label.clone(), 13.5),
        };
        let text = ctx.fonts_mut(|f| {
            f.layout_no_wrap(label, font(400, size), Color32::PLACEHOLDER)
                .size()
                .x
        });
        width = width.max(text + 24.0 + 2.0 * EDGE + extra);
    }
    let height: f32 = items.iter().map(Item::height).sum::<f32>() + 2.0 * EDGE;
    vec2(
        width.ceil().min(screen.width() - 16.0),
        height.min((screen.height() * 0.6).round()),
    )
}

/// Where item `i` of a menu drawn in `rect` is.
pub(crate) fn item_rect(rect: Rect, items: &[Item], i: usize, scroll: f32) -> Rect {
    let top: f32 = items[..i].iter().map(Item::height).sum();
    Rect::from_min_size(
        pos2(rect.left() + EDGE, rect.top() + EDGE + top - scroll),
        vec2(rect.width() - 2.0 * EDGE, items[i].height()),
    )
}

#[derive(Default)]
struct Listed {
    hovered: Option<usize>,
    clicked: Option<usize>,
    scroll: f32,
}

/// One menu panel.
fn list(
    ctx: &egui::Context,
    p: &Palette,
    id: Id,
    rect: Rect,
    items: &[Item],
    serial: u64,
) -> Listed {
    let natural: f32 = items.iter().map(Item::height).sum::<f32>() + 2.0 * EDGE;
    let mut out = Listed::default();
    egui::Area::new(id)
        .order(Order::Tooltip)
        .fixed_pos(rect.min)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            // Swallows clicks on the padding.
            ui.allocate_rect(rect, Sense::click());
            frame(ui, p, rect);
            if natural <= rect.height() + 0.5 {
                let top = rect.top() + EDGE;
                rows(ui, p, id, rect, top, items, &mut out);
                return;
            }
            let inner = rect.shrink(1.0);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
            child.set_clip_rect(inner);
            let scrolled = egui::ScrollArea::vertical()
                .id_salt((id, serial))
                .auto_shrink(false)
                .max_height(inner.height())
                .show(&mut child, |ui| {
                    let area = widgets::take(ui, natural - 2.0);
                    let row = Rect::from_min_size(
                        pos2(rect.left(), area.top()),
                        vec2(area.width() + 2.0, area.height()),
                    );
                    rows(ui, p, id, row, area.top() + 6.0, items, &mut out);
                });
            out.scroll = scrolled.state.clamped_offset().y;
        });
    out
}

fn frame(ui: &Ui, p: &Palette, rect: Rect) {
    let round = p.corner(8.0);
    widgets::shadow(ui.painter(), p, rect, round);
    let (fill, border) = match p.skin {
        // The frosted glass of the Frutiger theme.
        Skin::Frutiger => (
            Color32::from_rgba_unmultiplied(243, 251, 255, 235),
            Color32::from_white_alpha(230),
        ),
        _ => (p.panel, p.border),
    };
    widgets::bordered(ui.painter(), rect, round, fill, Stroke::new(1.0, border));
}

/// Lays out the items from `top`, painting those in sight.
#[allow(clippy::too_many_arguments)]
fn rows(ui: &mut Ui, p: &Palette, id: Id, rect: Rect, top: f32, items: &[Item], out: &mut Listed) {
    let clip = ui.clip_rect();
    let mut y = top;
    for (i, item) in items.iter().enumerate() {
        let at = Rect::from_min_size(
            pos2(rect.left() + EDGE, y),
            vec2(rect.width() - 2.0 * EDGE, item.height()),
        );
        y += item.height();
        if at.bottom() < clip.top() {
            continue;
        }
        if at.top() > clip.bottom() {
            break;
        }
        let (label, caret) = match item {
            Item::Header(label) => {
                let text = widgets::elided_spaced(
                    ui,
                    &label.to_uppercase(),
                    font(400, 11.0),
                    p.faint,
                    at.width() - 24.0,
                    0.5,
                );
                put(
                    ui.painter(),
                    pos2(at.left() + 12.0, at.center().y),
                    Align2::LEFT_CENTER,
                    text,
                );
                continue;
            }
            Item::Sep => {
                ui.painter().hline(
                    at.left() + 4.0..=at.right() - 4.0,
                    at.top() + 6.5,
                    Stroke::new(1.0, p.border),
                );
                continue;
            }
            Item::Act(label, _) => (label, false),
            Item::Sub(label, _) => (label, true),
        };
        let response = ui
            .interact(at, id.with(i), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        // Only the pointer highlights, as `:hover` does.
        if response.hovered() {
            let fill = match p.skin {
                Skin::Frutiger => Color32::from_rgba_unmultiplied(41, 182, 246, 56),
                _ => p.panel_hover,
            };
            ui.painter().rect_filled(at, p.corner(5.0), fill);
            out.hovered = Some(i);
        }
        if response.clicked() {
            out.clicked = Some(i);
        }
        let width = at.width() - 24.0 - if caret { 20.0 } else { 0.0 };
        let text = widgets::elided(ui, label, font(400, 13.5), p.text, width);
        put(
            ui.painter(),
            pos2(at.left() + 12.0, at.center().y),
            Align2::LEFT_CENTER,
            text,
        );
        if caret {
            let c = pos2(at.right() - 12.0 - 3.0, at.center().y);
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(-2.0, -3.5),
                    c + vec2(2.5, 0.0),
                    c + vec2(-2.0, 3.5),
                ],
                p.faint,
                Stroke::NONE,
            ));
        }
    }
}
