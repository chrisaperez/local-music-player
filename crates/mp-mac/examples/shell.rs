//! Every part of the macOS shell in one small app.
//!
//! `cargo run -p mp-mac --example shell` opens a window for a person to try the
//! media keys, Dock menu, dialogs and Trash. There is no audio: the "player" is
//! a few variables driven by the commands the shell sends.
//!
//! `cargo run -p mp-mac --example shell -- --check` checks what a program can,
//! then quits by itself (the window shows for a few seconds). Reopen is only
//! real when the binary sits in a `.app` bundle; otherwise it is simulated.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui;
use mp_core::PlayerCmd;
use mp_core::channel::{Receiver, unbounded};
use mp_mac::media::{MediaKeys, NowPlaying};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSImage, NSMenu,
    NSModalResponseOK, NSWindow,
};
use objc2_foundation::{NSPoint, NSSize, NSString, ns_string};

const TITLE: &str = "mp-mac shell";

const TRACKS: [(&str, &str, &str); 3] = [
    ("Shell check one", "Music Player Native", "Examples"),
    ("夜の散歩 two", "Music Player Native", "Examples"),
    ("Three #3 100%?", "Music Player Native", "Examples"),
];

fn testdata() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/testdata/mac");
    std::fs::create_dir_all(&dir).expect("testdata directory");
    dir.canonicalize().expect("testdata directory")
}

/// A 64x64 two-colour BMP, as cover art with a space and a `#` in its name.
fn write_art() -> PathBuf {
    let path = testdata().join("cover #1.bmp");
    let (side, data) = (64u32, 64 * 64 * 3u32);
    let mut bmp = b"BM".to_vec();
    for word in [54 + data, 0, 54, 40, side, side] {
        bmp.extend(word.to_le_bytes());
    }
    bmp.extend([1u8, 0, 24, 0]);
    for word in [0, data, 2835, 2835, 0, 0] {
        bmp.extend(word.to_le_bytes());
    }
    for y in 0..side {
        for x in 0..side {
            bmp.extend(if (x < 32) ^ (y < 32) {
                [0x40, 0xb4, 0x1e]
            } else {
                [0x20, 0x20, 0x20]
            });
        }
    }
    std::fs::write(&path, bmp).expect("art file");
    path
}

struct Player {
    track: usize,
    playing: bool,
    position: f64,
    since: Instant,
}

impl Player {
    fn position(&self) -> f64 {
        let moving = if self.playing {
            self.since.elapsed().as_secs_f64()
        } else {
            0.0
        };
        (self.position + moving).min(200.0)
    }

    fn set(&mut self, position: f64, playing: bool) {
        (self.position, self.playing, self.since) =
            (position.clamp(0.0, 200.0), playing, Instant::now());
    }

    fn apply(&mut self, command: &PlayerCmd) {
        let (at, playing) = (self.position(), self.playing);
        match command {
            PlayerCmd::Toggle => self.set(at, !playing),
            PlayerCmd::Play => self.set(at, true),
            PlayerCmd::Pause => self.set(at, false),
            PlayerCmd::Seek(to) => self.set(*to, playing),
            PlayerCmd::SeekBy(by) => self.set(at + by, playing),
            PlayerCmd::Next | PlayerCmd::Prev => {
                let step = if matches!(command, PlayerCmd::Next) {
                    1
                } else {
                    TRACKS.len() - 1
                };
                self.track = (self.track + step) % TRACKS.len();
                self.set(0.0, playing);
            }
            _ => {}
        }
    }
}

struct Shell {
    media: MediaKeys,
    commands: Receiver<PlayerCmd>,
    player: Player,
    art: PathBuf,
    log: Vec<String>,
    received: Vec<String>,
    reopened: Arc<AtomicUsize>,
    themes: Arc<AtomicUsize>,
    dialog: (mpsc::Sender<String>, mpsc::Receiver<String>),
    check: Option<Check>,
}

impl Shell {
    fn say(&mut self, line: String) {
        println!("{line}");
        self.log.push(line);
    }

    fn publish(&mut self) {
        let (title, artist, album) = TRACKS[self.player.track];
        let now = NowPlaying {
            title,
            artist,
            album,
            duration: 200.0,
            position: self.player.position(),
            playing: self.player.playing,
            art_path: Some(&self.art),
        };
        if let Err(error) = self.media.update(Some(&now)) {
            println!("FAIL publishing Now Playing: {error}");
        }
        mp_mac::dock::update(Some(title), Some(artist), self.player.playing);
    }

