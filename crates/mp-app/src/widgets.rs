//! The shared pieces of every screen, named after their CSS classes. They only
//! paint and report clicks; actions are the caller's.

use std::path::Path;
use std::sync::Arc;

use egui::epaint::{Mesh, RectShape, Shadow};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Galley, Id, Layout, Painter, Pos2,
    Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::art::ArtSize;
use crate::fonts::font;
use crate::icons::{self, Icon};
use crate::state::AppState;
use crate::theme::{Palette, Skin, lerp_color};

/// `.content` has 24 px on the sides and 28 below.
pub const PAGE_PAD: f32 = 24.0;
pub const PAGE_BOTTOM: f32 = 28.0;

/// CSS `line-height: normal` for Roboto Slab.
pub fn line_height(size: f32) -> f32 {
    (size * 1.319).round()
}

// ---- text

/// One line, cut with an ellipsis at `max_width`.
pub fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    elided_spaced(ui, text, font, color, max_width, 0.0)
}

/// [`elided`] with letter spacing.
pub fn elided_spaced(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
    spacing: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob {
        wrap: TextWrapping {
            max_width: max_width.max(0.0),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        },
        ..LayoutJob::default()
    };
    // Tags may hold line breaks; a list row is one line.
    let text = if text.contains(['\n', '\r']) {
        std::borrow::Cow::Owned(text.replace(['\n', '\r'], " "))
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    let mut format = TextFormat::simple(font, color);
    format.extra_letter_spacing = spacing;
    job.append(&text, 0.0, format);
    ui.painter().layout_job(job)
}

/// One line with letter spacing (negative tightens), never cut.
pub fn spaced(ui: &Ui, text: &str, font: FontId, color: Color32, spacing: f32) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    let mut format = TextFormat::simple(font, color);
    format.extra_letter_spacing = spacing;
    job.append(text, 0.0, format);
    ui.painter().layout_job(job)
}

/// Wrapped text with a CSS line height, at most `max_rows` rows.
pub fn paragraph(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
    line: f32,
    max_rows: usize,
) -> Arc<Galley> {
    paragraph_spaced(ui, text, font, color, width, line, max_rows, 0.0)
}

/// [`paragraph`] with letter spacing.
#[allow(clippy::too_many_arguments)]
pub fn paragraph_spaced(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
    line: f32,
    max_rows: usize,
    spacing: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob {
        wrap: TextWrapping {
            max_width: width,
            max_rows,
            ..TextWrapping::default()
        },
        ..LayoutJob::default()
    };
    let mut format = TextFormat::simple(font, color);
    format.line_height = Some(line);
    format.extra_letter_spacing = spacing;
    job.append(text, 0.0, format);
    ui.painter().layout_job(job)
}

/// Places `galley` so that `anchor` of its box is at `pos`; returns the box.
pub fn put(painter: &Painter, pos: Pos2, anchor: Align2, galley: Arc<Galley>) -> Rect {
    let rect = anchor.anchor_size(pos, galley.size());
    painter.galley(
        rect.min.round_to_pixels(painter.pixels_per_point()),
        galley,
        Color32::PLACEHOLDER,
    );
    rect
}

trait RoundPixels {
    fn round_to_pixels(self, pixels_per_point: f32) -> Self;
}

impl RoundPixels for Pos2 {
    fn round_to_pixels(self, ppp: f32) -> Self {
        pos2((self.x * ppp).round() / ppp, (self.y * ppp).round() / ppp)
    }
}

/// Text that acts as a link: underlined and in the text colour under the
/// pointer (`.link`). `left_center` is the middle of its left edge.
#[allow(clippy::too_many_arguments)]
pub fn link(
    ui: &Ui,
    p: &Palette,
    id: Id,
    left_center: Pos2,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
) -> Response {
    let galley = elided(ui, text, font.clone(), color, max_width);
    let rect = Align2::LEFT_CENTER.anchor_size(left_center, galley.size());
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if response.hovered() {
        let galley = elided(ui, text, font, p.text, max_width);
        let rect = put(ui.painter(), left_center, Align2::LEFT_CENTER, galley);
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 2.0,
            Stroke::new(1.0, p.text),
        );
    } else {
        put(ui.painter(), left_center, Align2::LEFT_CENTER, galley);
    }
    response
}

