use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Persistent, path-independent track id: `t_…`.
pub type TrackId = String;

/// One record in the library. Missing tags are already filled in by the scan
/// (cleaned file name, "Unknown Artist", "Unknown Album").
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: TrackId,
    pub path: PathBuf,
    /// Duplicate or ghost: stream this file instead of `path`.
    pub source_path: Option<PathBuf>,
    /// The record's own file was trashed as a duplicate.
    pub ghost: bool,
    /// Milliseconds since the Unix epoch.
    pub added_at: f64,
    pub size: u64,
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub track: Option<u32>,
    pub disc: Option<u32>,
    pub year: Option<i32>,
    /// The raw genre text, multiple values joined with ", ".
    pub genre: String,
    /// Canonical genre ids.
    pub genres: Vec<String>,
    /// Whole seconds, 0 when unknown.
    pub duration: u32,
    pub art_path: Option<PathBuf>,
}

impl Track {
    /// The file that is actually played.
    pub fn stream_path(&self) -> &Path {
        self.source_path.as_deref().unwrap_or(&self.path)
    }
}

/// A redundant physical file, and the larger copy that is kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Duplicate {
    pub path: PathBuf,
    pub size: u64,
    pub linked_to: PathBuf,
    pub title: String,
    pub artist: String,
}

/// An immutable scan result, shared between threads as `Arc<Library>`.
///
/// Build it with [`Library::new`]. Never change `tracks` afterwards, or the
/// indexes go stale; build a new `Library` instead.
#[derive(Clone, Debug, Default)]
pub struct Library {
    pub tracks: Vec<Track>,
    pub duplicates: Vec<Duplicate>,
    by_id: HashMap<TrackId, usize>,
    by_path: HashMap<PathBuf, usize>,
}

impl Library {
    /// If an id or path repeats, the last record wins.
    pub fn new(tracks: Vec<Track>, duplicates: Vec<Duplicate>) -> Self {
        let by_id = tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.clone(), i))
            .collect();
        let by_path = tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.path.clone(), i))
            .collect();
        Self {
            tracks,
            duplicates,
            by_id,
            by_path,
        }
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// Position of a track in `tracks`.
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    pub fn get(&self, id: &str) -> Option<&Track> {
        self.index_of(id).and_then(|i| self.tracks.get(i))
    }

    /// Looks up by the record's own `path`, not its `source_path`.
    pub fn get_by_path(&self, path: &Path) -> Option<&Track> {
        self.by_path.get(path).and_then(|&i| self.tracks.get(i))
    }

    /// A stored reference that is either an id or a legacy path.
    pub fn resolve(&self, reference: &str) -> Option<&Track> {
        self.get(reference)
            .or_else(|| self.get_by_path(Path::new(reference)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, path: &str) -> Track {
        Track {
            id: id.into(),
            path: path.into(),
            ..Track::default()
        }
    }

    #[test]
    fn resolves_by_id_then_path() {
        let lib = Library::new(vec![track("t_a", "/m/a"), track("t_b", "/m/b")], vec![]);
        assert_eq!(lib.resolve("t_b").map(|t| t.id.as_str()), Some("t_b"));
        assert_eq!(lib.resolve("/m/a").map(|t| t.id.as_str()), Some("t_a"));
        assert!(lib.resolve("/m/c").is_none());
        assert_eq!(lib.index_of("t_b"), Some(1));
    }

    #[test]
    fn stream_path_prefers_the_source() {
        let mut t = track("t_a", "/m/a");
        assert_eq!(t.stream_path(), Path::new("/m/a"));
        t.source_path = Some("/m/big".into());
        assert_eq!(t.stream_path(), Path::new("/m/big"));
    }
}