    fn drain(&mut self) {
        while let Ok(command) = self.commands.try_recv() {
            self.player.apply(&command);
            self.received.push(format!("{command:?}"));
            self.say(format!("received {command:?}"));
        }
        while let Ok(mut line) = self.dialog.1.try_recv() {
            // The automatic check keeps the user's paths out of its output.
            if self.check.is_some()
                && let Some(at) = line.find("Some(")
            {
                line.replace_range(at.., "Some(..)");
            }
            self.received.push(line.clone());
            self.say(line);
        }
    }

    fn open_dialog(&self, which: &str, frame: &eframe::Frame, ctx: &egui::Context) {
        let (sender, ctx) = (self.dialog.0.clone(), ctx.clone());
        let report = move |line: String| {
            let _ = sender.send(line);
            ctx.request_repaint();
        };
        match which {
            "folder" => mp_mac::dialogs::pick_folder(frame, "Choose your music folder", move |p| {
                report(format!("folder {p:?}"))
            }),
            "image" => mp_mac::dialogs::pick_file(
                frame,
                "Choose cover art",
                &["jpg", "jpeg", "png", "webp"],
                move |p| report(format!("image {p:?}")),
            ),
            _ => mp_mac::dialogs::pick_files(
                frame,
                "Choose Spotify playlist CSV files",
                &["csv"],
                move |p| report(format!("csv {p:?}")),
            ),
        }
    }

    fn trash_a_file(&mut self) {
        let path = testdata().join(format!("trash me {}.txt", std::process::id()));
        std::fs::write(&path, "made by mp-mac's shell example\n").expect("test file");
        let result = mp_mac::trash::move_to_trash(&path);
        self.say(format!(
            "trash {}: {result:?}, still there: {}",
            path.display(),
            path.exists()
        ));
    }
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // The hide-on-close recipe from the crate documentation.
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.say("close requested: hiding".into());
        }
        self.drain();
        self.publish();
        if let Some(mut check) = self.check.take() {
            check.tick(self, ctx, frame);
            self.check = Some(check);
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        egui::CentralPanel::default().show(ui, |ui| {
            let (title, ..) = TRACKS[self.player.track];
            ui.heading(format!(
                "{} {title} {:.0}s",
                if self.player.playing {
                    "Playing"
                } else {
                    "Paused"
                },
                self.player.position()
            ));
            ui.label(format!(
                "system is dark: {}",
                mp_mac::theme::system_is_dark()
            ));
            ui.horizontal(|ui| {
                if ui.button("Play/Pause").clicked() {
                    let at = self.player.position();
                    let playing = !self.player.playing;
                    self.player.set(at, playing);
                }
                for which in ["folder", "image", "csv"] {
                    if ui.button(format!("Pick {which}")).clicked() {
                        self.open_dialog(which, frame, &ctx);
                    }
                }
                if ui.button("Trash a test file").clicked() {
                    self.trash_a_file();
                }
            });
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &self.log {
                        ui.label(line);
                    }
                });
        });
    }

    fn on_exit(&mut self) {
        println!("on_exit ran: the app can record the current play here");
    }
}

// ---- the automatic check ----

fn app() -> Retained<NSApplication> {
    NSApplication::sharedApplication(MainThreadMarker::new().expect("main thread"))
}

fn delegate() -> Retained<AnyObject> {
    let app = app();
    // SAFETY: returns the delegate object winit installed.
    unsafe { msg_send![&*app, delegate] }
}

fn main_window() -> Option<Retained<NSWindow>> {
    app()
        .windows()
        .into_iter()
        // By title: KVO renames the class (`NSKVONotifying_WinitWindow`).
        .find(|w| w.title().to_string() == TITLE)
}

/// Runs `[target selector:nil]` on a later turn of the run loop, outside
/// winit's event handler, the way a real click would arrive.
fn later(target: &AnyObject, selector: Sel) {
    let none: Option<&AnyObject> = None;
    // SAFETY: the selectors used here take one object argument.
    unsafe {
        let _: () =
            msg_send![target, performSelector: selector, withObject: none, afterDelay: 0.05f64];
    }
}

fn report(ok: bool, what: impl std::fmt::Display) {
    println!("{} {what}", if ok { "PASS" } else { "FAIL" });
}

struct Check {
    step: u32,
    since: Instant,
    ticks_while_hidden: u32,
    themes_before: usize,
}

impl Check {
    fn next(&mut self) {
        self.step += 1;
        self.since = Instant::now();
    }

    fn after(&self, seconds: f64) -> bool {
        self.since.elapsed().as_secs_f64() >= seconds
    }

