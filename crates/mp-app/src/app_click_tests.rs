//! Clicks through the whole window with made-up pointer, wheel and key events,
//! against a real player thread and store, and asserts on what changed.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use egui::{
    Event, MouseWheelUnit, PointerButton, Pos2, Shape, TouchPhase, ViewportEvent, ViewportId, pos2,
    vec2,
};
use mp_core::grouping::{Catalog, SongSortKey};
use mp_core::recommend::Radio;
use mp_core::store::{Settings, Store, Theme};
use mp_core::{AudioError, AudioEvent, AudioOutput, Library, Repeat, Track, TrackId};

use super::*;
use crate::nav::Route;
use crate::theme::ACCENTS;

const TRACKS: u32 = 40;
const GENRES: [&str; 5] = ["rock", "pop", "jazz", "folk", "soul"];

// Where the icon-only controls are in a 1280 x 735 window.
const BACK: Pos2 = pos2(288.0, 56.0);
const FORWARD: Pos2 = pos2(326.0, 56.0);
const SEARCH: Pos2 = pos2(500.0, 56.0);
const ACCENT: Pos2 = pos2(1127.0, 56.0);
const SHUFFLE: Pos2 = pos2(541.0, 681.0);
const PREVIOUS: Pos2 = pos2(589.0, 681.0);
const PLAY: Pos2 = pos2(640.0, 681.0);
const NEXT: Pos2 = pos2(691.0, 681.0);
const REPEAT: Pos2 = pos2(739.0, 681.0);
const QUEUE: Pos2 = pos2(1104.0, 693.0);
/// The seek bar runs between these.
const SEEK: (f32, f32) = (419.2, 860.8);
const SEEK_Y: f32 = 713.0;
const VOLUME: (f32, f32) = (1152.0, 1262.0);
const VOLUME_Y: f32 = 691.0;

#[derive(Default)]
struct Heard {
    position: f64,
    seeks: Vec<f64>,
    gain: f32,
}

struct Recorder {
    heard: Arc<Mutex<Heard>>,
    _send: mp_core::channel::Sender<AudioEvent>,
    events: mp_core::channel::Receiver<AudioEvent>,
}

impl AudioOutput for Recorder {
    fn load(&mut self, _path: &Path, _autoplay: bool) -> Result<(), AudioError> {
        self.heard.lock().expect("heard").position = 0.0;
        Ok(())
    }
    fn play(&mut self) {}
    fn pause(&mut self) {}
    fn seek(&mut self, seconds: f64) {
        let mut heard = self.heard.lock().expect("heard");
        heard.seeks.push(seconds);
        heard.position = seconds;
    }
    fn set_volume(&mut self, gain: f32) {
        self.heard.lock().expect("heard").gain = gain;
    }
    fn set_normalization(&mut self, _on: bool) {}
    fn position(&self) -> f64 {
        self.heard.lock().expect("heard").position
    }
    fn duration(&self) -> Option<f64> {
        Some(100.0)
    }
    fn events(&self) -> mp_core::channel::Receiver<AudioEvent> {
        self.events.clone()
    }
}

fn track(n: u32) -> Track {
    let album = n * 7 % 8;
    Track {
        id: format!("t{n}"),
        path: PathBuf::from(format!("/nowhere/{n}.mp3")),
        title: format!("Song {n:02}"),
        artist: format!("Artist {}", album % 4),
        album: format!("Album {album}"),
        genres: vec![GENRES[(n * 3 % 5) as usize].to_string()],
        year: Some((1990 + n * 11 % 13) as _),
        track: Some(n as _),
        duration: (100 + n * 13 % 41) as _,
        ..Track::default()
    }
}

