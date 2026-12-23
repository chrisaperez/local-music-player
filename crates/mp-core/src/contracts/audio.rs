use std::fmt;
use std::path::{Path, PathBuf};

use crossbeam_channel::Receiver;

/// What the player needs from an audio engine. All times are in seconds.
///
/// One thread (the player's) owns the output and reads its events.
pub trait AudioOutput: Send {
    /// Replaces whatever is loaded. Before returning, it discards events of the
    /// previous file that were not yet received, so a late `Ended` can never
    /// skip the new track. An error means nothing is loaded. Failures found
    /// later arrive as [`AudioEvent::Failed`].
    fn load(&mut self, path: &Path, autoplay: bool) -> Result<(), AudioError>;
    fn play(&mut self);
    fn pause(&mut self);
    fn seek(&mut self, seconds: f64);
    /// Linear gain, 0..=1.
    fn set_volume(&mut self, gain: f32);
    fn set_normalization(&mut self, on: bool);
    fn position(&self) -> f64;
    fn duration(&self) -> Option<f64>;
    /// Every call returns a handle on the same queue of events.
    fn events(&self) -> Receiver<AudioEvent>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioEvent {
    /// The loaded file played to its end.
    Ended,
    /// The loaded file cannot be played further.
    Failed(String),
    /// Output moved to another device. Playback carries on.
    DeviceChanged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioError {
    NotFound(PathBuf),
    /// For example wma. The text names the format.
    Unsupported(String),
    Io(String),
    Decode(String),
    Device(String),
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(path) => write!(f, "file not found: {}", path.display()),
            Self::Unsupported(what) => write!(f, "unsupported format: {what}"),
            Self::Io(why) => write!(f, "cannot read file: {why}"),
            Self::Decode(why) => write!(f, "cannot decode file: {why}"),
            Self::Device(why) => write!(f, "audio device error: {why}"),
        }
    }
}

impl std::error::Error for AudioError {}