    fn tick(&mut self, shell: &mut Shell, ctx: &egui::Context, frame: &eframe::Frame) {
        // `None` if there is no window at all, which no check accepts.
        let visible = main_window().map(|w| w.isVisible());
        match self.step {
            0 if self.after(1.0) => {
                shell.player.set(12.0, true);
                shell.publish();
                check_now_playing();
                self.next();
            }
            1 if self.after(0.3) => {
                shell.player.apply(&PlayerCmd::Seek(90.0));
                shell.publish();
                let info = now_playing_number("MPNowPlayingInfoPropertyElapsedPlaybackTime");
                report(
                    info.is_some_and(|t| (t - 90.0).abs() < 0.5),
                    format_args!("elapsed time follows a seek: {info:?}"),
                );
                check_dock_menu(shell, "Pause");
                self.themes_before = shell.themes.load(Ordering::SeqCst);
                // Changes this app's appearance only, never the system setting.
                let other = if mp_mac::theme::system_is_dark() {
                    ns_string!("NSAppearanceNameAqua")
                } else {
                    ns_string!("NSAppearanceNameDarkAqua")
                };
                app().setAppearance(NSAppearance::appearanceNamed(other).as_deref());
                self.next();
            }
            2 if self.after(0.5) => {
                app().setAppearance(None);
                self.next();
            }
            3 if self.after(0.5) => {
                let calls = shell.themes.load(Ordering::SeqCst) - self.themes_before;
                report(
                    calls >= 2,
                    format_args!(
                        "theme watcher called {calls} times for two appearance changes; system_is_dark = {}",
                        mp_mac::theme::system_is_dark()
                    ),
                );
                check_trash();
                shell.received.clear();
                shell.open_dialog("folder", frame, ctx);
                self.next();
            }
            // Three dialogs, cancelled, then the folder one accepted.
            4 | 6 | 8 if self.after(1.5) => {
                end_sheet(sel!(cancel:));
                self.next();
            }
            5 | 7 | 9 if self.after(1.0) => {
                let expected =
                    ["folder None", "image None", "csv []"][(self.step as usize - 5) / 2];
                report(
                    shell.received.iter().any(|l| l == expected),
                    format_args!("cancelled dialog reports '{expected}'"),
                );
                shell.received.clear();
                let next = ["image", "csv", "folder"][(self.step as usize - 5) / 2];
                shell.open_dialog(next, frame, ctx);
                self.next();
            }
            10 if self.after(1.5) => {
                // The open panel is out of process and ignores `ok:`, so end
                // the sheet with the OK response instead.
                if let (Some(window), Some(panel)) = (main_window(), sheet()) {
                    window.endSheet_returnCode(&panel, NSModalResponseOK);
                }
                self.next();
            }
            11 if self.after(1.5) => {
                report(
                    shell.received.iter().any(|l| l == "folder Some(..)"),
                    "accepted dialog reports a folder",
                );
                if sheet().is_some() {
                    end_sheet(sel!(cancel:));
                }
                if let Some(window) = main_window() {
                    // What the red button does.
                    later(&window, sel!(performClose:));
                }
                self.next();
            }
            12 if self.after(1.0) => {
                report(
                    visible == Some(false),
                    "close hides the window and the app keeps running",
                );
                self.ticks_while_hidden = 0;
                shell.received.clear();
                check_dock_menu(shell, "Pause");
                self.next();
            }
            13 => {
                self.ticks_while_hidden += 1;
                if self.after(1.5) {
                    report(
                        self.ticks_while_hidden >= 5 && !shell.received.is_empty(),
                        format_args!(
                            "hidden: logic ran {} times in 1.5 s and received {} commands",
                            self.ticks_while_hidden,
                            shell.received.len()
                        ),
                    );
                    reopen(shell);
                    self.next();
                }
            }
            14 if self.after(3.0) => {
                let calls = shell.reopened.load(Ordering::SeqCst);
                report(
                    visible == Some(true) && calls > 0,
                    format_args!("reopen: handler calls = {calls}, window visible = {visible:?}"),
                );
                if let Some(window) = main_window() {
                    later(&window, sel!(performClose:));
                }
                self.next();
            }
            15 if self.after(1.0) => {
                report(visible == Some(false), "hidden again, now pressing ⌘Q");
                post_command_q();
                self.next();
            }
            16 if self.after(2.0) => {
                report(false, "⌘Q did not quit; calling terminate:");
                later(&app(), sel!(terminate:));
                self.next();
            }
            _ => {}
        }
    }
}

