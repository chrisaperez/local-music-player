//! Settings, playlists, history and ghost tombstones on disk. The ids
//! file is in [`crate::ids`]; history entries are [`crate::Play`].
//!
//! Rules: writes go to `file.tmp` and are renamed into place; unknown JSON
//! fields survive; a file that cannot be parsed is renamed to `*.corrupt` and
//! never overwritten.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::ids::time_and_random;
use crate::metadata::{base_name, parse_genres};
use crate::{
    Clock, Library, Play, PlaySink, Random, Repeat, SystemClock, SystemRandom, Track, TrackId,
};

// ---- Lenient fields -------------------------------------------------------

/// A field of the wrong type reads as its default instead of failing the file.
pub(crate) fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = Value::deserialize(deserializer)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

/// Moves `map[key]` into `slot` if it has the right type, else leaves the
/// default there.
fn take<T: DeserializeOwned>(map: &mut Map<String, Value>, key: &str, slot: &mut T) {
    if let Some(value) = map.remove(key)
        && let Ok(v) = T::deserialize(value)
    {
        *slot = v;
    }
}

/// Like [`take`] for lists. Bad elements are skipped, but something that is not
/// a list at all makes the file unreadable rather than silently empty.
fn take_list<T: DeserializeOwned, E: serde::de::Error>(
    map: &mut Map<String, Value>,
    key: &str,
    slot: &mut Vec<T>,
) -> Result<(), E> {
    match map.remove(key) {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Array(items)) => {
            *slot = items
                .into_iter()
                .filter_map(|v| T::deserialize(v).ok())
                .collect();
            Ok(())
        }
        Some(_) => Err(E::custom(format!("{key} is not a list"))),
    }
}

// ---- Settings -------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

/// The cached On Repeat or Discover Mix of one ISO week.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WeeklyCache {
    #[serde(deserialize_with = "lenient")]
    pub week: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub ids: Vec<TrackId>,
    /// Caches written before persistent ids.
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl WeeklyCache {
    /// The cached references, ids or paths.
    pub fn refs(&self) -> &[String] {
        if self.ids.is_empty() {
            &self.paths
        } else {
            &self.ids
        }
    }
}

/// `settings.json`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub theme: Theme,
    /// Id from the accent palette.
    pub accent: String,
    /// `None` is the default music folder.
    pub library_root: Option<PathBuf>,
    /// Linear gain.
    pub volume: f64,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub autoplay: bool,
    pub on_repeat: WeeklyCache,
    pub discover: WeeklyCache,
    pub imported_paths: Vec<PathBuf>,
    pub samples_installed: bool,
    /// Derived from `favorite_ids`, kept for older builds.
    pub favorites: Vec<PathBuf>,
    /// The hearted tracks, in heart order.
    pub favorite_ids: Vec<TrackId>,
    pub ids_migrated: bool,
    pub normalization: bool,
    /// `[["Canonical", "Alias", ...]]`.
    pub artist_aliases: Vec<Vec<String>>,
    /// Trashed duplicate path to the kept file.
    pub path_aliases: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            accent: "green".to_string(),
            library_root: None,
            volume: 1.0,
            shuffle: false,
            repeat: Repeat::Off,
            autoplay: true,
            on_repeat: WeeklyCache::default(),
            discover: WeeklyCache::default(),
            imported_paths: Vec::new(),
            samples_installed: false,
            favorites: Vec::new(),
            favorite_ids: Vec::new(),
            ids_migrated: false,
            normalization: false,
            artist_aliases: Vec::new(),
            path_aliases: BTreeMap::new(),
            extra: Map::new(),
        }
    }
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut m = Map::deserialize(deserializer)?;
        let mut s = Self::default();
        take(&mut m, "theme", &mut s.theme);
        take(&mut m, "accent", &mut s.accent);
        take(&mut m, "libraryRoot", &mut s.library_root);
        take(&mut m, "volume", &mut s.volume);
        take(&mut m, "shuffle", &mut s.shuffle);
        take(&mut m, "repeat", &mut s.repeat);
        take(&mut m, "autoplay", &mut s.autoplay);
        take(&mut m, "onRepeat", &mut s.on_repeat);
        take(&mut m, "discover", &mut s.discover);
        take_list(&mut m, "importedPaths", &mut s.imported_paths)?;
        take(&mut m, "samplesInstalled", &mut s.samples_installed);
        take_list(&mut m, "favorites", &mut s.favorites)?;
        take_list(&mut m, "favoriteIds", &mut s.favorite_ids)?;
        take(&mut m, "idsMigrated", &mut s.ids_migrated);
        take(&mut m, "normalization", &mut s.normalization);
        take_list(&mut m, "artistAliases", &mut s.artist_aliases)?;
        take(&mut m, "pathAliases", &mut s.path_aliases);
        s.extra = m;
        Ok(s)
    }
}

