//! The Edit tags screen (`renderTagEditor`), single and bulk. Tags are read and
//! written on job threads; only changed fields are written, the library is
//! scanned again and the screen goes back. A refused write stays on screen.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use egui::{
    Align, Align2, Color32, CursorIcon, Id, Layout, Rect, Sense, Stroke, TextEdit, Ui, UiBuilder,
    Vec2, pos2, vec2,
};
use mp_library::tags::{self, EditableTags, TagPatch};

use crate::art::ArtSize;
use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::widgets::{self, elided, elided_spaced, put};

const MULTIPLE: &str = "<Multiple values>";
const WIDTH: f32 = 860.0;
const ART: f32 = 200.0;
/// Art column and the gap after it.
const FORM_X: f32 = ART + 32.0;
const INPUT_H: f32 = 38.0;
const COMMENT_H: f32 = 64.0;
const ERROR: Color32 = Color32::from_rgb(0xff, 0x6b, 0x6b);

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    /// A short row, digits only.
    Number,
    Area,
}

const LABELS: [(&str, Kind); 9] = [
    ("TITLE", Kind::Text),
    ("ARTIST", Kind::Text),
    ("ALBUM ARTIST", Kind::Text),
    ("ALBUM", Kind::Text),
    ("YEAR", Kind::Number),
    ("TRACK #", Kind::Number),
    ("DISC #", Kind::Number),
    ("GENRE", Kind::Text),
    ("COMMENT", Kind::Area),
];

/// In the order of [`LABELS`].
fn values(t: &EditableTags) -> [&str; 9] {
    [
        &t.title,
        &t.artist,
        &t.album_artist,
        &t.album,
        &t.year,
        &t.track,
        &t.disc,
        &t.genre,
        &t.comment,
    ]
}

/// What the form shows for each field: the shared value, or `None` where the
/// files differ.
fn common(all: &[EditableTags]) -> [Option<String>; 9] {
    std::array::from_fn(|i| {
        let first = all.first().map_or("", |t| values(t)[i]);
        all.iter()
            .all(|t| values(t)[i] == first)
            .then(|| first.to_string())
    })
}

/// Only what the user changed: a mixed field only when typed in.
fn patch(initial: &[Option<String>; 9], fields: &[String; 9], cover: &Cover) -> TagPatch {
    let changed = |i: usize| -> Option<String> {
        let value = fields[i].trim();
        match &initial[i] {
            None => (!value.is_empty()).then(|| value.to_string()),
            Some(was) => (value != was.trim()).then(|| value.to_string()),
        }
    };
    TagPatch {
        title: changed(0),
        artist: changed(1),
        album_artist: changed(2),
        album: changed(3),
        year: changed(4),
        track: changed(5),
        disc: changed(6),
        genre: changed(7),
        comment: changed(8),
        cover: match cover {
            Cover::Keep => None,
            Cover::Remove => Some(None),
            Cover::New(path) => Some(Some(path.clone())),
        },
    }
}

#[derive(Clone, Default, PartialEq)]
enum Cover {
    #[default]
    Keep,
    Remove,
    New(PathBuf),
}

struct Form {
    initial: [Option<String>; 9],
    fields: [String; 9],
    cover: Cover,
    focused: bool,
}

impl Form {
    fn new(all: &[EditableTags]) -> Self {
        let initial = common(all);
        Self {
            fields: std::array::from_fn(|i| initial[i].clone().unwrap_or_default()),
            initial,
            cover: Cover::Keep,
            focused: false,
        }
    }
}

/// What job threads and dialogs hand back to the view.
#[derive(Default)]
struct Inbox {
    loaded: Option<Result<Vec<EditableTags>, String>>,
    picked: Option<PathBuf>,
    /// The messages of the files that could not be written.
    written: Option<Vec<String>>,
    /// The scan after writing has started.
    scanning: bool,
}

type Shared = Arc<Mutex<Inbox>>;

fn lock(inbox: &Shared) -> MutexGuard<'_, Inbox> {
    inbox.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The art column's picture while nothing new was chosen.
#[derive(Default)]
enum Shown {
    #[default]
    None,
    One(PathBuf),
    Mixed,
}

#[derive(Default)]
pub struct State {
    /// The visit the rest belongs to.
    visit: Option<u64>,
    inbox: Shared,
    sub: String,
    path_line: String,
    art: Shown,
    form: Option<Form>,
    failed: Option<String>,
    /// Why files could not be written.
    errors: Vec<String>,
    saving: bool,
}