/// The order `sortedSongs` in the old app gives.
fn expected(key: SongSortKey, descending: bool) -> Vec<TrackId> {
    let mut tracks: Vec<Track> = (1..=TRACKS).map(track).collect();
    tracks.sort_by(|a, b| {
        let by_key = match key {
            SongSortKey::Title => a.title.cmp(&b.title),
            SongSortKey::Album => a.album.cmp(&b.album).then(a.track.cmp(&b.track)),
            SongSortKey::Artist => a.artist.cmp(&b.artist),
            SongSortKey::Genre => a.genres.cmp(&b.genres),
            SongSortKey::Year => a.year.cmp(&b.year),
            SongSortKey::Duration => a.duration.cmp(&b.duration),
        };
        by_key.then_with(|| a.title.cmp(&b.title))
    });
    if descending {
        tracks.reverse();
    }
    tracks.into_iter().map(|t| t.id).collect()
}

/// A painted line of text.
#[derive(Clone, Debug)]
struct Text {
    text: String,
    rect: Rect,
}

fn gather(shape: &Shape, clip: Rect, out: &mut Vec<Text>) {
    match shape {
        Shape::Text(t) => {
            let rect = t.galley.rect.translate(t.pos.to_vec2());
            if clip.contains(rect.center()) {
                out.push(Text {
                    text: t.galley.text().to_string(),
                    rect,
                });
            }
        }
        Shape::Vec(shapes) => shapes.iter().for_each(|s| gather(s, clip, out)),
        _ => {}
    }
}