/// Resolves a stored reference (id or path) against the current library,
/// following `pathAliases`.
#[derive(Clone, Copy)]
pub struct Refs<'a> {
    pub library: &'a Library,
    pub path_aliases: &'a BTreeMap<String, String>,
}

impl<'a> Refs<'a> {
    pub fn new(library: &'a Library, settings: &'a Settings) -> Self {
        Self {
            library,
            path_aliases: &settings.path_aliases,
        }
    }

    pub fn get(&self, reference: &str) -> Option<&'a Track> {
        self.library.resolve(reference).or_else(|| {
            let to = self.path_aliases.get(reference)?;
            self.library.get_by_path(Path::new(to))
        })
    }
}

impl Settings {
    /// The hearts to show: `favorite_ids`, or for settings that predate ids the
    /// resolvable `favorites` paths (`seedFavorites`). Call once after the
    /// first scan and store the result in `favorite_ids`.
    pub fn seed_favorites(&self, refs: &Refs) -> Vec<TrackId> {
        let ids: Vec<TrackId> = self
            .favorite_ids
            .iter()
            .filter(|id| !id.is_empty())
            .cloned()
            .collect();
        if !ids.is_empty() {
            return ids;
        }
        self.favorites
            .iter()
            .filter_map(|p| refs.get(&p.to_string_lossy()).map(|t| t.id.clone()))
            .collect()
    }

    /// Hearts or unhearts a track and refreshes the derived `favorites`.
    /// Returns whether it is now a favorite.
    pub fn toggle_favorite(&mut self, id: &str, library: &Library) -> bool {
        let on = !self.favorite_ids.iter().any(|x| x == id);
        if on {
            self.favorite_ids.push(id.to_string());
        } else {
            self.favorite_ids.retain(|x| x != id);
        }
        self.sync_favorite_paths(library);
        on
    }

    /// Rebuilds `favorites` from `favorite_ids`.
    pub fn sync_favorite_paths(&mut self, library: &Library) {
        self.favorites = self
            .favorite_ids
            .iter()
            .filter_map(|id| library.get(id).map(|t| t.path.clone()))
            .collect();
    }
}

// ---- Playlists ------------------------------------------------------------

/// One entry of a playlist.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PlRef {
    Id(TrackId),
    /// A path that has never resolved to an id.
    Legacy {
        #[serde(rename = "legacyPath")]
        legacy_path: String,
        #[serde(flatten)]
        extra: Map<String, Value>,
    },
    /// Anything else, kept as it is.
    Other(Value),
}

impl PlRef {
    pub fn legacy(path: impl Into<String>) -> Self {
        Self::Legacy {
            legacy_path: path.into(),
            extra: Map::new(),
        }
    }

    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Id(id) => Some(id),
            _ => None,
        }
    }

    pub fn legacy_path(&self) -> Option<&str> {
        match self {
            Self::Legacy { legacy_path, .. } => Some(legacy_path),
            _ => None,
        }
    }

    /// The live track this entry points at. A marker never resolves: healing
    /// turns it into an id.
    pub fn resolve<'a>(&self, refs: &Refs<'a>) -> Option<&'a Track> {
        refs.get(self.id()?)
    }
}

