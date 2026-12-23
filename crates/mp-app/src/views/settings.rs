//! The Settings screen (`renderAdvanced`): a grid of cards.

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Align, Align2, Color32, FontFamily, FontId, Galley, Layout, Rect, Sense, Ui, UiBuilder, pos2,
    vec2,
};

use super::duplicates::fmt_bytes;
use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::widgets::{self, elided, put};

const CARD_MIN: f32 = 300.0;
const GAP: f32 = 20.0;
const PAD: f32 = 20.0;
const TITLE_H: f32 = 25.0;
const BUTTON_H: f32 = 38.0;
const TOGGLE_H: f32 = 22.0;

#[derive(Clone, Copy, PartialEq)]
enum Card {
    Folder,
    Rescan,
    Spotify,
    Normalization,
    Duplicates,
}

const CARDS: [Card; 5] = [
    Card::Folder,
    Card::Rescan,
    Card::Spotify,
    Card::Normalization,
    Card::Duplicates,
];

#[derive(Default)]
pub struct State {
    /// The library the duplicate summary was made for.
    rev: Option<u64>,
    duplicates: String,
}

fn summary(app: &AppState) -> String {
    let duplicates = &app.library.duplicates;
    if duplicates.is_empty() {
        return "No duplicate files in your library. Songs with the same title, artist and length are detected automatically at scan time.".into();
    }
    let bytes = duplicates.iter().map(|d| d.size).sum();
    format!(
        "{} duplicate file(s) found — {} reclaimable. Every copy stays listed on its own album; they all play the largest file.",
        duplicates.len(),
        fmt_bytes(bytes)
    )
}

/// The folder line, in the system's monospaced look, wrapped.
fn path_galley(ui: &Ui, text: &str, color: Color32, width: f32) -> Arc<Galley> {
    // The monospaced font has no fallbacks for other scripts.
    let font_id = if text.is_ascii() {
        FontId::new(13.0, FontFamily::Monospace)
    } else {
        font(400, 13.0)
    };
    let mut format = TextFormat::simple(font_id, color);
    format.line_height = Some(15.0);
    let mut job = LayoutJob {
        wrap: TextWrapping {
            max_width: width,
            ..TextWrapping::default()
        },
        ..LayoutJob::default()
    };
    job.append(text, 0.0, format);
    ui.painter().layout_job(job)
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    if state.rev != Some(app.revs.library) {
        state.rev = Some(app.revs.library);
        state.duplicates = summary(app);
    }
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        widgets::view_head(
            ui,
            app,
            "Settings",
            Some("Manage your library and import playlists."),
            |_, _| {},
        );
        let width = ui.available_width();
        let columns = (((width + GAP) / (CARD_MIN + GAP)) as usize).max(1);
        let w = (width - GAP * (columns - 1) as f32) / columns as f32;
        let inner = w - PAD * 2.0;
        let root = format!("Current: {}", app.library_root().display());

        for (n, row) in CARDS.chunks(columns).enumerate() {
            if n > 0 {
                widgets::take(ui, GAP);
            }
            // Lay the texts out first: the row is as high as its highest card.
            let cards: Vec<_> = row
                .iter()
                .map(|&card| {
                    let (title, text) = match card {
                        Card::Folder => (
                            "Change Library Folder",
                            "Select a different folder on your computer to use as your music library.",
                        ),
                        Card::Rescan => (
                            "Rescan Library",
                            "Check your music folder for any newly added songs or changes.",
                        ),
                        Card::Spotify => (
                            "Import from Spotify",
                            "Recreate your Spotify playlists locally by importing CSVs from Exportify.",
                        ),
                        Card::Normalization => (
                            "Volume Normalization",
                            "Even out loudness differences between tracks with a gentle limiter, so quiet and loud recordings play at a similar level.",
                        ),
                        Card::Duplicates => ("Duplicate Files", state.duplicates.as_str()),
                    };
                    let text = widgets::paragraph(ui, text, font(400, 13.0), p.text, inner, 17.0, 20);
                    let path = (card == Card::Folder).then(|| path_galley(ui, &root, p.text, inner));
                    let control = if card == Card::Normalization {
                        TOGGLE_H
                    } else {
                        BUTTON_H
                    };
                    let height = PAD * 2.0
                        + TITLE_H
                        + 8.0
                        + text.size().y
                        + 16.0
                        + path.as_ref().map_or(0.0, |g| g.size().y + 16.0)
                        + control;
                    (card, title, text, path, height.round())
                })
                .collect();
            let tallest = cards.iter().map(|c| c.4).fold(0.0, f32::max);
            let area = widgets::take(ui, tallest);
            for (i, (card, title, text, path, height)) in cards.into_iter().enumerate() {
                let rect = Rect::from_min_size(
                    area.min + vec2(i as f32 * (w + GAP), 0.0),
                    vec2(w, height),
                );
                let hovered = ui
                    .interact(rect, ui.scope_id().with(("card", title)), Sense::hover())
                    .contains_pointer();
                let fill = if hovered { p.panel_hover } else { p.panel };
                ui.painter().rect_filled(rect, p.corner(10.0), fill);
                let x = rect.left() + PAD;
                let mut y = rect.top() + PAD;
                let heading = elided(ui, title, font(700, 18.72), p.text, inner);
                put(
                    ui.painter(),
                    pos2(x, y + TITLE_H / 2.0),
                    Align2::LEFT_CENTER,
                    heading,
                );
                y += TITLE_H + 8.0;
                let h = text.size().y;
                put(ui.painter(), pos2(x, y), Align2::LEFT_TOP, text);
                y += h + 16.0;
                if let Some(path) = path {
                    let h = path.size().y;
                    put(ui.painter(), pos2(x, y), Align2::LEFT_TOP, path);
                    y += h + 16.0;
                }
                control(ui, app, card, pos2(x, y), inner);
            }
        }
    });
}

