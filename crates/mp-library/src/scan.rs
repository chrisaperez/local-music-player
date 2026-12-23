//! Parallel walk and tag read, then ids, duplicates and ghosts.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::UNIX_EPOCH;

use crossbeam_channel::{Receiver, unbounded};
use mp_core::metadata::{
    ArtistResolver, clean_title_from_filename, find_duplicates, leading_track_no, parse_genres,
    track_fingerprint,
};
use mp_core::migrate::{Healed, after_scan};
use mp_core::store::Store;
use mp_core::{Library, Track};
use rayon::prelude::*;

use crate::index::{Cache, CacheEntry};
use crate::tags::RawTags;
use crate::{art, index, tags, thumbs};

const AUDIO_EXTS: [&str; 10] = [
    "flac", "mp3", "m4a", "aac", "ogg", "opus", "wav", "wma", "aiff", "aif",
];
const EXCLUDE_DIRS: [&str; 8] = [
    "MusicPlayer",
    "node_modules",
    "Library",
    "Applications",
    "System",
    "private",
    "Network",
    "Volumes",
];
const MAX_DEPTH: usize = 14;
/// Files read before the first partial result, and the largest later step.
const BATCHES: (usize, usize) = (96, 1024);

#[derive(Clone, Debug, Default)]
pub struct ScanOptions {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    /// `artistAliases` from settings.
    pub artist_aliases: Vec<Vec<String>>,
    /// `importedPaths` from settings: listed even though outside `root`.
    pub imported_paths: Vec<PathBuf>,
    /// Read every file again, ignoring the scan cache.
    pub force: bool,
}

impl ScanOptions {
    pub fn new(root: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            root,
            data_dir,
            ..Self::default()
        }
    }
}

#[derive(Debug)]
pub struct ScanOutcome {
    pub library: Library,
    /// Stores rewritten after the scan: reload them.
    pub healed: Healed,
    /// Things that failed without stopping the scan.
    pub warnings: Vec<String>,
    /// Files found, and how many of them had to be parsed.
    pub files: usize,
    pub parsed: usize,
}

#[derive(Debug)]
pub enum ScanEvent {
    Partial(Arc<Library>),
    Done {
        library: Arc<Library>,
        healed: Healed,
        warnings: Vec<String>,
    },
    Failed(String),
}

/// One lock for everything that rewrites the index, the art cache or ghosts.
pub(crate) fn lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Scans on a new thread.
pub fn spawn(options: ScanOptions) -> Receiver<ScanEvent> {
    let (send, receive) = unbounded();
    let failed = send.clone();
    let spawned = thread::Builder::new()
        .name("library-scan".into())
        .spawn(move || {
            let result = scan(&options, &mut |partial| {
                let _ = send.send(ScanEvent::Partial(partial));
            });
            let _ = send.send(match result {
                Ok(o) => ScanEvent::Done {
                    library: Arc::new(o.library),
                    healed: o.healed,
                    warnings: o.warnings,
                },
                Err(e) => ScanEvent::Failed(e.to_string()),
            });
        });
    if let Err(e) = spawned {
        let _ = failed.send(ScanEvent::Failed(e.to_string()));
    }
    receive
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The audio files under `root`, in the order the original app visits them. Symbolic
/// links are not followed and unreadable folders are skipped.
pub fn walk(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_DEPTH {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            // Dot names include `.Trash`.
            if name.starts_with('.') {
                continue;
            }
            if kind.is_dir() {
                if !EXCLUDE_DIRS.contains(&&*name) {
                    stack.push((entry.path(), depth + 1));
                }
            } else if kind.is_file() && is_audio(&entry.path()) {
                out.push(entry.path());
            }
        }
    }
    out
}

/// One file as read, from the cache or the disk.
struct Loaded {
    path: PathBuf,
    entry: CacheEntry,
    parsed: bool,
}

fn load(path: &Path, cache: &Cache) -> Option<Loaded> {
    let meta = fs::metadata(path).ok()?;
    let since_epoch = |t: io::Result<std::time::SystemTime>| {
        t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok())
    };
    let modified = since_epoch(meta.modified()).unwrap_or_default();
    let mtime_ns = modified.as_nanos() as i64;
    let added = since_epoch(meta.created())
        .filter(|d| !d.is_zero())
        .unwrap_or(modified);
    let cached = cache
        .get(path)
        .filter(|c| c.mtime_ns == mtime_ns && c.size == meta.len());
    Some(Loaded {
        path: path.to_path_buf(),
        parsed: cached.is_none(),
        entry: CacheEntry {
            mtime_ns,
            size: meta.len(),
            added_at: added.as_secs_f64() * 1000.0,
            tags: cached.map_or_else(|| tags::read_raw(path), |c| c.tags.clone()),
        },
    })
}

