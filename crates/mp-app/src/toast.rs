//! The pill above the player bar. One message at a time, for 1.8 s.

use std::time::{Duration, Instant};

use egui::{Align2, Color32, CornerRadius, Id, LayerId, Order, Rect, pos2, vec2};

use crate::fonts::font;
use crate::theme::{PLAYER_H, Palette};

const SHOWN: f32 = 1.8;
const FADE: f32 = 0.25;

#[derive(Default)]
pub struct Toasts {
    current: Option<(String, Instant)>,
}

impl Toasts {
    pub fn push(&mut self, message: String) {
        self.current = Some((message, Instant::now()));
    }

    /// The message now showing.
    pub fn message(&self) -> Option<&str> {
        self.current.as_ref().map(|c| c.0.as_str())
    }

    pub fn show(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some((message, since)) = &self.current else {
            return;
        };
        let age = since.elapsed().as_secs_f32();
        if age >= SHOWN + FADE {
            self.current = None;
            return;
        }
        let alpha = 1.0 - ((age - SHOWN) / FADE).clamp(0.0, 1.0);
        if age < SHOWN {
            ctx.request_repaint_after(Duration::from_secs_f32(SHOWN - age));
        } else {
            ctx.request_repaint();
        }
        // Above the page and the queue, under dialogs.
        let painter = ctx.layer_painter(LayerId::new(Order::Middle, Id::unique("toast")));
        let screen = ctx.content_rect();
        let galley = painter.layout_no_wrap(message.clone(), font(600, 13.5), Color32::WHITE);
        let size = galley.size() + vec2(40.0, 22.0);
        let rect = Rect::from_center_size(
            pos2(
                screen.center().x,
                screen.bottom() - PLAYER_H - 18.0 - size.y / 2.0,
            ),
            size,
        );
        let shadow = egui::epaint::Shadow {
            offset: [0, 8],
            blur: 30,
            spread: 0,
            color: p.shadow.gamma_multiply(alpha),
        };
        painter.add(shadow.as_shape(rect, CornerRadius::same(255)));
        painter.rect_filled(
            rect,
            CornerRadius::same(255),
            p.accent.gamma_multiply(alpha),
        );
        let at = Align2::CENTER_CENTER.anchor_size(rect.center(), galley.size());
        painter.galley_with_override_text_color(
            at.min,
            galley,
            Color32::WHITE.gamma_multiply(alpha),
        );
    }
}
