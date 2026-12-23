//! Path-to-id migration and healing, and the first-launch copy of
//! the Electron data folder.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::metadata::{base_name, clean_title_from_filename, norm_name};
use crate::store::{PlRef, Store, write_atomic, write_lock};
use crate::{Track, TrackId};

// ---- Path -> id -----------------------------------------------------------

/// `None` marks a key that two tracks share.
type Unique = HashMap<String, Option<TrackId>>;

/// Resolves a stale path against a scan: exact path, then unique file name,
/// then unique cleaned file name against the titles. Never guesses between two.
pub struct PathResolver {
    by_path: HashMap<PathBuf, TrackId>,
    by_base: Unique,
    by_title: Unique,
}

impl PathResolver {
    pub fn new(tracks: &[Track]) -> Self {
        let mut r = Self {
            by_path: HashMap::new(),
            by_base: Unique::new(),
            by_title: Unique::new(),
        };
        let put = |map: &mut Unique, key: String, id: &TrackId| {
            if !key.is_empty() {
                map.entry(key)
                    .and_modify(|v| *v = None)
                    .or_insert_with(|| Some(id.clone()));
            }
        };
        for t in tracks {
            r.by_path.insert(t.path.clone(), t.id.clone());
            let path = t.path.to_string_lossy();
            put(&mut r.by_base, base_name(&path).to_string(), &t.id);
            put(&mut r.by_title, norm_name(&t.title), &t.id);
        }
        r
    }

    pub fn resolve(&self, path: &str) -> Option<TrackId> {
        if let Some(id) = self.by_path.get(Path::new(path)) {
            return Some(id.clone());
        }
        let unique = |map: &Unique, key: &str| map.get(key).cloned().flatten();
        unique(&self.by_base, base_name(path))
            .or_else(|| unique(&self.by_title, &norm_name(&clean_title_from_filename(path))))
    }
}

/// Which stores a migration or healing pass rewrote. Reload those.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Healed {
    pub playlists: bool,
    pub history: bool,
    pub favorites: bool,
}

/// Runs after ids are assigned: migrate once, then heal on every
/// later scan. `tracks` must already have their persistent ids.
pub fn after_scan(store: &Store, tracks: &[Track]) -> io::Result<Healed> {
    if store.load_settings()?.ids_migrated {
        return heal_legacy_refs(store, tracks);
    }
    let healed = migrate_to_ids(store, tracks)?;
    store.update_settings(|s| s.ids_migrated = true)?;
    Ok(healed)
}

/// Turns playlist `{legacyPath}` markers, id-less history entries and favorite
/// paths into ids wherever they resolve now. Only writes what changed.
pub fn heal_legacy_refs(store: &Store, tracks: &[Track]) -> io::Result<Healed> {
    let resolver = PathResolver::new(tracks);
    let mut healed = Healed::default();
    {
        let _lock = write_lock();
        let mut playlists = store.read_playlists()?;
        for pl in &mut playlists {
            let Some(ids) = &mut pl.ids else {
                continue;
            };
            for i in (0..ids.len()).rev() {
                let Some(id) = ids[i].legacy_path().and_then(|p| resolver.resolve(p)) else {
                    continue;
                };
                if ids.iter().any(|r| r.id() == Some(&id)) {
                    ids.remove(i); // the marker repeated a live entry
                } else {
                    ids[i] = PlRef::Id(id);
                }
                healed.playlists = true;
            }
        }
        if healed.playlists {
            store.write_playlists(playlists)?;
        }

        let mut plays = store.read_history()?;
        for play in &mut plays {
            if play.id.is_some() {
                continue;
            }
            let found = play
                .p
                .as_ref()
                .and_then(|p| resolver.resolve(&p.to_string_lossy()));
            if found.is_some() {
                play.id = found;
                healed.history = true;
            }
        }
        if healed.history {
            store.write_history(plays)?;
        }
    }

    let settings = store.load_settings()?;
    let found: Vec<TrackId> = settings
        .favorites
        .iter()
        .filter_map(|p| resolver.resolve(&p.to_string_lossy()))
        .filter(|id| !settings.favorite_ids.contains(id))
        .collect();
    if !found.is_empty() {
        store.update_settings(|s| {
            for id in found {
                if !s.favorite_ids.contains(&id) {
                    s.favorite_ids.push(id);
                }
            }
        })?;
        healed.favorites = true;
    }
    Ok(healed)
}