// ---- layout

/// The scrolling area of a screen (`.content`). Every view draws inside one.
/// The scroll position belongs to the history entry, so back and forward
/// restore it. Lists inside must lay out only what `ui.clip_rect()` shows.
pub fn page<R>(
    ui: &mut Ui,
    app: &mut AppState,
    add: impl FnOnce(&mut Ui, &mut AppState) -> R,
) -> R {
    let rect = ui.available_rect_before_wrap();
    let mut area = egui::ScrollArea::vertical()
        .id_salt(("page", app.nav.uid()))
        .auto_shrink(false)
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        });
    if let Some(offset) = app.force_scroll.take() {
        area = area.vertical_scroll_offset(offset);
    }
    area.show(ui, |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(rect));
        let mut inner = ui.available_rect_before_wrap();
        inner.min.x += PAGE_PAD;
        inner.max.x -= PAGE_PAD;
        let builder = UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min));
        ui.scope_builder(builder, |ui| {
            ui.set_width(inner.width());
            let out = add(ui, app);
            ui.add_space(PAGE_BOTTOM);
            out
        })
        .inner
    })
    .inner
}

/// Takes `height` of the layout at full width.
pub fn take(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover())
        .0
}

/// Lays out `count` rows of one height, calling `row` only for those in sight.
pub fn virtual_rows(
    ui: &mut Ui,
    count: usize,
    row_height: f32,
    mut row: impl FnMut(&mut Ui, usize, Rect),
) {
    let area = take(ui, count as f32 * row_height);
    for i in visible_rows(ui.clip_rect(), area.top(), row_height, count) {
        let rect = Rect::from_min_size(
            pos2(area.left(), area.top() + i as f32 * row_height),
            vec2(area.width(), row_height),
        );
        row(ui, i, rect);
    }
}

/// The rows of `row_height` starting at `top` that `clip` shows.
pub fn visible_rows(clip: Rect, top: f32, row_height: f32, count: usize) -> std::ops::Range<usize> {
    let first = ((clip.top() - top) / row_height).floor().max(0.0) as usize;
    let last = ((clip.bottom() - top) / row_height).ceil().max(0.0) as usize;
    first.min(count)..last.min(count)
}

/// `.view-head`: title, subtitle and actions. The actions are laid out from
/// the right, so add the rightmost first.
pub fn view_head(
    ui: &mut Ui,
    app: &mut AppState,
    title: &str,
    sub: Option<&str>,
    actions: impl FnOnce(&mut Ui, &mut AppState),
) {
    let p = app.theme;
    let left = 37.0 + sub.map_or(0.0, |_| 4.0 + 18.0);
    let area = take(ui, 8.0 + left + 18.0);
    let top = area.top() + 8.0;
    let mut right = area.right();
    let child = Rect::from_min_max(pos2(area.left(), top), pos2(right, top + left));
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(child)
            .layout(Layout::right_to_left(Align::Max)),
    );
    child.spacing_mut().item_spacing.x = 8.0;
    actions(&mut child, app);
    if child.min_rect().width() > 0.0 {
        right = child.min_rect().left() - 16.0;
    }
    let title = elided_spaced(
        ui,
        title,
        font(800, 28.0),
        p.text,
        right - area.left(),
        -0.3,
    );
    put(
        ui.painter(),
        pos2(area.left(), top + 18.5),
        Align2::LEFT_CENTER,
        title,
    );
    if let Some(sub) = sub {
        let sub = elided(ui, sub, font(400, 13.0), p.dim, right - area.left());
        put(
            ui.painter(),
            pos2(area.left(), top + 49.5),
            Align2::LEFT_CENTER,
            sub,
        );
    }
}