/// `toTrack`: missing tags filled in. The id is the path until assigned.
fn to_track(path: &Path, entry: &CacheEntry) -> Track {
    let tags: &RawTags = &entry.tags;
    let artist = tags.artist.clone();
    Track {
        id: path.to_string_lossy().into_owned(),
        path: path.to_path_buf(),
        source_path: None,
        ghost: false,
        added_at: entry.added_at,
        size: entry.size,
        title: tags
            .title
            .clone()
            .unwrap_or_else(|| clean_title_from_filename(path)),
        album_artist: tags
            .album_artist
            .clone()
            .or_else(|| artist.clone())
            .unwrap_or_else(|| "Unknown Artist".into()),
        artist: artist.unwrap_or_else(|| "Unknown Artist".into()),
        album: tags.album.clone().unwrap_or_else(|| "Unknown Album".into()),
        track: tags.track.or_else(|| leading_track_no(path)),
        disc: tags.disc,
        year: tags.year,
        genre: tags.genre.clone().unwrap_or_default(),
        genres: parse_genres(tags.genre.as_deref().unwrap_or("")),
        duration: tags.duration,
        art_path: None,
    }
}

/// The cover of each album, resolved as the scan goes (`artByAlbum`).
struct AlbumArt<'a> {
    data_dir: &'a Path,
    prune: bool,
    albums: HashMap<String, Option<PathBuf>>,
    folders: HashMap<PathBuf, Option<PathBuf>>,
    thumbnailed: HashSet<PathBuf>,
    /// Reading and decoding big covers on every core would spike memory.
    pool: Option<rayon::ThreadPool>,
}

impl<'a> AlbumArt<'a> {
    fn new(data_dir: &'a Path, prune: bool) -> Self {
        Self {
            data_dir,
            prune,
            albums: HashMap::new(),
            folders: HashMap::new(),
            thumbnailed: HashSet::new(),
            pool: rayon::ThreadPoolBuilder::new().num_threads(3).build().ok(),
        }
    }

    fn folder(&mut self, file: &Path) -> Option<PathBuf> {
        let dir = file.parent()?;
        self.folders
            .entry(dir.to_path_buf())
            .or_insert_with(|| art::find_folder_image(dir))
            .clone()
    }

    /// The cover a track with this key and picture gets, extracting it if need
    /// be. For records without a readable file (ghosts) too.
    fn embedded(&self, key: &str, file: &Path, fp: &str) -> Option<PathBuf> {
        art::cached_path(self.data_dir, key, fp).or_else(|| {
            let (data, mime) = tags::read_picture(file)?;
            art::save_embedded(self.data_dir, key, &data, &mime, self.prune).ok()
        })
    }

    /// Sets `art_path` on each track, in order. An album takes the first
    /// track's picture, else its folder image, else a later track's picture.
    fn resolve(&mut self, tracks: &mut [Track], loaded: &[Loaded]) {
        // Albums whose picture still has to be written out: key -> file.
        let mut jobs: Vec<(String, &Path, &str)> = Vec::new();
        let mut waiting: HashMap<String, usize> = HashMap::new();
        let mut pending: Vec<(usize, usize)> = Vec::new();
        for (i, (track, file)) in tracks.iter_mut().zip(loaded).enumerate() {
            let key = art::album_key(&track.album_artist, &track.album);
            let fp = file.entry.tags.art_fp.as_deref();
            if let Some(&job) = waiting.get(&key) {
                pending.push((i, job));
                continue;
            }
            let known = match self.albums.get(&key) {
                Some(found) => found.clone(),
                None if fp.is_some() => None,
                None => self.folder(&file.path),
            };
            match fp {
                Some(fp) if known.is_none() => {
                    waiting.insert(key.clone(), jobs.len());
                    pending.push((i, jobs.len()));
                    jobs.push((key, &file.path, fp));
                }
                _ => {
                    track.art_path = known.clone();
                    self.albums.insert(key, known);
                }
            }
        }
        let extracted: Vec<Option<PathBuf>> = self.throttled(|| {
            jobs.par_iter()
                .map(|(key, file, fp)| self.embedded(key, file, fp))
                .collect()
        });
        let resolved: Vec<Option<PathBuf>> = extracted
            .into_iter()
            .zip(&jobs)
            .map(|(found, (_, file, _))| found.or_else(|| self.folder(file)))
            .collect();
        for (i, job) in pending {
            tracks[i].art_path = resolved[job].clone();
        }
        for ((key, _, _), found) in jobs.into_iter().zip(resolved) {
            self.albums.insert(key, found);
        }
    }