/// A Spotify import row with no local file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MissingEntry {
    #[serde(deserialize_with = "lenient")]
    pub id: String,
    #[serde(deserialize_with = "lenient")]
    pub title: String,
    #[serde(deserialize_with = "lenient")]
    pub artist: String,
    #[serde(deserialize_with = "lenient")]
    pub album: String,
    /// Paths of close local matches.
    #[serde(deserialize_with = "lenient")]
    pub suggestions: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The `kind` of the shared Missing Songs playlist.
pub const MISSING_KIND: &str = "missing";

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Milliseconds since the Unix epoch, 0 when unknown.
    pub created_at: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_played: Option<f64>,
    /// The source of truth. `None` is a version 1 playlist not yet migrated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ids: Option<Vec<PlRef>>,
    /// Derived from `ids`, for older builds.
    pub paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing: Option<Vec<MissingEntry>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl<'de> Deserialize<'de> for Playlist {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut m = Map::deserialize(deserializer)?;
        let mut p = Self::default();
        take(&mut m, "id", &mut p.id);
        take(&mut m, "name", &mut p.name);
        take(&mut m, "description", &mut p.description);
        take(&mut m, "createdAt", &mut p.created_at);
        take(&mut m, "lastPlayed", &mut p.last_played);
        if matches!(m.get("ids"), Some(v) if !v.is_null()) {
            let mut ids = Vec::new();
            take_list(&mut m, "ids", &mut ids)?;
            p.ids = Some(ids);
        } else {
            m.remove("ids");
        }
        take_list(&mut m, "paths", &mut p.paths)?;
        take(&mut m, "coverPath", &mut p.cover_path);
        take(&mut m, "kind", &mut p.kind);
        if matches!(m.get("missing"), Some(v) if !v.is_null()) {
            let mut missing = Vec::new();
            take_list(&mut m, "missing", &mut missing)?;
            p.missing = Some(missing);
        } else {
            m.remove("missing");
        }
        p.extra = m;
        Ok(p)
    }
}

impl Playlist {
    /// A new playlist. Each seed is an id or a path; what resolves is stored as
    /// its id, the rest is kept as given (`newPlaylist`).
    pub fn new<S: AsRef<str>>(
        name: &str,
        description: &str,
        seeds: &[S],
        refs: &Refs,
        now_ms: f64,
        random: &mut dyn Random,
    ) -> Self {
        let name = if name.is_empty() {
            "New Playlist"
        } else {
            name
        };
        Self {
            id: format!("pl_{}", time_and_random(now_ms, 4, random)),
            name: name.to_string(),
            description: description.to_string(),
            created_at: now_ms,
            ids: Some(seeds.iter().map(|s| to_ref(s.as_ref(), refs)).collect()),
            ..Self::default()
        }
    }

    /// The empty Missing Songs playlist.
    pub fn new_missing(now_ms: f64) -> Self {
        Self {
            id: format!(
                "pl_missing_{}",
                time_and_random(now_ms, 0, &mut SystemRandom)
            ),
            name: "Missing Songs".to_string(),
            kind: Some(MISSING_KIND.to_string()),
            description: "Songs from your Spotify imports that aren’t in your library yet."
                .to_string(),
            created_at: now_ms,
            missing: Some(Vec::new()),
            ..Self::default()
        }
    }

    pub fn is_missing_songs(&self) -> bool {
        self.kind.as_deref() == Some(MISSING_KIND)
    }

    /// The entries, converting a version 1 playlist first (`plRefs`).
    pub fn refs_mut(&mut self, refs: &Refs) -> &mut Vec<PlRef> {
        let paths = &self.paths;
        self.ids.get_or_insert_with(|| {
            paths
                .iter()
                .map(|p| match refs.get(p) {
                    Some(t) => PlRef::Id(t.id.clone()),
                    None => PlRef::legacy(p.clone()),
                })
                .collect()
        })
    }

