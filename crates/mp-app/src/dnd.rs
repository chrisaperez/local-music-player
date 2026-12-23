//! The Finder drop overlay, and the dimming while a song row is
//! dragged (reordering itself is in `table.rs`).

use std::path::PathBuf;

use egui::{
    Align2, Color32, DragAndDrop, Id, LayerId, Order, Pos2, Rect, Shape, Stroke, pos2, vec2,
};

use crate::fonts::font;
use crate::modal::Backdrop;
use crate::nav::Route;
use crate::state::AppState;
use crate::theme::{PLAYER_H, QUEUE_W, SIDEBAR_W};

#[derive(Default)]
pub struct State {
    backdrop: Backdrop,
}

/// Draws the overlay while files hover over the window. Called every frame,
/// last.
pub fn show(ctx: &egui::Context, app: &mut AppState, state: &mut State) {
    if DragAndDrop::has_any_payload(ctx) {
        dim_for_row_drag(ctx, app);
    }
    if ctx.input(|i| i.raw.hovered_files.is_empty()) {
        state.backdrop.reset();
        return;
    }
    // A dialog's own backdrop is already a picture of the window.
    if !state.backdrop.ready(ctx, app.art.pending() > 0) {
        return;
    }
    let p = app.theme;
    let screen = ctx.content_rect();
    let layer = LayerId::new(Order::Tooltip, Id::unique("drop-overlay"));
    let painter = ctx.layer_painter(layer);
    let frame = screen.shrink(14.0);
    // The blur and the dim cover only the dashed frame, as the CSS box does.
    state.backdrop.paint(&painter, screen, frame, 18, 0.42);
    // A 3 px border lies wholly inside the box.
    painter.extend(Shape::dashed_line(
        &rounded(frame.shrink(1.5), 16.5),
        Stroke::new(3.0, p.accent),
        9.0,
        6.0,
    ));
    let text = painter.layout(
        "Drop songs or an album folder to add them".to_string(),
        font(800, 22.0),
        Color32::WHITE,
        frame.width() - 60.0,
    );
    let at = Align2::CENTER_CENTER.anchor_size(frame.center(), text.size());
    painter.galley(at.min, text, Color32::WHITE);
}

/// The outline of a rounded rectangle, closed.
fn rounded(r: Rect, radius: f32) -> Vec<Pos2> {
    let corners = [
        (pos2(r.right() - radius, r.top() + radius), -90.0f32),
        (pos2(r.right() - radius, r.bottom() - radius), 0.0),
        (pos2(r.left() + radius, r.bottom() - radius), 90.0),
        (pos2(r.left() + radius, r.top() + radius), 180.0),
    ];
    let mut points: Vec<Pos2> = corners
        .iter()
        .flat_map(|&(center, from)| {
            (0..=8).map(move |i| {
                let a = (from + i as f32 * 90.0 / 8.0).to_radians();
                center + radius * vec2(a.cos(), a.sin())
            })
        })
        .collect();
    points.push(points[0]);
    points
}

/// `body.dragging-track`: everything but the queue fades to 40 %.
fn dim_for_row_drag(ctx: &egui::Context, app: &AppState) {
    let p = app.theme;
    let screen = ctx.content_rect();
    let above = screen.bottom() - PLAYER_H;
    let right = screen.right() - if app.queue_open { QUEUE_W } else { 0.0 };
    let side = screen.left() + SIDEBAR_W;
    let painter = ctx.layer_painter(LayerId::new(Order::Middle, Id::unique("row-drag-dim")));
    for (rect, color) in [
        (Rect::from_min_max(screen.min, pos2(side, above)), p.sidebar),
        (
            Rect::from_min_max(pos2(side, screen.top()), pos2(right, above)),
            p.bg,
        ),
        (
            Rect::from_min_max(pos2(screen.left(), above), screen.max),
            p.bg_elev,
        ),
    ] {
        painter.rect_filled(rect, 0.0, color.gamma_multiply(0.6));
    }
}