    fn thumbnails(&mut self, tracks: &[Track]) {
        let new: Vec<&PathBuf> = tracks
            .iter()
            .filter_map(|t| t.art_path.as_ref())
            .filter(|p| self.thumbnailed.insert((*p).clone()))
            .collect();
        let data_dir = self.data_dir;
        self.throttled(|| {
            new.par_iter().for_each(|art| {
                // An undecodable cover shows the placeholder.
                let _ = thumbs::ensure(data_dir, art);
            });
        });
    }

    fn throttled<T: Send>(&self, work: impl FnOnce() -> T + Send) -> T {
        match &self.pool {
            Some(pool) => pool.install(work),
            None => work(),
        }
    }
}

/// Which files may appear in a partial result with their final id.
struct PartialIds {
    /// Paths that already have an id.
    known: HashSet<PathBuf>,
    /// Title, artist and duration of the ids whose file is gone: a match could
    /// be that file moved, so it waits for the full pass.
    gone: Vec<(String, String, f64)>,
}

impl PartialIds {
    fn new(store: &Store, files: &[PathBuf]) -> io::Result<Self> {
        let present: HashSet<&Path> = files.iter().map(PathBuf::as_path).collect();
        let mut out = Self {
            known: HashSet::new(),
            gone: Vec::new(),
        };
        for (_, entry) in store.load_ids()?.iter() {
            if present.contains(entry.path.as_path()) {
                out.known.insert(entry.path.clone());
            } else {
                out.gone
                    .push((entry.fp.t.clone(), entry.fp.a.clone(), entry.fp.d));
            }
        }
        Ok(out)
    }

    fn final_now(&self, track: &Track, resolver: &ArtistResolver) -> bool {
        if self.known.contains(&track.path) || self.gone.is_empty() {
            return true;
        }
        let fp = track_fingerprint(track, resolver);
        !self
            .gone
            .iter()
            .any(|(t, a, d)| *t == fp.t && *a == fp.a && (d - fp.d).abs() < 3.0)
    }
}

/// Threads for reading tags: more only holds more covers in memory at once.
const READERS: usize = 6;

/// Runs `work` on a pool of its own, which ends with the call.
fn on_readers<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    match rayon::ThreadPoolBuilder::new().num_threads(READERS).build() {
        Ok(pool) => pool.install(work),
        Err(_) => work(),
    }
}

