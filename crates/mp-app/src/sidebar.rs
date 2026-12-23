//! The sidebar (`#sidebar`).

use egui::{Align2, CornerRadius, CursorIcon, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::widgets::{self, put};

pub fn show(ui: &mut Ui, app: &mut AppState, rect: Rect) {
    let p = app.theme;
    ui.painter().rect_filled(rect, 0.0, p.sidebar);
    ui.painter().vline(
        rect.right() - 0.5,
        rect.y_range(),
        Stroke::new(1.0, p.border),
    );
    let (left, right) = (rect.left() + 12.0, rect.right() - 13.0);

    let brand = widgets::spaced(ui, "Music Player", font(800, 19.0), p.text, 0.3);
    put(
        ui.painter(),
        pos2(left + 10.0, rect.top() + 58.5),
        Align2::LEFT_CENTER,
        brand,
    );

    let active = app.nav.route().parent();
    let mut y = rect.top() + 89.0;
    let item = |ui: &mut Ui,
                app: &mut AppState,
                y: f32,
                label: &str,
                route: Route,
                count: Option<usize>| {
        let area = Rect::from_min_max(pos2(left, y), pos2(right, y + 37.0));
        let response = ui
            .interact(area, ui.scope_id().with(("nav", label)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let on = active.as_ref() == Some(&route);
        if on {
            ui.painter()
                .rect_filled(area, CornerRadius::same(6), p.panel_hover);
        }
        let color = if on || response.hovered() {
            p.text
        } else {
            p.dim
        };
        let text = widgets::elided(ui, label, font(600, 14.5), color, area.width() - 48.0);
        put(
            ui.painter(),
            pos2(left + 12.0, area.center().y),
            Align2::LEFT_CENTER,
            text,
        );
        if let Some(n) = count.filter(|n| *n > 0) {
            let n = widgets::elided(ui, &n.to_string(), font(600, 11.0), p.faint, 40.0);
            put(
                ui.painter(),
                pos2(right - 12.0, area.center().y),
                Align2::RIGHT_CENTER,
                n,
            );
        }
        if response.clicked() {
            app.navigate(route);
        }
    };
    for (label, route) in [
        ("Songs", Route::Songs),
        ("Albums", Route::Albums),
        ("Artists", Route::Artists),
        ("Genres", Route::Genres),
        ("Favorites", Route::Favorites),
        ("Recaps", Route::Recaps),
        ("Playlists", Route::Playlists),
        ("Settings", Route::Settings),
    ] {
        item(ui, app, y, label, route, None);
        y += 39.0;
    }
    y -= 3.0;

    let header = widgets::spaced(ui, "MADE FOR YOU", font(700, 11.0), p.faint, 0.8);
    put(
        ui.painter(),
        pos2(left + 12.0, y + 29.5),
        Align2::LEFT_CENTER,
        header,
    );
    y += 45.0;
    let (repeat, discover) = (app.on_repeat.len(), app.discover.len());
    item(ui, app, y, "On Repeat", Route::OnRepeat, Some(repeat));
    item(
        ui,
        app,
        y + 37.0,
        "Discover Mix",
        Route::Discover,
        Some(discover),
    );

    // The footer.
    let button = Rect::from_min_max(
        pos2(left, rect.bottom() - 12.0 - 38.0),
        pos2(right, rect.bottom() - 12.0),
    );
    ui.painter().hline(
        left..=right,
        button.top() - 10.5,
        Stroke::new(1.0, p.border),
    );
    let response = ui
        .interact(button, ui.scope_id().with("rescan"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let (fill, color) = if response.hovered() {
        (p.panel_hover, p.text)
    } else {
        (p.panel, p.dim)
    };
    widgets::bordered(
        ui.painter(),
        button,
        CornerRadius::same(7),
        fill,
        Stroke::new(1.0, p.border),
    );
    let text = widgets::elided(ui, "Resync", font(600, 13.5), color, button.width());
    put(
        ui.painter(),
        button.left_center() + vec2(13.0, 0.0),
        Align2::LEFT_CENTER,
        text,
    );
    if response.clicked() {
        app.rescan();
    }
}