struct Rig {
    ctx: egui::Context,
    app: App,
    heard: Arc<Mutex<Heard>>,
    texts: Vec<Text>,
    /// What the last frame asked of the window.
    commands: Vec<ViewportCommand>,
    time: f64,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.app.state.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    fn new(name: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/testdata")
            .join(format!("click-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tracks = (1..=TRACKS).map(track).collect();
        let library = Arc::new(Library::new(tracks, Vec::new()));
        let catalog = Arc::new(Catalog::new(library.clone(), &[]));
        let heard = Arc::new(Mutex::new(Heard::default()));
        let (send, events) = mp_core::channel::unbounded();
        let boot = Boot {
            store: Store::open(dir.clone()).expect("a data folder"),
            settings: Settings {
                theme: Theme::Dark,
                autoplay: false,
                ..Settings::default()
            },
            playlists: Vec::new(),
            radio: Radio::new(Vec::new(), &[], Default::default()),
            library: std::thread::spawn(move || Some((library, catalog))),
            engine: Box::new(Recorder {
                heard: heard.clone(),
                _send: send,
                events,
            }),
        };
        let options = Options {
            data_dir: dir.clone(),
            library: Some(dir.join("music")),
            import_from: None,
            mode: Mode::Run,
        };
        let ctx = egui::Context::default();
        let state = AppState::new(ctx.clone(), boot, &options);
        fonts::install(&ctx, state.theme.skin);
        theme::apply(&ctx, &state.theme);
        let app = App {
            state,
            views: Default::default(),
            topbar: Default::default(),
            playerbar: Default::default(),
            queue: Default::default(),
            menu: Default::default(),
            modal: Default::default(),
            dnd: Default::default(),
            media: None,
            driver: None,
            colors_matched: true,
            frames: 0,
        };
        let mut rig = Self {
            ctx,
            app,
            heard,
            texts: Vec::new(),
            commands: Vec::new(),
            time: 0.0,
            dir,
        };
        rig.frames(3);
        rig
    }

    fn input(&mut self, events: Vec<Event>) -> egui::RawInput {
        self.time += 0.05;
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 735.0))),
            events,
            time: Some(self.time),
            ..Default::default()
        }
    }

    fn run(&mut self, input: egui::RawInput) {
        let ctx = self.ctx.clone();
        let output = ctx.run_ui(input, |ui| {
            self.app.state.poll();
            let ctx = ui.ctx().clone();
            self.app.hide_on_close(&ctx);
            self.app.draw(ui);
        });
        self.texts.clear();
        for clipped in &output.shapes {
            gather(&clipped.shape, clipped.clip_rect, &mut self.texts);
        }
        self.commands = output
            .viewport_output
            .values()
            .flat_map(|v| v.commands.clone())
            .collect();
        output.drop_without_applying_deltas();
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = self.input(events);
        self.run(input);
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(Vec::new());
        }
    }

    /// Lets the player thread act, then draws what it says.
    fn settle(&mut self) {
        std::thread::sleep(Duration::from_millis(40));
        self.frames(2);
    }

    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < Duration::from_secs(10), "no {what}");
            self.settle();
        }
    }

    /// The settings file, once the writer thread has caught up.
    #[track_caller]
    fn saved(&mut self, what: &str, done: impl Fn(&Settings) -> bool) {
        self.until(what, |rig| {
            done(&rig.app.state.store.load_settings().expect("settings"))
        });
    }

    fn point(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
    }

    fn button(&mut self, at: Pos2, pressed: bool) {
        self.frame(vec![Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }

    fn press_release(&mut self, at: Pos2) {
        self.button(at, true);
        self.button(at, false);
        self.frames(1);
    }

    /// A single click, well apart from the one before.
    fn click(&mut self, at: Pos2) {
        self.time += 1.0;
        self.point(at);
        self.frames(1);
        self.press_release(at);
        self.settle();
    }

    fn double_click(&mut self, at: Pos2) {
        self.time += 1.0;
        self.point(at);
        self.frames(1);
        self.press_release(at);
        self.press_release(at);
        self.settle();
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.time += 1.0;
        self.point(from);
        self.button(from, true);
        for i in 1..=4 {
            self.point(from + (to - from) * (i as f32 / 4.0));
        }
        self.frames(1);
        self.button(to, false);
        self.settle();
    }

    fn key(&mut self, modifiers: Modifiers, key: Key) {
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.frames(1);
    }

    fn scroll(&mut self, at: Pos2, dy: f32) {
        self.point(at);
        self.frame(vec![Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, dy),
            phase: TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        }]);
        // Smooth scrolling takes a while to arrive.
        self.frames(30);
    }

    /// The first painted text equal to `label` whose centre `inside` accepts.
    #[track_caller]
    fn text_where(&self, label: &str, inside: impl Fn(Pos2) -> bool) -> Rect {
        self.texts
            .iter()
            .find(|t| t.text == label && inside(t.rect.center()))
            .unwrap_or_else(|| panic!("{label:?} is not on screen: {:?}", self.labels()))
            .rect
    }

    /// Where `label` is in the content area, not the sidebar or player bar.
    #[track_caller]
    fn content(&self, label: &str) -> Rect {
        self.text_where(label, |at| at.x > SIDEBAR_W && at.y < 647.0)
    }

    fn shows(&self, label: &str) -> bool {
        self.texts.iter().any(|t| t.text == label)
    }

    fn labels(&self) -> Vec<&str> {
        self.texts.iter().map(|t| t.text.as_str()).collect()
    }

    #[track_caller]
    fn click_text(&mut self, label: &str) {
        let at = self.content(label).center();
        self.click(at);
    }

    fn sidebar(&mut self, label: &str) {
        let at = self.text_where(label, |at| at.x < SIDEBAR_W).center();
        self.click(at);
    }

    /// The song titles in the table, top to bottom, with their row centres.
    fn rows(&self) -> Vec<(String, f32)> {
        let mut rows: Vec<(String, f32)> = self
            .texts
            .iter()
            .filter(|t| t.text.starts_with("Song ") && t.rect.left() < 600.0)
            .filter(|t| t.rect.left() > SIDEBAR_W && t.rect.center().y < 647.0)
            // The title line sits 8 above the middle of its row.
            .map(|t| (t.text.clone(), t.rect.center().y + 8.0))
            .collect();
        rows.sort_by(|a, b| a.1.total_cmp(&b.1));
        rows
    }

    fn row_y(&self, title: &str) -> f32 {
        let rows = self.rows();
        let row = rows.iter().find(|r| r.0 == title);
        row.unwrap_or_else(|| panic!("no row {title}: {rows:?}")).1
    }

    fn current(&self) -> String {
        self.app.state.snap.current.clone().unwrap_or_default()
    }

    fn playing(&self) -> bool {
        self.app.state.snap.playing
    }

    fn route(&self) -> Route {
        self.app.state.nav.route().clone()
    }

    /// Plays all songs from the title order and waits.
    fn play_all(&mut self) {
        self.click_text("Play all");
        self.until("playback", |rig| rig.playing() && rig.current() == "t1");
    }
}