/// `.results-section h2` and its kin.
pub fn section_title(ui: &mut Ui, p: &Palette, title: &str) {
    let rect = take(ui, line_height(18.0) + 12.0);
    let galley = elided(ui, title, font(800, 18.0), p.text, rect.width());
    put(ui.painter(), rect.left_top(), Align2::LEFT_TOP, galley);
}

/// `.empty`: a centred message.
pub fn empty_state(ui: &mut Ui, p: &Palette, big: &str, small: &str) {
    let rect = take(ui, 80.0 + 22.0 + 8.0 + 19.0 + 80.0);
    let title = elided(ui, big, font(700, 17.0), p.text, rect.width() - 40.0);
    put(
        ui.painter(),
        pos2(rect.center().x, rect.top() + 91.0),
        Align2::CENTER_CENTER,
        title,
    );
    let text = elided(ui, small, font(400, 14.0), p.dim, rect.width() - 40.0);
    put(
        ui.painter(),
        pos2(rect.center().x, rect.top() + 120.0),
        Align2::CENTER_CENTER,
        text,
    );
}

/// The empty library message of `emptyState()`.
pub fn empty_library(ui: &mut Ui, p: &Palette) {
    empty_state(
        ui,
        p,
        "Your library is empty",
        "Add music to your folder, then click “Rescan library”.",
    );
}

/// What a large cover shows.
pub enum Cover<'a> {
    Art(Option<&'a Path>),
    /// Plain accent colour, for empty playlists and Favorites.
    Solid,
}

/// `.detail-head`.
pub struct DetailHead<'a> {
    pub kind: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub meta: &'a str,
    pub cover: Cover<'a>,
    /// A circular cover (artists).
    pub round: bool,
}

pub fn detail_header(ui: &mut Ui, app: &mut AppState, head: DetailHead<'_>) {
    let p = app.theme;
    let area = take(ui, 200.0 + 24.0);
    let cover = Rect::from_min_size(area.min, Vec2::splat(200.0));
    let round = if head.round {
        CornerRadius::same(100)
    } else {
        p.corner(10.0)
    };
    shadow(ui.painter(), &p, cover, round);
    match head.cover {
        Cover::Art(path) => art(ui.painter(), app, cover, path, ArtSize::Full(400), round),
        Cover::Solid => {
            ui.painter().rect_filled(cover, round, p.accent);
        }
    }

    let x = cover.right() + 24.0;
    let width = area.right() - x;
    let kind = spaced(ui, &head.kind.to_uppercase(), font(700, 12.0), p.dim, 0.6);
    let big = font(800, 40.0);
    let title = paragraph_spaced(ui, head.title, big, p.text, width, 42.0, 2, -1.0);
    let desc = (!head.description.is_empty()).then(|| {
        paragraph(
            ui,
            head.description,
            font(400, 13.5),
            p.dim,
            width.min(540.0),
            20.0,
            4,
        )
    });
    let meta = elided(ui, head.meta, font(400, 13.5), p.dim, width);
    // The column sits on the bottom edge of the cover.
    let height = kind.size().y
        + 8.0
        + title.size().y
        + 8.0
        + desc.as_ref().map_or(0.0, |d| d.size().y + 8.0)
        + meta.size().y;
    let mut y = cover.bottom() - height;
    y = put(ui.painter(), pos2(x, y), Align2::LEFT_TOP, kind).bottom() + 8.0;
    y = put(ui.painter(), pos2(x, y), Align2::LEFT_TOP, title).bottom() + 8.0;
    if let Some(desc) = desc {
        y = put(ui.painter(), pos2(x, y), Align2::LEFT_TOP, desc).bottom() + 8.0;
    }
    put(ui.painter(), pos2(x, y), Align2::LEFT_TOP, meta);
}

/// `.detail-actions`: a row under the header, 62 px high, items 12 apart and
/// centred.
pub fn detail_actions(ui: &mut Ui, app: &mut AppState, add: impl FnOnce(&mut Ui, &mut AppState)) {
    let area = take(ui, 62.0 + 22.0);
    let row = Rect::from_min_size(area.min, vec2(area.width(), 62.0));
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(row)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 12.0;
    add(&mut child, app);
}

