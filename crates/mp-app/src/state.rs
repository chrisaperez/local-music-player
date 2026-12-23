//! [`AppState`]: everything the views read and the actions change, plus how it
//! is loaded at launch and refreshed by scans. Nothing here may touch the disk
//! on the UI thread: reads happen on loader threads, writes on [`Writer`].

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use mp_core::channel::Receiver as CoreReceiver;
use mp_core::grouping::{AlbumSort, Catalog, SongSort};
use mp_core::migrate::{self, Healed};
use mp_core::recommend::Radio;
use mp_core::store::{Playlist, Refs, Settings, Store, Theme};
use mp_core::{
    AudioError, AudioEvent, AudioOutput, Library, PlayerCmd, PlayerEvent, Snapshot, SystemClock,
    SystemRandom, Track, TrackId, smart,
};
use mp_library::{index, scan};
use mp_player::{PlayerDeps, PlayerHandle};

use crate::actions::{MenuRequest, Modal, PickRequest};
use crate::art::Art;
use crate::devswitch::Options;
use crate::nav::{History, Route};
use crate::theme::Palette;
use crate::toast::Toasts;

/// Read before the first frame, so it already has songs. The saved library is
/// read on its own thread while the window is being created.
pub struct Boot {
    pub store: Store,
    pub settings: Settings,
    pub playlists: Vec<Playlist>,
    pub radio: Radio,
    pub library: JoinHandle<Option<(Arc<Library>, Arc<Catalog>)>>,
    pub engine: Box<dyn AudioOutput>,
}

fn or_default<T: Default>(what: &str, result: std::io::Result<T>) -> T {
    result.unwrap_or_else(|error| {
        eprintln!("[app] could not read {what}: {error}");
        T::default()
    })
}

/// Import (first launch), stores, saved index and audio device.
pub fn boot(options: &Options) -> std::io::Result<Boot> {
    // Before anything writes to the data folder.
    if let Some(from) = &options.import_from
        && let Err(error) = migrate::import_electron_data(from, &options.data_dir)
    {
        eprintln!("[app] could not import the Electron data: {error}");
    }
    let store = Store::open(options.data_dir.clone())?;
    let settings = or_default("settings", store.load_settings());
    let playlists = or_default("playlists", store.load_playlists());
    let history = or_default("history", store.load_history());
    let data_dir = options.data_dir.clone();
    let aliases = settings.artist_aliases.clone();
    let library = std::thread::spawn(move || {
        index::load(&data_dir).map(|library| {
            let library = Arc::new(library);
            let catalog = Arc::new(Catalog::new(library.clone(), &aliases));
            (library, catalog)
        })
    });
    let radio = Radio::new(
        history,
        &settings.artist_aliases,
        settings.path_aliases.clone(),
    );
    Ok(Boot {
        store,
        settings,
        playlists,
        radio,
        library,
        engine: open_engine(),
    })
}

fn open_engine() -> Box<dyn AudioOutput> {
    match mp_audio::Engine::new() {
        Ok(engine) => Box::new(engine),
        Err(error) => {
            eprintln!("[app] no audio output: {error}");
            Box::new(NoAudio::default())
        }
    }
}

/// Stands in when no output device can be opened: every load fails, so the
/// library can still be browsed.
struct NoAudio {
    send: mp_core::channel::Sender<AudioEvent>,
    events: CoreReceiver<AudioEvent>,
}

impl Default for NoAudio {
    fn default() -> Self {
        let (send, events) = mp_core::channel::unbounded();
        Self { send, events }
    }
}

impl AudioOutput for NoAudio {
    fn load(&mut self, _path: &Path, _autoplay: bool) -> Result<(), AudioError> {
        let _keep_open = &self.send;
        Err(AudioError::Device("no audio output".into()))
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
        None
    }
    fn events(&self) -> CoreReceiver<AudioEvent> {
        self.events.clone()
    }
}

/// Work done off the UI thread comes back as one of these.
enum Msg {
    Partial(Arc<Library>, Arc<Catalog>),
    Scanned {
        library: Arc<Library>,
        catalog: Arc<Catalog>,
        healed: Healed,
    },
    ScanFailed(String),
    Apply(Box<dyn FnOnce(&mut AppState) + Send>),
}