/// Files were dropped: CSVs are a Spotify import, anything else is music.
pub fn dropped(app: &mut AppState, paths: Vec<PathBuf>) {
    let (csv, music): (Vec<_>, Vec<_>) = paths
        .into_iter()
        .partition(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv")));
    if csv.is_empty() {
        app.import_paths(music);
    } else {
        app.pending_csv = csv;
        app.navigate(Route::SpotImport);
    }
}

/// Drives the menus, dialogs, queue panel and playlist table with made-up
/// pointer and key events, against a real player thread and store.
#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
    use mp_core::grouping::Catalog;
    use mp_core::recommend::Radio;
    use mp_core::store::{Settings, Store, Theme};
    use mp_core::{AudioError, AudioEvent, AudioOutput, Library, Track, TrackId};

    use crate::actions::{MenuRequest, Modal};
    use crate::devswitch::{Mode, Options};
    use crate::menu::{self, Item};
    use crate::nav::Route;
    use crate::state::{AppState, Boot};
    use crate::{modal, queue, views};

    /// Plays nothing, successfully.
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

    #[derive(Clone, Copy, PartialEq)]
    enum Show {
        Nothing,
        Queue,
        Playlist,
        Playlists,
    }

    struct Rig {
        ctx: egui::Context,
        app: AppState,
        menu: menu::State,
        modal: modal::State,
        queue: queue::State,
        views: views::playlist::State,
        cards: views::playlists::State,
        show: Show,
        time: f64,
        dir: PathBuf,
        height: f32,
        /// The text the last frame drew inside its clip.
        texts: Vec<String>,
    }

    fn gather(shape: &egui::Shape, clip: Rect, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => {
                if clip.intersects(t.galley.rect.translate(t.pos.to_vec2())) {
                    out.push(t.galley.text().to_string());
                }
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| gather(s, clip, out)),
            _ => {}
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.app.shutdown();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    const PANEL: Rect = Rect {
        min: pos2(932.0, 28.0),
        max: pos2(1280.0, 647.0),
    };

    fn ids(n: &[u32]) -> Vec<TrackId> {
        n.iter().map(|n| format!("t{n}")).collect()
    }

    impl Rig {
        fn new(name: &str) -> Self {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/testdata")
                .join(format!("t9-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let tracks = (1..=8)
                .map(|n| Track {
                    id: format!("t{n}"),
                    path: PathBuf::from(format!("/nowhere/{n}.mp3")),
                    title: format!("Song {n}"),
                    artist: "Somebody".into(),
                    album: if n < 5 { "First" } else { "Second" }.into(),
                    duration: 100,
                    ..Track::default()
                })
                .collect();
            let library = Arc::new(Library::new(tracks, Vec::new()));
            let catalog = Arc::new(Catalog::new(library.clone(), &[]));
            let (send, events) = mp_core::channel::unbounded();
            let settings = Settings {
                theme: Theme::Dark,
                autoplay: false,
                ..Settings::default()
            };
            let boot = Boot {
                store: Store::open(dir.clone()).expect("a data folder"),
                settings,
                playlists: Vec::new(),
                radio: Radio::new(Vec::new(), &[], Default::default()),
                library: std::thread::spawn(move || Some((library, catalog))),
                engine: Box::new(Silent(send, events)),
            };
            let options = Options {
                data_dir: dir.clone(),
                library: Some(dir.join("music")),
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
                menu: menu::State::default(),
                modal: modal::State::default(),
                queue: queue::State::default(),
                views: Default::default(),
                cards: Default::default(),
                show: Show::Nothing,
                time: 0.0,
                dir,
                height: 735.0,
                texts: Vec::new(),
            };
            rig.frames(2);
            rig
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, self.height))),
                events,
                time: Some(self.time),
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let output = ctx.run_ui(input, |ui| {
                self.app.poll();
                let ctx = ui.ctx().clone();
                match self.show {
                    Show::Nothing => {}
                    Show::Queue => queue::show(ui, &mut self.app, &mut self.queue, PANEL),
                    Show::Playlist => {
                        let Route::Playlist(id) = self.app.nav.route().clone() else {
                            return;
                        };
                        views::playlist::show(ui, &mut self.app, &mut self.views, &id);
                    }
                    Show::Playlists => {
                        views::playlists::show(ui, &mut self.app, &mut self.cards);
                    }
                }
                menu::show(&ctx, &mut self.app, &mut self.menu);
                modal::show(&ctx, &mut self.app, &mut self.modal);
                super::show(&ctx, &mut self.app, &mut super::State::default());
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

        /// Lets the player thread act, then draws what it says.
        fn settle(&mut self) {
            std::thread::sleep(Duration::from_millis(60));
            self.frames(2);
        }

        fn point(&mut self, at: Pos2) {
            self.frame(vec![Event::PointerMoved(at)]);
        }

        fn button(&mut self, at: Pos2, button: PointerButton, pressed: bool) {
            self.frame(vec![Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }

        fn click_with(&mut self, at: Pos2, button: PointerButton) {
            self.point(at);
            self.button(at, button, true);
            self.button(at, button, false);
            self.frames(1);
        }

        fn click(&mut self, at: Pos2) {
            self.click_with(at, PointerButton::Primary);
        }

        fn drag(&mut self, from: Pos2, to: Pos2) {
            self.point(from);
            self.button(from, PointerButton::Primary, true);
            for i in 1..=4 {
                self.point(from + (to - from) * (i as f32 / 4.0));
            }
            self.frames(1);
            self.button(to, PointerButton::Primary, false);
            self.settle();
        }

        fn key(&mut self, key: Key) {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
            self.frames(1);
        }

        fn open(&mut self, request: MenuRequest) {
            self.app.menu = Some((pos2(300.0, 100.0), request));
            self.frames(3);
        }

        fn track_menu(&mut self, n: u32) {
            self.open(MenuRequest::Track {
                id: format!("t{n}"),
                playlist: None,
                queue_index: None,
            });
        }

        /// The middle of the item with this label, in the menu or submenu.
        fn item(&self, label: &str) -> Pos2 {
            let (_, request) = self.app.menu.as_ref().expect("a menu");
            let items = menu::items(&self.app, request);
            let named = |item: &Item| match item {
                Item::Act(l, _) | Item::Sub(l, _) => l == label,
                Item::Header(_) | Item::Sep => false,
            };
            if let Some(i) = items.iter().position(named) {
                let rect = self.menu.rect.expect("drawn");
                return menu::item_rect(rect, &items, i, 0.0).center();
            }
            for item in &items {
                if let Item::Sub(_, sub) = item
                    && let Some(i) = sub.iter().position(named)
                {
                    let rect = self.menu.sub_rect.expect("an open submenu");
                    return menu::item_rect(rect, sub, i, 0.0).center();
                }
            }
            panic!("no item {label}");
        }

        fn choose(&mut self, label: &str) {
            let at = self.item(label);
            self.click(at);
        }

        fn playlist_ids(&self, name: &str) -> Vec<TrackId> {
            let playlist = self.app.playlists.iter().find(|p| p.name == name);
            playlist
                .expect("the playlist")
                .tracks(&self.app.refs())
                .iter()
                .map(|t| t.id.clone())
                .collect()
        }

        /// Starts playback with three songs queued and two up next.
        fn queue_up(&mut self) {
            self.app.play_list(ids(&[1, 2, 3]), 0, None);
            self.app.add_to_queue(ids(&[5, 6, 7]));
            self.show = Show::Queue;
            self.settle();
            assert_eq!(self.app.snap.user_queue, ids(&[5, 6, 7]));
            assert_eq!(self.app.snap.up_next, ids(&[2, 3]));
        }

        /// The middle of a queue row. Above the list: "Now playing" and its
        /// song, then "Next in queue", the queue, "Next up" and what follows.
        fn queued(&self, i: usize) -> Pos2 {
            let top = self.queue.list.expect("drawn").top();
            pos2(1050.0, top + 128.0 + i as f32 * queue::ROW_H + 27.0)
        }

        fn coming(&self, i: usize) -> Pos2 {
            let queued = self.app.snap.user_queue.len() as f32;
            let top = self.queue.list.expect("drawn").top();
            let above = 91.0 + 37.0 + queued * queue::ROW_H + 37.0;
            pos2(1050.0, top + above + i as f32 * queue::ROW_H + 27.0)
        }
    }

    fn labels(items: &[Item]) -> Vec<&str> {
        items
            .iter()
            .map(|item| match item {
                Item::Act(l, _) | Item::Sub(l, _) => l.as_str(),
                Item::Header(l) => l.as_str(),
                Item::Sep => "|",
            })
            .collect()
    }

    #[test]
    fn menus_hold_the_items_of_the_spec_in_order() {
        let mut rig = Rig::new("labels");
        let b = rig.app.create_playlist("beta", "", &[]);
        rig.app.create_playlist("Alpha", "", &[]);
        let items = menu::items(
            &rig.app,
            &MenuRequest::Track {
                id: "t1".into(),
                playlist: Some((b.clone(), 0)),
                queue_index: Some(0),
            },
        );
        assert_eq!(
            labels(&items),
            [
                "Play",
                "Play next",
                "Add to queue",
                "Remove from Queue",
                "|",
                "Add to Favorites",
                "Add to Playlist",
                "|",
                "Go to album",
                "Go to artist",
                "|",
                "Edit tags…",
                "|",
                "Remove from this playlist",
            ]
        );
        let Item::Sub(_, targets) = &items[6] else {
            panic!("a submenu");
        };
        assert_eq!(labels(targets), ["＋ New playlist…", "|", "Alpha", "beta"]);

        let key = rig.app.catalog.album_key(0).expect("an album").to_string();
        assert_eq!(
            labels(&menu::items(&rig.app, &MenuRequest::Album(key))),
            [
                "Play",
                "Play next",
                "Add to queue",
                "|",
                "Add to Playlist",
                "|",
                "Bulk edit tags…",
            ]
        );
        assert_eq!(
            labels(&menu::items(&rig.app, &MenuRequest::Playlist(b.clone()))),
            [
                "Play",
                "Play next",
                "Add to queue",
                "|",
                "Add to Playlist",
                "|",
                "Rename…",
                "Delete",
            ]
        );
        let photo = MenuRequest::PlaylistPhoto(b.clone());
        assert_eq!(labels(&menu::items(&rig.app, &photo)), ["Change photo…"]);
        rig.app
            .update_playlist(&b, |p| p.cover_path = Some("/x.png".into()));
        assert_eq!(
            labels(&menu::items(&rig.app, &photo)),
            ["Change photo…", "Remove photo"]
        );
    }

    #[test]
    fn menu_items_act_and_close_the_menu() {
        let mut rig = Rig::new("acts");
        rig.app.play_list(ids(&[1, 2]), 0, None);
        rig.settle();

        rig.track_menu(3);
        rig.choose("Add to queue");
        rig.settle();
        assert!(rig.app.menu.is_none());
        assert_eq!(rig.app.snap.user_queue, ids(&[3]));
        assert_eq!(rig.app.toasts.message(), Some("Added to queue"));

        rig.track_menu(4);
        rig.choose("Play next");
        rig.settle();
        assert_eq!(rig.app.snap.user_queue, ids(&[4, 3]));
        assert_eq!(rig.app.toasts.message(), Some("Playing next"));

        rig.open(MenuRequest::Track {
            id: "t4".into(),
            playlist: None,
            queue_index: Some(0),
        });
        rig.choose("Remove from Queue");
        rig.settle();
        assert_eq!(rig.app.snap.user_queue, ids(&[3]));

        rig.track_menu(6);
        rig.choose("Add to Favorites");
        assert!(rig.app.is_favorite("t6"));

        rig.track_menu(6);
        rig.choose("Play");
        rig.settle();
        assert_eq!(rig.app.snap.current.as_deref(), Some("t6"));

        rig.track_menu(6);
        rig.choose("Go to album");
        assert!(matches!(rig.app.nav.route(), Route::Album(_)));
        rig.track_menu(6);
        rig.choose("Go to artist");
        assert_eq!(rig.app.nav.route(), &Route::Artist("Somebody".into()));
        rig.track_menu(6);
        rig.choose("Edit tags…");
        assert_eq!(
            rig.app.nav.route(),
            &Route::TagEdit(vec!["/nowhere/6.mp3".into()])
        );
    }

    #[test]
    fn the_submenu_follows_the_pointer_and_adds() {
        let mut rig = Rig::new("submenu");
        rig.app.create_playlist("Mine", "", &[]);
        rig.track_menu(2);
        assert!(rig.menu.sub_rect.is_none());
        rig.point(rig.item("Add to Playlist"));
        rig.frames(2);
        let root = rig.menu.rect.expect("the menu");
        let sub = rig.menu.sub_rect.expect("the submenu");
        assert!((sub.left() - (root.right() - 9.0)).abs() < 0.1, "{sub:?}");
        // Another item closes it.
        rig.point(rig.item("Play"));
        rig.frames(1);
        assert!(rig.menu.sub_rect.is_none());

        rig.point(rig.item("Add to Playlist"));
        rig.frames(2);
        rig.choose("Mine");
        assert!(rig.app.menu.is_none());
        assert_eq!(rig.playlist_ids("Mine"), ids(&[2]));
        assert_eq!(rig.app.toasts.message(), Some("1 added to “Mine”"));
    }

    #[test]
    fn a_long_submenu_is_capped_and_near_the_edge_flips() {
        let mut rig = Rig::new("long");
        for n in 0..60 {
            rig.app.create_playlist(&format!("List {n:02}"), "", &[]);
        }
        rig.app.menu = Some((
            pos2(1270.0, 700.0),
            MenuRequest::Playlist(rig.app.playlists[0].id.clone()),
        ));
        rig.frames(3);
        let root = rig.menu.rect.expect("the menu");
        assert!(root.right() <= 1272.0 && root.bottom() <= 727.0, "{root:?}");
        rig.point(rig.item("Add to Playlist"));
        rig.frames(2);
        let sub = rig.menu.sub_rect.expect("the submenu");
        assert!(sub.height() <= 441.0, "60 % of the window: {sub:?}");
        assert!(sub.right() < root.center().x, "flipped to the left");
        // Scrolling inside it does not close it.
        rig.point(sub.center());
        rig.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -200.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }]);
        rig.frames(2);
        assert!(rig.app.menu.is_some());
    }

    #[test]
    fn a_click_or_a_scroll_elsewhere_closes_the_menu() {
        let mut rig = Rig::new("close");
        rig.track_menu(1);
        assert!(rig.app.menu.is_some(), "stays open while nothing happens");
        rig.click(pos2(900.0, 500.0));
        assert!(rig.app.menu.is_none());

        // A separator is part of no item: the click closes, as in the page.
        rig.track_menu(1);
        let above = rig.item("Add to queue") + vec2(0.0, 24.0);
        rig.click(above);
        assert!(rig.app.menu.is_none());

        rig.track_menu(1);
        rig.point(pos2(900.0, 500.0));
        rig.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -40.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }]);
        assert!(rig.app.menu.is_none());
    }

    #[test]
    fn new_playlist_from_the_submenu_holds_the_song() {
        let mut rig = Rig::new("new");
        rig.track_menu(5);
        rig.point(rig.item("Add to Playlist"));
        rig.frames(2);
        rig.choose("＋ New playlist…");
        assert!(matches!(rig.app.modal, Some(Modal::NewPlaylist { .. })));
        rig.frames(4);
        // Enter with no name stays.
        rig.key(Key::Enter);
        rig.frames(3);
        assert!(rig.app.modal.is_some());
        rig.frame(vec![Event::Text("  Road trip ".into())]);
        rig.key(Key::Enter);
        assert!(rig.app.modal.is_none());
        assert_eq!(rig.playlist_ids("Road trip"), ids(&[5]));
        assert_eq!(rig.app.toasts.message(), Some("1 added to “Road trip”"));
        assert_eq!(rig.app.nav.route(), &Route::Songs, "no navigation");
    }

    #[test]
    fn the_dialog_cancels_by_escape_and_by_a_click_outside() {
        let mut rig = Rig::new("cancel");
        for outside in [false, true] {
            rig.app.modal = Some(Modal::NewPlaylist { seed: Vec::new() });
            rig.frames(5);
            rig.frame(vec![Event::Text("Nope".into())]);
            let inside = rig.modal.rect.expect("drawn").left_top() + vec2(8.0, 8.0);
            rig.click(inside);
            assert!(rig.app.modal.is_some(), "a click inside stays");
            if outside {
                rig.click(pos2(30.0, 30.0));
            } else {
                rig.key(Key::Escape);
            }
            assert!(rig.app.modal.is_none());
        }
        assert!(rig.app.playlists.is_empty());
    }

    #[test]
    fn creating_from_the_playlists_screen_opens_it() {
        let mut rig = Rig::new("create");
        rig.app.modal = Some(Modal::NewPlaylist { seed: Vec::new() });
        rig.frames(5);
        rig.frame(vec![Event::Text("Fresh".into())]);
        rig.key(Key::Enter);
        let id = rig.app.playlists[0].id.clone();
        assert_eq!(rig.app.nav.route(), &Route::Playlist(id));
    }

    #[test]
    fn editing_selects_the_name_and_saves() {
        let mut rig = Rig::new("edit");
        let id = rig.app.create_playlist("Old", "words", &[]);
        rig.app.modal = Some(Modal::EditPlaylist { id: id.clone() });
        rig.frames(5);
        rig.frame(vec![Event::Text("New".into())]);
        rig.key(Key::Enter);
        let playlist = rig.app.playlist(&id).expect("still there");
        assert_eq!(
            (playlist.name.as_str(), playlist.description.as_str()),
            ("New", "words")
        );
    }

    #[test]
    fn the_cover_button_opens_its_menu_over_the_dialog() {
        let mut rig = Rig::new("photo");
        let id = rig.app.create_playlist("Mine", "", &[]);
        rig.app.modal = Some(Modal::EditPlaylist { id });
        rig.frames(5);
        let photo = rig.modal.rect.expect("drawn").left_top() + vec2(70.0, 110.0);
        rig.click(photo);
        rig.frames(3);
        assert!(matches!(
            rig.app.menu,
            Some((_, MenuRequest::PlaylistPhoto(_)))
        ));
        rig.choose("Change photo…");
        assert!(rig.app.menu.is_none() && rig.app.modal.is_some());
        assert_eq!(rig.app.picks.len(), 1);
    }

    #[test]
    fn delete_asks_first_and_leaves_the_page() {
        let mut rig = Rig::new("delete");
        let id = rig.app.create_playlist("Doomed", "", &ids(&[1]));
        rig.app.navigate(Route::Playlist(id.clone()));
        for ok in [false, true] {
            rig.open(MenuRequest::Playlist(id.clone()));
            rig.choose("Delete");
            let Some(Modal::Confirm { message, .. }) = &rig.app.modal else {
                panic!("asks first");
            };
            assert_eq!(message, "Delete playlist “Doomed”?");
            rig.frames(4);
            rig.key(if ok { Key::Enter } else { Key::Escape });
            assert!(rig.app.modal.is_none());
            assert_eq!(rig.app.playlists.len(), usize::from(!ok));
        }
        assert_eq!(rig.app.nav.route(), &Route::Songs);
    }

    #[test]
    fn dragging_reorders_the_queue() {
        let mut rig = Rig::new("queue-order");
        rig.queue_up();
        rig.drag(rig.queued(2), rig.queued(0) - vec2(0.0, 12.0));
        assert_eq!(rig.app.snap.user_queue, ids(&[7, 5, 6]));
        assert_eq!(rig.app.snap.current.as_deref(), Some("t1"), "no jump");
    }

    #[test]
    fn dragging_moves_between_the_sections() {
        let mut rig = Rig::new("queue-across");
        rig.queue_up();
        rig.drag(rig.coming(1), rig.queued(0) - vec2(0.0, 12.0));
        assert_eq!(rig.app.snap.user_queue, ids(&[3, 5, 6, 7]));
        assert_eq!(rig.app.snap.up_next, ids(&[2]));
        rig.drag(rig.queued(0), rig.coming(0) + vec2(0.0, 40.0));
        assert_eq!(rig.app.snap.user_queue, ids(&[5, 6, 7]));
        assert_eq!(rig.app.snap.up_next, ids(&[2, 3]));
    }

    #[test]
    fn queue_rows_play_remove_and_open_their_menu() {
        let mut rig = Rig::new("queue-click");
        rig.queue_up();
        rig.click_with(rig.queued(1), PointerButton::Secondary);
        rig.frames(2);
        assert!(matches!(
            &rig.app.menu,
            Some((_, MenuRequest::Track { id, queue_index: Some(1), .. })) if id == "t6"
        ));
        rig.click(pos2(100.0, 100.0));
        assert!(rig.app.menu.is_none());

        let cross = pos2(1280.0 - 10.0 - 21.0, rig.queued(0).y);
        rig.click(cross);
        rig.settle();
        assert_eq!(rig.app.snap.user_queue, ids(&[6, 7]));
        assert_eq!(rig.app.snap.current.as_deref(), Some("t1"));

        // Jumping drops the entries above.
        rig.click(rig.queued(1));
        rig.settle();
        assert_eq!(rig.app.snap.current.as_deref(), Some("t7"));
        assert!(rig.app.snap.user_queue.is_empty());
    }

    #[test]
    fn dragging_a_row_reorders_the_playlist() {
        let mut rig = Rig::new("playlist-order");
        let id = rig.app.create_playlist("Mine", "", &ids(&[1, 2, 3]));
        rig.app.navigate(Route::Playlist(id));
        rig.show = Show::Playlist;
        rig.frames(3);
        // Header 224, actions 84, table header 36; rows of 53.
        let row = |i: usize| pos2(700.0, 344.0 + i as f32 * 53.0 + 26.0);
        rig.drag(row(0), row(2));
        assert_eq!(rig.playlist_ids("Mine"), ids(&[2, 3, 1]));
    }

    #[test]
    fn missing_and_unavailable_songs_draw() {
        let mut rig = Rig::new("missing");
        let id = rig
            .app
            .create_playlist("Imports", "", &["gone".to_string()]);
        rig.app.update_playlist(&id, |p| {
            p.ids
                .get_or_insert_default()
                .push(mp_core::store::PlRef::legacy("/old/01 - Lost.mp3"));
            p.missing = Some(vec![
                mp_core::store::MissingEntry {
                    id: "m1".into(),
                    title: "Near".into(),
                    artist: "Somebody".into(),
                    suggestions: vec!["/nowhere/1.mp3".into()],
                    ..Default::default()
                },
                mp_core::store::MissingEntry {
                    id: "m2".into(),
                    title: "Far".into(),
                    ..Default::default()
                },
            ]);
        });
        rig.app.navigate(Route::Playlist(id));
        rig.show = Show::Playlist;
        // Tall enough that every box is in sight.
        rig.height = 2000.0;
        rig.frames(3);
        for text in [
            "Unavailable songs",
            "2 not in your library right now",
            "Unknown track",
            "Lost",
            "/old/01 - Lost.mp3",
            "Missing songs",
            "2 not found in your library",
            "Near",
            "Somebody",
            "SUGGESTED MATCHES FROM YOUR LIBRARY",
            "Song 1",
            "Somebody · First",
            "Accept",
            "Dismiss",
            "Dismiss all",
            "Far",
            "No close matches in your library.",
            "0 songs, 0 min · 2 unavailable · 2 missing",
        ] {
            assert!(
                rig.texts.iter().any(|t| t == text),
                "no {text:?} among {:?}",
                rig.texts
            );
        }
        rig.show = Show::Playlists;
        rig.frames(3);
        assert!(rig.texts.iter().any(|t| t == "Imports"), "{:?}", rig.texts);
    }

    /// A second of silence.
    fn wav(path: &Path) {
        let data = 16_000u32;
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
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        std::fs::write(path, bytes).expect("a wav");
    }

    impl Rig {
        fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
            let start = std::time::Instant::now();
            while !done(self) {
                assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
                self.settle();
            }
        }
    }

    #[test]
    fn dropped_audio_files_and_folders_are_imported() {
        let mut rig = Rig::new("drop-audio");
        let folder = rig.dir.join("Dropped Album");
        wav(&folder.join("one.wav"));
        wav(&folder.join("two.wav"));
        let single = rig.dir.join("single.wav");
        wav(&single);
        super::dropped(&mut rig.app, vec![folder.clone(), single.clone()]);
        rig.until("import", |rig| rig.app.library.len() == 11);
        for title in ["one", "two", "single"] {
            assert!(rig.app.library.tracks.iter().any(|t| t.title == title));
        }
        assert_eq!(rig.app.settings.imported_paths, vec![folder, single]);
        assert!(matches!(rig.app.nav.route(), Route::Album(_)));
        assert!(rig.app.pending_csv.is_empty());
        assert_eq!(rig.app.toasts.message(), Some("Added 3 songs"));
    }

    #[test]
    fn dropped_csv_files_go_to_the_spotify_import() {
        let mut rig = Rig::new("drop-csv");
        let song = rig.dir.join("song.wav");
        wav(&song);
        let csv = [rig.dir.join("a.csv"), rig.dir.join("B.CSV")];
        // CSVs win: music dropped with them is left out.
        super::dropped(&mut rig.app, vec![csv[0].clone(), song, csv[1].clone()]);
        assert_eq!(rig.app.pending_csv, csv);
        assert_eq!(rig.app.nav.route(), &Route::SpotImport);
        rig.settle();
        assert_eq!(rig.app.library.len(), 8);
        assert!(rig.app.settings.imported_paths.is_empty());
    }

    #[test]
    fn a_drop_without_audio_says_so() {
        let mut rig = Rig::new("drop-nothing");
        let notes = rig.dir.join("notes.txt");
        std::fs::write(&notes, "no music").expect("a file");
        super::dropped(&mut rig.app, vec![notes]);
        rig.until("answer", |rig| {
            rig.app.toasts.message() == Some("No playable audio found")
        });
        assert_eq!(rig.app.library.len(), 8);
        assert_eq!(rig.app.nav.route(), &Route::Songs);
    }

    #[test]
    fn the_missing_song_buttons_link_and_dismiss() {
        let mut rig = Rig::new("suggestions");
        let id = rig.app.create_playlist("Imports", "", &[]);
        rig.app.update_playlist(&id, |p| {
            p.missing = Some(vec![mp_core::store::MissingEntry {
                id: "m1".into(),
                title: "Near".into(),
                artist: "Somebody".into(),
                suggestions: vec!["/nowhere/1.mp3".into(), "/nowhere/2.mp3".into()],
                ..Default::default()
            }]);
        });
        rig.app.navigate(Route::Playlist(id.clone()));
        rig.show = Show::Playlist;
        rig.frames(3);
        // Header 224, buttons 60, heading 61; then the box's first match.
        let first = 345.0 + 15.0 + 20.0 + 19.0 + 21.0 + 36.0 + 26.0;
        rig.click(pos2(1215.0, first));
        let entry = |rig: &Rig| rig.app.playlist(&id).and_then(|p| p.missing.clone());
        assert_eq!(
            entry(&rig).expect("kept")[0].suggestions,
            ["/nowhere/2.mp3"]
        );
        rig.frames(2);
        rig.click(pos2(1140.0, first));
        assert_eq!(entry(&rig), Some(Vec::new()));
        assert_eq!(rig.playlist_ids("Imports"), ids(&[2]));
        assert_eq!(rig.app.toasts.message(), Some("Linked “Song 2”"));
    }
}