// ---- controls

/// `.btn`: a pill. `primary` is filled with the accent.
pub fn button(ui: &mut Ui, p: &Palette, label: &str, primary: bool) -> Response {
    pill(ui, p, None, label, primary, 13.5, 700, vec2(18.0, 9.0))
}

/// `.btn.tiny`.
pub fn tiny_button(ui: &mut Ui, p: &Palette, label: &str, primary: bool) -> Response {
    pill(ui, p, None, label, primary, 12.0, 600, vec2(12.0, 5.0))
}

/// A `.btn` with an icon before the label ("▶  Play all").
pub fn icon_button(ui: &mut Ui, p: &Palette, icon: Icon, label: &str, primary: bool) -> Response {
    pill(
        ui,
        p,
        Some(icon),
        label,
        primary,
        13.5,
        700,
        vec2(18.0, 9.0),
    )
}

#[allow(clippy::too_many_arguments)]
fn pill(
    ui: &mut Ui,
    p: &Palette,
    icon: Option<Icon>,
    label: &str,
    primary: bool,
    size: f32,
    weight: u16,
    pad: Vec2,
) -> Response {
    let (mut fill, mut text, mut stroke) = if primary {
        (p.accent, Color32::WHITE, Color32::TRANSPARENT)
    } else {
        (p.panel, p.text, p.border)
    };
    let label: std::borrow::Cow<'_, str> = if p.skin == Skin::Cyberpunk {
        label.to_uppercase().into()
    } else {
        label.into()
    };
    let galley = elided(
        ui,
        &label,
        font(weight, size),
        Color32::PLACEHOLDER,
        f32::INFINITY,
    );
    let icon_w = icon.map_or(0.0, |_| size + 1.0);
    let desired = vec2(
        galley.size().x + icon_w + pad.x * 2.0 + 2.0,
        line_height(size) + pad.y * 2.0 + 2.0,
    );
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = response.hovered();
    let mut round = CornerRadius::same(255);
    match p.skin {
        Skin::Normal => {
            if hovered {
                fill = if primary {
                    p.accent_hover
                } else {
                    p.panel_hover
                };
            }
        }
        Skin::Frutiger => {
            fill = Color32::from_white_alpha(if hovered { 240 } else { 205 });
            text = p.text;
            stroke = Color32::WHITE;
            round = CornerRadius::same(16);
            shadow(ui.painter(), p, rect, round);
        }
        Skin::Cyberpunk => {
            fill = if hovered {
                p.dim.gamma_multiply(0.2)
            } else {
                Color32::TRANSPARENT
            };
            text = if hovered { Color32::WHITE } else { p.dim };
            stroke = p.dim;
        }
    }
    bordered(ui.painter(), rect, round, fill, Stroke::new(1.0, stroke));
    let mut x = rect.left() + pad.x + 1.0;
    if let Some(icon) = icon {
        let r = Rect::from_center_size(pos2(x + 5.5, rect.center().y), Vec2::splat(size + 6.0));
        icons::paint(ui.painter(), icon, r, text);
        x += icon_w;
    }
    let at = Align2::LEFT_CENTER.anchor_size(pos2(x, rect.center().y), galley.size());
    ui.painter().galley(at.min, galley, text);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// `.play-big`: the round accent button under a detail header.
pub fn play_big(ui: &mut Ui, p: &Palette) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(62.0), Sense::click());
    let (radius, fill) = if response.hovered() {
        (31.0 * 1.04, p.accent_hover)
    } else {
        (31.0, p.accent)
    };
    shadow(ui.painter(), p, rect, CornerRadius::same(31));
    ui.painter().circle_filled(rect.center(), radius, fill);
    let icon = Rect::from_center_size(rect.center(), Vec2::splat(19.0));
    icons::paint(ui.painter(), Icon::Play, icon, Color32::WHITE);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// `.q-toggle`: the 38 x 22 switch.