fn id_of(title: &str) -> TrackId {
    let n: u32 = title.trim_start_matches("Song ").parse().expect("a number");
    format!("t{n}")
}

#[test]
fn every_column_header_sorts_both_ways_and_play_all_follows() {
    let mut rig = Rig::new("sort");
    let head_y = rig.content("TITLE").center().y;
    // Title is sorted ascending at the start, so its first click reverses it.
    let columns = [
        ("TITLE", SongSortKey::Title, [true, false]),
        ("ALBUM", SongSortKey::Album, [false, true]),
        ("GENRE", SongSortKey::Genre, [false, true]),
        ("YEAR", SongSortKey::Year, [false, true]),
        ("", SongSortKey::Duration, [false, true]),
    ];
    for (label, key, directions) in columns {
        for descending in directions {
            // The duration header is a clock, without text.
            let at = if label.is_empty() {
                pos2(1225.0, head_y)
            } else {
                rig.content(label).center()
            };
            rig.click(at);
            let want = expected(key, descending);
            let shown: Vec<TrackId> = rig.rows().iter().map(|r| id_of(&r.0)).collect();
            assert!(shown.len() >= 7, "{key:?}: {shown:?}");
            assert_eq!(
                shown,
                want[..shown.len()],
                "{key:?} descending {descending}"
            );

            rig.click_text("Play all");
            rig.until("the sorted list", |rig| {
                rig.current() == want[0] && rig.app.state.snap.up_next.first() == Some(&want[1])
            });
            let next = &rig.app.state.snap.up_next;
            assert_eq!(next[..], want[1..=next.len()], "{key:?} {descending}");
        }
    }
}

#[test]
fn shuffle_turns_shuffle_on_and_plays_a_mixed_order() {
    let mut rig = Rig::new("shuffle");
    rig.click_text("Shuffle");
    rig.until("shuffled playback", |rig| {
        rig.playing() && rig.app.state.snap.shuffle && !rig.app.state.snap.up_next.is_empty()
    });
    let next = rig.app.state.snap.up_next.clone();
    let order = expected(SongSortKey::Title, false);
    let in_order = next
        .windows(2)
        .all(|w| order.iter().position(|i| *i == w[0]) < order.iter().position(|i| *i == w[1]));
    assert!(!in_order, "not shuffled: {next:?}");
    assert!(!next.contains(&rig.current()));
    rig.saved("shuffle on file", |s| s.shuffle);
}

#[test]
fn a_row_plays_from_its_hover_button_and_on_double_click() {
    let mut rig = Rig::new("rows");
    // The number column turns into a play button under the pointer.
    let y = rig.row_y("Song 03");
    let number = rig.text_where("3", |at| at.x < 340.0 && (at.y - y).abs() < 4.0);
    rig.click(pos2(number.right() - 6.0, y));
    rig.until("Song 03", |rig| rig.playing() && rig.current() == "t3");
    assert_eq!(rig.app.state.snap.up_next.first(), Some(&"t4".to_string()));

    // Away from the links, one click does nothing and two play.
    let year = rig.content("YEAR").right();
    let at = pos2(year + 25.0, rig.row_y("Song 05"));
    rig.click(at);
    assert_eq!(rig.current(), "t3");
    rig.double_click(at);
    rig.until("Song 05", |rig| rig.current() == "t5");
}