/// Sends work to run on the UI thread from any other thread.
#[derive(Clone)]
pub struct UiSender {
    send: Sender<Msg>,
    ctx: egui::Context,
}

impl UiSender {
    pub fn run(&self, work: impl FnOnce(&mut AppState) + Send + 'static) {
        self.send(Msg::Apply(Box::new(work)));
    }

    fn send(&self, msg: Msg) {
        let _ = self.send.send(msg);
        self.ctx.request_repaint();
    }
}

type Write = Box<dyn FnOnce(&Store) -> std::io::Result<()> + Send>;

/// One thread that does every write, in order.
pub struct Writer {
    send: Option<Sender<Write>>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    fn new(store: Store) -> Self {
        let (send, receive) = channel::<Write>();
        let thread = std::thread::Builder::new()
            .name("writer".into())
            .spawn(move || {
                for write in receive {
                    if let Err(error) = write(&store) {
                        eprintln!("[app] could not save: {error}");
                    }
                }
            });
        Self {
            send: Some(send),
            thread: thread
                .map_err(|e| eprintln!("[app] no writer thread: {e}"))
                .ok(),
        }
    }

    pub fn push(&self, write: impl FnOnce(&Store) -> std::io::Result<()> + Send + 'static) {
        if let Some(send) = &self.send {
            let _ = send.send(Box::new(write));
        }
    }