    /// The tracks that are there, in playlist order.
    pub fn tracks<'a>(&self, refs: &Refs<'a>) -> Vec<&'a Track> {
        match &self.ids {
            Some(ids) => ids.iter().filter_map(|r| r.resolve(refs)).collect(),
            None => self.paths.iter().filter_map(|p| refs.get(p)).collect(),
        }
    }

    /// Entries with no live track, to show under "Unavailable songs".
    pub fn unavailable(&self, refs: &Refs) -> Vec<PlRef> {
        match &self.ids {
            Some(ids) => ids
                .iter()
                .filter(|r| r.resolve(refs).is_none())
                .cloned()
                .collect(),
            None => self
                .paths
                .iter()
                .filter(|p| refs.get(p).is_none())
                .map(|p| PlRef::legacy(p.clone()))
                .collect(),
        }
    }

    /// Position in `ids` of the `resolved_index`-th track of [`Self::tracks`].
    pub fn ref_index(&mut self, resolved_index: usize, refs: &Refs) -> Option<usize> {
        self.refs_mut(refs)
            .iter()
            .enumerate()
            .filter(|(_, r)| r.resolve(refs).is_some())
            .nth(resolved_index)
            .map(|(i, _)| i)
    }

    /// Appends without repeating. Returns how many were added.
    pub fn add<S: AsRef<str>>(&mut self, seeds: &[S], refs: &Refs) -> usize {
        let ids = self.refs_mut(refs);
        let mut added = 0;
        for seed in seeds {
            let r = to_ref(seed.as_ref(), refs);
            if !ids.contains(&r) {
                ids.push(r);
                added += 1;
            }
        }
        added
    }

    /// Removes the `resolved_index`-th track of [`Self::tracks`].
    pub fn remove(&mut self, resolved_index: usize, refs: &Refs) {
        if let Some(i) = self.ref_index(resolved_index, refs) {
            self.refs_mut(refs).remove(i);
        }
    }

    /// Rebuilds `paths` from `ids` (`persistPlaylists`).
    pub fn refresh_paths(&mut self, refs: &Refs) {
        let Some(ids) = &self.ids else {
            return;
        };
        self.paths = ids
            .iter()
            .filter_map(|r| match r.resolve(refs) {
                Some(t) => Some(t.path.to_string_lossy().into_owned()),
                None => r.legacy_path().map(str::to_string),
            })
            .filter(|p| !p.is_empty())
            .collect();
    }
}

fn to_ref(seed: &str, refs: &Refs) -> PlRef {
    PlRef::Id(
        refs.get(seed)
            .map_or_else(|| seed.to_string(), |t| t.id.clone()),
    )
}

// ---- Ghost tombstones -----------------------------------------------------