/// The one-time migration: back up the path-keyed stores, give version 1
/// playlists their `ids`, then heal history and favorites.
pub fn migrate_to_ids(store: &Store, tracks: &[Track]) -> io::Result<Healed> {
    let resolver = PathResolver::new(tracks);
    let mut converted = false;
    {
        let _lock = write_lock();
        for name in ["playlists", "history"] {
            let source = store.dir.join(format!("{name}.json"));
            let backup = store.dir.join(format!("{name}.pre-ids.bak.json"));
            if source.exists() && !backup.exists() {
                copy_atomic(&source, &backup)?;
            }
        }
        let mut playlists = store.read_playlists()?;
        for pl in &mut playlists {
            if pl.ids.is_none() {
                let ids = pl.paths.iter().map(|p| match resolver.resolve(p) {
                    Some(id) => PlRef::Id(id),
                    None => PlRef::legacy(p.clone()),
                });
                pl.ids = Some(ids.collect());
                converted = true;
            }
        }
        if converted {
            store.write_playlists(playlists)?;
        }
    }
    let mut healed = heal_legacy_refs(store, tracks)?;
    healed.playlists |= converted;
    Ok(healed)
}

// ---- Import from the Electron app -----------------------------------------

/// The files the Electron app keeps that the native app reads.
/// `library-cache.json` is deliberately not one of them.
const DATA_FILES: [&str; 5] = [
    "playlists.json",
    "history.json",
    "track-ids.json",
    "ghost-tracks.json",
    "settings.json",
];
const DATA_DIRS: [&str; 2] = ["artcache", "playlist-covers"];
/// Present while a copy is under way, so an interrupted one is finished.
const PENDING: &str = "electron-import.pending";

/// Copies the Electron folder's data into a native folder that has none yet.
/// Only reads from `electron_dir` and never replaces a file in `native_dir`.
/// Call it before anything opens a [`Store`] for writing. Returns whether it
/// copied.
pub fn import_electron_data(electron_dir: &Path, native_dir: &Path) -> io::Result<bool> {
    if !electron_dir.is_dir() {
        return Ok(false);
    }
    if is_inside(native_dir, electron_dir)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the native data folder is inside the Electron one",
        ));
    }
    let pending = native_dir.join(PENDING);
    let fresh = DATA_FILES
        .iter()
        .all(|f| native_dir.join(f).symlink_metadata().is_err());
    let has_data = DATA_FILES
        .iter()
        .chain(&DATA_DIRS)
        .any(|f| electron_dir.join(f).exists());
    if !has_data || !(fresh || pending.exists()) {
        return Ok(false);
    }

    fs::create_dir_all(native_dir)?;
    write_atomic(&pending, b"")?;
    for dir in DATA_DIRS {
        copy_dir(&electron_dir.join(dir), &native_dir.join(dir))?;
    }
    for file in DATA_FILES {
        let (from, to) = (electron_dir.join(file), native_dir.join(file));
        if from.is_file() && to.symlink_metadata().is_err() {
            if file == "playlists.json" {
                write_atomic(&to, &moved_covers(fs::read(&from)?, native_dir))?;
            } else {
                copy_atomic(&from, &to)?;
            }
        }
    }
    fs::remove_file(&pending)?;
    Ok(true)
}

/// Points each `coverPath` at the copied cover, so the native app never touches
/// the Electron folder. Anything unexpected is copied unchanged.
fn moved_covers(bytes: Vec<u8>, native_dir: &Path) -> Vec<u8> {
    let Ok(mut doc) = serde_json::from_slice::<Value>(&bytes) else {
        return bytes;
    };
    let covers = native_dir.join("playlist-covers");
    let mut changed = false;
    let playlists = doc.get_mut("playlists").and_then(Value::as_array_mut);
    for pl in playlists.into_iter().flatten() {
        let Some(cover) = pl.get_mut("coverPath") else {
            continue;
        };
        let old = cover.as_str().map(Path::new);
        let name = old
            .filter(|p| p.parent().is_some_and(|d| d.ends_with("playlist-covers")))
            .and_then(Path::file_name);
        if let Some(new) = name.map(|n| covers.join(n)).filter(|p| p.is_file()) {
            *cover = Value::String(new.to_string_lossy().into_owned());
            changed = true;
        }
    }
    if changed && let Ok(out) = serde_json::to_vec_pretty(&doc) {
        return out;
    }
    bytes
}

/// Whether `path`, or its nearest existing ancestor, is `dir` or lies under it.
fn is_inside(path: &Path, dir: &Path) -> io::Result<bool> {
    let target = fs::metadata(dir)?;
    let mut existing = std::path::absolute(path)?;
    while !existing.exists() && existing.pop() {}
    Ok(fs::canonicalize(&existing)?
        .ancestors()
        .any(|a| fs::metadata(a).is_ok_and(|m| m.dev() == target.dev() && m.ino() == target.ino())))
}

fn copy_atomic(from: &Path, to: &Path) -> io::Result<()> {
    write_atomic(to, &fs::read(from)?)
}

/// Copies regular files and folders that are not already there.
fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else if kind.is_file() && dest.symlink_metadata().is_err() {
            copy_atomic(&entry.path(), &dest)?;
        }
    }
    Ok(())
}
