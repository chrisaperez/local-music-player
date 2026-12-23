use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{Library, TrackId};

/// Sent to the player thread by the UI and by the media keys and Dock menu.
#[derive(Clone, Debug)]
pub enum PlayerCmd {
    /// Replace the context with `ids` and play `ids[start]`.
    PlayList {
        ids: Vec<TrackId>,
        start: usize,
    },
    Toggle,
    Play,
    Pause,
    Next,
    Prev,
    /// Absolute position in seconds.
    Seek(f64),
    /// Relative seek in seconds, negative goes back.
    SeekBy(f64),
    /// Linear gain, 0..=1. See [`crate::volume`] for the slider curve.
    SetVolume(f32),
    SetShuffle(bool),
    CycleRepeat,
    /// For restoring the saved setting at startup.
    SetRepeat(Repeat),
    SetAutoplay(bool),
    SetNormalization(bool),
    AddToQueue(Vec<TrackId>),
    PlayNext(Vec<TrackId>),
    /// Index into the user queue.
    RemoveFromQueue(usize),
    ClearQueue,
    MoveQueue {
        from: Slot,
        to: Slot,
    },
    JumpTo(Slot),
    /// A new scan result. Queued tracks follow their id; vanished ones drop.
    LibraryChanged(Arc<Library>),
    /// Record the current play, stop, and end the player thread.
    Shutdown,
}

/// A position in one of the three visible queue sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    User(usize),
    UpNext(usize),
    Auto(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    /// off -> all -> one -> off
    pub fn cycled(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// What the UI draws. Published by the player thread.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub current: Option<TrackId>,
    pub playing: bool,
    /// Seconds.
    pub position: f64,
    /// Seconds, 0 when nothing is loaded.
    pub duration: f64,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub autoplay: bool,
    pub normalization: bool,
    /// Linear gain.
    pub volume: f32,
    pub user_queue: Vec<TrackId>,
    pub up_next: Vec<TrackId>,
    pub auto_next: Vec<TrackId>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            current: None,
            playing: false,
            position: 0.0,
            duration: 0.0,
            shuffle: false,
            repeat: Repeat::Off,
            autoplay: true,
            normalization: false,
            volume: 1.0,
            user_queue: Vec::new(),
            up_next: Vec::new(),
            auto_next: Vec::new(),
        }
    }
}

/// Things that happen once, which a snapshot cannot express.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerEvent {
    /// Show a toast; the player has already moved on.
    TrackFailed { id: TrackId, message: String },
}
