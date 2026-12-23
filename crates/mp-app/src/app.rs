//! The window and the top-level `eframe::App`: layout, keys and the life cycle.

use std::process::ExitCode;
use std::sync::Arc;

use egui::{Key, Modifiers, Rect, Stroke, Ui, UiBuilder, ViewportCommand, pos2};
use mp_mac::media::{MediaKeys, NowPlaying};

use crate::actions::PickRequest;
use crate::devswitch::{Driver, Mode, Options};
use crate::state::{AppState, Boot};
use crate::theme::{PLAYER_H, QUEUE_W, SIDEBAR_W, TITLEBAR_H};
use crate::{dnd, fonts, macwindow, menu, modal, playerbar, queue, sidebar, theme, topbar, views};

pub struct App {
    state: AppState,
    views: views::States,
    topbar: topbar::State,
    playerbar: playerbar::State,
    queue: queue::State,
    menu: menu::State,
    modal: modal::State,
    dnd: dnd::State,
    media: Option<MediaKeys>,
    driver: Option<Driver>,
    colors_matched: bool,
    frames: u32,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, boot: Boot, options: &Options) -> Self {
        let ctx = cc.egui_ctx.clone();
        let state = AppState::new(ctx.clone(), boot, options);
        fonts::install(&ctx, state.theme.skin);
        theme::apply(&ctx, &state.theme);

        // The macOS shell, in the order mp-mac's documentation asks for.
        let commands = state.player.commands();
        let media = MediaKeys::new(commands.clone())
            .map_err(|e| eprintln!("[app] no media keys: {e}"))
            .ok();
        if let Err(error) = mp_mac::dock::install(commands) {
            eprintln!("[app] no Dock menu: {error}");
        }
        let reopen = ctx.clone();
        if let Err(error) = mp_mac::window::install_reopen_handler(Box::new(move || {
            reopen.send_viewport_cmd(ViewportCommand::Visible(true));
            reopen.send_viewport_cmd(ViewportCommand::Focus);
        })) {
            eprintln!("[app] no reopen handler: {error}");
        }
        let sender = state.ui_sender();
        if let Err(error) = mp_mac::theme::watch(Box::new(move |_dark| {
            sender.run(AppState::apply_palette);
        })) {
            eprintln!("[app] not following the system theme: {error}");
        }

        let mut app = Self {
            state,
            views: views::States::default(),
            topbar: topbar::State::default(),
            playerbar: playerbar::State::default(),
            queue: queue::State::default(),
            menu: menu::State::default(),
            modal: modal::State::default(),
            dnd: dnd::State::default(),
            media,
            driver: Driver::new(options),
            colors_matched: false,
            frames: 0,
        };
        app.state.start_scan(true);
        app
    }

    /// Now Playing and the Dock menu. Both are cheap when nothing changed.
    fn publish(&mut self) {
        let state = &self.state;
        let current = state.current();
        mp_mac::dock::update(
            current.map(|t| t.title.as_str()),
            current.map(|t| t.artist.as_str()),
            state.snap.playing,
        );
        let Some(media) = &mut self.media else { return };
        let now = current.map(|t| NowPlaying {
            title: &t.title,
            artist: &t.artist,
            album: &t.album,
            duration: if state.snap.duration > 0.0 {
                state.snap.duration
            } else {
                f64::from(t.duration)
            },
            position: state.snap.position,
            playing: state.snap.playing,
            art_path: t.art_path.as_deref(),
        });
        if let Err(error) = media.update(now.as_ref()) {
            eprintln!("[app] Now Playing: {error}");
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        let state = &mut self.state;
        let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
        if pressed(Modifiers::COMMAND, Key::W) {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        if state.modal.is_some() {
            return;
        }
        if pressed(Modifiers::COMMAND, Key::OpenBracket) {
            state.back();
        }
        if pressed(Modifiers::COMMAND, Key::CloseBracket) {
            state.forward();
        }
        // The rest do nothing while typing.
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        if pressed(Modifiers::NONE, Key::Slash) {
            self.topbar.focus_search = true;
            ctx.input_mut(|i| {
                i.events
                    .retain(|e| !matches!(e, egui::Event::Text(t) if t == "/"))
            });
        }
        if pressed(Modifiers::NONE, Key::Space) {
            state.toggle_play();
        }
        if pressed(Modifiers::COMMAND, Key::ArrowRight) {
            state.next();
        }
        if pressed(Modifiers::COMMAND, Key::ArrowLeft) {
            state.prev();
        }
        if pressed(Modifiers::NONE, Key::ArrowRight) {
            state.seek_by(5.0);
        }
        if pressed(Modifiers::NONE, Key::ArrowLeft) {
            state.seek_by(-5.0);
        }
    }

    /// The red button hides; music carries on. ⌘Q does not come this way.
    fn hide_on_close(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    /// Keys, the screen and everything over it: all of a frame that needs no
    /// native window.
    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.keys(&ctx);
        self.layout(ui);
        menu::show(&ctx, &mut self.state, &mut self.menu);
        modal::show(&ctx, &mut self.state, &mut self.modal);
        let p = self.state.theme;
        self.state.toasts.show(&ctx, &p);
        dnd::show(&ctx, &mut self.state, &mut self.dnd);
        let dropped: Vec<_> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            dnd::dropped(&mut self.state, dropped);
        }
    }

    /// Native file dialogs need the window, which only the app has.
    fn open_pickers(&mut self, frame: &eframe::Frame) {
        while let Some(request) = self.state.picks.pop_front() {
            let sender = self.state.ui_sender();
            match request {
                PickRequest::Folder { title, done } => {
                    mp_mac::dialogs::pick_folder(frame, &title, move |path| {
                        sender.run(move |app| done(app, path));
                    });
                }
                PickRequest::File {
                    title,
                    extensions,
                    done,
                } => {
                    mp_mac::dialogs::pick_file(frame, &title, &extensions, move |path| {
                        sender.run(move |app| done(app, path));
                    });
                }
                PickRequest::Files {
                    title,
                    extensions,
                    done,
                } => {
                    mp_mac::dialogs::pick_files(frame, &title, &extensions, move |paths| {
                        sender.run(move |app| done(app, paths));
                    });
                }
            }
        }
    }

    fn layout(&mut self, ui: &mut Ui) {
        let p = self.state.theme;
        let window = ui.max_rect();
        p.fill_bg(ui.painter(), window, window);

        let player =
            Rect::from_min_max(pos2(window.left(), window.bottom() - PLAYER_H), window.max);
        let above = player.top();
        let side = Rect::from_min_max(window.min, pos2(window.left() + SIDEBAR_W, above));
        let right = window.right() - if self.state.queue_open { QUEUE_W } else { 0.0 };
        let top = Rect::from_min_max(
            pos2(side.right(), window.top()),
            pos2(right, window.top() + topbar::HEIGHT),
        );
        let content = Rect::from_min_max(top.left_bottom(), pos2(right, above));

        // The strip that drags the window, under the other widgets.
        let strip = Rect::from_min_max(window.min, pos2(window.right(), window.top() + TITLEBAR_H));
        topbar::drag_window(ui, strip, "title-strip");

        self.child(ui, "sidebar", side, |app, ui| {
            sidebar::show(ui, &mut app.state, side)
        });
        self.child(ui, "topbar", top, |app, ui| {
            topbar::show(ui, &mut app.state, &mut app.topbar, top);
        });
        self.child(ui, "content", content, |app, ui| {
            views::show(ui, &mut app.state, &mut app.views);
        });
        // The content snaps; the panel alone slides (`transform .2s`).
        let slide = ui.ctx().animate_bool_with_time_and_easing(
            egui::Id::unique("queue-slide"),
            self.state.queue_open,
            0.2,
            egui::emath::easing::cubic_out,
        );
        if slide > 0.0 {
            let panel = Rect::from_min_max(
                pos2(window.right() - QUEUE_W, window.top() + TITLEBAR_H),
                pos2(window.right(), above),
            )
            .translate(egui::vec2((1.0 - slide) * (QUEUE_W + 12.0), 0.0));
            crate::widgets::shadow(ui.painter(), &p, panel, egui::CornerRadius::ZERO);
            ui.painter().rect_filled(panel, 0.0, p.bg_elev);
            ui.painter().vline(
                panel.left() + 0.5,
                panel.y_range(),
                Stroke::new(1.0, p.border),
            );
            self.child(ui, "queue", panel, |app, ui| {
                queue::show(ui, &mut app.state, &mut app.queue, panel);
            });
        } else {
            self.queue.closed();
        }
        self.child(ui, "player", player, |app, ui| {
            playerbar::show(ui, &mut app.state, &mut app.playerbar, player);
        });
    }

    /// A child `Ui` clipped to one region of the window.
    /// `salt` names the region, so its ids hold while it moves or resizes.
    fn child(&mut self, ui: &mut Ui, salt: &str, rect: Rect, add: impl FnOnce(&mut Self, &mut Ui)) {
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(salt));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        add(self, &mut child);
    }

    fn quitting(&self) -> bool {
        self.driver.as_ref().is_some_and(Driver::done)
    }
}