#[test]
fn hearts_in_the_table_and_the_player_bar_save_favorites() {
    let mut rig = Rig::new("hearts");
    // The heart column, between the year and the duration.
    let heart = pos2(1162.0, rig.row_y("Song 02"));
    rig.click(heart);
    assert!(rig.app.state.is_favorite("t2"));
    rig.saved("the favorite on file", |s| s.favorite_ids == ["t2"]);
    rig.click(heart);
    assert!(!rig.app.state.is_favorite("t2"));
    rig.saved("no favorite on file", |s| s.favorite_ids.is_empty());

    rig.play_all();
    // The player bar's heart follows the wider of title and artist.
    let title = rig.text_where("Song 01", |at| at.y > 647.0);
    let artist = rig.text_where("Artist 3", |at| at.y > 647.0);
    let x = title.right().max(artist.right()) + 34.5;
    rig.click(pos2(x, 691.5));
    rig.saved("the playing song on file", |s| s.favorite_ids == ["t1"]);
}

#[test]
fn chips_and_links_in_a_row_open_their_pages() {
    let mut rig = Rig::new("links");
    let in_row = |rig: &Rig, label: &str| {
        let y = rig.row_y("Song 01");
        rig.text_where(label, |at| at.x > SIDEBAR_W && (at.y - y).abs() < 12.0)
            .center()
    };
    // Song 01: folk, Album 7, Artist 3.
    let chip = in_row(&rig, "Folk");
    rig.click(chip);
    assert_eq!(rig.route(), Route::Genre("folk".into()));
    rig.click(BACK);

    let album = in_row(&rig, "Album 7");
    rig.click(album);
    let Route::Album(key) = rig.route() else {
        panic!("{:?}", rig.route());
    };
    let title = |rig: &Rig, key: &str| rig.app.state.catalog.album(key).map(|a| a.title.clone());
    assert_eq!(title(&rig, &key).as_deref(), Some("Album 7"));
    rig.click(BACK);

    let artist = in_row(&rig, "Artist 3");
    rig.click(artist);
    assert_eq!(rig.route(), Route::Artist("Artist 3".into()));
}

#[test]
fn transport_buttons_drive_the_player() {
    let mut rig = Rig::new("transport");
    rig.play_all();

    rig.click(PLAY);
    rig.until("pause", |rig| !rig.playing());
    rig.click(PLAY);
    rig.until("resume", |rig| rig.playing());

    rig.click(NEXT);
    rig.until("the next song", |rig| rig.current() == "t2");
    rig.click(PREVIOUS);
    rig.until("the song before", |rig| rig.current() == "t1");

    // Past three seconds Previous restarts the song.
    rig.click(NEXT);
    rig.until("the next song", |rig| rig.current() == "t2");
    rig.heard.lock().expect("heard").position = 10.0;
    rig.settle();
    rig.click(PREVIOUS);
    rig.until("a restart", |rig| {
        rig.heard.lock().expect("heard").seeks.last() == Some(&0.0)
    });
    assert_eq!(rig.current(), "t2");

    rig.click(SHUFFLE);
    rig.until("shuffle on", |rig| rig.app.state.snap.shuffle);
    rig.saved("shuffle on file", |s| s.shuffle);
    rig.click(SHUFFLE);
    rig.until("shuffle off", |rig| !rig.app.state.snap.shuffle);
    rig.saved("shuffle off file", |s| !s.shuffle);

    for mode in [Repeat::All, Repeat::One, Repeat::Off] {
        rig.click(REPEAT);
        rig.until("the repeat mode", |rig| rig.app.state.snap.repeat == mode);
        rig.saved("repeat on file", |s| s.repeat == mode);
    }
}

