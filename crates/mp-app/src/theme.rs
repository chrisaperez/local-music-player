//! Colours, the thirteen accents and the two complex themes.

use egui::{Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Shape, pos2};

pub const SIDEBAR_W: f32 = 248.0;
pub const PLAYER_H: f32 = 88.0;
pub const QUEUE_W: f32 = 348.0;
/// The strip at the top that drags the window.
pub const TITLEBAR_H: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skin {
    Normal,
    Frutiger,
    Cyberpunk,
}

pub struct Accent {
    pub id: &'static str,
    pub accent: Color32,
    pub hover: Color32,
    /// Row of the picker: warm, cool, neutral.
    pub group: u8,
}

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const fn accent(id: &'static str, a: u32, h: u32, group: u8) -> Accent {
    Accent {
        id,
        accent: rgb(a),
        hover: rgb(h),
        group,
    }
}

pub const ACCENTS: [Accent; 13] = [
    accent("rose", 0xff5d8f, 0xff85ac, 0),
    accent("red", 0xff5252, 0xff7b7b, 0),
    accent("orange", 0xff8a1f, 0xffa64d, 0),
    accent("amber", 0xffb524, 0xffca5c, 0),
    accent("gold", 0xffd60a, 0xffe45c, 0),
    accent("green", 0x2be86a, 0x58f08e, 1),
    accent("teal", 0x1fdcc6, 0x52e8d6, 1),
    accent("cyan", 0x1ad4f0, 0x54e0f5, 1),
    accent("blue", 0x3d9bff, 0x6fb6ff, 1),
    accent("purple", 0xa36bff, 0xbd92ff, 1),
    accent("frutiger", 0x3d9bff, 0x6fb6ff, 2),
    accent("grey", 0x8b94a6, 0xa6aebd, 2),
    accent("cyberpunk", 0xff00ff, 0xff33ff, 2),
];

/// The accent for an id from settings, following the two retired ids. Unknown
/// ids are green.
pub fn accent_for(id: &str) -> &'static Accent {
    let id = match id {
        "pink" => "rose",
        "indigo" => "purple",
        other => other,
    };
    ACCENTS.iter().find(|a| a.id == id).unwrap_or(&ACCENTS[5])
}

/// `--swatch-bg`: a gradient for the two themes, the accent otherwise.
pub fn swatch_stops(a: &Accent) -> [Color32; 3] {
    match a.id {
        "frutiger" => [rgb(0x0099cc), rgb(0xffffff), rgb(0x66ccff)],
        "cyberpunk" => [rgb(0xff00ff), rgb(0x00ffff), rgb(0xffff00)],
        _ => [a.accent; 3],
    }
}

/// Every colour a view needs. `Copy`, so take it once: `let p = app.theme;`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub skin: Skin,
    /// Solid window background. Frutiger paints a gradient instead, see
    /// [`Palette::fill_bg`].
    pub bg: Color32,
    pub bg_elev: Color32,
    pub sidebar: Color32,
    pub panel: Color32,
    pub panel_hover: Color32,
    pub row_hover: Color32,
    pub row_active: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub faint: Color32,
    pub border: Color32,
    pub shadow: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    /// `--radius`.
    pub radius: f32,
}

fn a(r: u8, g: u8, b: u8, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, (alpha * 255.0).round() as u8)
}

impl Palette {
    pub fn new(accent_id: &str, dark: bool) -> Self {
        let acc = accent_for(accent_id);
        let skin = match acc.id {
            "frutiger" => Skin::Frutiger,
            "cyberpunk" => Skin::Cyberpunk,
            _ => Skin::Normal,
        };
        let mut p = if dark {
            Self {
                dark,
                skin,
                bg: rgb(0x0a0a0c),
                bg_elev: rgb(0x121214),
                sidebar: rgb(0x000000),
                panel: rgb(0x18181b),
                panel_hover: rgb(0x232327),
                row_hover: a(255, 255, 255, 0.07),
                row_active: a(29, 185, 84, 0.16),
                text: rgb(0xf2f2f3),
                dim: rgb(0xa7a7ad),
                faint: rgb(0x6e6e76),
                border: a(255, 255, 255, 0.08),
                shadow: a(0, 0, 0, 0.5),
                accent: acc.accent,
                accent_hover: acc.hover,
                radius: 8.0,
            }
        } else {
            Self {
                dark,
                skin,
                bg: rgb(0xffffff),
                bg_elev: rgb(0xf6f6f7),
                sidebar: rgb(0xf1f1f3),
                panel: rgb(0xffffff),
                panel_hover: rgb(0xececef),
                row_hover: a(0, 0, 0, 0.05),
                row_active: a(29, 185, 84, 0.14),
                text: rgb(0x18181b),
                dim: rgb(0x5a5a63),
                faint: rgb(0x9a9aa3),
                border: a(0, 0, 0, 0.1),
                shadow: a(0, 0, 0, 0.16),
                accent: acc.accent,
                accent_hover: acc.hover,
                radius: 8.0,
            }
        };
        match skin {
            Skin::Frutiger => {
                p.dark = false;
                p.bg = rgb(0x29b6f6);
                p.bg_elev = a(255, 255, 255, 0.5);
                p.sidebar = a(255, 255, 255, 0.4);
                p.panel = a(255, 255, 255, 0.7);
                p.panel_hover = a(255, 255, 255, 0.85);
                p.row_hover = a(255, 255, 255, 0.5);
                p.row_active = a(255, 255, 255, 0.9);
                p.text = rgb(0x01579b);
                p.dim = rgb(0x0277bd);
                p.faint = rgb(0x0288d1);
                p.border = a(255, 255, 255, 0.25);
                p.shadow = a(2, 119, 189, 0.25);
                p.radius = 12.0;
            }
            Skin::Cyberpunk => {
                p.dark = true;
                p.bg = rgb(0x050510);
                p.bg_elev = rgb(0x090915);
                p.sidebar = rgb(0x03030a);
                p.panel = rgb(0x0a0a20);
                p.panel_hover = rgb(0x151530);
                p.row_hover = a(255, 0, 255, 0.15);
                p.row_active = a(0, 255, 255, 0.2);
                p.text = rgb(0x00ffff);
                p.dim = rgb(0xff00ff);
                p.faint = rgb(0xffff00);
                p.border = rgb(0xff00ff);
                p.shadow = a(255, 0, 255, 0.5);
                p.radius = 0.0;
            }
            Skin::Normal => {}
        }
        p
    }