fn now_playing_info() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"MPNowPlayingInfoCenter")?;
    // SAFETY: documented MediaPlayer API.
    unsafe {
        let center: Retained<AnyObject> = msg_send![class, defaultCenter];
        msg_send![&*center, nowPlayingInfo]
    }
}

/// The MediaPlayer keys used here have their own names as values, apart from
/// the `MPMediaItemProperty` ones, which are the short names below.
fn now_playing_value(key: &str) -> Option<Retained<AnyObject>> {
    let info = now_playing_info()?;
    // SAFETY: an NSDictionary keyed by NSString.
    unsafe { msg_send![&*info, objectForKey: &*NSString::from_str(key)] }
}

fn now_playing_number(key: &str) -> Option<f64> {
    let value = now_playing_value(key)?;
    // SAFETY: these keys hold NSNumbers.
    Some(unsafe { msg_send![&*value, doubleValue] })
}

fn now_playing_text(key: &str) -> Option<String> {
    let value: Retained<AnyObject> = now_playing_value(key)?;
    value.downcast::<NSString>().ok().map(|s| s.to_string())
}

fn check_now_playing() {
    let (title, artist, album) = TRACKS[0];
    for (key, expected) in [("title", title), ("artist", artist), ("albumTitle", album)] {
        let got = now_playing_text(key);
        report(
            got.as_deref() == Some(expected),
            format_args!("Now Playing {key} = {got:?}"),
        );
    }
    for (key, expected) in [
        ("playbackDuration", 200.0),
        ("MPNowPlayingInfoPropertyElapsedPlaybackTime", 12.0),
        ("MPNowPlayingInfoPropertyPlaybackRate", 1.0),
    ] {
        let got = now_playing_number(key);
        report(
            got.is_some_and(|v| (v - expected).abs() < 1.5),
            format_args!("Now Playing {key} = {got:?}"),
        );
    }
    let size = now_playing_value("artwork").map(|artwork| {
        // SAFETY: an MPMediaItemArtwork; this runs the request handler.
        let image: Option<Retained<NSImage>> =
            unsafe { msg_send![&*artwork, imageWithSize: NSSize::new(64.0, 64.0)] };
        image.map(|i| i.size())
    });
    report(
        matches!(size, Some(Some(s)) if s.width > 0.0),
        format_args!("artwork handler returns an image: {size:?}"),
    );
    // SAFETY: documented MediaPlayer API.
    unsafe {
        let Some(class) = AnyClass::get(c"MPRemoteCommandCenter") else {
            return report(false, "no MPRemoteCommandCenter");
        };
        let center: Retained<AnyObject> = msg_send![class, sharedCommandCenter];
        let enabled = |command: Retained<AnyObject>| -> bool {
            let enabled: Bool = msg_send![&*command, isEnabled];
            enabled.as_bool()
        };
        let all = [
            enabled(msg_send![&*center, togglePlayPauseCommand]),
            enabled(msg_send![&*center, playCommand]),
            enabled(msg_send![&*center, pauseCommand]),
            enabled(msg_send![&*center, nextTrackCommand]),
            enabled(msg_send![&*center, previousTrackCommand]),
            enabled(msg_send![&*center, changePlaybackPositionCommand]),
        ];
        report(
            all.iter().all(|&e| e),
            format_args!("remote commands enabled: {all:?}"),
        );
    }
    // souvlaki's scrubbing handler reads this private variable and would abort
    // the app if a macOS release renamed it.
    let ivar = AnyClass::get(c"MPChangePlaybackPositionCommandEvent")
        .and_then(|class| class.instance_variable(c"_positionTime"));
    let encoding = ivar.map(|i| i.type_encoding());
    report(
        encoding == Some(c"d"),
        format_args!("scrub event has _positionTime: {encoding:?}"),
    );
}

/// Asks the delegate for the menu, as AppKit does, and clicks every item.
fn check_dock_menu(shell: &mut Shell, toggle: &str) {
    let app = app();
    // SAFETY: the method added by `dock::install`.
    let menu: Option<Retained<NSMenu>> =
        unsafe { msg_send![&*delegate(), applicationDockMenu: &*app] };
    let Some(menu) = menu else {
        return report(false, "no Dock menu");
    };
    let items: Vec<_> = (0..menu.numberOfItems())
        .filter_map(|i| menu.itemAtIndex(i))
        .collect();
    let titles: Vec<String> = items
        .iter()
        .map(|item| {
            if item.isSeparatorItem() {
                "---".into()
            } else if item.isEnabled() {
                item.title().to_string()
            } else {
                format!("({})", item.title())
            }
        })
        .collect();
    report(
        titles.get(2).is_some_and(|t| t == toggle),
        format_args!("Dock menu {titles:?}"),
    );
    for (index, item) in items.iter().enumerate() {
        if item.isEnabled() && !item.isSeparatorItem() {
            menu.performActionForItemAtIndex(index as isize);
        }
    }
    let got: Vec<String> = shell
        .commands
        .try_iter()
        .map(|c| format!("{c:?}"))
        .collect();
    report(
        got == ["Toggle", "Next", "Prev"],
        format_args!("Dock menu items send {got:?}"),
    );
    shell.received = got;
}

