//! The card grid (`.card-grid`): as many columns of at least `min_width` as
//! fit, only the rows in sight laid out.

use std::path::Path;

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Id, Pos2, Rect, Sense, Ui, Vec2, pos2, vec2,
};

use crate::art::ArtSize;
use crate::fonts::font;
use crate::icons::{self, Icon};
use crate::state::AppState;
use crate::widgets::{self, put};

/// `.card-grid`: minimum width and gap.
pub const CARD_MIN: f32 = 168.0;
pub const CARD_GAP: f32 = 20.0;

/// Lays out `count` items. `height` gives an item's height from its width;
/// `item` draws those in sight.
pub fn grid(
    ui: &mut Ui,
    count: usize,
    min_width: f32,
    gap: f32,
    height: impl Fn(f32) -> f32,
    mut item: impl FnMut(&mut Ui, usize, Rect),
) {
    if count == 0 {
        return;
    }
    let total = ui.available_width();
    let columns = (((total + gap) / (min_width + gap)).floor() as usize).max(1);
    let width = (total - gap * (columns - 1) as f32) / columns as f32;
    let tall = height(width);
    let rows = count.div_ceil(columns);
    let area = widgets::take(ui, rows as f32 * (tall + gap) - gap);
    for row in widgets::visible_rows(ui.clip_rect(), area.top(), tall + gap, rows) {
        for column in 0..columns {
            let i = row * columns + column;
            if i >= count {
                break;
            }
            let min = pos2(
                area.left() + column as f32 * (width + gap),
                area.top() + row as f32 * (tall + gap),
            );
            item(ui, i, Rect::from_min_size(min, vec2(width, tall)));
        }
    }
}

/// The height of a card with a title and one line under it. Each extra line of
/// `note` adds 18, plus 5 above them.
pub fn card_height(width: f32) -> f32 {
    14.0 + (width - 28.0) + 12.0 + 18.0 + 3.0 + 16.0 + 14.0 + 1.0
}

pub enum CardCover<'a> {
    Art(Option<&'a Path>),
    /// Plain accent colour.
    Solid,
    /// Four covers in a square.
    Mosaic([&'a Path; 4]),
}

pub struct Card<'a> {
    pub title: &'a str,
    pub sub: &'a str,
    /// More lines under `sub` (`.pl-card-sub`).
    pub note: &'a [String],
    pub cover: CardCover<'a>,
    pub round: bool,
    /// The green button that rises over the cover.
    pub play_button: bool,
}

#[derive(Default)]
pub struct CardResponse {
    pub clicked: bool,
    pub play: bool,
    /// Right-clicked here.
    pub menu: Option<Pos2>,
}

pub fn card(ui: &mut Ui, app: &mut AppState, id: Id, rect: Rect, card: &Card<'_>) -> CardResponse {
    let p = app.theme;
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let hovered = ui.rect_contains_pointer(rect);
    let fill = if hovered { p.panel_hover } else { p.panel };
    ui.painter().rect_filled(rect, p.corner(10.0), fill);

    let side = rect.width() - 28.0;
    let cover = Rect::from_min_size(rect.min + vec2(14.0, 14.0), Vec2::splat(side));
    let round = if card.round {
        CornerRadius::same((side / 2.0).min(255.0) as u8)
    } else {
        p.corner(7.0)
    };
    widgets::shadow(ui.painter(), &p, cover, round);
    match &card.cover {
        CardCover::Art(path) => {
            widgets::art(ui.painter(), app, cover, *path, ArtSize::Card, round);
        }
        CardCover::Solid => {
            ui.painter().rect_filled(cover, round, p.accent);
        }
        CardCover::Mosaic(paths) => {
            let half = side / 2.0;
            let r = round.nw;
            for (i, path) in paths.iter().enumerate() {
                let min = cover.min + vec2((i % 2) as f32 * half, (i / 2) as f32 * half);
                let mut corner = CornerRadius::ZERO;
                match i {
                    0 => corner.nw = r,
                    1 => corner.ne = r,
                    2 => corner.sw = r,
                    _ => corner.se = r,
                }
                let part = Rect::from_min_size(min, Vec2::splat(half));
                widgets::art(ui.painter(), app, part, Some(path), ArtSize::Card, corner);
            }
        }
    }

    let mut y = cover.bottom() + 12.0;
    let title = widgets::elided(ui, card.title, font(700, 14.0), p.text, side);
    put(
        ui.painter(),
        pos2(cover.left(), y + 9.0),
        Align2::LEFT_CENTER,
        title,
    );
    y += 18.0 + 3.0;
    let sub = widgets::elided(ui, card.sub, font(400, 12.5), p.dim, side);
    put(
        ui.painter(),
        pos2(cover.left(), y + 8.0),
        Align2::LEFT_CENTER,
        sub,
    );
    y += 16.0 + 5.0;
    for line in card.note {
        let line = widgets::elided(ui, line, font(400, 12.0), p.dim, side);
        put(
            ui.painter(),
            pos2(cover.left(), y + 9.0),
            Align2::LEFT_CENTER,
            line,
        );
        y += 18.0;
    }

    let mut out = CardResponse::default();
    if card.play_button {
        let t = ui
            .ctx()
            .animate_bool_with_time(id.with("fab"), hovered, 0.18);
        if t > 0.0 {
            // right: 22px; bottom: 64px; 44px across.
            let center = pos2(rect.right() - 44.0, rect.bottom() - 86.0 + 8.0 * (1.0 - t));
            let hit = Rect::from_center_size(center, Vec2::splat(44.0));
            let fab = ui
                .interact(hit, id.with("play"), Sense::click())
                .on_hover_text("Play");
            let color = if fab.hovered() {
                p.accent_hover
            } else {
                p.accent
            };
            ui.painter().circle_filled(
                center + vec2(0.0, 4.0),
                23.0,
                Color32::from_black_alpha((60.0 * t) as u8),
            );
            ui.painter()
                .circle_filled(center, 22.0, color.gamma_multiply(t));
            let icon = Rect::from_center_size(center, Vec2::splat(16.0));
            icons::paint(
                ui.painter(),
                Icon::Play,
                icon,
                Color32::WHITE.gamma_multiply(t),
            );
            out.play = fab.clicked();
        }
    }
    out.clicked = response.clicked() && !out.play;
    if response.secondary_clicked() {
        out.menu = response.interact_pointer_pos();
    }
    out
}
