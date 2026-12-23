//! Modal dialogs and the blurred backdrop behind them and behind the drop
//! overlay.

use std::sync::{Arc, Mutex};

use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::{
    Align, Align2, Color32, ColorImage, CursorIcon, FontFamily, FontId, Id, Key, Layout, Modifiers,
    Order, Rect, RichText, Sense, Stroke, TextEdit, TextureHandle, TextureOptions, Ui, UiBuilder,
    Vec2, pos2, vec2,
};

use crate::actions::{MenuRequest, Modal};
use crate::art::ArtSize;
use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::widgets::{self, put};

const NAME_MAX: usize = 120;
const DESC_MAX: usize = 500;
/// Placeholder text.
const HINT: Color32 = Color32::from_rgb(0x75, 0x75, 0x75);

// ---- the backdrop

/// `backdrop-filter: blur(2px)`: a picture of the window taken just before the
/// overlay appears, shrunk and softened.
#[derive(Default)]
pub struct Backdrop {
    frame: u8,
    waited: u8,
    size: Vec2,
    picture: Arc<Mutex<Option<TextureHandle>>>,
}

impl Backdrop {
    /// Call on every frame the overlay is up. False on the first two, which
    /// must be left uncovered for the picture; `loading` (covers still on
    /// their way) puts the picture off for up to half a second.
    pub fn ready(&mut self, ctx: &egui::Context, loading: bool) -> bool {
        match self.frame {
            0 => {
                self.frame = 1;
                self.waited = 0;
                self.size = ctx.content_rect().size();
                self.picture = Arc::default();
                ctx.request_repaint();
                false
            }
            1 if loading && self.waited < 30 => {
                self.waited += 1;
                ctx.request_repaint_after(std::time::Duration::from_millis(16));
                false
            }
            1 => {
                self.frame = 2;
                let slot = self.picture.clone();
                let ctx2 = ctx.clone();
                let ppp = ctx.pixels_per_point();
                // A few milliseconds of arithmetic, once per dialog.
                ctx.request_screenshot(move |image| {
                    let small = soften(&image, (2.0 * ppp).round().max(1.0) as usize);
                    let texture = ctx2.load_texture("backdrop", small, TextureOptions::LINEAR);
                    if let Ok(mut slot) = slot.lock() {
                        *slot = Some(texture);
                    }
                    ctx2.request_repaint();
                });
                ctx.request_repaint();
                false
            }
            _ => true,
        }
    }

    pub fn reset(&mut self) {
        if self.frame != 0 {
            *self = Self::default();
        }
    }

    /// The softened window behind `area`, then `dim` black over it. `screen`
    /// is the whole window, `round` the corners of `area`.
    pub fn paint(&self, painter: &egui::Painter, screen: Rect, area: Rect, round: u8, dim: f32) {
        // A resized window would stretch the old picture.
        if screen.size() == self.size
            && let Ok(slot) = self.picture.lock()
            && let Some(texture) = slot.as_ref()
        {
            let at = |p: egui::Pos2| ((p - screen.min) / screen.size()).to_pos2();
            let uv = Rect::from_min_max(at(area.min), at(area.max));
            painter.add(egui::Shape::Rect(
                egui::epaint::RectShape::filled(area, round, Color32::WHITE)
                    .with_texture(texture.id(), uv),
            ));
        }
        let shade = Color32::from_black_alpha((dim * 255.0) as u8);
        painter.rect_filled(area, round, shade);
    }
}