/// Scans `root`, assigns ids, marks duplicates, lists ghosts, heals old
/// references and saves the index. `partial` receives growing results when
/// there is no index yet.
///
/// An unreadable `root` (an unmounted drive) is an error and changes nothing.
pub fn scan(
    options: &ScanOptions,
    partial: &mut dyn FnMut(Arc<Library>),
) -> io::Result<ScanOutcome> {
    let _lock = lock();
    fs::read_dir(&options.root)?;
    let data_dir = options.data_dir.as_path();
    let store = Store::open(data_dir.to_path_buf())?;
    let resolver = ArtistResolver::new(&options.artist_aliases);
    let files = walk(&options.root);
    let cache = if options.force {
        Cache::new()
    } else {
        index::load_cache(data_dir)
    };
    let mut warnings = Vec::new();

    let mut publish = match index::load(data_dir) {
        Some(_) => None,
        None => match PartialIds::new(&store, &files) {
            Ok(ids) => Some((ids, Vec::new())),
            Err(e) => {
                warnings.push(format!("ids: {e}"));
                None
            }
        },
    };

    let mut covers = AlbumArt::new(data_dir, true);
    let mut tracks: Vec<Track> = Vec::with_capacity(files.len());
    let mut new_cache = Cache::with_capacity(files.len());
    let mut parsed = 0;
    let mut size = if publish.is_some() {
        BATCHES.0
    } else {
        files.len().max(1)
    };
    let mut start = 0;
    while start < files.len() {
        let end = files.len().min(start + size);
        let chunk = &files[start..end];
        let loaded: Vec<Loaded> =
            on_readers(|| chunk.par_iter().filter_map(|p| load(p, &cache)).collect());
        let mut batch: Vec<Track> = loaded.iter().map(|l| to_track(&l.path, &l.entry)).collect();
        covers.resolve(&mut batch, &loaded);
        covers.thumbnails(&batch);
        parsed += loaded.iter().filter(|l| l.parsed).count();
        new_cache.extend(loaded.into_iter().map(|l| (l.path, l.entry)));

        if let Some((ids, shown)) = &mut publish
            && end < files.len()
        {
            let mut ready: Vec<Track> = batch
                .iter()
                .filter(|t| ids.final_now(t, &resolver))
                .cloned()
                .collect();
            if !ready.is_empty() && store.assign_ids(&mut ready, &resolver, true).is_ok() {
                shown.append(&mut ready);
                partial(Arc::new(Library::new(shown.clone(), Vec::new())));
            }
        }
        tracks.append(&mut batch);
        start = end;
        size = (size * 2).min(BATCHES.1.max(size));
    }

    // Every record stays; each smaller copy streams the largest.
    let duplicates = find_duplicates(&tracks, &resolver);
    let kept: HashMap<&Path, &Path> = duplicates
        .iter()
        .map(|d| (d.path.as_path(), d.linked_to.as_path()))
        .collect();
    for t in &mut tracks {
        t.source_path = kept.get(t.path.as_path()).map(|p| p.to_path_buf());
    }

    match store.live_ghosts(&tracks, |p| p.is_file()) {
        Ok(ghosts) => {
            for (ghost, source) in ghosts {
                let mut track = ghost.to_track(source, None);
                let key = art::album_key(&track.album_artist, &track.album);
                track.art_path = match covers.albums.get(&key) {
                    Some(found) => found.clone(),
                    None => {
                        let found = ghost
                            .tags
                            .art_fp
                            .as_deref()
                            .and_then(|fp| art::cached_path(data_dir, &key, fp))
                            .or_else(|| covers.folder(&ghost.path));
                        covers.albums.insert(key, found.clone());
                        found
                    }
                };
                covers.thumbnails(std::slice::from_ref(&track));
                tracks.push(track);
            }
        }
        Err(e) => warnings.push(format!("ghosts: {e}")),
    }

    let mut healed = Healed::default();
    match store.assign_ids(&mut tracks, &resolver, false) {
        Ok(_) => match after_scan(&store, &tracks) {
            Ok(h) => healed = h,
            Err(e) => warnings.push(format!("healing: {e}")),
        },
        Err(e) => warnings.push(format!("ids: {e}")),
    }

    if !options.imported_paths.is_empty() {
        let (mut extra, entries) = read_dropped(&options.imported_paths, &cache, data_dir);
        if let Err(e) = store.assign_ids(&mut extra, &resolver, true) {
            warnings.push(format!("imported ids: {e}"));
        }
        let listed: HashSet<PathBuf> = tracks.iter().map(|t| t.path.clone()).collect();
        extra.retain(|t| !listed.contains(&t.path));
        tracks.append(&mut extra);
        new_cache.extend(entries);
    }

    let library = Library::new(tracks, duplicates);
    if let Err(e) =
        index::save(data_dir, &library).and_then(|()| index::save_cache(data_dir, &new_cache))
    {
        warnings.push(format!("index: {e}"));
    }
    Ok(ScanOutcome {
        library,
        healed,
        warnings,
        files: files.len(),
        parsed,
    })
}

/// Tracks for dropped files and folders, without ids.
fn read_dropped(
    paths: &[PathBuf],
    cache: &Cache,
    data_dir: &Path,
) -> (Vec<Track>, Vec<(PathBuf, CacheEntry)>) {
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for p in paths {
        if p.is_dir() {
            files.extend(walk(p));
        } else if p.is_file() && is_audio(p) {
            files.push(p.clone());
        }
    }
    files.retain(|f| seen.insert(f.clone()));
    let loaded: Vec<Loaded> =
        on_readers(|| files.par_iter().filter_map(|p| load(p, cache)).collect());
    let mut tracks: Vec<Track> = loaded.iter().map(|l| to_track(&l.path, &l.entry)).collect();
    // No pruning: the library may still use another picture for the album.
    let mut covers = AlbumArt::new(data_dir, false);
    covers.resolve(&mut tracks, &loaded);
    covers.thumbnails(&tracks);
    let entries = loaded.into_iter().map(|l| (l.path, l.entry)).collect();
    (tracks, entries)
}

/// Drag-and-drop import (`importPaths`): the dropped files as tracks with ids.
/// The rest of the library is not treated as gone.
pub fn import_paths(options: &ScanOptions, paths: &[PathBuf]) -> io::Result<Vec<Track>> {
    let _lock = lock();
    let data_dir = options.data_dir.as_path();
    let store = Store::open(data_dir.to_path_buf())?;
    let (mut tracks, _) = read_dropped(paths, &Cache::new(), data_dir);
    store.assign_ids(
        &mut tracks,
        &ArtistResolver::new(&options.artist_aliases),
        true,
    )?;
    Ok(tracks)
}

/// `library` plus the imported tracks whose path it lacks (`mergeTracks`).
pub fn merge(library: &Library, imported: &[Track]) -> Library {
    let mut tracks = library.tracks.clone();
    tracks.extend(
        imported
            .iter()
            .filter(|t| library.get_by_path(&t.path).is_none())
            .cloned(),
    );
    Library::new(tracks, library.duplicates.clone())
}