#[test]
fn the_seek_bar_seeks_once_on_click_and_on_release() {
    let mut rig = Rig::new("seek");
    rig.play_all();
    rig.until("a duration", |rig| rig.app.state.snap.duration > 0.0);
    // The knob's centre travels between 6 px insets.
    let at = |f: f32| pos2(SEEK.0 + 6.0 + (SEEK.1 - SEEK.0 - 12.0) * f, SEEK_Y);
    let seeks = |rig: &Rig| std::mem::take(&mut rig.heard.lock().expect("heard").seeks);
    seeks(&rig);

    rig.click(at(0.5));
    let got = seeks(&rig);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!((got[0] - 50.0).abs() < 0.5, "{got:?}");
    rig.until("the new position", |rig| {
        (rig.app.state.snap.position - 50.0).abs() < 0.5
    });

    rig.drag(at(0.2), at(0.75));
    let got = seeks(&rig);
    assert_eq!(got.len(), 1, "one seek for a drag: {got:?}");
    assert!((got[0] - 75.0).abs() < 0.5, "{got:?}");

    // A button held still past the click time still seeks on release.
    rig.time += 1.0;
    rig.point(at(0.3));
    rig.button(at(0.3), true);
    rig.time += 2.0;
    rig.frames(2);
    rig.button(at(0.3), false);
    rig.settle();
    let got = seeks(&rig);
    assert_eq!(got.len(), 1, "a long press: {got:?}");
    assert!((got[0] - 30.0).abs() < 0.5, "{got:?}");
    assert_eq!(rig.app.playerbar.seeking, None);
}

#[test]
fn the_volume_slider_follows_the_curve_down_to_silence() {
    let mut rig = Rig::new("volume");
    let at = |f: f32| pos2(VOLUME.0 + 6.0 + (VOLUME.1 - VOLUME.0 - 12.0) * f, VOLUME_Y);
    // `sliderToGain`: -40 dB at the bottom, and nothing at 0.
    for (position, gain) in [(0.5, 0.1), (0.75, 0.316_227_8), (1.0, 1.0), (0.0, 0.0)] {
        rig.click(at(position));
        rig.until("the gain", |rig| {
            (rig.app.state.snap.volume - gain).abs() < 0.005
        });
        assert!((rig.heard.lock().expect("heard").gain - gain).abs() < 0.005);
        rig.saved("the volume on file", |s| {
            (s.volume - f64::from(gain)).abs() < 0.005
        });
    }
    // Dragging past either end stops there.
    rig.drag(at(0.5), pos2(1279.0, VOLUME_Y));
    rig.until("full volume", |rig| rig.app.state.snap.volume == 1.0);
    rig.drag(at(0.5), pos2(1000.0, VOLUME_Y));
    rig.until("mute", |rig| rig.app.state.snap.volume == 0.0);
    rig.saved("mute on file", |s| s.volume == 0.0);
}

#[test]
fn queue_button_clear_and_autoplay_toggle() {
    let mut rig = Rig::new("queue");
    rig.play_all();
    rig.click(QUEUE);
    assert!(rig.app.state.queue_open);
    rig.app
        .state
        .add_to_queue(vec!["t9".to_string(), "t8".to_string()]);
    rig.until("two queued songs", |rig| {
        rig.app.state.snap.user_queue.len() == 2
    });
    rig.frames(8);

    let clear = rig.text_where("Clear", |at| at.x > 932.0).center();
    rig.click(clear);
    rig.until("an empty queue", |rig| {
        rig.app.state.snap.user_queue.is_empty()
    });

    // The switch is at the right of its label.
    let label = rig.text_where("Autoplay similar when queue ends", |_| true);
    let switch = pos2(1280.0 - 18.0 - 19.0, label.center().y);
    for on in [true, false] {
        rig.click(switch);
        rig.until("autoplay", |rig| rig.app.state.snap.autoplay == on);
        rig.saved("autoplay on file", |s| s.autoplay == on);
    }

    rig.click(QUEUE);
    assert!(!rig.app.state.queue_open);
    rig.frames(8);
    assert!(!rig.shows("Autoplay similar when queue ends"));
}