pub fn toggle(ui: &mut Ui, p: &Palette, rect: Rect, id: Id, on: bool) -> Response {
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let t = ui.ctx().animate_bool_with_time(id, on, 0.15);
    let fill = lerp_color(p.border, p.accent, t);
    ui.painter()
        .rect_filled(rect, CornerRadius::same(255), fill);
    let x = rect.left() + 11.0 + 16.0 * t;
    ui.painter()
        .circle_filled(pos2(x, rect.center().y), 9.0, Color32::WHITE);
    response
}

/// A heart (`.fav-btn`) centred in `rect`. It shows when `on`, or when
/// `visible` (the row under the pointer).
pub fn heart(ui: &Ui, p: &Palette, rect: Rect, id: Id, on: bool, visible: bool) -> Response {
    let hit = Rect::from_center_size(rect.center(), Vec2::splat(23.0));
    let response = ui
        .interact(hit, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if on {
            "Remove from Favorites"
        } else {
            "Add to Favorites"
        });
    if !on && !visible {
        return response;
    }
    let hover = response.hovered();
    let size = if hover { 15.0 * 1.12 } else { 15.0 };
    let color = match (p.skin, on, hover) {
        (Skin::Frutiger, true, _) => Color32::from_rgb(0xf5, 0x00, 0x57),
        (Skin::Frutiger, false, false) => Color32::from_rgba_unmultiplied(2, 119, 189, 191),
        (Skin::Frutiger, false, true) => Color32::from_rgb(0xff, 0x40, 0x81),
        (Skin::Cyberpunk, true, _) => Color32::from_rgb(0xff, 0x00, 0xff),
        (Skin::Cyberpunk, false, false) => p.text,
        (Skin::Cyberpunk, false, true) => Color32::WHITE,
        (Skin::Normal, true, _) => Color32::from_rgb(0xff, 0x00, 0x00),
        (Skin::Normal, false, false) => p.faint,
        (Skin::Normal, false, true) => p.text,
    };
    if p.skin == Skin::Cyberpunk && on {
        ui.painter().add(Shape::Rect(
            RectShape::filled(
                Rect::from_center_size(rect.center(), Vec2::splat(9.0)),
                CornerRadius::same(5),
                color.gamma_multiply(0.6),
            )
            .with_blur_width(14.0),
        ));
    }
    let icon = Rect::from_center_size(rect.center(), Vec2::splat(size));
    let which = if on { Icon::HeartFilled } else { Icon::Heart };
    icons::paint(ui.painter(), which, icon, color);
    response
}

/// `.genre-chip`. Returns the response and the chip's width; 4 px follow it.
pub fn chip(ui: &Ui, p: &Palette, id: Id, left_center: Pos2, label: &str) -> (Response, f32) {
    let galley = elided(
        ui,
        label,
        font(400, 12.0),
        Color32::PLACEHOLDER,
        f32::INFINITY,
    );
    let width = galley.size().x + 18.0;
    let rect = Rect::from_min_size(pos2(left_center.x, left_center.y - 10.0), vec2(width, 20.0));
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let (fill, text) = if response.hovered() {
        (p.accent, Color32::BLACK)
    } else {
        (p.row_hover, p.dim)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
    let at = Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size());
    ui.painter().galley(at.min, galley, text);
    (response, width)
}

