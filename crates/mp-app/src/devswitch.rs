//! The developer switches: `MP_DATA_DIR`, `MP_LIBRARY`,
//! `--screenshot`, `--timings` and `--play`. See the crate README.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{ColorImage, ViewportCommand, pos2};
use mp_core::grouping::{SongSort, SongSortKey};
use mp_core::recap::Period;
use mp_core::store::Theme;
use mp_core::{PlayerCmd, TrackId};

use crate::actions::{MenuRequest, Modal};
use crate::nav::Route;
use crate::state::{AppState, home};

/// Set before the re-exec, so `--timings` counts from the first launch.
const STARTED: &str = "MP_STARTED_US";

/// macOS keeps large freed blocks resident unless the process *starts* with
/// this set, so start again with it (see mp-library's documentation).
pub fn ensure_environment() {
    if std::env::var_os("MallocLargeCache").is_some() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let now = since_epoch().as_micros().to_string();
    let error = std::os::unix::process::CommandExt::exec(
        std::process::Command::new(exe)
            .args(std::env::args_os().skip(1))
            .env("MallocLargeCache", "0")
            .env(STARTED, now),
    );
    eprintln!("[app] could not restart with MallocLargeCache=0: {error}");
}

fn since_epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

pub struct Shot {
    /// `name` or `name:argument`.
    pub view: String,
    pub file: PathBuf,
    /// `--playing <title>`: that song is playing, silently.
    pub playing: Option<String>,
    pub theme: Option<Theme>,
    pub accent: Option<String>,
    pub scroll: Option<f32>,
}

pub enum Mode {
    Run,
    Screenshot(Shot),
    Timings,
    Play { file: PathBuf, seconds: f64 },
}

pub struct Options {
    pub data_dir: PathBuf,
    /// `MP_LIBRARY`.
    pub library: Option<PathBuf>,
    /// Where to copy the old app's data from on first launch.
    pub import_from: Option<PathBuf>,
    pub mode: Mode,
}

impl Options {
    /// Toasts and the like would spoil a screenshot.
    pub fn quiet(&self) -> bool {
        matches!(self.mode, Mode::Screenshot(_) | Mode::Timings)
    }

    pub fn read() -> Result<Self, String> {
        let env_path = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(|v| absolute(PathBuf::from(v)))
        };
        let support = home().join("Library/Application Support");
        let chosen = env_path("MP_DATA_DIR");
        // With a chosen data folder the real Electron data stays unread unless
        // MP_IMPORT_FROM names a folder.
        let import_from = env_path("MP_IMPORT_FROM")
            .or_else(|| chosen.is_none().then(|| support.join("Music Player")));
        Ok(Self {
            data_dir: chosen.unwrap_or_else(|| support.join("Music Player Native")),
            library: env_path("MP_LIBRARY"),
            import_from,
            mode: parse(std::env::args_os().skip(1).collect())?,
        })
    }
}

fn absolute(path: PathBuf) -> PathBuf {
    std::path::absolute(&path).unwrap_or(path)
}

fn parse(args: Vec<OsString>) -> Result<Mode, String> {
    const USAGE: &str = "usage: mp-app [--screenshot <view[:arg]> <file.png> [--playing <title>] \
        [--theme light|dark|system] [--accent <id>] [--scroll <points>]] | [--timings] | \
        [--play <file> --for <seconds>]";
    let mut args = args.into_iter();
    let mut mode = Mode::Run;
    let text = |a: Option<OsString>| a.and_then(|a| a.into_string().ok()).ok_or(USAGE);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--screenshot") => {
                let view = text(args.next())?;
                let file = PathBuf::from(args.next().ok_or(USAGE)?);
                mode = Mode::Screenshot(Shot {
                    view,
                    file,
                    playing: None,
                    theme: None,
                    accent: None,
                    scroll: None,
                });
            }
            Some("--timings") => mode = Mode::Timings,
            Some("--play") => {
                let file = PathBuf::from(args.next().ok_or(USAGE)?);
                mode = Mode::Play { file, seconds: 5.0 };
            }
            Some("--for") => match &mut mode {
                Mode::Play { seconds, .. } => {
                    *seconds = text(args.next())?.parse().map_err(|_| USAGE)?;
                }
                _ => return Err(USAGE.into()),
            },
            Some(flag @ ("--playing" | "--theme" | "--accent" | "--scroll")) => {
                let value = text(args.next())?;
                let Mode::Screenshot(shot) = &mut mode else {
                    return Err(USAGE.into());
                };
                match flag {
                    "--playing" => shot.playing = Some(value),
                    "--accent" => shot.accent = Some(value),
                    "--scroll" => shot.scroll = Some(value.parse().map_err(|_| USAGE)?),
                    _ => {
                        shot.theme = Some(match value.as_str() {
                            "light" => Theme::Light,
                            "dark" => Theme::Dark,
                            "system" => Theme::System,
                            _ => return Err(USAGE.into()),
                        });
                    }
                }
            }
            // Finder passes a process serial number to bundled apps.
            Some(other) if other.starts_with("-psn_") => {}
            _ => return Err(USAGE.into()),
        }
    }
    Ok(mode)
}

