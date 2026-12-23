//! The player bar (`#player-bar`).

use egui::{Align2, Color32, CursorIcon, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use mp_core::{Repeat, volume};

use crate::actions::MenuRequest;
use crate::art::ArtSize;
use crate::fonts::font;
use crate::icons::{self, Icon};
use crate::state::AppState;
use crate::table::fmt_time;
use crate::widgets::{self, put};

#[derive(Default)]
pub struct State {
    /// The fraction under the pointer while the seek bar is held.
    pub(crate) seeking: Option<f32>,
}

pub fn show(ui: &mut Ui, app: &mut AppState, state: &mut State, rect: Rect) {
    let p = app.theme;
    ui.painter().rect_filled(rect, 0.0, p.bg_elev);
    ui.painter()
        .hline(rect.x_range(), rect.top() + 0.5, Stroke::new(1.0, p.border));
    let mid = rect.center().y + 0.5;
    let center_width = (rect.width() * 0.42).min(540.0);
    let side = (rect.width() - 36.0 - 32.0 - center_width) / 2.0;
    now_playing(ui, app, rect, mid, side);
    transport(ui, app, state, rect, center_width);
    right_side(ui, app, rect, mid);
}

fn now_playing(ui: &mut Ui, app: &mut AppState, rect: Rect, mid: f32, side: f32) {
    let p = app.theme;
    let cover = Rect::from_min_size(pos2(rect.left() + 18.0, mid - 28.0), Vec2::splat(56.0));
    let current = app.current().map(|t| {
        (
            t.id.clone(),
            t.title.clone(),
            t.artist.clone(),
            t.art_path.clone(),
        )
    });
    let left = cover.right() + 13.0;
    let Some((id, title, artist, art)) = current else {
        // An empty `<img class="np-art">`.
        widgets::bordered(
            ui.painter(),
            cover,
            p.corner(6.0),
            p.panel,
            Stroke::new(1.0, p.faint.gamma_multiply(0.85)),
        );
        let dash = widgets::elided(ui, "—", font(600, 13.5), p.text, 40.0);
        put(ui.painter(), pos2(left, mid), Align2::LEFT_CENTER, dash);
        return;
    };
    widgets::art(
        ui.painter(),
        app,
        cover,
        art.as_deref(),
        ArtSize::Row,
        p.corner(6.0),
    );
    // Meta shrinks to its text; the heart follows it.
    let room = (rect.left() + 18.0 + side - left - 13.0 - 10.0 - 23.0).max(0.0);
    let title_galley = widgets::elided(ui, &title, font(600, 13.5), p.text, room);
    let artist_width = widgets::elided(ui, &artist, font(400, 12.0), p.dim, room)
        .size()
        .x;
    let width = title_galley.size().x.max(artist_width);
    put(
        ui.painter(),
        pos2(left, mid - 8.0),
        Align2::LEFT_CENTER,
        title_galley,
    );
    let link = widgets::link(
        ui,
        &p,
        ui.scope_id().with("np-artist"),
        pos2(left, mid + 9.5),
        &artist,
        font(400, 12.0),
        p.dim,
        room,
    );
    if link.clicked() {
        app.goto_artist(&id);
    }
    let art_click = ui
        .interact(cover, ui.scope_id().with("np-art"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if art_click.clicked() {
        app.goto_album(&id);
    }
    let heart = Rect::from_center_size(pos2(left + width + 34.5, mid), Vec2::splat(15.0));
    let on = app.is_favorite(&id);
    if widgets::heart(ui, &p, heart, ui.scope_id().with("np-fav"), on, true).clicked() {
        app.toggle_favorite(&id);
    }
    // Right click anywhere on the block opens the track menu.
    let block = Rect::from_min_max(cover.min, pos2(left + width, cover.bottom()));
    let right_clicked = ui.rect_contains_pointer(block)
        && ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Secondary));
    if right_clicked && let Some(at) = ui.input(|i| i.pointer.interact_pos()) {
        app.menu = Some((
            at,
            MenuRequest::Track {
                id,
                playlist: None,
                queue_index: None,
            },
        ));
    }
}

fn transport(ui: &mut Ui, app: &mut AppState, state: &mut State, rect: Rect, width: f32) {
    let p = app.theme;
    let cx = rect.center().x;
    let y = rect.top() + 34.0;
    let repeat = app.snap.repeat;
    let buttons = [
        (Icon::Shuffle, -99.0, 16.0, app.snap.shuffle, "Shuffle"),
        (Icon::Prev, -51.0, 19.2, false, "Previous"),
        (Icon::Play, 0.0, 19.2, false, "Play/Pause"),
        (Icon::Next, 51.0, 19.2, false, "Next"),
        (
            if repeat == Repeat::One {
                Icon::RepeatOne
            } else {
                Icon::Repeat
            },
            99.0,
            16.0,
            repeat != Repeat::Off,
            match repeat {
                Repeat::Off => "Repeat: off",
                Repeat::All => "Repeat: all",
                Repeat::One => "Repeat: one",
            },
        ),
    ];
    for (i, (icon, dx, size, on, hint)) in buttons.into_iter().enumerate() {
        let center = pos2(cx + dx, y);
        let across = if i == 2 { 36.0 } else { 30.0 };
        let hit = Rect::from_center_size(center, Vec2::splat(across));
        let response = ui
            .interact(hit, ui.scope_id().with(("transport", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(hint);
        let at = Rect::from_center_size(center, Vec2::splat(size));
        if i == 2 {
            let radius = if response.hovered() { 19.0 } else { 18.0 };
            ui.painter().circle_filled(center, radius, p.text);
            let icon = if app.snap.playing {
                Icon::Pause
            } else {
                Icon::Play
            };
            let color = Color32::from_rgb(p.bg_elev.r(), p.bg_elev.g(), p.bg_elev.b());
            let color = if p.bg_elev.a() < 255 {
                Color32::WHITE
            } else {
                color
            };
            icons::paint(ui.painter(), icon, at, color);
        } else {
            let color = if on {
                if p.skin == crate::theme::Skin::Cyberpunk {
                    p.faint
                } else {
                    p.accent
                }
            } else if response.hovered() {
                p.text
            } else {
                p.dim
            };
            icons::paint(ui.painter(), icon, at, color);
            if on {
                ui.painter()
                    .circle_filled(center + vec2(0.0, 11.0), 1.5, color);
            }
        }
        if response.clicked() {
            match i {
                0 => app.set_shuffle(!app.snap.shuffle),
                1 => app.prev(),
                2 => app.toggle_play(),
                3 => app.next(),
                _ => app.cycle_repeat(),
            }
        }
    }

    // The seek row.
    let y = rect.top() + 66.0;
    let left = cx - width / 2.0;
    let bar = Rect::from_min_max(
        pos2(left + 48.0, y - 6.0),
        pos2(left + width - 48.0, y + 6.0),
    );
    let duration = if app.snap.duration > 0.0 {
        app.snap.duration
    } else {
        app.current().map_or(0.0, |t| f64::from(t.duration))
    };
    let position = if app.snap.duration > 0.0 {
        (app.snap.position / app.snap.duration) as f32
    } else {
        0.0
    };
    let row = Rect::from_min_max(pos2(left, y - 8.0), pos2(left + width, y + 8.0));
    let reveal = ui.rect_contains_pointer(row);
    let value = state.seeking.unwrap_or(position);
    let (response, held) = widgets::slider(ui, &p, bar, ui.scope_id().with("seek"), value, reveal);
    if let Some(fraction) = held {
        state.seeking = Some(fraction);
    }
    // Seek once, on release.
    if (response.drag_stopped() || response.clicked())
        && let Some(fraction) = state.seeking.take()
        && app.snap.duration > 0.0
    {
        app.seek(f64::from(fraction) * app.snap.duration);
    }
    for (x, seconds) in [
        (left + 19.0, app.snap.position),
        (left + width - 19.0, duration),
    ] {
        let time = widgets::elided(ui, &fmt_time(seconds), font(400, 11.0), p.faint, 38.0);
        put(ui.painter(), pos2(x, y), Align2::CENTER_CENTER, time);
    }
}

fn right_side(ui: &mut Ui, app: &mut AppState, rect: Rect, mid: f32) {
    let p = app.theme;
    let right = rect.right() - 18.0;
    let bar = Rect::from_min_max(pos2(right - 110.0, mid - 6.0), pos2(right, mid + 6.0));
    let zone = Rect::from_min_max(pos2(bar.left() - 55.0, mid - 16.0), pos2(right, mid + 16.0));
    let reveal = ui.rect_contains_pointer(zone);
    let position = volume::gain_to_slider(f64::from(app.snap.volume)) as f32;
    let (_, held) = widgets::slider(ui, &p, bar, ui.scope_id().with("volume"), position, reveal);
    if let Some(picked) = held
        && (picked - position).abs() > 0.001
    {
        // Two decimals, as the range input's step.
        app.set_volume_position((f64::from(picked) * 100.0).round() / 100.0);
    }
    let icon = Rect::from_center_size(pos2(bar.left() - 16.5, mid), Vec2::splat(17.0));
    icons::paint(ui.painter(), Icon::Volume, icon, p.dim);

    let center = pos2(icon.center().x - 31.5, mid + 2.0);
    let hit = Rect::from_center_size(center, Vec2::splat(30.0));
    let response = ui
        .interact(hit, ui.scope_id().with("queue-btn"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Queue");
    let color = if app.queue_open {
        p.accent
    } else if response.hovered() {
        p.text
    } else {
        p.dim
    };
    let at = Rect::from_center_size(center, Vec2::splat(13.0));
    icons::paint(ui.painter(), Icon::Queue, at, color);
    if app.queue_open {
        ui.painter()
            .circle_filled(center + vec2(0.0, 9.0), 1.5, color);
    }
    if response.clicked() {
        app.queue_open = !app.queue_open;
    }
}