#[test]
fn theme_buttons_change_the_palette_and_the_setting() {
    let mut rig = Rig::new("theme");
    let buttons = [
        (1173.0, Theme::Light, egui::SystemTheme::Light),
        (1205.0, Theme::System, egui::SystemTheme::SystemDefault),
        (1237.0, Theme::Dark, egui::SystemTheme::Dark),
    ];
    for (x, choice, window) in buttons {
        let at = pos2(x, 56.0);
        rig.time += 1.0;
        rig.point(at);
        rig.frames(1);
        rig.button(at, true);
        rig.button(at, false);
        assert!(
            rig.commands.contains(&ViewportCommand::SetTheme(window)),
            "{:?}",
            rig.commands
        );
        assert_eq!(rig.app.state.settings.theme, choice);
        match choice {
            Theme::Light => assert!(!rig.app.state.theme.dark),
            Theme::Dark => assert!(rig.app.state.theme.dark),
            Theme::System => {
                assert_eq!(rig.app.state.theme.dark, mp_mac::theme::system_is_dark());
            }
        }
        rig.saved("the theme on file", |s| s.theme == choice);
    }
}

#[test]
fn the_accent_picker_applies_every_colour_and_closes() {
    let mut rig = Rig::new("accent");
    // Three rows of 26 px discs, 12 apart, under the button.
    let swatch = |id: &str| {
        let chosen = ACCENTS.iter().find(|a| a.id == id).expect("an accent");
        let row: Vec<_> = ACCENTS.iter().filter(|a| a.group == chosen.group).collect();
        let i = row.iter().position(|a| a.id == id).expect("in its row");
        let width = row.len() as f32 * 38.0 - 12.0;
        let center = 1144.0 - 226.0 / 2.0;
        pos2(
            center - width / 2.0 + 13.0 + i as f32 * 38.0,
            81.0 + 28.0 + f32::from(chosen.group) * 38.0,
        )
    };
    // Green is the default, so it comes last.
    let mut order: Vec<_> = ACCENTS.iter().collect();
    order.sort_by_key(|a| a.id == "green");
    for accent in order {
        rig.click(ACCENT);
        rig.click(swatch(accent.id));
        assert_eq!(rig.app.state.settings.accent, accent.id);
        assert_eq!(rig.app.state.theme.accent, accent.accent, "{}", accent.id);
        rig.saved("the accent on file", |s| s.accent == accent.id);
        // Closed again: the same spot changes nothing now.
        rig.click(swatch("blue"));
        assert_eq!(rig.app.state.settings.accent, accent.id);
    }
    // A click elsewhere closes it, and so does the button itself.
    for elsewhere in [pos2(700.0, 400.0), ACCENT] {
        rig.click(ACCENT);
        rig.click(elsewhere);
        rig.click(swatch("blue"));
        assert_eq!(rig.app.state.settings.accent, "green");
    }
}

#[test]
fn back_and_forward_restore_the_scroll_position() {
    let mut rig = Rig::new("history");
    // Nothing to go back to yet.
    rig.click(BACK);
    assert_eq!(rig.route(), Route::Songs);

    let middle = pos2(700.0, 450.0);
    rig.scroll(middle, -700.0);
    let songs = rig.rows();
    assert_ne!(songs[0].0, "Song 01", "did not scroll");

    rig.sidebar("Albums");
    assert_eq!(rig.route(), Route::Albums);
    rig.scroll(middle, -120.0);
    let albums_at = rig.content("Album 4").top();

    rig.click(BACK);
    rig.frames(3);
    assert_eq!(rig.route(), Route::Songs);
    assert_eq!(rig.rows(), songs);

    rig.click(FORWARD);
    rig.frames(3);
    assert_eq!(rig.route(), Route::Albums);
    assert_eq!(rig.content("Album 4").top(), albums_at);

    // A new visit starts at the top.
    rig.sidebar("Songs");
    assert_eq!(rig.rows()[0].0, "Song 01");
}