/// One pixel per `step` x `step` block (the mean of four samples in it), then
/// a 1-2-1 pass each way. Plain loops: this is also quick in a debug build.
fn soften(image: &ColorImage, step: usize) -> ColorImage {
    let [w, h] = image.resolution();
    let raw = image.as_raw();
    let (sw, sh) = ((w / step).max(1), (h / step).max(1));
    let (near, far) = (step / 4, step * 3 / 4);
    let mut small = vec![0u8; sw * sh * 4];
    for y in 0..sh {
        let rows = [
            (y * step + near).min(h - 1) * w,
            (y * step + far).min(h - 1) * w,
        ];
        for x in 0..sw {
            let a = (x * step + near).min(w - 1);
            let b = (x * step + far).min(w - 1);
            let at = [rows[0] + a, rows[0] + b, rows[1] + a, rows[1] + b];
            for c in 0..3 {
                let sum = u16::from(raw[at[0] * 4 + c])
                    + u16::from(raw[at[1] * 4 + c])
                    + u16::from(raw[at[2] * 4 + c])
                    + u16::from(raw[at[3] * 4 + c]);
                small[(y * sw + x) * 4 + c] = (sum / 4) as u8;
            }
            small[(y * sw + x) * 4 + 3] = 255;
        }
    }
    // Across, then down.
    for (stride, length) in [(1, sw), (sw, sh)] {
        let from = small.clone();
        for i in 0..sw * sh {
            let along = if stride == 1 { i % sw } else { i / sw };
            let before = if along == 0 { i } else { i - stride };
            let after = if along + 1 == length { i } else { i + stride };
            for c in 0..3 {
                let sum = u16::from(from[before * 4 + c])
                    + 2 * u16::from(from[i * 4 + c])
                    + u16::from(from[after * 4 + c]);
                small[i * 4 + c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    ColorImage::from_rgba_premultiplied([sw, sh], &small)
}

// ---- the dialogs

#[derive(Default)]
struct Form {
    name: String,
    desc: String,
    /// Frames on which the name field still asks for the keyboard.
    focus: u8,
    select_all: bool,
    /// The first track's cover, shown when there is no custom one.
    fallback: Option<std::path::PathBuf>,
}

#[derive(Default)]
pub struct State {
    form: Option<Form>,
    backdrop: Backdrop,
    /// Where the box was last drawn.
    pub(crate) rect: Option<Rect>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Answer {
    Stay,
    Cancel,
    Submit,
}

fn name_id() -> Id {
    Id::unique("modal-name")
}

fn open_form(app: &AppState, modal: &Modal) -> Form {
    let mut form = Form {
        focus: 2,
        ..Form::default()
    };
    if let Modal::EditPlaylist { id } = modal
        && let Some(playlist) = app.playlist(id)
    {
        form.name = playlist.name.clone();
        form.desc = playlist.description.clone();
        form.select_all = true;
        form.fallback = playlist
            .tracks(&app.refs())
            .iter()
            .find_map(|t| t.art_path.clone());
    }
    form
}

/// Draws `app.modal` (a [`crate::actions::Modal`]) over everything, and clears
/// it when it closes. Called every frame after the menu.
pub fn show(ctx: &egui::Context, app: &mut AppState, state: &mut State) {
    let Some(modal) = app.modal.take() else {
        state.form = None;
        state.rect = None;
        state.backdrop.reset();
        return;
    };
    let form = state.form.get_or_insert_with(|| open_form(app, &modal));
    if !state.backdrop.ready(ctx, app.art.pending() > 0) {
        app.modal = Some(modal);
        return;
    }

    // Keys first, so the fields do not take them.
    let mut answer = Answer::Stay;
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        answer = Answer::Cancel;
        app.menu = None;
    }
    if matches!(modal, Modal::Confirm { .. })
        && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
    {
        answer = Answer::Submit;
    }

    let p = app.theme;
    let screen = ctx.content_rect();
    let width = 440.0f32.min(screen.width() * 0.9);
    egui::Area::new(Id::unique("modal"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_clip_rect(screen);
            let overlay = ui.allocate_rect(screen, Sense::click_and_drag());
            state.backdrop.paint(ui.painter(), screen, screen, 0, 0.5);

            let inner = width - 50.0;
            let message = match &modal {
                Modal::Confirm { message, .. } => Some(widgets::paragraph(
                    ui,
                    message,
                    font(400, 14.0),
                    p.text,
                    inner,
                    20.0,
                    12,
                )),
                _ => None,
            };
            let height = match &modal {
                Modal::NewPlaylist { .. } => 350.0,
                Modal::EditPlaylist { .. } => 350.0 + 102.0,
                Modal::Confirm { .. } => {
                    50.0 + message.as_ref().map_or(0.0, |m| m.size().y) + 22.0 + 38.0
                }
            };
            let rect = Rect::from_center_size(screen.center(), vec2(width, height));
            let rect = Rect::from_min_size(rect.min.floor(), rect.size());
            state.rect = Some(rect);
            let round = p.corner(14.0);
            widgets::shadow(ui.painter(), &p, rect, round);
            widgets::bordered(
                ui.painter(),
                rect,
                round,
                p.bg_elev,
                Stroke::new(1.0, p.border),
            );
            ui.interact(rect, Id::unique("modal-box"), Sense::click_and_drag());
            if overlay.clicked() {
                answer = Answer::Cancel;
            }

            let left = rect.left() + 25.0;
            let right = rect.right() - 25.0;
            let mut y = rect.top() + 25.0;
            let buttons = rect.bottom() - 25.0 - 38.0;
            let ok = match &modal {
                Modal::Confirm { ok, .. } => {
                    if let Some(message) = message {
                        put(ui.painter(), pos2(left, y), Align2::LEFT_TOP, message);
                    }
                    ok.clone()
                }
                Modal::NewPlaylist { .. } => "Create".to_string(),
                Modal::EditPlaylist { .. } => "Save".to_string(),
            };

            if !matches!(modal, Modal::Confirm { .. }) {
                let title = match &modal {
                    Modal::EditPlaylist { .. } => "Edit Playlist",
                    _ => "New Playlist",
                };
                let title = widgets::elided(ui, title, font(800, 20.0), p.text, inner);
                put(
                    ui.painter(),
                    pos2(left, y + 13.0),
                    Align2::LEFT_CENTER,
                    title,
                );
                y += 26.0;
                if let Modal::EditPlaylist { id } = &modal {
                    y += 10.0;
                    photo_row(ui, app, id, form, pos2(left, y));
                    y += 92.0;
                }
                y += 14.0;
                if fields(ui, app, form, left, right, y) {
                    answer = Answer::Submit;
                }
            }

            let row = Rect::from_min_max(pos2(left, buttons), pos2(right, buttons + 38.0));
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(row)
                    .layout(Layout::right_to_left(Align::Min)),
            );
            child.spacing_mut().item_spacing.x = 10.0;
            if widgets::button(&mut child, &p, &ok, true).clicked() {
                answer = Answer::Submit;
            }
            if widgets::button(&mut child, &p, "Cancel", false).clicked() {
                answer = Answer::Cancel;
            }
        });

    match answer {
        Answer::Stay => {
            if app.modal.is_none() {
                app.modal = Some(modal);
            }
        }
        Answer::Cancel => close(ctx, state),
        Answer::Submit => {
            let name = state
                .form
                .as_ref()
                .map_or_else(String::new, |f| f.name.trim().to_string());
            let desc = state
                .form
                .as_ref()
                .map_or_else(String::new, |f| f.desc.trim().to_string());
            if name.is_empty() && !matches!(modal, Modal::Confirm { .. }) {
                // Stay, with the keyboard back in the name field.
                if let Some(form) = &mut state.form {
                    form.focus = 2;
                }
                app.modal = Some(modal);
                ctx.request_repaint();
                return;
            }
            close(ctx, state);
            submit(app, modal, &name, &desc);
        }
    }
}

fn close(ctx: &egui::Context, state: &mut State) {
    state.form = None;
    state.rect = None;
    state.backdrop.reset();
    ctx.memory_mut(|m| {
        if let Some(focused) = m.focused() {
            m.surrender_focus(focused);
        }
    });
    ctx.request_repaint();
}

fn submit(app: &mut AppState, modal: Modal, name: &str, desc: &str) {
    match modal {
        Modal::NewPlaylist { mut seed } => {
            let add = !seed.is_empty();
            seed.retain(|id| !id.is_empty());
            let id = app.create_playlist(name, desc, &[]);
            if add {
                app.add_to_playlist(&id, &seed);
            } else {
                app.navigate(Route::Playlist(id));
            }
        }
        Modal::EditPlaylist { id } => {
            app.update_playlist(&id, |p| {
                p.name = name.to_string();
                p.description = desc.to_string();
            });
        }
        Modal::Confirm { action, .. } => action(app),
    }
}

/// The cover button of the edit dialog and its hint.
fn photo_row(ui: &mut Ui, app: &mut AppState, id: &str, form: &Form, at: egui::Pos2) {
    let p = app.theme;
    let cover = app
        .playlist(id)
        .and_then(|pl| pl.cover_path.clone())
        .or_else(|| form.fallback.clone());
    let rect = Rect::from_min_size(at, Vec2::splat(92.0));
    let response = ui
        .interact(rect, Id::unique("modal-photo"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Change cover photo");
    let round = p.corner(10.0);
    let fill = if cover.is_some() { p.panel } else { p.accent };
    widgets::bordered(ui.painter(), rect, round, fill, Stroke::new(1.0, p.border));
    if let Some(cover) = &cover {
        widgets::art(
            ui.painter(),
            app,
            rect.shrink(1.0),
            Some(cover),
            ArtSize::Full(184),
            p.corner(9.0),
        );
    }
    if response.hovered() {
        let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 25.0), rect.max);
        let mut corners = egui::CornerRadius::ZERO;
        corners.sw = round.sw;
        corners.se = round.se;
        ui.painter()
            .rect_filled(bar, corners, Color32::from_black_alpha(140));
        let text = widgets::spaced(ui, "EDIT", font(700, 11.0), Color32::WHITE, 0.5);
        put(ui.painter(), bar.center(), Align2::CENTER_CENTER, text);
    }
    if response.clicked() {
        app.menu = Some((
            pos2(rect.left(), rect.bottom() + 4.0),
            MenuRequest::PlaylistPhoto(id.to_string()),
        ));
    }
    let x = rect.right() + 14.0;
    let hint = widgets::elided(ui, "Cover photo", font(600, 13.0), p.text, 260.0);
    put(
        ui.painter(),
        pos2(x, rect.center().y - 9.0),
        Align2::LEFT_CENTER,
        hint,
    );
    let small = widgets::elided(
        ui,
        "Click the photo to change or remove it",
        font(400, 10.8),
        p.faint,
        260.0,
    );
    put(
        ui.painter(),
        pos2(x, rect.center().y + 10.0),
        Align2::LEFT_CENTER,
        small,
    );
}

fn label(ui: &Ui, app: &AppState, text: &str, left: f32, y: f32) {
    let galley = widgets::spaced(ui, text, font(700, 11.5), app.theme.dim, 0.4);
    put(
        ui.painter(),
        pos2(left, y + 7.5),
        Align2::LEFT_CENTER,
        galley,
    );
}

/// The box of an input, with the accent border while it has the keyboard.
fn input_box(ui: &Ui, app: &AppState, rect: Rect, id: Id) {
    let p = app.theme;
    let border = if ui.memory(|m| m.has_focus(id)) {
        p.accent
    } else {
        p.border
    };
    widgets::bordered(
        ui.painter(),
        rect,
        p.corner(8.0),
        p.panel,
        Stroke::new(1.0, border),
    );
}

/// Name and description from `y`. True when Enter was pressed in the name.
fn fields(
    ui: &mut Ui,
    app: &mut AppState,
    form: &mut Form,
    left: f32,
    right: f32,
    mut y: f32,
) -> bool {
    let p = app.theme;
    label(ui, app, "NAME", left, y);
    y += 15.0 + 6.0;

    let id = name_id();
    let rect = Rect::from_min_max(pos2(left, y), pos2(right, y + 40.0));
    if form.focus > 0 {
        form.focus -= 1;
        ui.memory_mut(|m| m.request_focus(id));
        if form.select_all {
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(form.name.chars().count()),
            )));
            state.store(ui.ctx(), id);
        }
        ui.ctx().request_repaint();
    }
    input_box(ui, app, rect, id);
    let edit = ui.put(
        rect.shrink2(vec2(13.0, 1.0)),
        TextEdit::singleline(&mut form.name)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(font(400, 14.0))
            .text_color(p.text)
            .align(Align2::LEFT_CENTER)
            .desired_width(rect.width() - 26.0)
            .char_limit(NAME_MAX)
            .hint_text(RichText::new("My playlist").color(HINT)),
    );
    let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    y = rect.bottom() + 14.0;

    label(ui, app, "DESCRIPTION", left, y);
    let count = widgets::elided(
        ui,
        &format!("{}/{DESC_MAX}", form.desc.chars().count()),
        font(500, 11.5),
        p.faint,
        120.0,
    );
    put(
        ui.painter(),
        pos2(right, y + 7.5),
        Align2::RIGHT_CENTER,
        count,
    );
    y += 15.0 + 6.0;

    let id = Id::unique("modal-desc");
    let rect = Rect::from_min_max(pos2(left, y), pos2(right, y + 100.0));
    input_box(ui, app, rect, id);
    let area = rect.shrink2(vec2(13.0, 11.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(area));
    child.set_clip_rect(area.intersect(ui.clip_rect()));
    let mono = FontId::new(14.0, FontFamily::Monospace);
    let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, wrap: f32| {
        let mut format = TextFormat::simple(mono.clone(), p.text);
        format.line_height = Some(19.6);
        let mut job = LayoutJob::default();
        job.wrap.max_width = wrap;
        job.append(text.as_str(), 0.0, format);
        ui.painter().layout_job(job)
    };
    egui::ScrollArea::vertical()
        .id_salt("modal-desc-scroll")
        .auto_shrink(false)
        .max_height(area.height())
        .show(&mut child, |ui| {
            ui.add(
                TextEdit::multiline(&mut form.desc)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .font(mono.clone())
                    .desired_width(area.width())
                    .desired_rows(4)
                    .char_limit(DESC_MAX)
                    .layouter(&mut layouter)
                    .hint_text(
                        RichText::new("Add an optional description…")
                            .font(mono.clone())
                            .color(HINT),
                    ),
            );
        });
    // The textarea's resize corner.
    for d in [4.0, 8.0] {
        let corner = rect.max - vec2(3.0, 3.0);
        ui.painter().line_segment(
            [corner - vec2(d, 0.0), corner - vec2(0.0, d)],
            Stroke::new(1.0, HINT),
        );
    }
    entered
}
