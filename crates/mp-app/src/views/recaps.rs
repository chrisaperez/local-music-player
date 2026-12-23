//! The Recaps screen (`renderRecaps`), and the accent gradient its cards share
//! with the recap page.

use egui::epaint::Mesh;
use egui::{Color32, CursorIcon, Painter, Pos2, Rect, Sense, Shape, Ui, pos2, vec2};
use mp_core::recap::{self, Period};

use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::widgets::{self, spaced};

const CARD_MIN: f32 = 240.0;
const CARD_GAP: f32 = 18.0;
const CARD_H: f32 = 168.0;

/// A translucent white or black stop of a `linear-gradient`.
#[derive(Clone, Copy)]
pub(super) struct Stop {
    pub value: f32,
    pub alpha: f32,
}

const fn white(alpha: f32) -> Stop {
    Stop {
        value: 255.0,
        alpha,
    }
}

const fn black(alpha: f32) -> Stop {
    Stop { value: 0.0, alpha }
}

/// The wash over the accent: a card's (`.recap-card.week`) or the hero's.
pub(super) fn wash(period: Period, hero: bool) -> (Stop, Stop) {
    match (period, hero) {
        (Period::Lifetime, _) => (black(0.20), black(0.52)),
        (_, true) => (white(0.16), black(0.22)),
        (Period::Week, false) => (white(0.20), white(0.0)),
        (Period::Month, false) => (white(0.04), black(0.16)),
        (Period::Year, false) => (black(0.04), black(0.34)),
    }
}

/// `linear-gradient(150deg, a, b)` over `base`, in a rounded rectangle with a
/// soft edge.
pub(super) fn gradient(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    base: Color32,
    a: Stop,
    b: Stop,
) {
    let dir = vec2(0.5, 0.866);
    let length = rect.width() * dir.x + rect.height() * dir.y;
    let color = |at: Pos2| {
        let t = ((at - rect.center()).dot(dir) / length + 0.5).clamp(0.0, 1.0);
        let premultiplied = egui::lerp(a.value * a.alpha..=b.value * b.alpha, t);
        let alpha = egui::lerp(a.alpha..=b.alpha, t);
        let mix = |c: u8| (f32::from(c) * (1.0 - alpha) + premultiplied).round() as u8;
        Color32::from_rgb(mix(base.r()), mix(base.g()), mix(base.b()))
    };
    let radius = radius.min(rect.height() / 2.0);
    let corners = [
        (rect.right_bottom() + vec2(-radius, -radius), 0.0f32),
        (rect.left_bottom() + vec2(radius, -radius), 90.0),
        (rect.left_top() + vec2(radius, radius), 180.0),
        (rect.right_top() + vec2(-radius, radius), 270.0),
    ];
    const STEPS: u32 = 12;
    let feather = 0.5 / painter.pixels_per_point();
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), color(rect.center()));
    for (centre, from) in corners {
        for step in 0..=STEPS {
            let angle = (from + 90.0 * step as f32 / STEPS as f32).to_radians();
            let out = vec2(angle.cos(), angle.sin());
            let inner = centre + out * (radius - feather);
            let outer = centre + out * (radius + feather);
            mesh.colored_vertex(inner, color(inner));
            mesh.colored_vertex(outer, Color32::TRANSPARENT);
        }
    }
    let points = 4 * (STEPS + 1);
    for i in 0..points {
        let (here, next) = (1 + 2 * i, 1 + 2 * ((i + 1) % points));
        mesh.add_triangle(0, here, next);
        mesh.add_triangle(here, here + 1, next);
        mesh.add_triangle(next, here + 1, next + 1);
    }
    painter.add(Shape::mesh(mesh));
}

/// White text on a gradient, with its `text-shadow`. `at` is the middle of its
/// left edge. Returns the width.
#[allow(clippy::too_many_arguments)]
pub(super) fn ink(
    ui: &Ui,
    at: Pos2,
    text: &str,
    weight: u16,
    size: f32,
    opacity: f32,
    spacing: f32,
) -> f32 {
    let galley = spaced(ui, text, font(weight, size), Color32::PLACEHOLDER, spacing);
    let pos = pos2(at.x, (at.y - galley.size().y / 2.0).round());
    let width = galley.size().x;
    ui.painter().galley(
        pos + vec2(0.0, 1.0),
        galley.clone(),
        Color32::from_black_alpha((46.0 * opacity) as u8),
    );
    ui.painter()
        .galley(pos, galley, Color32::WHITE.gamma_multiply(opacity));
    width
}

