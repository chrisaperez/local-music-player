//! Listened-time accounting for the current track. Times are in milliseconds.

use std::path::PathBuf;

use mp_core::{Play, Track, TrackId};

pub(crate) struct Listening {
    id: TrackId,
    path: PathBuf,
    started: f64,
    listened: f64,
    /// Set while audio is running.
    since: Option<f64>,
    /// Seconds, 0 when unknown.
    duration: f64,
}

impl Listening {
    /// A new, not yet running, account. `decoded` is the engine's duration,
    /// which beats the tag's.
    pub fn new(track: &Track, decoded: Option<f64>, now: f64) -> Self {
        Self {
            id: track.id.clone(),
            path: track.path.clone(),
            started: now,
            listened: 0.0,
            since: None,
            duration: decoded
                .filter(|d| d.is_finite() && *d > 0.0)
                .unwrap_or(f64::from(track.duration)),
        }
    }

    pub fn resume(&mut self, now: f64) {
        self.since.get_or_insert(now);
    }

    pub fn pause(&mut self, now: f64) {
        if let Some(since) = self.since.take() {
            self.listened += (now - since).max(0.0);
        }
    }

    /// The play to record, if enough of the track was heard: half of it or
    /// 30 s, whichever is less, and at least a second.
    pub fn finish(mut self, now: f64) -> Option<Play> {
        self.pause(now);
        let half = self.duration * 500.0;
        let threshold = if half > 0.0 {
            half.min(30_000.0)
        } else {
            30_000.0
        };
        (self.listened >= threshold && self.listened >= 1000.0).then(|| Play {
            id: Some(self.id),
            p: Some(self.path),
            t: self.started,
            ms: self.listened,
            extra: Default::default(),
        })
    }
}