/// Scans again once no scan is running (one that already is may have read the
/// files before they changed), then calls `started`.
pub(super) fn rescan_when_free(
    app: &mut AppState,
    announce: bool,
    started: impl FnOnce(&mut AppState) + Send + 'static,
) {
    if app.scanning {
        app.spawn_job(move || {
            std::thread::sleep(Duration::from_millis(200));
            move |app: &mut AppState| rescan_when_free(app, announce, started)
        });
    } else {
        app.start_scan(announce);
        started(app);
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

fn read(app: &AppState, paths: Vec<PathBuf>, inbox: Shared) {
    app.spawn_job(move || {
        let all: Result<Vec<_>, String> = paths
            .iter()
            .map(|p| tags::read_tags(p).map_err(|e| format!("{}: {e}", file_name(p))))
            .collect();
        move |_: &mut AppState| lock(&inbox).loaded = Some(all)
    });
}

fn open(app: &AppState, paths: &[PathBuf]) -> State {
    let tracks: Vec<_> = paths
        .iter()
        .filter_map(|p| app.library.get_by_path(p))
        .collect();
    let mut art = Shown::None;
    if let Some(first) = tracks.first() {
        art = match &first.art_path {
            _ if tracks.iter().any(|t| t.art_path != first.art_path) => Shown::Mixed,
            Some(path) => Shown::One(path.clone()),
            None => Shown::None,
        };
    }
    let (sub, path_line) = match paths {
        [one] => (
            tracks
                .first()
                .map(|t| t.title.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| file_name(one)),
            one.display().to_string(),
        ),
        _ => (
            format!("{} tracks selected", paths.len()),
            format!("{} files selected", paths.len()),
        ),
    };
    let state = State {
        visit: Some(app.nav.uid()),
        sub,
        path_line,
        art,
        ..State::default()
    };
    if !paths.is_empty() {
        read(app, paths.to_vec(), state.inbox.clone());
    }
    state
}

fn save(app: &mut AppState, state: &mut State, paths: &[PathBuf]) {
    let Some(form) = &state.form else { return };
    let patch = patch(&form.initial, &form.fields, &form.cover);
    let paths = paths.to_vec();
    let inbox = state.inbox.clone();
    state.saving = true;
    state.errors.clear();
    app.spawn_job(move || {
        let errors: Vec<String> = paths
            .iter()
            .filter_map(|p| {
                let error = tags::write_tags(p, &patch).err()?;
                Some(format!("{}: {error}", file_name(p)))
            })
            .collect();
        move |app: &mut AppState| {
            match errors.first() {
                None => app.toast("Tags saved"),
                Some(first) => app.toast(format!("Error: {first}")),
            }
            lock(&inbox).written = Some(errors);
            rescan_when_free(app, false, move |_| lock(&inbox).scanning = true);
        }
    });
}

/// Back to where the editor was opened from. A renamed album or artist is a
/// new page, so the old entry is pointed at it.
fn leave(app: &mut AppState, paths: &[PathBuf]) {
    if !app.nav.can_back() {
        app.replace_route(Route::Songs);
        return;
    }
    app.back();
    let Some(index) = paths
        .first()
        .and_then(|p| app.library.get_by_path(p))
        .and_then(|t| app.library.index_of(&t.id))
    else {
        return;
    };
    let now = match app.nav.route() {
        Route::Album(old) => app
            .catalog
            .album_key(index)
            .filter(|key| key != old)
            .map(|key| Route::Album(key.to_string())),
        Route::Artist(old) => Some(mp_core::grouping::primary_artist_display(
            &app.library.tracks[index],
        ))
        .filter(|name| name != old)
        .map(Route::Artist),
        _ => None,
    };
    if let Some(route) = now {
        app.replace_route(route);
    }
}

/// Takes what arrived since the last frame. True when the editor is done.
fn collect(app: &AppState, state: &mut State, paths: &[PathBuf]) -> bool {
    let mut inbox = lock(&state.inbox);
    if let Some(loaded) = inbox.loaded.take() {
        match loaded {
            // After a partial failure the form starts again from the files.
            Ok(all) => state.form = Some(Form::new(&all)),
            Err(error) => state.failed = Some(error),
        }
    }
    if let Some(picked) = inbox.picked.take()
        && let Some(form) = &mut state.form
    {
        form.cover = Cover::New(picked);
    }
    if inbox.scanning && !app.scanning {
        inbox.scanning = false;
        state.saving = false;
        match inbox.written.take() {
            Some(errors) if !errors.is_empty() => {
                // Some files may have been written.
                let written_some = errors.len() < paths.len();
                state.errors = errors;
                if written_some {
                    read(app, paths.to_vec(), state.inbox.clone());
                }
            }
            _ => return true,
        }
    }
    false
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State, paths: &[PathBuf]) {
    if state.visit != Some(app.nav.uid()) {
        *state = open(app, paths);
    }
    if collect(app, state, paths) {
        leave(app, paths);
        state.visit = None;
        app.ctx.request_repaint();
        return;
    }
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        let title = if paths.len() > 1 {
            "Edit Tags (Bulk)"
        } else {
            "Edit Tags"
        };
        widgets::view_head(ui, app, title, Some(&state.sub), |_, _| {});
        if paths.is_empty() {
            widgets::empty_state(ui, &p, "No files selected", "");
            return;
        }
        if let Some(error) = &state.failed {
            let text = format!("Could not read tags: {error}");
            widgets::empty_state(ui, &p, "", &text);
            return;
        }
        if state.form.is_none() {
            let area = widgets::take(ui, 70.0);
            let text = elided(ui, "Loading tags…", font(400, 14.0), p.faint, area.width());
            put(
                ui.painter(),
                area.min + vec2(0.0, 28.0),
                Align2::LEFT_TOP,
                text,
            );
            return;
        }
        editor(ui, app, state, paths);
    });
}

