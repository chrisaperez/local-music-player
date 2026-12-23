//! The top bar: back and forward, search, accent picker, theme switch.

use std::time::{Duration, Instant};

use egui::{
    Color32, CornerRadius, CursorIcon, Frame, Id, Margin, Mesh, Order, Pos2, Rect, Sense, Shape,
    Stroke, TextEdit, Ui, Vec2, pos2, vec2,
};
use mp_core::store::Theme;

use crate::fonts::font;
use crate::icons::{self, Icon};
use crate::nav::Route;
use crate::state::AppState;
use crate::theme::{ACCENTS, Accent, lerp_color, swatch_stops};
use crate::widgets;

pub const HEIGHT: f32 = 88.0;
const DEBOUNCE: Duration = Duration::from_millis(120);

#[derive(Default)]
pub struct State {
    /// When the search box last changed, until it is applied.
    typed: Option<Instant>,
    accent_open: bool,
    pub focus_search: bool,
}

/// The id of the search field.
pub fn search_id() -> Id {
    Id::unique("search-box")
}

pub fn show(ui: &mut Ui, app: &mut AppState, state: &mut State, rect: Rect) {
    let p = app.theme;
    // Under everything else: dragging the bar moves the window.
    drag_window(ui, rect, "topbar-drag");

    let y = rect.top() + 56.0;
    let mut x = rect.left() + 24.0;
    for (icon, enabled, hint, back) in [
        (Icon::ChevronLeft, app.nav.can_back(), "Back (⌘[)", true),
        (
            Icon::ChevronRight,
            app.nav.can_forward(),
            "Forward (⌘])",
            false,
        ),
    ] {
        let button = Rect::from_center_size(pos2(x + 16.0, y), Vec2::splat(32.0));
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui
            .interact(button, ui.scope_id().with(("history", back)), sense)
            .on_hover_text(hint);
        let hover = enabled && response.hovered();
        let alpha = if enabled { 1.0 } else { 0.35 };
        let fill = if hover { p.panel_hover } else { p.panel };
        ui.painter()
            .circle_filled(button.center(), 16.0, fill.gamma_multiply(alpha));
        ui.painter().circle_stroke(
            button.center(),
            15.5,
            Stroke::new(1.0, p.border.gamma_multiply(alpha)),
        );
        let color = if hover { p.text } else { p.dim };
        let at = Rect::from_center_size(button.center(), Vec2::splat(18.0));
        icons::paint(ui.painter(), icon, at, color.gamma_multiply(alpha));
        if response.clicked() {
            if back {
                app.back();
            } else {
                app.forward();
            }
        }
        x += 38.0;
    }
    x += 6.0;

    let seg = Rect::from_min_size(
        pos2(rect.right() - 24.0 - 102.0, y - 17.0),
        vec2(102.0, 34.0),
    );
    let accent = Rect::from_min_size(pos2(seg.left() - 10.0 - 34.0, y - 15.0), vec2(34.0, 30.0));
    let width = (accent.left() - 16.0 - x).min(420.0);
    search(
        ui,
        app,
        state,
        Rect::from_min_size(pos2(x, y - 20.0), vec2(width, 40.0)),
    );
    accent_picker(ui, app, state, accent);
    theme_switch(ui, app, seg);
}

/// Dragging the strip moves the window; a double click zooms it.
pub fn drag_window(ui: &Ui, rect: Rect, id: &str) {
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click_and_drag());
    if response.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        let zoomed = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::Maximized(!zoomed));
    }
}

fn search(ui: &mut Ui, app: &mut AppState, state: &mut State, rect: Rect) {
    let p = app.theme;
    let id = search_id();
    let focused = ui.memory(|m| m.has_focus(id));
    let stroke = if focused { p.accent } else { p.border };
    widgets::bordered(
        ui.painter(),
        rect,
        CornerRadius::same(20),
        p.panel,
        Stroke::new(1.0, stroke),
    );
    let icon = Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), Vec2::splat(11.0));
    icons::paint(ui.painter(), Icon::Search, icon, p.faint);

    let inner = Rect::from_min_max(
        pos2(rect.left() + 35.0, rect.top() + 1.0),
        pos2(rect.right() - 14.0, rect.bottom() - 1.0),
    );
    let hint = egui::RichText::new("Search songs, artists, or albums")
        .font(font(400, 14.0))
        .color(p.faint);
    let edit = TextEdit::singleline(&mut app.search_text)
        .id(id)
        .font(font(400, 14.0))
        .text_color(p.text)
        .hint_text(hint)
        .frame(Frame::NONE)
        .margin(Margin::ZERO)
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(inner.width());
    let response = ui.put(inner, edit);
    if std::mem::take(&mut state.focus_search) {
        response.request_focus();
    }
    if response.changed() {
        state.typed = Some(Instant::now());
    }
    if let Some(typed) = state.typed {
        let waited = typed.elapsed();
        if waited >= DEBOUNCE {
            state.typed = None;
            apply_search(app);
        } else {
            ui.ctx().request_repaint_after(DEBOUNCE - waited);
        }
    }
}

fn apply_search(app: &mut AppState) {
    let query = app.search_text.clone();
    let searching = matches!(app.nav.route(), Route::Search(_));
    if query.trim().is_empty() {
        if searching {
            app.replace_route(Route::Songs);
        }
    } else if searching {
        app.replace_route(Route::Search(query));
    } else {
        app.navigate(Route::Search(query));
    }
}