    /// Waits for everything queued.
    pub fn finish(&mut self) {
        self.send = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Bumped when something changes; cache derived lists against these.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Revs {
    pub library: u64,
    pub playlists: u64,
    pub favorites: u64,
    /// The play history (a track changed).
    pub history: u64,
}

pub struct AppState {
    pub ctx: egui::Context,
    pub data_dir: PathBuf,
    /// `MP_LIBRARY`, which wins over the setting.
    pub library_env: Option<PathBuf>,
    pub store: Store,
    pub writer: Writer,
    /// The settings in memory. Change them with [`AppState::update_settings`].
    pub settings: Settings,
    /// Change these through the playlist actions, or call
    /// [`AppState::save_playlists`] afterwards.
    pub playlists: Vec<Playlist>,
    pub player: PlayerHandle,
    /// The player's state this frame.
    pub snap: Snapshot,
    /// Play history, and autoplay's recommender.
    pub radio: Radio,
    pub library: Arc<Library>,
    /// The library grouped into albums, artists and genres.
    pub catalog: Arc<Catalog>,
    pub revs: Revs,
    pub favorites: HashSet<TrackId>,
    /// This week's smart lists.
    pub on_repeat: Vec<TrackId>,
    pub discover: Vec<TrackId>,
    /// A scan is running.
    pub scanning: bool,
    /// The saved index or a first scan result is showing.
    pub loaded: bool,
    pub nav: History,
    pub theme: Palette,
    pub art: Art,
    pub toasts: Toasts,
    /// The open context menu, drawn by `menu.rs`.
    pub menu: Option<(egui::Pos2, MenuRequest)>,
    /// The open dialog, drawn by `modal.rs`.
    pub modal: Option<Modal>,
    pub queue_open: bool,
    /// The text of the search box.
    pub search_text: String,
    /// The Albums view's order, also used by artist pages and search.
    pub album_sort: AlbumSort,
    pub song_sort: SongSort,
    /// Spotify CSV files waiting for `views/spotimport.rs`.
    pub pending_csv: Vec<PathBuf>,
    /// The `--screenshot` and `--timings` switches: no toasts, no settings
    /// written by overrides.
    pub quiet: bool,
    /// Set for one frame to move the page's scroll position (developer use).
    pub force_scroll: Option<f32>,
    /// Set by the table while drawing song rows.
    pub rows_drawn: bool,
    pub(crate) picks: VecDeque<PickRequest>,
    messages: Receiver<Msg>,
    ui_sender: UiSender,
    player_events: CoreReceiver<PlayerEvent>,
    last_track: Option<TrackId>,
    /// Toast when the running scan ends.
    announce_scan: bool,
}

impl AppState {
    pub fn new(ctx: egui::Context, boot: Boot, options: &Options) -> Self {
        let Boot {
            store,
            settings,
            playlists,
            radio,
            library,
            engine,
        } = boot;
        let waker = ctx.clone();
        let player = mp_player::spawn(PlayerDeps {
            output: engine,
            recommender: Box::new(radio.clone()),
            sink: Box::new(radio.sink(store.clone())),
            clock: Box::new(SystemClock),
            random: Box::new(SystemRandom),
            on_change: Box::new(move || waker.request_repaint()),
        });
        player.send(PlayerCmd::SetVolume(settings.volume as f32));
        player.send(PlayerCmd::SetShuffle(settings.shuffle));
        player.send(PlayerCmd::SetRepeat(settings.repeat));
        player.send(PlayerCmd::SetNormalization(settings.normalization));
        player.send(PlayerCmd::SetAutoplay(settings.autoplay));

        let dark = match settings.theme {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::System => mp_mac::theme::system_is_dark(),
        };
        let theme = Palette::new(&settings.accent, dark);
        let (send, messages) = channel();
        let ui_sender = UiSender {
            send,
            ctx: ctx.clone(),
        };
        let empty = Arc::new(Library::default());
        let catalog = Arc::new(Catalog::new(empty.clone(), &[]));
        let player_events = player.events();
        let snap = player.snapshot();
        let art = Art::new(ctx.clone(), options.data_dir.clone());
        let mut app = Self {
            ctx,
            data_dir: options.data_dir.clone(),
            library_env: options.library.clone(),
            writer: Writer::new(store.clone()),
            store,
            settings,
            playlists,
            player,
            snap,
            radio,
            library: empty,
            catalog,
            revs: Revs::default(),
            favorites: HashSet::new(),
            on_repeat: Vec::new(),
            discover: Vec::new(),
            scanning: false,
            loaded: false,
            nav: History::new(Route::Songs),
            theme,
            art,
            toasts: Toasts::default(),
            menu: None,
            modal: None,
            queue_open: false,
            search_text: String::new(),
            album_sort: AlbumSort::default(),
            song_sort: SongSort::default(),
            pending_csv: Vec::new(),
            quiet: options.quiet(),
            force_scroll: None,
            rows_drawn: false,
            picks: VecDeque::new(),
            messages,
            ui_sender,
            player_events,
            last_track: None,
            announce_scan: false,
        };
        app.refresh_favorites();
        if let Some((library, catalog)) = library.join().ok().flatten() {
            app.set_library(library, catalog);
            app.refresh_weekly();
        }
        app
    }

    // ---- the library

    /// Where the music is: `MP_LIBRARY`, the chosen folder, or `~/Music`.
    pub fn library_root(&self) -> PathBuf {
        self.library_env
            .clone()
            .or_else(|| self.settings.library_root.clone())
            .unwrap_or_else(|| home().join("Music"))
    }

    pub fn scan_options(&self) -> scan::ScanOptions {
        let mut options = scan::ScanOptions::new(self.library_root(), self.data_dir.clone());
        options.artist_aliases = self.settings.artist_aliases.clone();
        options.imported_paths = self.settings.imported_paths.clone();
        options
    }

    /// Scans in the background and swaps the result in. `announce` toasts the
    /// song count at the end. Does nothing while a scan is running.
    pub fn start_scan(&mut self, announce: bool) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.announce_scan = announce;
        let options = self.scan_options();
        let sender = self.ui_sender.clone();
        let install_samples = self.library_env.is_none()
            && !self.settings.samples_installed
            && std::env::var_os("MP_DATA_DIR").is_none();
        if install_samples {
            self.settings.samples_installed = true;
        }
        let store = self.store.clone();
        let spawned = std::thread::Builder::new()
            .name("scan-forward".into())
            .spawn(move || {
                if install_samples {
                    install_sample_tracks(&store);
                }
                let aliases = options.artist_aliases.clone();
                let group =
                    |library: &Arc<Library>| Arc::new(Catalog::new(library.clone(), &aliases));
                for event in scan::spawn(options) {
                    match event {
                        scan::ScanEvent::Partial(library) => {
                            let catalog = group(&library);
                            sender.send(Msg::Partial(library, catalog));
                        }
                        scan::ScanEvent::Done {
                            library,
                            healed,
                            warnings,
                        } => {
                            for warning in warnings {
                                eprintln!("[scan] {warning}");
                            }
                            let catalog = group(&library);
                            sender.send(Msg::Scanned {
                                library,
                                catalog,
                                healed,
                            });
                        }
                        scan::ScanEvent::Failed(message) => {
                            sender.send(Msg::ScanFailed(message));
                        }
                    }
                }
            });
        if spawned.is_err() {
            self.scanning = false;
        }
    }

    /// Swaps in a new library and tells the player, the views and the textures.
    pub fn set_library(&mut self, library: Arc<Library>, catalog: Arc<Catalog>) {
        self.library = library;
        self.catalog = catalog;
        self.revs.library += 1;
        self.loaded = true;
        self.art.invalidate();
        self.player
            .send(PlayerCmd::LibraryChanged(self.library.clone()));
    }

    /// Stores the scan rewrote are read again, on the UI thread's behalf by the
    /// writer, after anything still queued for them.
    fn reload_stores(&self, healed: Healed) {
        let sender = self.ui_sender.clone();
        self.writer.push(move |store| {
            let settings = store.load_settings()?;
            let playlists = healed
                .playlists
                .then(|| store.load_playlists())
                .transpose()?;
            let history = healed.history.then(|| store.load_history()).transpose()?;
            sender.run(move |app| {
                app.settings = settings;
                if let Some(playlists) = playlists {
                    app.playlists = playlists;
                    app.revs.playlists += 1;
                }
                if let Some(history) = history {
                    app.radio.set_history(history);
                    app.revs.history += 1;
                }
                app.radio
                    .set_path_aliases(app.settings.path_aliases.clone());
                app.seed_favorites();
                app.refresh_weekly();
            });
            Ok(())
        });
    }

    fn refresh_favorites(&mut self) {
        self.favorites = self.settings.favorite_ids.iter().cloned().collect();
        self.revs.favorites += 1;
    }

    /// Settings from before ids carry only paths (`seedFavorites`).
    fn seed_favorites(&mut self) {
        let refs = Refs::new(&self.library, &self.settings);
        let ids = self.settings.seed_favorites(&refs);
        if ids != self.settings.favorite_ids {
            self.update_settings(move |s| s.favorite_ids = ids.clone());
        }
        self.refresh_favorites();
    }

    /// On Repeat and Discover Mix: this week's cached list, or a new one.
    pub(crate) fn refresh_weekly(&mut self) {
        if self.library.is_empty() {
            return;
        }
        let now = mp_core::Clock::now_ms(&SystemClock);
        let today = chrono_today();
        let history = self.radio.history();
        let refs = Refs::new(&self.library, &self.settings);
        let repeat = smart::on_repeat(&self.settings.on_repeat, today, now, &history, &refs);
        let discover = smart::discover(
            &self.settings.discover,
            today,
            false,
            &self.catalog,
            &history,
            &refs,
            &mut SystemRandom,
        );
        self.on_repeat = repeat.ids;
        self.discover = discover.ids;
        if let Some(cache) = repeat.cache {
            self.update_settings(move |s| s.on_repeat = cache.clone());
        }
        if let Some(cache) = discover.cache {
            self.update_settings(move |s| s.discover = cache.clone());
        }
    }

    // ---- frame

    /// Applies finished background work, the player's state and its events.
    /// Runs every frame, also while the window is hidden.
    pub fn poll(&mut self) {
        while let Ok(msg) = self.messages.try_recv() {
            match msg {
                Msg::Partial(library, catalog) => self.set_library(library, catalog),
                Msg::Scanned {
                    library,
                    catalog,
                    healed,
                } => {
                    self.scanning = false;
                    self.set_library(library, catalog);
                    self.reload_stores(healed);
                    if std::mem::take(&mut self.announce_scan) && !self.quiet {
                        let n = self.library.len();
                        self.toast(format!("Library updated · {n} songs"));
                    }
                }
                Msg::ScanFailed(message) => {
                    self.scanning = false;
                    self.loaded = true;
                    eprintln!("[scan] {message}");
                    self.toast(format!("Couldn’t scan the library: {message}"));
                }
                Msg::Apply(work) => work(self),
            }
        }
        self.snap = self.player.snapshot();
        if self.snap.current != self.last_track {
            self.last_track.clone_from(&self.snap.current);
            self.revs.history += 1;
            let title = self.current().map_or_else(
                || "Music Player".to_string(),
                |t| format!("{} — {}", t.title, t.artist),
            );
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
        while let Ok(event) = self.player_events.try_recv() {
            let PlayerEvent::TrackFailed { id, message } = event;
            eprintln!("[player] {message}");
            let title = self.library.get(&id).map_or("this song", |t| &t.title);
            let text = format!("Couldn’t play “{title}”");
            self.toast(text);
        }
    }

    pub fn ui_sender(&self) -> UiSender {
        self.ui_sender.clone()
    }

    /// Runs `work` on a new thread, then what it returns on the UI thread.
    pub fn spawn_job<F>(&self, work: impl FnOnce() -> F + Send + 'static)
    where
        F: FnOnce(&mut AppState) + Send + 'static,
    {
        let sender = self.ui_sender.clone();
        let spawned = std::thread::Builder::new()
            .name("job".into())
            .spawn(move || sender.run(work()));
        if let Err(error) = spawned {
            eprintln!("[app] could not start a job: {error}");
        }
    }

    // ---- reading

    /// The track that is loaded.
    pub fn current(&self) -> Option<&Track> {
        self.snap
            .current
            .as_deref()
            .and_then(|id| self.library.get(id))
    }

    /// Up next as the queue panel shows it: the first 60.
    pub fn up_next(&self) -> &[TrackId] {
        &self.snap.up_next[..self.snap.up_next.len().min(60)]
    }

    pub fn refs(&self) -> Refs<'_> {
        Refs::new(&self.library, &self.settings)
    }

    pub fn playlist(&self, id: &str) -> Option<&Playlist> {
        self.playlists.iter().find(|p| p.id == id)
    }

    /// Favorites that are in the library, in heart order.
    pub fn favorite_tracks(&self) -> Vec<usize> {
        self.settings
            .favorite_ids
            .iter()
            .filter_map(|id| self.library.index_of(id))
            .collect()
    }

    /// Stops the player (recording the current play) and finishes writes.
    pub fn shutdown(&mut self) {
        self.player.shutdown();
        self.writer.finish();
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

fn chrono_today() -> chrono::NaiveDate {
    chrono::Local::now().date_naive()
}

/// Copies the bundled tracks into `~/Music` once, never over a file.
fn install_sample_tracks(store: &Store) {
    const ALBUM: &str = "Music Player Samples";
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            Some(
                exe.parent()?
                    .parent()?
                    .join("Resources/samples")
                    .join(ALBUM),
            )
        })
        .filter(|p| p.is_dir());
    // Only a development build falls back to the source tree.
    #[cfg(debug_assertions)]
    let bundled = bundled.or_else(|| {
        Some(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../samples")
                .join(ALBUM),
        )
    });
    let Some(source) = bundled else {
        return;
    };
    let dest = home().join("Music").join(ALBUM);
    let copy = || -> std::io::Result<()> {
        let Ok(files) = std::fs::read_dir(&source) else {
            return Ok(());
        };
        std::fs::create_dir_all(&dest)?;
        for file in files.flatten() {
            let to = dest.join(file.file_name());
            // `exists` follows symlinks and would write through a dangling one.
            if file.path().is_file() && to.symlink_metadata().is_err() {
                std::fs::copy(file.path(), to)?;
            }
        }
        Ok(())
    };
    match copy() {
        Ok(()) => {
            if let Err(error) = store.update_settings(|s| s.samples_installed = true) {
                eprintln!("[app] could not save: {error}");
            }
        }
        Err(error) => eprintln!("[samples] install failed: {error}"),
    }
}