impl eframe::App for App {
    /// Runs also while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.state.poll();
        self.publish();
        self.hide_on_close(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frames += 1;
        self.state.rows_drawn = false;
        self.state.art.begin_frame();
        macwindow::place_traffic_lights(frame);
        // The Metal layer exists once the first frame has been shown.
        if !self.colors_matched && self.frames > 1 {
            self.colors_matched = macwindow::match_srgb(frame) || self.frames > 5;
        }
        self.draw(ui);
        self.open_pickers(frame);
        if let Some(driver) = &mut self.driver {
            driver.frame(&ctx, &mut self.state);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.state.theme.bg.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self) {
        self.state.shutdown();
    }
}

fn native_options(options: &Options) -> eframe::NativeOptions {
    let size = match options.mode {
        // The size of the reference screenshots.
        Mode::Screenshot(_) => [1280.0, 735.0],
        _ => [1280.0, 820.0],
    };
    eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Music Player")
            .with_inner_size(size)
            .with_min_inner_size([880.0, 560.0])
            .with_fullsize_content_view(true)
            .with_title_shown(false)
            .with_titlebar_shown(false)
            .with_drag_and_drop(true)
            // Keep the bundle's icon rather than eframe's.
            .with_icon(Arc::new(egui::IconData::default())),
        persist_window: false,
        ..Default::default()
    }
}