/// A disc filled with up to three colours at 135 degrees.
fn swatch(painter: &egui::Painter, center: Pos2, radius: f32, accent: &Accent) {
    let stops = swatch_stops(accent);
    if stops[0] == stops[2] && stops[0] == stops[1] {
        painter.circle_filled(center, radius, stops[0]);
        return;
    }
    let color = |at: Pos2| {
        let t =
            ((at - center).dot(Vec2::splat(std::f32::consts::FRAC_1_SQRT_2)) / radius + 1.0) / 2.0;
        if t < 0.5 {
            lerp_color(stops[0], stops[1], t * 2.0)
        } else {
            lerp_color(stops[1], stops[2], t * 2.0 - 1.0)
        }
    };
    const N: u32 = 32;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, stops[1]);
    for i in 0..N {
        let at = center + Vec2::angled(i as f32 / N as f32 * std::f32::consts::TAU) * radius;
        mesh.colored_vertex(at, color(at));
    }
    for i in 0..N {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % N);
    }
    painter.add(Shape::mesh(mesh));
}

fn accent_picker(ui: &mut Ui, app: &mut AppState, state: &mut State, button: Rect) {
    let p = app.theme;
    let response = ui
        .interact(button, ui.scope_id().with("accent"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Accent color");
    let fill = if response.hovered() {
        p.panel_hover
    } else {
        p.panel
    };
    widgets::bordered(
        ui.painter(),
        button,
        CornerRadius::same(15),
        fill,
        Stroke::new(1.0, p.border),
    );
    let current = crate::theme::accent_for(&app.settings.accent);
    swatch(ui.painter(), button.center(), 8.0, current);
    if response.clicked() {
        state.accent_open = !state.accent_open;
    }
    if !state.accent_open {
        return;
    }
    let size = vec2(226.0, 14.0 * 2.0 + 26.0 * 3.0 + 12.0 * 2.0 + 2.0);
    let pop = Rect::from_min_size(pos2(button.right() - size.x, button.top() + 40.0), size);
    let area = egui::Area::new(Id::unique("accent-pop"))
        .order(Order::Foreground)
        .fixed_pos(pop.min)
        .show(ui.ctx(), |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::click());
            widgets::shadow(ui.painter(), &p, rect, CornerRadius::same(14));
            widgets::bordered(
                ui.painter(),
                rect,
                CornerRadius::same(14),
                p.panel,
                Stroke::new(1.0, p.border),
            );
            let mut picked = None;
            for group in 0..3u8 {
                let row: Vec<&Accent> = ACCENTS.iter().filter(|a| a.group == group).collect();
                let width = row.len() as f32 * 26.0 + (row.len() as f32 - 1.0) * 12.0;
                let y = rect.top() + 15.0 + 13.0 + f32::from(group) * 38.0;
                for (i, a) in row.iter().enumerate() {
                    let c = pos2(rect.center().x - width / 2.0 + 13.0 + i as f32 * 38.0, y);
                    let hit = ui
                        .interact(
                            Rect::from_center_size(c, Vec2::splat(26.0)),
                            ui.scope_id().with(a.id),
                            Sense::click(),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(a.id);
                    let radius = if hit.hovered() { 14.5 } else { 13.0 };
                    if a.id == current.id {
                        ui.painter().circle_filled(c, radius + 4.0, p.text);
                        ui.painter().circle_filled(c, radius + 2.0, p.panel);
                    }
                    swatch(ui.painter(), c, radius, a);
                    if hit.clicked() {
                        picked = Some(a.id);
                    }
                }
            }
            picked
        });
    if let Some(id) = area.inner {
        app.set_accent(id);
        state.accent_open = false;
    }
    let outside = ui.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|at| !pop.contains(at) && !button.contains(at))
    });
    if outside {
        state.accent_open = false;
    }
}

fn theme_switch(ui: &mut Ui, app: &mut AppState, seg: Rect) {
    let p = app.theme;
    widgets::bordered(
        ui.painter(),
        seg,
        CornerRadius::same(17),
        p.panel,
        Stroke::new(1.0, p.border),
    );
    let choices = [
        (Theme::Light, Icon::Sun, "Light"),
        (Theme::System, Icon::Half, "Match system"),
        (Theme::Dark, Icon::Moon, "Dark"),
    ];
    for (i, (choice, icon, hint)) in choices.into_iter().enumerate() {
        let at = Rect::from_min_size(seg.min + vec2(4.0 + i as f32 * 32.0, 4.0), vec2(30.0, 26.0));
        let response = ui
            .interact(at, ui.scope_id().with(("theme", i)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(hint);
        let on = app.settings.theme == choice;
        if on {
            ui.painter()
                .rect_filled(at, CornerRadius::same(13), p.accent);
        }
        let color = if on { Color32::WHITE } else { p.dim };
        let size = if icon == Icon::Half { 14.0 } else { 13.0 };
        let glyph = Rect::from_center_size(at.center(), Vec2::splat(size));
        icons::paint(ui.painter(), icon, glyph, color);
        if response.clicked() {
            app.set_theme(choice);
        }
    }
}
