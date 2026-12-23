//! The native index, so songs show before any scan, and the scan cache that
//! spares unchanged files a second parse. The Electron app's `library-cache.json` is
//! neither read nor written.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use mp_core::{Duplicate, Library, Track};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::art::write_atomic;
use crate::tags::RawTags;

/// The finished track list.
pub const INDEX_FILE: &str = "library-index.bin";
/// Per file: modification time, size and raw tags.
pub const CACHE_FILE: &str = "scan-cache.bin";

/// Raise when `Track` or `RawTags` changes shape or a file reads differently:
/// old files are then rescanned.
const HEADER: &[u8; 8] = b"MPIX\x03\0\0\0";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct CacheEntry {
    pub mtime_ns: i64,
    pub size: u64,
    pub added_at: f64,
    pub tags: RawTags,
}

pub(crate) type Cache = HashMap<PathBuf, CacheEntry>;

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = fs::read(path).ok()?;
    postcard::from_bytes(bytes.strip_prefix(HEADER.as_slice())?).ok()
}

fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let mut bytes = HEADER.to_vec();
    bytes.extend(
        postcard::to_stdvec(value).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
    );
    write_atomic(path, &bytes)
}

/// `None` when there is no readable index.
pub fn load(data_dir: &Path) -> Option<Library> {
    let (tracks, duplicates): (Vec<Track>, Vec<Duplicate>) = read(&data_dir.join(INDEX_FILE))?;
    Some(Library::new(tracks, duplicates))
}

pub fn save(data_dir: &Path, library: &Library) -> io::Result<()> {
    fs::create_dir_all(data_dir)?;
    write(
        &data_dir.join(INDEX_FILE),
        &(&library.tracks, &library.duplicates),
    )
}

pub(crate) fn load_cache(data_dir: &Path) -> Cache {
    read(&data_dir.join(CACHE_FILE)).unwrap_or_default()
}

pub(crate) fn save_cache(data_dir: &Path, cache: &Cache) -> io::Result<()> {
    write(&data_dir.join(CACHE_FILE), cache)
}