#[test]
fn typing_searches_after_a_pause_and_replaces_the_entry() {
    let mut rig = Rig::new("search");
    rig.click(SEARCH);
    rig.frame(vec![Event::Text("Song 1".into())]);
    // Still inside the 120 ms of the debounce.
    assert_eq!(rig.route(), Route::Songs);
    std::thread::sleep(Duration::from_millis(150));
    rig.frames(2);
    assert_eq!(rig.route(), Route::Search("Song 1".into()));
    assert!(rig.shows("Song 10"), "{:?}", rig.labels());
    assert!(!rig.shows("Song 02"));

    // Keys pressed close together give one search, in the same entry.
    rig.frame(vec![Event::Text("2".into())]);
    assert_eq!(rig.route(), Route::Search("Song 1".into()));
    std::thread::sleep(Duration::from_millis(150));
    rig.frames(2);
    assert_eq!(rig.route(), Route::Search("Song 12".into()));
    rig.app.state.back();
    assert_eq!(rig.route(), Route::Songs);
    assert!(!rig.app.state.nav.can_back(), "typing added history");
    rig.app.state.forward();
    rig.frames(2);

    // Emptying the box goes to Songs.
    rig.click(SEARCH);
    rig.key(Modifiers::COMMAND, Key::A);
    rig.key(Modifiers::NONE, Key::Backspace);
    std::thread::sleep(Duration::from_millis(150));
    rig.frames(2);
    assert_eq!(rig.route(), Route::Songs);
}

#[test]
fn album_artist_and_genre_cards_open_and_play() {
    let mut rig = Rig::new("cards");
    let album_key = |rig: &Rig, title: &str| {
        let albums = rig.app.state.catalog.albums(rig.app.state.album_sort);
        let mut found = albums.filter(|a| a.title == title);
        found.next().expect("the album").key.clone()
    };

    rig.sidebar("Albums");
    let name = rig.content("Album 2");
    // The play button floats over the lower right of the cover.
    let fab = pos2(name.left() + 120.0, name.center().y - 43.0);
    rig.click(fab);
    assert_eq!(rig.route(), Route::Albums, "the button also opened it");
    rig.until("the album", |rig| rig.playing());
    let playing = rig.current();
    assert_eq!(
        rig.app
            .state
            .library
            .get(&playing)
            .map(|t| t.album.as_str()),
        Some("Album 2")
    );

    rig.click_text("Album 2");
    assert_eq!(rig.route(), Route::Album(album_key(&rig, "Album 2")));
    // The artist's name under the album title is a link.
    let meta = rig
        .texts
        .iter()
        .find(|t| t.text.starts_with("Artist ") && t.text.contains(" songs"))
        .expect("the meta line")
        .rect;
    rig.click(pos2(meta.left() + 10.0, meta.center().y));
    let Route::Artist(artist) = rig.route() else {
        panic!("{:?}", rig.route());
    };
    assert_eq!(artist, "Artist 2");

    // An album card on the artist's page.
    let card = rig
        .texts
        .iter()
        .filter(|t| t.text.starts_with("Album ") && t.rect.left() > SIDEBAR_W)
        .max_by(|a, b| a.rect.left().total_cmp(&b.rect.left()))
        .expect("an album card")
        .clone();
    rig.click(card.rect.center());
    assert_eq!(rig.route(), Route::Album(album_key(&rig, &card.text)));

    rig.sidebar("Artists");
    rig.click_text("Artist 1");
    assert_eq!(rig.route(), Route::Artist("Artist 1".into()));

    rig.sidebar("Genres");
    rig.click_text("Jazz");
    assert_eq!(rig.route(), Route::Genre("jazz".into()));
}

#[test]
fn closing_the_window_hides_it_and_the_music_plays_on() {
    let mut rig = Rig::new("close");
    rig.play_all();
    assert!(!rig.commands.contains(&ViewportCommand::CancelClose));

    let mut input = rig.input(Vec::new());
    let root = input.viewports.entry(ViewportId::ROOT).or_default();
    root.events.push(ViewportEvent::Close);
    rig.run(input);
    assert!(
        rig.commands.contains(&ViewportCommand::CancelClose),
        "{:?}",
        rig.commands
    );
    assert!(rig.commands.contains(&ViewportCommand::Visible(false)));
    assert!(!rig.commands.contains(&ViewportCommand::Close));
    rig.settle();
    assert!(rig.playing());
}