fn check_trash() {
    let dir = testdata();
    let file = dir.join(format!("trash check {}.txt", std::process::id()));
    let target = dir.join("link target.txt");
    let link = dir.join(format!("trash link {}", std::process::id()));
    std::fs::write(&file, "made by mp-mac's shell example\n").expect("test file");
    std::fs::write(&target, "kept\n").expect("test file");
    std::os::unix::fs::symlink(&target, &link).expect("test link");
    let result = mp_mac::trash::move_to_trash(&file);
    report(
        result.is_ok() && !file.exists(),
        format_args!("trash {}: {result:?}", file.display()),
    );
    let result = mp_mac::trash::move_to_trash(&link);
    report(
        result.is_ok() && link.symlink_metadata().is_err() && target.exists(),
        format_args!("trashing a symlink leaves its target: {result:?}"),
    );
    let result = mp_mac::trash::move_to_trash(&file);
    report(
        result
            .as_ref()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        format_args!("trashing a missing file: {result:?}"),
    );
}

fn sheet() -> Option<Retained<NSWindow>> {
    main_window()?.attachedSheet()
}

fn end_sheet(action: Sel) {
    match sheet() {
        Some(panel) => later(&panel, action),
        None => report(false, "no dialog sheet is open"),
    }
}

/// From a bundle, opens it again, which is what a Dock click sends. Otherwise
/// calls the delegate method directly.
fn reopen(shell: &mut Shell) {
    let exe = std::env::current_exe().expect("own path");
    match exe
        .ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
    {
        Some(bundle) => {
            shell.say("reopen: running `open` on the bundle".into());
            let status = std::process::Command::new("open").arg(bundle).status();
            report(
                status.as_ref().is_ok_and(|s| s.success()),
                format_args!("open: {status:?}"),
            );
        }
        None => {
            shell.say("reopen: SIMULATED (not in a .app bundle)".into());
            let app = app();
            // SAFETY: the method added by `install_reopen_handler`.
            unsafe {
                let _: Bool = msg_send![&*delegate(), applicationShouldHandleReopen: &*app, hasVisibleWindows: Bool::NO];
            }
        }
    }
}

fn post_command_q() {
    let app = app();
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown,
        NSPoint::new(0.0, 0.0),
        NSEventModifierFlags::Command,
        0.0,
        0,
        None,
        ns_string!("q"),
        ns_string!("q"),
        false,
        12,
    );
    match event {
        // Into this process's own queue only.
        Some(event) => app.postEvent_atStart(&event, false),
        None => report(false, "could not make the key event"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let check = std::env::args().any(|a| a == "--check");
    let art = write_art();
    eframe::run_native(
        TITLE,
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([640.0, 420.0]),
            ..Default::default()
        },
        Box::new(move |cc| {
            let (sender, commands) = unbounded();
            let media = MediaKeys::new(sender.clone())?;
            mp_mac::dock::install(sender)?;
            let reopened = Arc::new(AtomicUsize::new(0));
            let (count, ctx) = (reopened.clone(), cc.egui_ctx.clone());
            mp_mac::window::install_reopen_handler(Box::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
                println!("reopen handler called");
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }))?;
            let themes = Arc::new(AtomicUsize::new(0));
            let (count, ctx) = (themes.clone(), cc.egui_ctx.clone());
            mp_mac::theme::watch(Box::new(move |dark| {
                count.fetch_add(1, Ordering::SeqCst);
                println!("theme watcher: system is dark = {dark}");
                ctx.request_repaint();
            }))?;
            Ok(Box::new(Shell {
                media,
                commands,
                player: Player {
                    track: 0,
                    playing: false,
                    position: 0.0,
                    since: Instant::now(),
                },
                art,
                log: Vec::new(),
                received: Vec::new(),
                reopened,
                themes,
                dialog: mpsc::channel(),
                check: check.then(|| Check {
                    step: 0,
                    since: Instant::now(),
                    ticks_while_hidden: 0,
                    themes_before: 0,
                }),
            }))
        }),
    )?;
    println!("run_native returned (not reached when quitting with ⌘Q)");
    Ok(())
}