fn editor(ui: &mut Ui, app: &mut AppState, state: &mut State, paths: &[PathBuf]) {
    let p = app.theme;
    let width = ui.available_width().min(WIDTH);
    widgets::take(ui, 4.0);
    let top = ui.cursor().min.y;
    let left = ui.cursor().min.x;
    art_column(ui, app, state, pos2(left, top));

    let x = left + FORM_X;
    let w = (width - FORM_X).max(120.0);
    let Some(form) = &mut state.form else { return };
    let mut y = top;
    for (i, &(label, kind)) in LABELS.iter().enumerate() {
        let id = Id::unique(("tag-field", i));
        y += 8.0;
        let field = if kind == Kind::Number {
            let text = elided_spaced(ui, label, font(700, 11.0), p.faint, 74.0, 0.5);
            put(
                ui.painter(),
                pos2(x, y + INPUT_H / 2.0),
                Align2::LEFT_CENTER,
                text,
            );
            Rect::from_min_size(pos2(x + 88.0, y), vec2(90.0, INPUT_H))
        } else {
            let text = elided_spaced(ui, label, font(700, 11.0), p.faint, w, 0.5);
            put(ui.painter(), pos2(x, y + 9.5), Align2::LEFT_CENTER, text);
            y += 22.0;
            let height = if kind == Kind::Area {
                COMMENT_H
            } else {
                INPUT_H
            };
            Rect::from_min_size(pos2(x, y), vec2(w, height))
        };
        let hint = if form.initial[i].is_none() {
            MULTIPLE
        } else {
            ""
        };
        input(ui, app, id, field, kind, hint, &mut form.fields[i]);
        y = field.bottom() + 8.0;
        ui.painter().hline(
            egui::Rangef::new(x, x + w),
            y + 0.5,
            Stroke::new(1.0, p.border),
        );
        y += 1.0 + 2.0;
    }
    if !form.focused {
        form.focused = true;
        ui.memory_mut(|m| m.request_focus(Id::unique(("tag-field", 0usize))));
    }

    // `.tagedit-path`.
    y += 12.0;
    let path = widgets::paragraph(ui, &state.path_line, font(400, 11.5), p.faint, w, 15.0, 8);
    y = put(ui.painter(), pos2(x, y), Align2::LEFT_TOP, path).bottom() + 20.0;

    let mut row = ui.new_child(
        UiBuilder::new()
            .id_salt("tag-buttons")
            .max_rect(Rect::from_min_size(pos2(x, y), vec2(w, INPUT_H)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 10.0;
    let label = if state.saving { "Saving…" } else { "Save" };
    let save_clicked = widgets::button(&mut row, &p, label, true).clicked();
    let cancel_clicked = widgets::button(&mut row, &p, "Cancel", false).clicked();
    y += INPUT_H;

    for error in &state.errors {
        let text = widgets::paragraph(ui, error, font(400, 13.0), ERROR, w, 18.0, 6);
        y = put(ui.painter(), pos2(x, y + 12.0), Align2::LEFT_TOP, text).bottom();
    }
    // The wrap's bottom padding.
    widgets::take(ui, (y + 32.0 - ui.cursor().min.y).max(0.0));

    if save_clicked && !state.saving {
        save(app, state, paths);
    }
    if cancel_clicked {
        app.back();
    }
}

/// `.tagedit-input` around a frameless field.
fn input(
    ui: &mut Ui,
    app: &AppState,
    id: Id,
    rect: Rect,
    kind: Kind,
    hint: &str,
    value: &mut String,
) {
    let p = app.theme;
    let focused = ui.memory(|m| m.has_focus(id));
    let border = if focused { p.accent } else { p.border };
    widgets::bordered(
        ui.painter(),
        rect,
        p.corner(8.0),
        p.panel,
        Stroke::new(1.0, border),
    );
    let edit = if kind == Kind::Area {
        TextEdit::multiline(value).desired_rows(2)
    } else {
        TextEdit::singleline(value).align(Align2::LEFT_CENTER)
    };
    let edit = edit
        .id(id)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .font(font(400, 14.0))
        .text_color(p.text)
        .desired_width(rect.width() - 26.0)
        .hint_text(egui::RichText::new(hint).color(p.faint));
    let pad = if kind == Kind::Area { 10.0 } else { 1.0 };
    let inner = rect.shrink2(vec2(13.0, pad));
    let response = if kind == Kind::Area {
        // Longer comments scroll inside the box.
        let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(inner));
        child.set_clip_rect(child.clip_rect().intersect(inner));
        egui::ScrollArea::vertical()
            .id_salt(id)
            .max_height(inner.height())
            .show(&mut child, |ui| ui.add(edit))
            .inner
    } else {
        ui.put(inner, edit)
    };
    if kind == Kind::Number && response.changed() {
        value.retain(|c| c.is_ascii_digit());
    }
}

/// A `.btn` as wide as the art column.
fn wide_button(ui: &mut Ui, app: &AppState, rect: Rect, label: &str) -> bool {
    let p = app.theme;
    let response = ui
        .interact(rect, ui.scope_id().with(label), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let fill = if response.hovered() {
        p.panel_hover
    } else {
        p.panel
    };
    widgets::bordered(
        ui.painter(),
        rect,
        egui::CornerRadius::same(255),
        fill,
        Stroke::new(1.0, p.border),
    );
    let text = elided(ui, label, font(700, 13.5), p.text, rect.width() - 20.0);
    put(ui.painter(), rect.center(), Align2::CENTER_CENTER, text);
    response.clicked()
}

/// The cover and its buttons, which stay in sight (`position: sticky`).
fn art_column(ui: &mut Ui, app: &mut AppState, state: &mut State, at: egui::Pos2) {
    let p = app.theme;
    let at = pos2(at.x, at.y.max(ui.clip_rect().top()));
    let cover = Rect::from_min_size(at, Vec2::splat(ART));
    let round = p.corner(10.0);
    let choice = state.form.as_ref().map(|f| f.cover.clone());
    match (&choice.unwrap_or_default(), &state.art) {
        (Cover::New(path), _) | (Cover::Keep, Shown::One(path)) => {
            widgets::art(
                ui.painter(),
                app,
                cover,
                Some(path),
                ArtSize::Full(400),
                round,
            );
        }
        (Cover::Keep, Shown::Mixed) => {
            let mut faded = ui.painter().clone();
            faded.set_opacity(0.5);
            widgets::placeholder(&faded, cover, round);
        }
        _ => widgets::placeholder(ui.painter(), cover, round),
    }
    let button = |n: f32| {
        Rect::from_min_size(
            pos2(at.x, cover.bottom() + 16.0 + n * (37.0 + 12.0)),
            vec2(ART, 37.0),
        )
    };
    if wide_button(ui, app, button(0.0), "Change art…") {
        let inbox = state.inbox.clone();
        app.pick_file(
            "Choose cover art",
            &["jpg", "jpeg", "png", "webp", "gif", "bmp"],
            move |_, file| lock(&inbox).picked = file,
        );
    }
    if wide_button(ui, app, button(1.0), "Remove art")
        && let Some(form) = &mut state.form
    {
        form.cover = Cover::Remove;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(title: &str, album: &str) -> EditableTags {
        EditableTags {
            title: title.into(),
            album: album.into(),
            year: "2019".into(),
            ..EditableTags::default()
        }
    }

    #[test]
    fn only_changed_fields_are_written() {
        let form = Form::new(&[tags("A", "One"), tags("B", "One")]);
        assert_eq!(form.initial[0], None);
        assert_eq!(form.initial[3].as_deref(), Some("One"));
        let untouched = patch(&form.initial, &form.fields, &Cover::Keep);
        assert!(untouched.title.is_none() && untouched.album.is_none());
        assert!(untouched.year.is_none() && untouched.cover.is_none());

        let mut fields = form.fields.clone();
        fields[0] = "Same".into();
        fields[4] = String::new();
        let changed = patch(&form.initial, &fields, &Cover::Remove);
        assert_eq!(changed.title.as_deref(), Some("Same"));
        assert_eq!(changed.year.as_deref(), Some(""));
        assert!(changed.album.is_none());
        assert_eq!(changed.cover, Some(None));
    }
}