/// The tags of a trashed duplicate, as the scan cache had them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GhostTags {
    #[serde(deserialize_with = "lenient")]
    pub title: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub artist: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub album_artist: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub album: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub track: Option<u32>,
    #[serde(deserialize_with = "lenient")]
    pub disc: Option<u32>,
    #[serde(deserialize_with = "lenient")]
    pub year: Option<i32>,
    #[serde(deserialize_with = "lenient")]
    pub genre: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub duration: Option<f64>,
    #[serde(deserialize_with = "lenient")]
    pub has_picture: bool,
    /// First 8 hex characters of the SHA-1 of the embedded picture.
    #[serde(deserialize_with = "lenient")]
    pub art_fp: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A record whose file was moved to the Trash as a duplicate.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Ghost {
    #[serde(deserialize_with = "lenient")]
    pub path: PathBuf,
    /// The kept copy.
    #[serde(deserialize_with = "lenient")]
    pub linked_to: PathBuf,
    #[serde(deserialize_with = "lenient")]
    pub added_at: f64,
    #[serde(deserialize_with = "lenient")]
    pub size: u64,
    #[serde(deserialize_with = "lenient")]
    pub tags: GhostTags,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Ghost {
    /// The tombstone for a track whose file is being trashed. `art_fp` is the
    /// fingerprint of its embedded picture, if it had one.
    pub fn from_track(track: &Track, linked_to: PathBuf, art_fp: Option<String>) -> Self {
        let text = |s: &str| (!s.is_empty()).then(|| s.to_string());
        Self {
            path: track.path.clone(),
            linked_to,
            added_at: track.added_at,
            size: track.size,
            tags: GhostTags {
                title: text(&track.title),
                artist: text(&track.artist),
                album_artist: text(&track.album_artist),
                album: text(&track.album),
                track: track.track,
                disc: track.disc,
                year: track.year,
                genre: text(&track.genre),
                duration: (track.duration > 0).then(|| f64::from(track.duration)),
                has_picture: art_fp.is_some(),
                art_fp,
                extra: Map::new(),
            },
            extra: Map::new(),
        }
    }

    /// The record to list again (`toTrack` for a ghost). Its `id` is the path
    /// until ids are assigned.
    pub fn to_track(&self, source: PathBuf, art_path: Option<PathBuf>) -> Track {
        let or = |v: &Option<String>, fallback: &str| {
            v.as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback)
                .to_string()
        };
        let path = self.path.to_string_lossy();
        let tags = &self.tags;
        let artist = or(&tags.artist, "Unknown Artist");
        Track {
            id: path.to_string(),
            path: self.path.clone(),
            source_path: Some(source),
            ghost: true,
            added_at: self.added_at,
            size: self.size,
            title: or(&tags.title, base_name(&path)),
            album_artist: or(&tags.album_artist, &artist),
            artist,
            album: or(&tags.album, "Unknown Album"),
            track: tags.track,
            disc: tags.disc,
            year: tags.year,
            genre: or(&tags.genre, ""),
            genres: parse_genres(tags.genre.as_deref().unwrap_or("")),
            duration: tags.duration.map_or(0, |d| d.round() as u32),
            art_path,
        }
    }
}

// ---- Files ----------------------------------------------------------------