/// A range input: a 4 px track filled to `value` (0..=1), a knob while
/// `reveal`. While held, returns the pointer's value.
pub fn slider(
    ui: &Ui,
    p: &Palette,
    rect: Rect,
    id: Id,
    value: f32,
    reveal: bool,
) -> (Response, Option<f32>) {
    let response = ui
        .interact(rect.expand2(vec2(0.0, 6.0)), id, Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::PointingHand);
    let held = response.is_pointer_button_down_on() || response.clicked();
    let picked = held
        .then(|| response.interact_pointer_pos())
        .flatten()
        // The knob's centre travels between 6 px insets.
        .map(|at| ((at.x - rect.left() - 6.0) / (rect.width() - 12.0)).clamp(0.0, 1.0));
    let value = picked.unwrap_or(value).clamp(0.0, 1.0);
    let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), 4.0));
    ui.painter()
        .rect_filled(bar, CornerRadius::same(2), p.border);
    let mut filled = bar;
    filled.set_width(bar.width() * value);
    if value > 0.0 {
        let fill = match p.skin {
            Skin::Cyberpunk => p.text,
            _ if reveal => p.accent_hover,
            _ => p.accent,
        };
        ui.painter()
            .rect_filled(filled, CornerRadius::same(2), fill);
    }
    if reveal || held {
        let x = bar.left() + 6.0 + (bar.width() - 12.0) * value;
        ui.painter()
            .circle_filled(pos2(x, bar.center().y), 6.0, p.text);
    }
    (response, picked)
}

// ---- pictures

/// A CSS box with a 1 px border: the border lies over the box's own fill, which
/// egui's `Painter::rect` does not do (it shows what is behind the box).
pub fn bordered(
    painter: &Painter,
    rect: Rect,
    round: impl Into<CornerRadius>,
    fill: Color32,
    stroke: Stroke,
) {
    let round = round.into();
    painter.rect_filled(rect, round, fill);
    painter.rect_stroke(rect, round, stroke, StrokeKind::Inside);
}

/// `box-shadow: var(--shadow)`.
pub fn shadow(painter: &Painter, p: &Palette, rect: Rect, round: CornerRadius) {
    let shadow = Shadow {
        offset: [0, 8],
        blur: 30,
        spread: 0,
        color: p.shadow,
    };
    painter.add(shadow.as_shape(rect, round));
}

/// A square cover, or the placeholder while it loads or when there is none.
pub fn art(
    painter: &Painter,
    app: &mut AppState,
    rect: Rect,
    path: Option<&Path>,
    size: ArtSize,
    round: CornerRadius,
) {
    match path.and_then(|path| app.art.get(path, size)) {
        Some(texture) => {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            painter.add(Shape::Rect(
                RectShape::filled(rect, round, Color32::WHITE).with_texture(texture, uv),
            ));
        }
        // Still loading: a quiet box, so the placeholder does not flash.
        None if path.is_some() => {
            painter.rect_filled(rect, round, app.theme.panel);
        }
        None => placeholder(painter, rect, round),
    }
}

/// `assets/placeholder-cover.svg`.
pub fn placeholder(painter: &Painter, rect: Rect, round: CornerRadius) {
    let from = Color32::from_rgb(0x3a, 0x3a, 0x44);
    let to = Color32::from_rgb(0x23, 0x23, 0x2a);
    // Flat under a gradient inset by the corner radius, so corners stay round.
    painter.rect_filled(rect, round, lerp_color(from, to, 0.5));
    let inner = rect.shrink(f32::from(round.nw) * 0.3);
    if round.nw < 30 {
        let mut mesh = Mesh::default();
        mesh.colored_vertex(inner.left_top(), from);
        mesh.colored_vertex(inner.right_top(), lerp_color(from, to, 0.5));
        mesh.colored_vertex(inner.right_bottom(), to);
        mesh.colored_vertex(inner.left_bottom(), lerp_color(from, to, 0.5));
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(Shape::mesh(mesh));
    }
    let s = rect.width() / 300.0;
    let c = rect.center();
    let grey = Color32::from_rgb(0x8a, 0x8a, 0x96);
    let stroke = Stroke::new(10.0 * s, grey);
    painter.circle_stroke(c, 58.0 * s, stroke);
    painter.circle_filled(c, 10.0 * s, grey);
    for dir in [
        vec2(0.0, -1.0),
        vec2(0.0, 1.0),
        vec2(-1.0, 0.0),
        vec2(1.0, 0.0),
    ] {
        painter.line_segment([c + dir * 58.0 * s, c + dir * 92.0 * s], stroke);
    }
}
