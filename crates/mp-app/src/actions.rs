//! What views ask the app to do. Everything here is a method on
//! [`AppState`], so a view calls `app.play_list(..)`, `app.toast(..)` and so on.

use std::path::PathBuf;
use std::sync::Arc;

use mp_core::grouping::{Catalog, SongSort, SongSortKey};
use mp_core::store::{Playlist, Settings, Theme};
use mp_core::{Clock, PlayerCmd, Slot, SystemClock, SystemRandom, TrackId, smart, volume};
use mp_library::scan;

use crate::nav::Route;
use crate::state::AppState;
use crate::theme::{self, Palette};

/// Which context menu to show (`menu.rs` builds the items).
#[derive(Clone, Debug)]
pub enum MenuRequest {
    Track {
        id: TrackId,
        /// The playlist and the row's position among its resolved tracks, for
        /// "Remove from this playlist".
        playlist: Option<(String, usize)>,
        /// Position in the user queue, for "Remove from Queue".
        queue_index: Option<usize>,
    },
    /// An album key.
    Album(String),
    /// A playlist id.
    Playlist(String),
    /// The playlists to add `ids` to, under a heading.
    AddToPlaylist { ids: Vec<TrackId>, header: String },
    /// The cover photo menu of the edit dialog.
    PlaylistPhoto(String),
}

/// A function to run when a dialog is confirmed.
pub type Action = Box<dyn FnOnce(&mut AppState)>;

/// Which dialog is open (`modal.rs` draws it).
pub enum Modal {
    /// New playlist holding `seed`.
    NewPlaylist { seed: Vec<TrackId> },
    /// Name, description and cover of a playlist.
    EditPlaylist { id: String },
    /// A yes/no question, for where the old app used `window.confirm`.
    Confirm {
        message: String,
        ok: String,
        action: Action,
    },
}

type Picked<T> = Box<dyn FnOnce(&mut AppState, T) + Send>;

/// A native file dialog the app opens on the next frame.
pub enum PickRequest {
    Folder {
        title: String,
        done: Picked<Option<PathBuf>>,
    },
    File {
        title: String,
        extensions: Vec<&'static str>,
        done: Picked<Option<PathBuf>>,
    },
    Files {
        title: String,
        extensions: Vec<&'static str>,
        done: Picked<Vec<PathBuf>>,
    },
}

impl AppState {
    // ---- navigation

    pub fn navigate(&mut self, route: Route) {
        self.menu = None;
        if !matches!(route, Route::Search(_)) {
            self.search_text.clear();
        }
        self.nav.push(route);
    }

    /// Takes the place of the current history entry.
    pub fn replace_route(&mut self, route: Route) {
        self.menu = None;
        self.nav.replace(route);
    }

    pub fn back(&mut self) {
        self.menu = None;
        self.nav.back();
        self.sync_search_text();
    }

    pub fn forward(&mut self) {
        self.menu = None;
        self.nav.forward();
        self.sync_search_text();
    }

    fn sync_search_text(&mut self) {
        if let Route::Search(q) = self.nav.route() {
            self.search_text.clone_from(q);
        }
    }

    pub fn goto_album(&mut self, id: &str) {
        if let Some(index) = self.library.index_of(id)
            && let Some(key) = self.catalog.album_key(index)
        {
            let route = Route::Album(key.to_string());
            self.navigate(route);
        }
    }

    pub fn goto_artist(&mut self, id: &str) {
        if let Some(track) = self.library.get(id) {
            let name = mp_core::grouping::primary_artist_display(track);
            self.navigate(Route::Artist(name));
        }
    }

    /// `genre` in any spelling.
    pub fn goto_genre(&mut self, genre: &str) {
        self.navigate(Route::Genre(mp_core::metadata::canonical_genre(genre)));
    }

    // ---- playback

    /// Plays `ids` from `start`. `playlist` marks that playlist as just played.
    pub fn play_list(&mut self, ids: Vec<TrackId>, start: usize, playlist: Option<&str>) {
        if ids.is_empty() {
            return;
        }
        let start = start.min(ids.len() - 1);
        self.player.send(PlayerCmd::PlayList { ids, start });
        if let Some(pid) = playlist {
            let now = SystemClock.now_ms();
            self.update_playlist(pid, |p| p.last_played = Some(now));
        }
    }