/// The program: switches first, then the window.
pub fn main() -> ExitCode {
    crate::devswitch::ensure_environment();
    let options = match Options::read() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    if let Mode::Play { file, seconds } = &options.mode {
        return crate::devswitch::play(file, *seconds);
    }
    // Read the index and stores before the window, so it opens with songs.
    let boot = match crate::state::boot(&options) {
        Ok(boot) => boot,
        Err(error) => {
            eprintln!(
                "cannot use the data folder {}: {error}",
                options.data_dir.display()
            );
            return ExitCode::FAILURE;
        }
    };
    let native = native_options(&options);
    let result = eframe::run_native(
        "Music Player Native",
        native,
        Box::new(move |cc| Ok(Box::new(App::new(cc, boot, &options)))),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("could not open the window: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `App::keys` against docs/BEHAVIOUR.md, "Window, keys, menus", with a real player.
#[cfg(test)]
#[path = "app_click_tests.rs"]
mod click_tests;

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use egui::{Event, Id, TextEdit};
    use mp_core::grouping::Catalog;
    use mp_core::recommend::Radio;
    use mp_core::store::{Settings, Store};
    use mp_core::{AudioError, AudioEvent, AudioOutput, Library, Track, TrackId};

    use super::*;
    use crate::actions::Modal;
    use crate::nav::Route;

    #[derive(Default)]
    struct Heard {
        position: f64,
        seeks: Vec<f64>,
    }

    struct Recorder {
        heard: Arc<Mutex<Heard>>,
        _send: mp_core::channel::Sender<AudioEvent>,
        events: mp_core::channel::Receiver<AudioEvent>,
    }

    impl AudioOutput for Recorder {
        fn load(&mut self, _path: &Path, _autoplay: bool) -> Result<(), AudioError> {
            Ok(())
        }
        fn play(&mut self) {}
        fn pause(&mut self) {}
        fn seek(&mut self, seconds: f64) {
            self.heard.lock().expect("heard").seeks.push(seconds);
        }
        fn set_volume(&mut self, _gain: f32) {}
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

    struct Rig {
        ctx: egui::Context,
        app: App,
        heard: Arc<Mutex<Heard>>,
        /// A text field that holds the keyboard while set.
        typing: bool,
        typed: String,
        /// What the last frame left after the keys: a "/" text event.
        slash_left: bool,
        hidden: bool,
        dir: PathBuf,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.app.state.shutdown();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    const NONE: Modifiers = Modifiers::NONE;
    const CMD: Modifiers = Modifiers::COMMAND;

    impl Rig {
        fn new(name: &str) -> Self {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/testdata")
                .join(format!("keys-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let tracks = (1..=8)
                .map(|n| Track {
                    id: format!("t{n}"),
                    path: PathBuf::from(format!("/nowhere/{n}.mp3")),
                    title: format!("Song {n}"),
                    duration: 100,
                    ..Track::default()
                })
                .collect();
            let library = Arc::new(Library::new(tracks, Vec::new()));
            let catalog = Arc::new(Catalog::new(library.clone(), &[]));
            let heard = Arc::new(Mutex::new(Heard::default()));
            let (send, events) = mp_core::channel::unbounded();
            let boot = Boot {
                store: Store::open(dir.clone()).expect("a data folder"),
                settings: Settings {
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
            let app = App {
                state: AppState::new(ctx.clone(), boot, &options),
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
                typing: false,
                typed: String::new(),
                slash_left: false,
                hidden: false,
                dir,
            };
            let ids: Vec<TrackId> = (1..=8).map(|n| format!("t{n}")).collect();
            rig.app.state.play_list(ids, 2, None);
            rig.until("playback", |rig| rig.playing() && rig.current() == "t3");
            rig
        }

        fn frame(&mut self, events: Vec<Event>) {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let ctx = self.ctx.clone();
            let output = ctx.run_ui(input, |ui| {
                self.app.state.poll();
                let ctx = ui.ctx().clone();
                self.app.keys(&ctx);
                self.slash_left = ctx.input(|i| {
                    i.events
                        .iter()
                        .any(|e| matches!(e, Event::Text(t) if t == "/"))
                });
                if self.typing {
                    let id = Id::unique("typing");
                    ui.add(TextEdit::singleline(&mut self.typed).id(id));
                    ui.memory_mut(|m| m.request_focus(id));
                }
            });
            self.hidden |= output
                .viewport_output
                .values()
                .any(|v| v.commands.contains(&ViewportCommand::Visible(false)));
            output.drop_without_applying_deltas();
        }

        /// A press as winit sends it, then time for the player to act.
        fn press(&mut self, modifiers: Modifiers, key: Key) {
            let mut events = vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }];
            match key {
                Key::Space if modifiers == NONE => events.push(Event::Text(" ".into())),
                Key::Slash => events.push(Event::Text("/".into())),
                _ => {}
            }
            self.frame(events);
            self.settle();
        }

        fn settle(&mut self) {
            std::thread::sleep(Duration::from_millis(60));
            self.frame(Vec::new());
        }

        fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
            let start = Instant::now();
            while !done(self) {
                assert!(start.elapsed() < Duration::from_secs(10), "no {what}");
                self.settle();
            }
        }

        fn current(&self) -> String {
            self.app.state.snap.current.clone().unwrap_or_default()
        }

        fn playing(&self) -> bool {
            self.app.state.snap.playing
        }

        fn at(&mut self, position: f64) {
            let mut heard = self.heard.lock().expect("heard");
            heard.position = position;
            heard.seeks.clear();
        }

        fn seeks(&self) -> Vec<f64> {
            self.heard.lock().expect("heard").seeks.clone()
        }

        fn route(&self) -> Route {
            self.app.state.nav.route().clone()
        }
    }

    #[test]
    fn space_and_arrows_drive_the_player() {
        let mut rig = Rig::new("transport");
        rig.press(NONE, Key::Space);
        rig.until("pause", |rig| !rig.playing());
        rig.press(NONE, Key::Space);
        rig.until("resume", |rig| rig.playing());

        rig.at(50.0);
        rig.press(NONE, Key::ArrowRight);
        assert_eq!(rig.seeks(), [55.0]);
        rig.at(50.0);
        rig.press(NONE, Key::ArrowLeft);
        assert_eq!(rig.seeks(), [45.0]);
        assert_eq!(rig.current(), "t3");

        rig.at(0.0);
        rig.press(CMD, Key::ArrowRight);
        rig.until("the next song", |rig| rig.current() == "t4");
        assert!(rig.seeks().is_empty(), "⌘→ also sought");
        rig.press(CMD, Key::ArrowLeft);
        rig.until("the previous song", |rig| rig.current() == "t3");
        assert!(rig.seeks().is_empty(), "⌘← also sought");
    }

    #[test]
    fn brackets_walk_the_history_and_slash_opens_the_search() {
        let mut rig = Rig::new("routes");
        rig.app.state.navigate(Route::Albums);
        rig.app.state.navigate(Route::Artists);
        rig.press(CMD, Key::OpenBracket);
        assert_eq!(rig.route(), Route::Albums);
        rig.press(CMD, Key::CloseBracket);
        assert_eq!(rig.route(), Route::Artists);

        assert!(!rig.app.topbar.focus_search);
        rig.frame(vec![
            Event::Key {
                key: Key::Slash,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: NONE,
            },
            Event::Text("/".into()),
        ]);
        assert!(rig.app.topbar.focus_search);
        assert!(!rig.slash_left, "the / would be typed into the box");
    }

    #[test]
    fn nothing_but_the_brackets_fires_while_typing() {
        let mut rig = Rig::new("typing");
        rig.app.state.navigate(Route::Albums);
        rig.typing = true;
        // One frame to take the focus, one for egui to know.
        rig.frame(Vec::new());
        rig.frame(Vec::new());
        rig.at(50.0);
        for (modifiers, key) in [
            (NONE, Key::Space),
            (NONE, Key::ArrowRight),
            (NONE, Key::ArrowLeft),
            (CMD, Key::ArrowRight),
            (CMD, Key::ArrowLeft),
        ] {
            rig.press(modifiers, key);
        }
        assert!(rig.playing());
        assert_eq!(rig.current(), "t3");
        assert!(rig.seeks().is_empty(), "{:?}", rig.seeks());
        rig.press(NONE, Key::Slash);
        assert!(!rig.app.topbar.focus_search);
        assert!(rig.typed.contains('/') && rig.typed.contains(' '));

        rig.press(CMD, Key::OpenBracket);
        assert_eq!(rig.route(), Route::Songs);
        rig.press(CMD, Key::CloseBracket);
        assert_eq!(rig.route(), Route::Albums);
    }

    #[test]
    fn a_dialog_leaves_only_close_window() {
        let mut rig = Rig::new("dialog");
        rig.app.state.navigate(Route::Albums);
        rig.app.state.modal = Some(Modal::NewPlaylist { seed: Vec::new() });
        rig.press(NONE, Key::Space);
        rig.press(CMD, Key::OpenBracket);
        assert!(rig.playing());
        assert_eq!(rig.route(), Route::Albums);
        assert!(!rig.hidden);
        rig.press(CMD, Key::W);
        assert!(rig.hidden);
    }
}