/// `--play <file> --for <seconds>`: headless, quiet playback.
pub fn play(file: &Path, seconds: f64) -> ExitCode {
    let options = mp_audio::PlayOptions {
        seconds,
        ..Default::default()
    };
    match mp_audio::play_file(file, &options) {
        Ok(report) => {
            println!("{report:?}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs `--screenshot` or `--timings` from inside the frame loop.
pub struct Driver {
    what: What,
    began: Instant,
    done: bool,
}

enum What {
    Screenshot {
        shot: ShotRun,
        image: Option<Receiver<Arc<ColorImage>>>,
    },
    Timings(Box<Timings>),
}

struct ShotRun {
    view: String,
    file: PathBuf,
    playing: Option<String>,
    theme: Option<Theme>,
    accent: Option<String>,
    scroll: Option<f32>,
    /// When the view was set up.
    set_up: Option<Instant>,
    settled: u32,
}

impl Driver {
    pub fn new(options: &Options) -> Option<Self> {
        let what = match &options.mode {
            Mode::Screenshot(s) => What::Screenshot {
                shot: ShotRun {
                    view: s.view.clone(),
                    file: s.file.clone(),
                    playing: s.playing.clone(),
                    theme: s.theme,
                    accent: s.accent.clone(),
                    scroll: s.scroll,
                    set_up: None,
                    settled: 0,
                },
                image: None,
            },
            Mode::Timings => What::Timings(Box::default()),
            _ => return None,
        };
        Some(Self {
            what,
            began: Instant::now(),
            done: false,
        })
    }

    /// Finished: the next close request really closes.
    pub fn done(&self) -> bool {
        self.done
    }

    pub fn frame(&mut self, ctx: &egui::Context, app: &mut AppState) {
        if self.done {
            return;
        }
        let late = self.began.elapsed() > Duration::from_secs(180);
        let finished = match &mut self.what {
            What::Screenshot { shot, image } => screenshot(ctx, app, shot, image),
            What::Timings(t) => t.frame(ctx, app),
        };
        if finished || late {
            if late && !finished {
                eprintln!("gave up after three minutes");
            }
            self.done = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

fn screenshot(
    ctx: &egui::Context,
    app: &mut AppState,
    shot: &mut ShotRun,
    image: &mut Option<Receiver<Arc<ColorImage>>>,
) -> bool {
    ctx.request_repaint();
    if app.scanning || !app.loaded {
        return false;
    }
    if shot.set_up.is_none() {
        shot.set_up = Some(Instant::now());
        set_up(app, shot);
        return false;
    }
    override_look(app, shot);
    if let Some(receive) = image {
        let Ok(captured) = receive.try_recv() else {
            return false;
        };
        match save(&captured, ctx.pixels_per_point(), &shot.file) {
            Ok(()) => println!("saved {}", shot.file.display()),
            Err(error) => eprintln!("could not save {}: {error}", shot.file.display()),
        }
        return true;
    }
    if let Some(offset) = shot.scroll
        && shot.settled < 3
    {
        app.force_scroll = Some(offset);
    }
    // Wait for the covers, then for hover and fade animations to end.
    let waiting = app.art.pending() > 0 || (shot.playing.is_some() && !app.snap.playing);
    shot.settled = if waiting { 0 } else { shot.settled + 1 };
    // Frames can come faster than the animations run, so wait by the clock too.
    let elapsed = shot
        .set_up
        .is_some_and(|at| at.elapsed() > Duration::from_millis(700));
    if shot.settled >= 40 && elapsed && image.is_none() {
        let (send, receive) = channel();
        let waker = ctx.clone();
        ctx.request_screenshot(move |captured| {
            let _ = send.send(captured);
            waker.request_repaint();
        });
        *image = Some(receive);
    }
    false
}

/// Saved at one pixel per point, like the reference screenshots.
fn save(image: &ColorImage, pixels_per_point: f32, file: &Path) -> Result<(), String> {
    let [w, h] = image.resolution().map(|v| v as u32);
    let full = image::RgbaImage::from_raw(w, h, image.as_raw().to_vec()).ok_or("bad image")?;
    let logical = |v: u32| (v as f32 / pixels_per_point).round() as u32;
    let (lw, lh) = (logical(w), logical(h));
    let out = if (lw, lh) == (w, h) {
        full
    } else {
        // Area average, what the eye does with a 2x picture.
        image::imageops::thumbnail(&full, lw, lh)
    };
    out.save(file).map_err(|e| e.to_string())
}

/// The first track whose title matches, else the first of the Songs list.
fn track_named(app: &AppState, title: Option<&str>) -> Option<usize> {
    let rows = app.catalog.sorted_songs(SongSort::default());
    title
        .and_then(|title| {
            rows.iter()
                .copied()
                .find(|&i| app.library.tracks[i].title == title)
        })
        .or_else(|| rows.first().copied())
}

/// `--theme` and `--accent`, in memory only. Repeated every frame, because the
/// settings are read again after the scan.
fn override_look(app: &mut AppState, shot: &ShotRun) {
    let theme = shot.theme.unwrap_or(app.settings.theme);
    let accent = shot.accent.clone().unwrap_or(app.settings.accent.clone());
    if theme != app.settings.theme || accent != app.settings.accent {
        app.settings.theme = theme;
        app.settings.accent = accent;
        app.apply_palette();
    }
}

fn set_up(app: &mut AppState, shot: &mut ShotRun) {
    if let Some(title) = &shot.playing {
        let rows = app.catalog.sorted_songs(SongSort::default());
        let ids: Vec<TrackId> = app.catalog.ids(&rows);
        if let Some(i) = track_named(app, Some(title))
            && let Some(start) = rows.iter().position(|&r| r == i)
        {
            // Sent directly, so the silence is not saved.
            app.player.send(PlayerCmd::SetVolume(0.0));
            app.player.send(PlayerCmd::PlayList { ids, start });
        }
    }

    let (name, arg) = match shot.view.split_once(':') {
        Some((name, arg)) => (name.to_string(), Some(arg.to_string())),
        None => (shot.view.clone(), None),
    };
    let arg = arg.as_deref();
    let route = match name.as_str() {
        "songs" => Route::Songs,
        "albums" => Route::Albums,
        "artists" => Route::Artists,
        "genres" => Route::Genres,
        "favorites" => Route::Favorites,
        "recaps" => Route::Recaps,
        "playlists" => Route::Playlists,
        "settings" => Route::Settings,
        "onrepeat" => Route::OnRepeat,
        "discover" => Route::Discover,
        "duplicates" => Route::Duplicates,
        "spotimport" => Route::SpotImport,
        "album" => {
            let albums = || app.catalog.albums(app.album_sort);
            let found = albums()
                .find(|a| Some(a.title.as_str()) == arg)
                .or_else(|| albums().next());
            Route::Album(found.map(|a| a.key.clone()).unwrap_or_default())
        }
        "artist" => {
            let first = app.catalog.artists().first().map(|a| a.name.clone());
            Route::Artist(arg.map(str::to_string).or(first).unwrap_or_default())
        }
        "genre" => {
            let first = app.catalog.genres().first().map(|g| g.id.clone());
            Route::Genre(arg.map(str::to_string).or(first).unwrap_or_default())
        }
        "playlist" => {
            let found = app
                .playlists
                .iter()
                .find(|p| Some(p.name.as_str()) == arg)
                .or_else(|| app.playlists.first());
            Route::Playlist(found.map(|p| p.id.clone()).unwrap_or_default())
        }
        "recap" => Route::Recap(match arg {
            Some("month") => Period::Month,
            Some("year") => Period::Year,
            Some("lifetime") => Period::Lifetime,
            _ => Period::Week,
        }),
        "search" => {
            let query = arg.unwrap_or("a").to_string();
            app.search_text.clone_from(&query);
            Route::Search(query)
        }
        "tagedit" => {
            let path = track_named(app, arg).map(|i| app.library.tracks[i].path.clone());
            Route::TagEdit(path.into_iter().collect())
        }
        "queue" => {
            app.queue_open = true;
            Route::Songs
        }
        "menu" => {
            if let Some(i) = track_named(app, arg) {
                app.menu = Some((
                    pos2(640.0, 260.0),
                    MenuRequest::Track {
                        id: app.library.tracks[i].id.clone(),
                        playlist: None,
                        queue_index: None,
                    },
                ));
            }
            return;
        }
        "modal" => {
            app.replace_route(Route::Playlists);
            app.modal = Some(Modal::NewPlaylist { seed: Vec::new() });
            return;
        }
        other => {
            eprintln!("unknown view {other:?}, showing Songs");
            Route::Songs
        }
    };
    // Back is enabled on all but the first screen, as after a click.
    if route != Route::Songs {
        let search = app.search_text.clone();
        app.navigate(route);
        app.search_text = search;
    }
}

/// `--timings`: launch, scan, memory, sort, scrolling and idle CPU.
#[derive(Default)]
pub struct Timings {
    step: u32,
    first_frame: Option<Duration>,
    songs: Option<Duration>,
    scanned: Option<Duration>,
    wait_until: Option<Instant>,
    sweep: u32,
    last: Option<Instant>,
    slowest_frame: Duration,
    idle_from: Option<(Instant, Duration)>,
    idle_frames: u32,
}

const SWEEP: u32 = 240;
const IDLE: Duration = Duration::from_secs(5);

/// Time since the process was first started.
fn launched() -> Duration {
    let started = std::env::var(STARTED)
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_micros);
    // A bundle gets `MallocLargeCache` from its Info.plist and never re-execs,
    // so then ask the system when the process began.
    started
        .or_else(process_start)
        .map_or(Duration::ZERO, |s| since_epoch().saturating_sub(s))
}

fn process_start() -> Option<Duration> {
    // SAFETY: the flavour matches the struct, whose size is passed with it.
    unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let pid = std::process::id() as libc::c_int;
        let buffer = (&raw mut info).cast::<libc::c_void>();
        if libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, buffer, size) != size {
            return None;
        }
        Some(Duration::new(
            info.pbi_start_tvsec,
            info.pbi_start_tvusec as u32 * 1000,
        ))
    }
}

/// Resident size and physical footprint (what Activity Monitor shows), in MB.
fn memory() -> (f64, f64) {
    // SAFETY: the flavour matches the struct, which the call fills.
    unsafe {
        let mut info: libc::rusage_info_v2 = std::mem::zeroed();
        let pid = std::process::id() as libc::c_int;
        let buffer = (&raw mut info).cast::<libc::rusage_info_t>();
        if libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, buffer) != 0 {
            return (0.0, 0.0);
        }
        let mb = |v: u64| v as f64 / 1_048_576.0;
        (mb(info.ri_resident_size), mb(info.ri_phys_footprint))
    }
}

/// User and system CPU time used so far.
fn cpu() -> Duration {
    // SAFETY: getrusage fills the struct.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        let of = |t: libc::timeval| {
            Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64)
        };
        of(usage.ru_utime) + of(usage.ru_stime)
    }
}