    /// Plays library rows from `start`.
    pub fn play_rows(&mut self, rows: &[usize], start: usize, playlist: Option<&str>) {
        let ids = self.catalog.ids(rows);
        self.play_list(ids, start, playlist);
    }

    /// Turns shuffle on and starts somewhere random.
    pub fn shuffle_play(&mut self, ids: Vec<TrackId>) {
        if ids.is_empty() {
            return;
        }
        self.set_shuffle(true);
        let start = (mp_core::Random::random(&mut SystemRandom) * ids.len() as f64) as usize;
        self.play_list(ids, start, None);
    }

    pub fn play_next(&mut self, ids: Vec<TrackId>) {
        self.player.send(PlayerCmd::PlayNext(ids));
    }

    pub fn add_to_queue(&mut self, ids: Vec<TrackId>) {
        self.player.send(PlayerCmd::AddToQueue(ids));
    }

    pub fn remove_from_queue(&mut self, index: usize) {
        self.player.send(PlayerCmd::RemoveFromQueue(index));
    }

    pub fn clear_queue(&mut self) {
        self.player.send(PlayerCmd::ClearQueue);
    }

    pub fn move_queue(&mut self, from: Slot, to: Slot) {
        self.player.send(PlayerCmd::MoveQueue { from, to });
    }

    pub fn jump_to(&mut self, slot: Slot) {
        self.player.send(PlayerCmd::JumpTo(slot));
    }

    pub fn toggle_play(&mut self) {
        self.player.send(PlayerCmd::Toggle);
    }

    pub fn next(&mut self) {
        self.player.send(PlayerCmd::Next);
    }

    pub fn prev(&mut self) {
        self.player.send(PlayerCmd::Prev);
    }

    pub fn seek(&mut self, seconds: f64) {
        self.player.send(PlayerCmd::Seek(seconds));
    }

    pub fn seek_by(&mut self, seconds: f64) {
        self.player.send(PlayerCmd::SeekBy(seconds));
    }

    /// `position` is the slider's, 0..=1. The gain is saved.
    pub fn set_volume_position(&mut self, position: f64) {
        let gain = volume::slider_to_gain(position);
        self.player.send(PlayerCmd::SetVolume(gain as f32));
        self.update_settings(move |s| s.volume = gain);
    }

    pub fn set_shuffle(&mut self, on: bool) {
        self.player.send(PlayerCmd::SetShuffle(on));
        self.update_settings(move |s| s.shuffle = on);
    }

    pub fn cycle_repeat(&mut self) {
        let next = self.settings.repeat.cycled();
        self.player.send(PlayerCmd::SetRepeat(next));
        self.update_settings(move |s| s.repeat = next);
    }

    pub fn set_autoplay(&mut self, on: bool) {
        self.player.send(PlayerCmd::SetAutoplay(on));
        self.update_settings(move |s| s.autoplay = on);
    }

    pub fn set_normalization(&mut self, on: bool) {
        self.player.send(PlayerCmd::SetNormalization(on));
        self.update_settings(move |s| s.normalization = on);
    }

    // ---- settings and appearance

    /// Applies `change` to the settings in memory now and to the file shortly.
    /// `change` runs twice, so it must set values rather than flip them.
    pub fn update_settings(&mut self, change: impl Fn(&mut Settings) + Send + 'static) {
        change(&mut self.settings);
        self.writer
            .push(move |store| store.update_settings(change).map(|_| ()));
    }