    /// A corner radius, squared off by the cyberpunk theme where the CSS uses
    /// `--radius`.
    pub fn corner(&self, r: f32) -> CornerRadius {
        CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
    }

    /// The window background behind `rect`. `window` is the whole window, which
    /// the Frutiger gradient spans.
    pub fn fill_bg(&self, painter: &Painter, rect: Rect, window: Rect) {
        if self.skin != Skin::Frutiger {
            painter.rect_filled(rect, 0.0, self.bg);
            return;
        }
        // linear-gradient(150deg, #b2ff59 0%, #18ffff 30%, #29b6f6 70%, #0277bd 100%)
        let stops = [
            (0.0, rgb(0xb2ff59)),
            (0.3, rgb(0x18ffff)),
            (0.7, rgb(0x29b6f6)),
            (1.0, rgb(0x0277bd)),
        ];
        let dir = egui::vec2(0.5, 0.866);
        let half = (window.width() * dir.x + window.height() * dir.y) / 2.0;
        let at = |p: Pos2| ((p - window.center()).dot(dir) / half + 1.0) / 2.0;
        let color = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            let i = stops.iter().rposition(|s| s.0 <= t).unwrap_or(0).min(2);
            let (a, b) = (stops[i], stops[i + 1]);
            lerp_color(a.1, b.1, (t - a.0) / (b.0 - a.0))
        };
        const N: u32 = 12;
        let mut mesh = Mesh::default();
        for y in 0..=N {
            for x in 0..=N {
                let p = pos2(
                    rect.left() + rect.width() * x as f32 / N as f32,
                    rect.top() + rect.height() * y as f32 / N as f32,
                );
                mesh.colored_vertex(p, color(at(p)));
            }
        }
        for y in 0..N {
            for x in 0..N {
                let i = y * (N + 1) + x;
                mesh.add_triangle(i, i + 1, i + N + 1);
                mesh.add_triangle(i + 1, i + N + 2, i + N + 1);
            }
        }
        painter.add(Shape::mesh(mesh));
    }
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgba_premultiplied(
        f(a.r(), b.r()),
        f(a.g(), b.g()),
        f(a.b(), b.b()),
        f(a.a(), b.a()),
    )
}

/// Sets egui's own widgets (text fields, scroll bars, tooltips) to match.
pub fn apply(ctx: &egui::Context, p: &Palette) {
    let p = *p;
    ctx.set_theme(if p.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.all_styles_mut(move |style| {
        let mut v = if p.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        // Plain coverage, as Chrome draws text; egui's dark-mode boost makes
        // every weight look one step bolder.
        v.text_options.color_transfer_function = egui::epaint::FontColorTransferFunction::Off;
        // Nor does Chrome on macOS snap stems to whole pixels.
        v.text_options.font_hinting = false;
        v.panel_fill = p.bg;
        v.window_fill = p.panel;
        v.window_stroke = egui::Stroke::new(1.0, p.border);
        // Also the scroll bar's track, which CSS leaves clear.
        v.extreme_bg_color = Color32::TRANSPARENT;
        v.text_edit_bg_color = Some(Color32::TRANSPARENT);
        v.override_text_color = Some(p.text);
        v.weak_text_color = Some(p.faint);
        v.selection.bg_fill = p.accent.gamma_multiply(0.45);
        v.selection.stroke = egui::Stroke::new(1.0, p.text);
        v.text_cursor.stroke = egui::Stroke::new(1.0, p.text);
        // Scroll bar handle: --border, --text-faint under the pointer.
        v.widgets.inactive.bg_fill = p.border;
        v.widgets.inactive.fg_stroke.color = p.border;
        v.widgets.hovered.bg_fill = p.faint;
        v.widgets.hovered.fg_stroke.color = p.faint;
        v.widgets.active.bg_fill = p.faint;
        v.widgets.active.fg_stroke.color = p.faint;
        style.visuals = v;
        // An 11 px bar with a 5 px handle, as the ::-webkit-scrollbar rules.
        let mut scroll = egui::style::ScrollStyle::solid();
        scroll.bar_width = 5.0;
        scroll.bar_inner_margin = 3.0;
        scroll.bar_outer_margin = 3.0;
        scroll.foreground_color = false;
        scroll.dormant_background_opacity = 0.0;
        scroll.active_background_opacity = 0.0;
        scroll.interact_background_opacity = 0.0;
        scroll.fade.strength = 0.0;
        style.spacing.scroll = scroll;
        // The page must not reflow while a scroll bar slides in.
        style.animation_time = 0.0;
        style.spacing.item_spacing = egui::vec2(0.0, 0.0);
        style.interaction.selectable_labels = false;
    });
}