fn ms(d: Option<Duration>) -> String {
    d.map_or("never".into(), |d| {
        format!("{:.0} ms", d.as_secs_f64() * 1000.0)
    })
}

fn report_memory(label: &str) {
    let (resident, footprint) = memory();
    println!("memory {label}: resident {resident:.0} MB, footprint {footprint:.0} MB");
}

impl Timings {
    fn frame(&mut self, ctx: &egui::Context, app: &mut AppState) -> bool {
        if self.first_frame.is_none() {
            self.first_frame = Some(launched());
        }
        if self.songs.is_none() && app.rows_drawn {
            self.songs = Some(launched());
        }
        if let Some(until) = self.wait_until {
            if let Some(left) = until.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(left);
                return false;
            }
            self.wait_until = None;
        }
        match self.step {
            // The scan.
            0 => {
                if !app.scanning {
                    self.scanned = Some(launched());
                    println!("tracks: {}", app.library.len());
                    println!("time to first frame: {}", ms(self.first_frame));
                    self.step = 1;
                    self.wait(ctx, 2.0);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(5));
                }
            }
            1 => {
                println!("time to songs visible: {}", ms(self.songs));
                println!("scan finished at: {}", ms(self.scanned));
                report_memory("on Songs after the scan");
                sorts(app);
                self.step = 2;
                ctx.request_repaint();
            }
            // Scroll from top to bottom, as a fast flick would.
            2 => {
                let now = Instant::now();
                if let Some(last) = self.last.replace(now)
                    && self.sweep > 2
                {
                    self.slowest_frame = self.slowest_frame.max(now - last);
                }
                let height = app.library.len() as f32 * crate::table::ROW_H;
                app.force_scroll = Some(height * self.sweep as f32 / SWEEP as f32);
                self.sweep += 1;
                if self.sweep > SWEEP {
                    app.force_scroll = Some(0.0);
                    self.step = 3;
                }
                ctx.request_repaint();
            }
            3 => {
                if app.art.pending() == 0 && app.toasts.message().is_none() {
                    println!(
                        "slowest frame interval while scrolling: {}",
                        ms(Some(self.slowest_frame))
                    );
                    report_memory("after scrolling the whole list");
                    self.step = 4;
                    self.wait(ctx, 1.0);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(50));
                }
            }
            // Idle: nothing may ask for frames but this timer.
            4 => {
                self.idle_from = Some((Instant::now(), cpu()));
                self.step = 5;
                ctx.request_repaint_after(IDLE);
            }
            _ => {
                let Some((since, used)) = self.idle_from else {
                    return true;
                };
                self.idle_frames += 1;
                let elapsed = since.elapsed();
                if elapsed < IDLE {
                    ctx.request_repaint_after(IDLE - elapsed);
                    return false;
                }
                let percent = (cpu() - used).as_secs_f64() / elapsed.as_secs_f64() * 100.0;
                println!(
                    "idle CPU over {:.1} s: {percent:.2} % ({} frames)",
                    elapsed.as_secs_f64(),
                    self.idle_frames
                );
                report_memory("at the end");
                return true;
            }
        }
        false
    }

    fn wait(&mut self, ctx: &egui::Context, seconds: f64) {
        let wait = Duration::from_secs_f64(seconds);
        self.wait_until = Some(Instant::now() + wait);
        ctx.request_repaint_after(wait);
    }
}

fn sorts(app: &AppState) {
    let mut slowest = Duration::ZERO;
    let mut line = String::from("sort:");
    for key in [
        SongSortKey::Title,
        SongSortKey::Artist,
        SongSortKey::Album,
        SongSortKey::Genre,
        SongSortKey::Year,
        SongSortKey::Duration,
    ] {
        let mut worst = Duration::ZERO;
        for descending in [false, true] {
            let start = Instant::now();
            let rows = app.catalog.sorted_songs(SongSort { key, descending });
            std::hint::black_box(&rows);
            worst = worst.max(start.elapsed());
        }
        slowest = slowest.max(worst);
        line.push_str(&format!(" {key:?} {:.1} ms,", worst.as_secs_f64() * 1000.0));
    }
    line.pop();
    println!("{line}");
    println!("slowest sort: {:.1} ms", slowest.as_secs_f64() * 1000.0);
}