struct CardData {
    period: Period,
    kind: String,
    label: String,
    minutes: String,
    plays: String,
}

#[derive(Default)]
pub struct State {
    /// History, library and visit the cards were counted for.
    key: Option<(u64, u64, u64)>,
    /// Empty without any history.
    cards: Vec<CardData>,
}

fn build(app: &AppState) -> Vec<CardData> {
    let history = app.radio.history();
    if history.is_empty() {
        return Vec::new();
    }
    let now = chrono::Local::now();
    let refs = app.refs();
    Period::ALL
        .into_iter()
        .map(|period| {
            let range = recap::period_range(period, &now);
            let totals = recap::aggregate(&app.catalog, &history, &refs, &range, &chrono::Local);
            CardData {
                period,
                kind: range.kind.to_uppercase(),
                label: range.label,
                minutes: totals.minutes().to_string(),
                plays: format!("minutes · {} plays", totals.plays),
            }
        })
        .collect()
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    let key = (app.revs.history, app.revs.library, app.nav.uid());
    if state.key != Some(key) {
        state.key = Some(key);
        state.cards = build(app);
    }
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        widgets::view_head(
            ui,
            app,
            "Your Recaps",
            Some("A look at your listening — computed privately on your device"),
            |_, _| {},
        );
        if state.cards.is_empty() {
            widgets::empty_state(
                ui,
                &p,
                "No listening data yet",
                "Play some music and your weekly, monthly and yearly recaps will appear here.",
            );
            return;
        }
        let width = ui.available_width();
        let count = state.cards.len();
        let columns = (((width + CARD_GAP) / (CARD_MIN + CARD_GAP)) as usize).clamp(1, count);
        let w = (width - CARD_GAP * (columns - 1) as f32) / columns as f32;
        let rows = count.div_ceil(columns) as f32;
        let area = widgets::take(ui, rows * (CARD_H + CARD_GAP) - CARD_GAP);
        for (i, card) in state.cards.iter().enumerate() {
            let at = area.min
                + vec2(
                    (i % columns) as f32 * (w + CARD_GAP),
                    (i / columns) as f32 * (CARD_H + CARD_GAP),
                );
            let slot = Rect::from_min_size(at, vec2(w, CARD_H));
            let response = ui
                .interact(slot, ui.scope_id().with(("recap", i)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let lift = if response.hovered() { -3.0 } else { 0.0 };
            let rect = slot.translate(vec2(0.0, lift));
            widgets::shadow(ui.painter(), &p, rect, p.corner(18.0));
            let (a, b) = wash(card.period, false);
            gradient(ui.painter(), rect, 18.0, p.accent, a, b);
            let x = rect.left() + 22.0;
            let top = rect.top() + 22.0;
            ink(ui, pos2(x, top + 8.0), &card.kind, 700, 12.0, 0.85, 0.6);
            ink(ui, pos2(x, top + 35.0), &card.label, 800, 23.0, 1.0, 0.0);
            let bottom = rect.bottom() - 22.0;
            ink(
                ui,
                pos2(x, bottom - 34.5),
                &card.minutes,
                800,
                30.0,
                0.92,
                0.0,
            );
            ink(ui, pos2(x, bottom - 9.0), &card.plays, 400, 13.5, 0.92, 0.0);
            if response.clicked() {
                app.navigate(Route::Recap(card.period));
            }
        }
        let note = widgets::take(ui, 26.0 + 16.0);
        let text = widgets::elided(
            ui,
            "Only the song and time are recorded, and only on this Mac. Nothing is uploaded.",
            font(400, 12.0),
            p.faint,
            note.width(),
        );
        widgets::put(
            ui.painter(),
            pos2(note.left(), note.bottom() - 8.0),
            egui::Align2::LEFT_CENTER,
            text,
        );
    });
}