fn control(ui: &mut Ui, app: &mut AppState, card: Card, at: egui::Pos2, width: f32) {
    let p = app.theme;
    if card == Card::Normalization {
        let on = app.settings.normalization;
        let rect = Rect::from_min_size(at, vec2(38.0, TOGGLE_H));
        if widgets::toggle(ui, &p, rect, ui.scope_id().with("normalization"), on)
            .on_hover_text("Toggle volume normalization")
            .clicked()
        {
            app.set_normalization(!on);
        }
        let label = elided(
            ui,
            if on { "On" } else { "Off" },
            font(400, 13.0),
            p.dim,
            width,
        );
        put(
            ui.painter(),
            pos2(rect.right() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
        );
        return;
    }
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(("control", card as u8))
            .max_rect(Rect::from_min_size(at, vec2(width, BUTTON_H)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let (label, primary) = match card {
        Card::Folder => ("Choose Folder", true),
        Card::Rescan => ("Rescan Now", false),
        Card::Spotify => ("Import Playlists", false),
        _ => ("Review Duplicates", false),
    };
    if widgets::button(&mut child, &p, label, primary).clicked() {
        match card {
            Card::Folder => app.choose_library_folder(),
            Card::Rescan => app.rescan(),
            Card::Spotify => app.navigate(Route::SpotImport),
            _ => app.navigate(Route::Duplicates),
        }
    }
}

/// End-to-end tests of these screens: synthetic clicks and typing on files
/// made under `target/testdata`, with the real scan, tag writer and importer.
#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape, pos2, vec2};
    use mp_core::recommend::Radio;
    use mp_core::store::{Settings, Store, Theme};
    use mp_core::{AudioError, AudioEvent, AudioOutput, Play, TrackId};
    use mp_library::tags;

    use crate::actions::{Modal, PickRequest};
    use crate::devswitch::{Mode, Options};
    use crate::nav::Route;
    use crate::state::{AppState, Boot};
    use crate::{modal, views};

    struct Silent(
        #[allow(dead_code)] mp_core::channel::Sender<AudioEvent>,
        mp_core::channel::Receiver<AudioEvent>,
    );

    impl AudioOutput for Silent {
        fn load(&mut self, _path: &Path, _autoplay: bool) -> Result<(), AudioError> {
            Ok(())
        }
        fn play(&mut self) {}
        fn pause(&mut self) {}
        fn seek(&mut self, _seconds: f64) {}
        fn set_volume(&mut self, _gain: f32) {}
        fn set_normalization(&mut self, _on: bool) {}
        fn position(&self) -> f64 {
            0.0
        }
        fn duration(&self) -> Option<f64> {
            Some(100.0)
        }
        fn events(&self) -> mp_core::channel::Receiver<AudioEvent> {
            self.1.clone()
        }
    }

    fn testdata() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/testdata")
    }

    struct Rig {
        ctx: egui::Context,
        app: AppState,
        views: views::States,
        modal: modal::State,
        /// The text drawn by the last frame: what, where, and whether cut.
        texts: Vec<(String, Rect, bool)>,
        time: f64,
        dir: PathBuf,
        music: PathBuf,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.app.shutdown();
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn gather(shape: &Shape, clip: Rect, out: &mut Vec<(String, Rect, bool)>) {
        match shape {
            Shape::Text(t) => {
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                if clip.intersects(rect) {
                    out.push((t.galley.text().to_string(), rect, t.galley.elided));
                }
            }
            Shape::Vec(shapes) => shapes.iter().for_each(|s| gather(s, clip, out)),
            _ => {}
        }
    }

    impl Rig {
        /// A library made by `fill` in a fresh folder, scanned.
        fn new(name: &str, fill: impl FnOnce(&Path)) -> Self {
            let dir = testdata().join(format!("e2e-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let music = dir.join("music");
            fs::create_dir_all(&music).expect("a music folder");
            fill(&music);
            let music = music.canonicalize().expect("it exists");
            let data = dir.join("data");
            let (send, events) = mp_core::channel::unbounded();
            let settings = Settings {
                theme: Theme::Dark,
                autoplay: false,
                ..Settings::default()
            };
            let boot = Boot {
                store: Store::open(data.clone()).expect("a data folder"),
                settings,
                playlists: Vec::new(),
                radio: Radio::new(Vec::new(), &[], Default::default()),
                library: std::thread::spawn(|| None),
                engine: Box::new(Silent(send, events)),
            };
            let options = Options {
                data_dir: data,
                library: Some(music.clone()),
                import_from: None,
                mode: Mode::Run,
            };
            let ctx = egui::Context::default();
            let app = AppState::new(ctx.clone(), boot, &options);
            crate::fonts::install(&ctx, app.theme.skin);
            crate::theme::apply(&ctx, &app.theme);
            let mut rig = Self {
                ctx,
                app,
                views: Default::default(),
                modal: Default::default(),
                texts: Vec::new(),
                time: 0.0,
                dir,
                music,
            };
            rig.scan();
            rig
        }

        fn scan(&mut self) {
            self.app.start_scan(false);
            self.until("the scan", |rig| !rig.app.scanning);
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 1400.0))),
                events,
                time: Some(self.time),
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let output = ctx.run_ui(input, |ui| {
                self.app.poll();
                self.app.art.begin_frame();
                views::show(ui, &mut self.app, &mut self.views);
                let ctx = ui.ctx().clone();
                modal::show(&ctx, &mut self.app, &mut self.modal);
            });
            self.texts.clear();
            for clipped in &output.shapes {
                gather(&clipped.shape, clipped.clip_rect, &mut self.texts);
            }
            output.drop_without_applying_deltas();
        }

        fn frames(&mut self, n: usize) {
            for _ in 0..n {
                self.frame(Vec::new());
            }
        }

        fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
            let start = Instant::now();
            loop {
                self.frames(2);
                if done(self) {
                    return;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "timed out on {what}; showing {:?}",
                    self.texts.iter().map(|t| &t.0).collect::<Vec<_>>()
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn shows(&self, text: &str) -> bool {
            self.texts.iter().any(|t| t.0.contains(text))
        }

        /// The last drawn (topmost) text that is exactly `label`.
        fn find(&self, label: &str) -> Rect {
            self.texts
                .iter()
                .rev()
                .find(|t| t.0 == label)
                .unwrap_or_else(|| {
                    panic!(
                        "no {label:?} among {:?}",
                        self.texts.iter().map(|t| &t.0).collect::<Vec<_>>()
                    )
                })
                .1
        }

        fn click_at(&mut self, at: Pos2) {
            self.frame(vec![Event::PointerMoved(at)]);
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            self.frames(2);
        }

        fn click(&mut self, label: &str) {
            self.click_at(self.find(label).center());
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                }]);
            }
        }

        /// Replaces what a tag field holds.
        fn fill(&mut self, label: &str, text: &str) {
            let at = self.find(label);
            let small = ["YEAR", "TRACK #", "DISC #"].contains(&label);
            self.click_at(if small {
                pos2(at.left() + 130.0, at.center().y)
            } else {
                pos2(at.left() + 60.0, at.center().y + 31.0)
            });
            self.key(Key::A, Modifiers::COMMAND);
            if text.is_empty() {
                self.key(Key::Backspace, Modifiers::NONE);
            } else {
                self.frame(vec![Event::Text(text.into())]);
            }
            self.frames(1);
        }

        fn visit(&mut self, route: Route) {
            self.app.navigate(route);
            self.frames(3);
        }

        /// Opens the editor over the Songs page and waits for the tags.
        fn edit(&mut self, paths: &[PathBuf]) {
            self.visit(Route::TagEdit(paths.to_vec()));
            self.until("the tags", |rig| rig.shows("COMMENT"));
        }

        fn save_and_leave(&mut self) {
            self.click("Save");
            self.until("the save", |rig| {
                !matches!(rig.app.nav.route(), Route::TagEdit(_))
            });
        }

        /// Answers the file dialog the last click asked for.
        fn pick(&mut self, file: &Path) {
            match self.app.picks.pop_front().expect("a file dialog") {
                PickRequest::File { done, .. } => done(&mut self.app, Some(file.to_path_buf())),
                PickRequest::Files { done, .. } => done(&mut self.app, vec![file.to_path_buf()]),
                PickRequest::Folder { .. } => panic!("a folder dialog"),
            }
        }

        fn ids(&self) -> Vec<TrackId> {
            self.app
                .library
                .tracks
                .iter()
                .map(|t| t.id.clone())
                .collect()
        }

        fn title(&self, path: &Path) -> String {
            self.app
                .library
                .get_by_path(path)
                .map(|t| t.title.clone())
                .unwrap_or_default()
        }
    }

    /// Six tagged MP3s with a cover, as the demo library's "Paper Lanterns",
    /// made here so that no test depends on a generated folder.
    fn album(to: &Path) {
        let cover = to.join("cover.png");
        image::RgbImage::from_pixel(64, 64, image::Rgb([200, 120, 40]))
            .save(&cover)
            .expect("a picture");
        let titles = [
            "Harbor Lights",
            "Slow Return",
            "Porcelain",
            "Cedar Street",
            "Afterglow",
            "Tin Roof",
        ];
        for (i, title) in titles.iter().enumerate() {
            let path = to.join(format!("{:02} {title}.mp3", i + 1));
            silent_mp3(&path, 40 + i);
            let text = |v: &str| Some(v.to_string());
            let patch = tags::TagPatch {
                title: text(title),
                artist: text("The Quiet Harbors"),
                album_artist: text("The Quiet Harbors"),
                album: text("Paper Lanterns"),
                year: text("2019"),
                track: text(&(i + 1).to_string()),
                genre: text("Indie Pop, Dream Pop"),
                cover: Some(Some(cover.clone())),
                ..tags::TagPatch::default()
            };
            tags::write_tags(&path, &patch).expect("tags");
        }
        fs::remove_file(cover).expect("removed");
    }

    /// Silent MPEG-1 layer III frames: 128 kbit/s, 44.1 kHz.
    fn silent_mp3(path: &Path, frames: usize) {
        let mut frame = vec![0; 417];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x64]);
        fs::write(path, frame.repeat(frames)).expect("an mp3");
    }

    fn files(dir: &Path) -> Vec<PathBuf> {
        let mut all: Vec<_> = fs::read_dir(dir)
            .expect("a folder")
            .flatten()
            .map(|f| f.path())
            .filter(|p| p.extension().is_some_and(|e| e == "mp3"))
            .collect();
        all.sort();
        all
    }

    #[test]
    fn tags_of_one_file_are_written_and_the_library_follows() {
        let mut rig = Rig::new("single", album);
        let file = files(&rig.music)[4].clone();
        let id = rig
            .app
            .library
            .get_by_path(&file)
            .expect("scanned")
            .id
            .clone();
        let before = tags::read_tags(&file).expect("tags");
        rig.edit(std::slice::from_ref(&file));
        assert!(rig.shows("Edit Tags") && rig.shows("Paper Lanterns"));
        rig.fill("TITLE", "Renamed Glow");
        rig.fill("GENRE", "Jazz, Soul");
        rig.fill("YEAR", "20x01");
        rig.save_and_leave();

        let after = tags::read_tags(&file).expect("tags");
        assert_eq!(after.title, "Renamed Glow");
        assert_eq!(after.genre, "Jazz, Soul");
        assert_eq!(after.year, "2001");
        assert_eq!(after.artist, before.artist);
        assert!(after.has_cover);
        assert_eq!(rig.title(&file), "Renamed Glow");
        assert_eq!(rig.app.library.get_by_path(&file).expect("kept").id, id);
        assert_eq!(rig.app.nav.route(), &Route::Songs);
    }

    #[test]
    fn bulk_edit_writes_only_what_was_typed_and_follows_the_renamed_album() {
        let mut rig = Rig::new("bulk", album);
        let all = files(&rig.music);
        let titles: Vec<_> = all.iter().map(|f| rig.title(f)).collect();
        let key = rig.app.catalog.album_key(0).expect("an album").to_string();
        rig.app.navigate(Route::Album(key.clone()));
        rig.edit(&all);
        assert!(rig.shows("Edit Tags (Bulk)") && rig.shows("6 tracks selected"));
        assert!(rig.shows("<Multiple values>"));
        rig.fill("ALBUM", "Paper Boats");
        rig.save_and_leave();

        for (file, title) in all.iter().zip(&titles) {
            let after = tags::read_tags(file).expect("tags");
            assert_eq!(after.album, "Paper Boats");
            assert_eq!(&after.title, title);
            assert!(after.has_cover);
        }
        let Route::Album(now) = rig.app.nav.route() else {
            panic!("not back on the album: {:?}", rig.app.nav.route());
        };
        assert_ne!(now, &key);
        assert_eq!(
            rig.app.catalog.album(now).expect("renamed").title,
            "Paper Boats"
        );
    }

    #[test]
    fn a_cover_is_changed_and_then_removed() {
        let mut rig = Rig::new("cover", album);
        let all = files(&rig.music)[..2].to_vec();
        let picture = rig.dir.join("new.png");
        image::RgbImage::from_pixel(64, 64, image::Rgb([10, 200, 90]))
            .save(&picture)
            .expect("a picture");

        rig.edit(&all);
        rig.click("Change art…");
        rig.pick(&picture);
        rig.frames(3);
        rig.save_and_leave();
        let wanted = fs::read(&picture).expect("the picture");
        for file in &all {
            assert_eq!(tags::read_picture(file).expect("a cover").0, wanted);
        }

        rig.edit(&all);
        rig.click("Remove art");
        rig.save_and_leave();
        for file in &all {
            assert!(!tags::read_tags(file).expect("tags").has_cover);
        }
        // The other files of the album keep theirs.
        assert!(
            tags::read_tags(&files(&rig.music)[3])
                .expect("tags")
                .has_cover
        );
    }

    #[test]
    fn a_refused_write_is_shown_and_the_file_left_alone() {
        let mut rig = Rig::new("refused", album);
        let file = files(&rig.music)[0].clone();
        let before = fs::read(&file).expect("the file");
        rig.edit(std::slice::from_ref(&file));
        rig.fill("YEAR", "12345");
        rig.click("Save");
        rig.until("the refusal", |rig| {
            !rig.app.scanning && rig.shows("year is not a number") && rig.shows("Save")
        });
        rig.frames(5);
        assert!(matches!(rig.app.nav.route(), Route::TagEdit(_)));
        assert!(rig.shows("year is not a number"));
        assert_eq!(fs::read(&file).expect("the file"), before);
        rig.click("Cancel");
        assert_eq!(rig.app.nav.route(), &Route::Songs);
    }

    #[test]
    fn csv_files_become_playlists_and_missing_songs() {
        let mut rig = Rig::new("csv", album);
        let csv = rig.dir.join("Road Trip.csv");
        let [a, b] = [0, 1].map(|i| rig.title(&files(&rig.music)[i]));
        fs::write(
            &csv,
            format!(
                "Track Name,Artist Name(s),Album Name\n{a},The Quiet Harbors,Paper Lanterns\n\
                 {b},The Quiet Harbors,Paper Lanterns\n\"Nowhere, Man\",Nobody,None\n"
            ),
        )
        .expect("a csv");

        rig.visit(Route::SpotImport);
        rig.click("Choose CSV files…");
        rig.pick(&csv);
        rig.until("the import", |rig| rig.shows("2 of 3 matched"));
        let list = rig.app.playlists.iter().find(|p| p.name == "Road Trip");
        let list = list.expect("a playlist");
        assert_eq!(list.ids.as_ref().map(Vec::len), Some(2));
        let id = list.id.clone();
        assert!(rig.shows("1 unmatched song(s) added to "));
        rig.click("1 missing (not in your library)");
        assert!(rig.shows("Nowhere, Man — Nobody"));

        // Again, as a drop: one more playlist, no second missing entry.
        rig.app.pending_csv = vec![csv.clone()];
        rig.until("the second import", |rig| rig.app.playlists.len() == 3);
        let missing = rig.app.playlists.iter().find(|p| p.is_missing_songs());
        assert_eq!(
            missing.expect("kept").missing.as_ref().map(Vec::len),
            Some(1)
        );
        assert!(!rig.shows("unmatched song(s)"));

        rig.app.writer.finish();
        let saved = rig.app.store.load_playlists().expect("saved");
        assert_eq!(saved.len(), 3);
        rig.click("Road Trip");
        assert!(matches!(rig.app.nav.route(), Route::Playlist(open) if *open != id));
    }

    /// A second of silence, or a little more.
    fn wav(path: &Path, samples: u32) {
        let data = samples * 2;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        for v in [16u32, 0x0001_0001, 8000, 16000, 0x0010_0002] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data.to_le_bytes());
        bytes.resize(bytes.len() + data as usize, 0);
        fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        fs::write(path, bytes).expect("a wav");
    }

    fn twins(music: &Path) {
        wav(&music.join("a/mp-test-dupe.wav"), 8800);
        wav(&music.join("b/mp-test-dupe.wav"), 8000);
    }

    #[test]
    fn duplicates_ask_first_and_cancel_keeps_them() {
        let mut rig = Rig::new("cancel", twins);
        assert_eq!(rig.app.library.duplicates.len(), 1);
        rig.visit(Route::Settings);
        assert!(rig.shows("1 duplicate file(s) found"));
        rig.click("Review Duplicates");
        assert_eq!(rig.app.nav.route(), &Route::Duplicates);
        assert!(rig.shows("1 unused copies"));
        rig.click("Move all to Trash…");
        rig.frames(5);
        assert!(matches!(rig.app.modal, Some(Modal::Confirm { .. })));
        let message = rig
            .texts
            .iter()
            .find(|t| t.0.starts_with("Move 1 duplicate"));
        assert!(!message.expect("the question").2, "the question is cut off");
        rig.click("Cancel");
        assert!(rig.app.modal.is_none());
        assert!(rig.music.join("b/mp-test-dupe.wav").exists());
    }

    /// Puts a 16 KB file in the user's Trash, so it only runs when asked for.
    #[test]
    #[ignore = "moves a test file to the Trash"]
    fn confirmed_duplicates_go_to_the_trash_and_stay_listed() {
        let mut rig = Rig::new("trash", twins);
        rig.visit(Route::Duplicates);
        rig.click("Move all to Trash…");
        rig.frames(5);
        rig.click("OK");
        let copy = rig.music.join("b/mp-test-dupe.wav");
        rig.until("the trash", |rig| {
            !rig.app.scanning && rig.shows("No duplicates found")
        });
        assert!(!copy.exists());
        assert!(rig.music.join("a/mp-test-dupe.wav").exists());
        for _ in 0..2 {
            let ghost = rig.app.library.get_by_path(&copy).expect("still listed");
            assert!(ghost.ghost);
            assert_eq!(ghost.stream_path(), rig.music.join("a/mp-test-dupe.wav"));
            rig.scan();
        }
    }

    fn play(rig: &Rig, track: usize, ago_hours: f64) -> Play {
        let t = &rig.app.library.tracks[track];
        Play {
            id: Some(t.id.clone()),
            p: Some(t.path.clone()),
            t: mp_core::Clock::now_ms(&mp_core::SystemClock) - ago_hours * 3_600_000.0,
            ms: 90_000.0,
            extra: Default::default(),
        }
    }

    #[test]
    fn recaps_smart_lists_and_settings_act() {
        let mut rig = Rig::new("lists", album);
        rig.visit(Route::Recaps);
        assert!(rig.shows("No listening data yet"));
        rig.visit(Route::OnRepeat);
        assert!(rig.shows("Nothing on repeat yet"));

        let history = vec![play(&rig, 1, 0.1), play(&rig, 1, 0.2), play(&rig, 2, 0.3)];
        rig.app.radio.set_history(history);
        rig.app.revs.history += 1;
        rig.visit(Route::Recaps);
        rig.click("All Time");
        assert_eq!(
            rig.app.nav.route(),
            &Route::Recap(mp_core::recap::Period::Lifetime)
        );
        rig.click("Play top tracks");
        let first = rig.ids()[1].clone();
        rig.until("playback", |rig| {
            rig.app.snap.current.as_ref() == Some(&first)
        });
        rig.click("Save as playlist");
        let list = rig.app.playlists.last().expect("saved");
        assert_eq!(list.name, "All Time Recap");
        assert_eq!(list.ids.as_ref().map(Vec::len), Some(2));
        assert!(matches!(rig.app.nav.route(), Route::Playlist(_)));

        rig.app.settings.on_repeat = Default::default();
        rig.app.refresh_weekly();
        rig.visit(Route::OnRepeat);
        rig.click("Add all to queue");
        rig.until("the queue", |rig| rig.app.snap.user_queue.len() == 1);

        rig.visit(Route::Discover);
        rig.app.discover.clear();
        rig.frames(2);
        assert!(rig.shows("No recommendations yet"));
        rig.click("Refresh");
        assert!(!rig.app.discover.is_empty());
        assert!(rig.shows("Add all to queue"));

        rig.visit(Route::Settings);
        let label = rig.find("Off");
        rig.click_at(pos2(label.left() - 29.0, label.center().y));
        assert!(rig.app.settings.normalization && rig.shows("On"));
        rig.until("any earlier scan", |rig| !rig.app.scanning);
        silent_mp3(&rig.music.join("07 Late Arrival.mp3"), 30);
        assert_eq!(rig.app.library.len(), 6);
        rig.click("Rescan Now");
        rig.until("the new file", |rig| rig.app.library.len() == 7);
        rig.click("Choose Folder");
        assert!(matches!(
            rig.app.picks.pop_front(),
            Some(PickRequest::Folder { .. })
        ));
        rig.click("Import Playlists");
        assert_eq!(rig.app.nav.route(), &Route::SpotImport);
    }
}