    pub fn set_theme(&mut self, choice: Theme) {
        self.update_settings(move |s| s.theme = choice);
        self.apply_palette();
        let window = match choice {
            Theme::Dark => egui::SystemTheme::Dark,
            Theme::Light => egui::SystemTheme::Light,
            Theme::System => egui::SystemTheme::SystemDefault,
        };
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::SetTheme(window));
    }

    pub fn set_accent(&mut self, id: &'static str) {
        self.update_settings(move |s| s.accent = id.to_string());
        self.apply_palette();
    }

    /// Recomputes the palette from the settings and the system appearance.
    pub fn apply_palette(&mut self) {
        let dark = match self.settings.theme {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::System => mp_mac::theme::system_is_dark(),
        };
        let next = Palette::new(&self.settings.accent, dark);
        if next == self.theme {
            return;
        }
        if next.skin != self.theme.skin {
            crate::fonts::install(&self.ctx, next.skin);
        }
        self.theme = next;
        theme::apply(&self.ctx, &next);
        self.ctx.request_repaint();
    }

    pub fn toast(&mut self, message: impl Into<String>) {
        self.toasts.push(message.into());
    }

    // ---- favorites

    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.contains(id)
    }

    pub fn toggle_favorite(&mut self, id: &str) {
        let on = !self.is_favorite(id);
        let id = id.to_string();
        let library = self.library.clone();
        self.update_settings(move |s| {
            if on != s.favorite_ids.contains(&id) {
                s.toggle_favorite(&id, &library);
            }
        });
        self.favorites = self.settings.favorite_ids.iter().cloned().collect();
        self.revs.favorites += 1;
        self.toast(if on {
            "Added to Favorites"
        } else {
            "Removed from Favorites"
        });
    }

    // ---- playlists

    /// Writes `playlists` (refreshing their derived paths).
    pub fn save_playlists(&mut self) {
        self.revs.playlists += 1;
        let mut playlists = self.playlists.clone();
        let library = self.library.clone();
        let aliases = self.settings.path_aliases.clone();
        self.writer.push(move |store| {
            let refs = mp_core::store::Refs {
                library: &library,
                path_aliases: &aliases,
            };
            store.save_playlists(&mut playlists, &refs)
        });
    }

    /// Changes one playlist and saves. Returns false if there is none.
    pub fn update_playlist(&mut self, id: &str, change: impl FnOnce(&mut Playlist)) -> bool {
        let Some(playlist) = self.playlists.iter_mut().find(|p| p.id == id) else {
            return false;
        };
        change(playlist);
        self.save_playlists();
        true
    }

    /// Returns the new playlist's id. Seeds are track ids or paths.
    pub fn create_playlist(&mut self, name: &str, description: &str, seeds: &[String]) -> String {
        let playlist = Playlist::new(
            name,
            description,
            seeds,
            &self.refs(),
            SystemClock.now_ms(),
            &mut SystemRandom,
        );
        let id = playlist.id.clone();
        self.playlists.push(playlist);
        self.save_playlists();
        id
    }

    /// Adds without repeating and says how many went in.
    pub fn add_to_playlist(&mut self, id: &str, seeds: &[String]) {
        let library = self.library.clone();
        let aliases = self.settings.path_aliases.clone();
        let mut message = None;
        self.update_playlist(id, |p| {
            let refs = mp_core::store::Refs {
                library: &library,
                path_aliases: &aliases,
            };
            let added = p.add(seeds, &refs);
            message = Some(format!("{added} added to “{}”", p.name));
        });
        if let Some(message) = message {
            self.toast(message);
        }
    }

    /// `index` counts the playlist's resolved tracks.
    pub fn remove_from_playlist(&mut self, id: &str, index: usize) {
        let library = self.library.clone();
        let aliases = self.settings.path_aliases.clone();
        self.update_playlist(id, |p| {
            let refs = mp_core::store::Refs {
                library: &library,
                path_aliases: &aliases,
            };
            p.remove(index, &refs);
        });
    }

    /// Moves a resolved track to another resolved position (drag and drop).
    pub fn move_in_playlist(&mut self, id: &str, from: usize, to: usize) {
        let library = self.library.clone();
        let aliases = self.settings.path_aliases.clone();
        self.update_playlist(id, |p| {
            let refs = mp_core::store::Refs {
                library: &library,
                path_aliases: &aliases,
            };
            if let (Some(a), Some(b)) = (p.ref_index(from, &refs), p.ref_index(to, &refs)) {
                let entries = p.refs_mut(&refs);
                let moved = entries.remove(a);
                entries.insert(b.min(entries.len()), moved);
            }
        });
    }

    /// Deletes (ask first, with [`Modal::Confirm`]). Leaves its page if open.
    pub fn delete_playlist(&mut self, id: &str) {
        self.playlists.retain(|p| p.id != id);
        self.save_playlists();
        if matches!(self.nav.route(), Route::Playlist(open) if open == id) {
            self.replace_route(Route::Songs);
        }
    }

    /// Copies `image` in as the cover, or removes the custom cover.
    pub fn set_playlist_cover(&mut self, id: &str, image: Option<PathBuf>) {
        let Some(image) = image else {
            self.update_playlist(id, |p| p.cover_path = None);
            return;
        };
        let store = self.store.clone();
        let data_dir = self.data_dir.clone();
        let id = id.to_string();
        self.spawn_job(move || {
            let copied = store.save_playlist_cover(&id, &image).inspect(|path| {
                let _ = mp_library::thumbs::ensure(&data_dir, path);
            });
            move |app: &mut AppState| match copied {
                Ok(path) => {
                    app.update_playlist(&id, |p| p.cover_path = Some(path));
                }
                Err(error) => app.toast(format!("Couldn’t use that photo: {error}")),
            }
        });
    }

    // ---- lists

    /// Sorts by `key`, or flips the direction if already sorted by it.
    pub fn sort_songs(&mut self, key: SongSortKey) {
        self.song_sort = if self.song_sort.key == key {
            SongSort {
                key,
                descending: !self.song_sort.descending,
            }
        } else {
            SongSort {
                key,
                descending: false,
            }
        };
    }

    /// The Discover Mix "Refresh" button.
    pub fn refresh_discover(&mut self) {
        let history = self.radio.history();
        let discover = smart::discover(
            &self.settings.discover,
            chrono::Local::now().date_naive(),
            true,
            &self.catalog,
            &history,
            &self.refs(),
            &mut SystemRandom,
        );
        self.discover = discover.ids;
        if let Some(cache) = discover.cache {
            self.update_settings(move |s| s.discover = cache.clone());
        }
        self.toast("Discover Mix refreshed");
    }

    // ---- files

    /// The sidebar's Resync: scan again and say what was found.
    pub fn rescan(&mut self) {
        self.start_scan(true);
    }

    /// Asks for a folder, makes it the library and scans it.
    pub fn choose_library_folder(&mut self) {
        self.pick_folder("Choose your music folder", |app, folder| {
            let Some(folder) = folder else { return };
            app.update_settings(move |s| s.library_root = Some(folder.clone()));
            app.rescan();
        });
    }

    pub fn pick_folder(
        &mut self,
        title: &str,
        done: impl FnOnce(&mut AppState, Option<PathBuf>) + Send + 'static,
    ) {
        self.picks.push_back(PickRequest::Folder {
            title: title.into(),
            done: Box::new(done),
        });
    }

    pub fn pick_file(
        &mut self,
        title: &str,
        extensions: &[&'static str],
        done: impl FnOnce(&mut AppState, Option<PathBuf>) + Send + 'static,
    ) {
        self.picks.push_back(PickRequest::File {
            title: title.into(),
            extensions: extensions.to_vec(),
            done: Box::new(done),
        });
    }

    pub fn pick_files(
        &mut self,
        title: &str,
        extensions: &[&'static str],
        done: impl FnOnce(&mut AppState, Vec<PathBuf>) + Send + 'static,
    ) {
        self.picks.push_back(PickRequest::Files {
            title: title.into(),
            extensions: extensions.to_vec(),
            done: Box::new(done),
        });
    }

    /// Files or folders dropped on the window: added, remembered, and the first
    /// one's album opened.
    pub fn import_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.toast("Importing…");
        let options = self.scan_options();
        let library = self.library.clone();
        self.spawn_job(move || {
            let imported = scan::import_paths(&options, &paths).unwrap_or_default();
            let merged = (!imported.is_empty()).then(|| {
                let merged = Arc::new(scan::merge(&library, &imported));
                let catalog = Arc::new(Catalog::new(merged.clone(), &options.artist_aliases));
                (merged, catalog)
            });
            move |app: &mut AppState| {
                let Some((merged, catalog)) = merged else {
                    app.toast("No playable audio found");
                    return;
                };
                app.set_library(merged, catalog);
                let mut remembered = app.settings.imported_paths.clone();
                for path in paths {
                    if !remembered.contains(&path) {
                        remembered.push(path);
                    }
                }
                app.update_settings(move |s| s.imported_paths = remembered.clone());
                app.goto_album(&imported[0].id);
                let n = imported.len();
                let s = if n == 1 { "" } else { "s" };
                app.toast(format!("Added {n} song{s}"));
            }
        });
    }
}