/// Serialises every read-modify-write in the process: the player thread records
/// plays while the UI saves and the scan heals.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn write_lock() -> MutexGuard<'static, ()> {
    WRITE_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub(crate) struct PlaylistsFile {
    version: u32,
    #[serde(deserialize_with = "list_or_null")]
    playlists: Vec<Playlist>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub(crate) struct HistoryFile {
    version: u32,
    #[serde(deserialize_with = "list_or_null")]
    plays: Vec<Play>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct GhostsFile {
    #[serde(deserialize_with = "list_or_null")]
    ghosts: Vec<Ghost>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

fn list_or_null<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

const SETTINGS: &str = "settings.json";
const PLAYLISTS: &str = "playlists.json";
const HISTORY: &str = "history.json";
const GHOSTS: &str = "ghost-tracks.json";

/// Writes `bytes` to `path.tmp`, then renames it over `path`.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut file = fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)
}

/// Renames an unreadable file to `name.corrupt` (or `.corrupt.2`, …) without
/// replacing an earlier one.
fn set_aside(path: &Path) -> io::Result<()> {
    let mut name = path.as_os_str().to_os_string();
    name.push(".corrupt");
    let mut target = PathBuf::from(&name);
    let mut n = 2;
    while target.symlink_metadata().is_ok() {
        let mut next = name.clone();
        next.push(format!(".{n}"));
        target = PathBuf::from(next);
        n += 1;
    }
    fs::rename(path, target)
}

/// The JSON files of one data folder.
///
/// Loading a missing file gives the defaults. Loading an unparsable one sets it
/// aside as `*.corrupt` and also gives the defaults. Any other I/O error is
/// returned, and nothing is then written.
#[derive(Clone, Debug)]
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    /// Creates the folder if needed.
    pub fn open(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub(crate) fn read<T: DeserializeOwned>(&self, file: &str) -> io::Result<Option<T>> {
        let path = self.dir.join(file);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        match serde_json::from_slice(&bytes) {
            Ok(value) => Ok(Some(value)),
            Err(_) => {
                set_aside(&path)?;
                Ok(None)
            }
        }
    }

    pub(crate) fn write<T: Serialize>(&self, file: &str, value: &T) -> io::Result<()> {
        write_atomic(&self.dir.join(file), &serde_json::to_vec_pretty(value)?)
    }

    pub(crate) fn write_compact<T: Serialize>(&self, file: &str, value: &T) -> io::Result<()> {
        write_atomic(&self.dir.join(file), &serde_json::to_vec(value)?)
    }

    // ---- settings

    pub fn load_settings(&self) -> io::Result<Settings> {
        let _lock = write_lock();
        Ok(self.read(SETTINGS)?.unwrap_or_default())
    }

    /// Reads, changes and saves the settings in one step, so that nothing
    /// written since the caller last loaded them is lost (`setSettings`).
    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> io::Result<Settings> {
        let _lock = write_lock();
        let mut settings: Settings = self.read(SETTINGS)?.unwrap_or_default();
        change(&mut settings);
        self.write(SETTINGS, &settings)?;
        Ok(settings)
    }

    /// Replaces the whole file.
    pub fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        let _lock = write_lock();
        // Sets an unreadable file aside before it can be overwritten.
        self.read::<Settings>(SETTINGS)?;
        self.write(SETTINGS, settings)
    }

    // ---- playlists

    pub fn load_playlists(&self) -> io::Result<Vec<Playlist>> {
        let _lock = write_lock();
        Ok(self.playlists_file()?.playlists)
    }

    fn playlists_file(&self) -> io::Result<PlaylistsFile> {
        Ok(self.read(PLAYLISTS)?.unwrap_or_default())
    }

    /// Refreshes every playlist's derived `paths`, then saves.
    pub fn save_playlists(&self, playlists: &mut [Playlist], refs: &Refs) -> io::Result<()> {
        for p in playlists.iter_mut() {
            p.refresh_paths(refs);
        }
        let _lock = write_lock();
        self.write_playlists(playlists.to_vec())
    }

    /// The caller holds the lock.
    pub(crate) fn write_playlists(&self, playlists: Vec<Playlist>) -> io::Result<()> {
        let mut file = self.playlists_file()?;
        file.version = 2;
        file.playlists = playlists;
        self.write(PLAYLISTS, &file)
    }

    pub(crate) fn read_playlists(&self) -> io::Result<Vec<Playlist>> {
        Ok(self.playlists_file()?.playlists)
    }

    /// Copies a chosen image into `playlist-covers/` and returns the copy's
    /// path, removing the playlist's earlier covers (`savePlaylistCover`).
    pub fn save_playlist_cover(&self, playlist_id: &str, source: &Path) -> io::Result<PathBuf> {
        if playlist_id.is_empty() || playlist_id.contains('/') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "bad playlist id",
            ));
        }
        let covers = self.dir.join("playlist-covers");
        fs::create_dir_all(&covers)?;
        let ext = source
            .extension()
            .map_or_else(|| "jpg".into(), |e| e.to_string_lossy().to_lowercase());
        let name = format!("{playlist_id}-{}.{ext}", SystemClock.now_ms() as u64);
        let dest = covers.join(&name);
        fs::copy(source, &dest)?;
        let prefix = format!("{playlist_id}-");
        for entry in fs::read_dir(&covers)?.flatten() {
            let old = entry.file_name();
            let old = old.to_string_lossy();
            if old.starts_with(&prefix) && old != name {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(dest)
    }

    // ---- history

    pub fn load_history(&self) -> io::Result<Vec<Play>> {
        let _lock = write_lock();
        Ok(self.history_file()?.plays)
    }

    fn history_file(&self) -> io::Result<HistoryFile> {
        Ok(self.read(HISTORY)?.unwrap_or_default())
    }

    pub(crate) fn read_history(&self) -> io::Result<Vec<Play>> {
        Ok(self.history_file()?.plays)
    }

    /// The caller holds the lock.
    pub(crate) fn write_history(&self, plays: Vec<Play>) -> io::Result<()> {
        let mut file = self.history_file()?;
        file.version = 2;
        file.plays = plays;
        self.write(HISTORY, &file)
    }

    /// Appends one play. Returns false, writing nothing, for a play with
    /// neither an id nor a path (`recordPlay`).
    pub fn append_play(&self, mut play: Play) -> io::Result<bool> {
        play.id = play.id.filter(|id| !id.is_empty());
        play.p = play.p.filter(|p| !p.as_os_str().is_empty());
        if play.id.is_none() && play.p.is_none() {
            return Ok(false);
        }
        if play.t == 0.0 || !play.t.is_finite() {
            play.t = SystemClock.now_ms();
        }
        play.ms = if play.ms.is_finite() {
            play.ms.round().max(0.0)
        } else {
            0.0
        };
        let _lock = write_lock();
        let mut file = self.history_file()?;
        file.version = 2;
        file.plays.push(play);
        self.write(HISTORY, &file)?;
        Ok(true)
    }

    // ---- ghosts

    pub fn load_ghosts(&self) -> io::Result<Vec<Ghost>> {
        let _lock = write_lock();
        Ok(self.ghosts_file()?.ghosts)
    }

    fn ghosts_file(&self) -> io::Result<GhostsFile> {
        Ok(self.read(GHOSTS)?.unwrap_or_default())
    }

    /// Adds tombstones for trashed files; a path already recorded is left as it
    /// was (`recordGhosts`). Returns the number held.
    pub fn record_ghosts(&self, new: Vec<Ghost>) -> io::Result<usize> {
        let _lock = write_lock();
        let mut file = self.ghosts_file()?;
        let mut have: HashSet<PathBuf> = file.ghosts.iter().map(|g| g.path.clone()).collect();
        for g in new {
            if !g.path.as_os_str().is_empty()
                && !g.linked_to.as_os_str().is_empty()
                && have.insert(g.path.clone())
            {
                file.ghosts.push(g);
            }
        }
        self.write_compact(GHOSTS, &file)?;
        Ok(file.ghosts.len())
    }

    /// The tombstones to list again after a scan, each with the file to stream.
    ///
    /// `scanned` are the records of the files found, with duplicates already
    /// given their `source_path`. A tombstone whose file is back, or whose kept
    /// copy is gone according to `exists`, is dropped from the file.
    pub fn live_ghosts(
        &self,
        scanned: &[Track],
        exists: impl Fn(&Path) -> bool,
    ) -> io::Result<Vec<(Ghost, PathBuf)>> {
        let by_path: std::collections::HashMap<&Path, &Track> =
            scanned.iter().map(|t| (t.path.as_path(), t)).collect();
        let _lock = write_lock();
        let mut file = self.ghosts_file()?;
        let total = file.ghosts.len();
        let mut live = Vec::new();
        for g in std::mem::take(&mut file.ghosts) {
            if g.path.as_os_str().is_empty()
                || g.linked_to.as_os_str().is_empty()
                || by_path.contains_key(g.path.as_path())
            {
                continue;
            }
            // Follow a kept file that is itself now a duplicate.
            let source = by_path
                .get(g.linked_to.as_path())
                .and_then(|t| t.source_path.clone())
                .unwrap_or_else(|| g.linked_to.clone());
            if !exists(&source) {
                continue;
            }
            file.ghosts.push(g.clone());
            live.push((g, source));
        }
        if file.ghosts.len() != total {
            self.write_compact(GHOSTS, &file)?;
        }
        Ok(live)
    }
}

impl PlaySink for Store {
    fn record_play(&mut self, play: Play) {
        if let Err(e) = self.append_play(play) {
            eprintln!("[history] could not record a play: {e}");
        }
    }
}
