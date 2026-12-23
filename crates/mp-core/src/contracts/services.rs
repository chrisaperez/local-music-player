//! Small traits the player and the smart features take, so tests can fake
//! time, randomness, history and recommendations.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{Library, Track, TrackId};

/// One entry of `history.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Play {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<TrackId>,
    /// File path at play time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p: Option<PathBuf>,
    /// Start time, milliseconds since the Unix epoch.
    #[serde(default)]
    pub t: f64,
    /// Milliseconds listened.
    #[serde(default)]
    pub ms: f64,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Receives each finished play from the player, on the player thread.
pub trait PlaySink: Send {
    fn record_play(&mut self, play: Play);
}

/// The tracks autoplay must not pick: playing, queued, up next, recent.
///
/// It keeps ids and paths separately because the recommender also counts
/// artists over every entry, as the original app does.
#[derive(Clone, Debug, Default)]
pub struct ExcludeSet {
    pub ids: HashSet<TrackId>,
    /// Record paths and streamed paths.
    pub paths: HashSet<PathBuf>,
}

impl ExcludeSet {
    pub fn insert(&mut self, track: &Track) {
        self.ids.insert(track.id.clone());
        self.paths.insert(track.path.clone());
        self.paths.insert(track.stream_path().to_path_buf());
    }

    /// True for the same record, or another record of the same file.
    pub fn contains(&self, track: &Track) -> bool {
        self.ids.contains(&track.id)
            || self.paths.contains(&track.path)
            || self.paths.contains(track.stream_path())
    }

    pub fn contains_path(&self, path: &Path) -> bool {
        self.paths.contains(path)
    }
}

/// Autoplay's "what comes after `seed`". The
/// implementation brings its own history and artist aliases.
pub trait Recommender: Send {
    fn recommend_next(
        &mut self,
        library: &Library,
        seed: &Track,
        exclude: &ExcludeSet,
    ) -> Option<TrackId>;
}

/// Wall-clock time in milliseconds since the Unix epoch.
pub trait Clock: Send {
    fn now_ms(&self) -> f64;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64)
    }
}

impl<F: Fn() -> f64 + Send> Clock for F {
    fn now_ms(&self) -> f64 {
        self()
    }
}

/// `Math.random()`: uniform in `[0, 1)`.
pub trait Random: Send {
    fn random(&mut self) -> f64;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemRandom;

impl Random for SystemRandom {
    fn random(&mut self) -> f64 {
        rand::random()
    }
}

impl<F: FnMut() -> f64 + Send> Random for F {
    fn random(&mut self) -> f64 {
        self()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclude_set_covers_a_duplicate_and_its_primary() {
        let dup = Track {
            id: "t_d".into(),
            path: "/m/small".into(),
            source_path: Some("/m/big".into()),
            ..Track::default()
        };
        let primary = Track {
            id: "t_p".into(),
            path: "/m/big".into(),
            ..Track::default()
        };
        let mut set = ExcludeSet::default();
        set.insert(&dup);
        assert!(set.contains(&primary));
    }

    #[test]
    fn play_keeps_unknown_fields() {
        let play: Play =
            serde_json::from_str(r#"{"id":"t_a","t":1.5,"ms":9,"x":[1]}"#).expect("valid play");
        let out = serde_json::to_value(&play).expect("serialises");
        assert_eq!(out["x"][0], 1);
        assert!(out.get("p").is_none());
    }
}
