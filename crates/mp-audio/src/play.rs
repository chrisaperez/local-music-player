//! Headless playback of one file, for the `--play` developer switch.

use std::path::Path;
use std::time::{Duration, Instant};

use mp_core::{AudioError, AudioEvent, AudioOutput};

use crate::Engine;

pub struct PlayOptions {
    /// Longest time to play for.
    pub seconds: f64,
    /// Position to jump to before playing.
    pub seek: Option<f64>,
    /// Linear gain, 0..=1.
    pub volume: f32,
    pub normalize: bool,
}

impl Default for PlayOptions {
    fn default() -> Self {
        Self {
            seconds: 5.0,
            seek: None,
            volume: 0.05,
            normalize: false,
        }
    }
}

#[derive(Debug)]
pub struct PlayReport {
    pub duration: Option<f64>,
    /// Position when playback stopped.
    pub position: f64,
    /// Time from starting until the position first moved.
    pub started_after: Option<Duration>,
    /// `Ended` or `Failed`, if the file got that far.
    pub outcome: Option<AudioEvent>,
}

/// Plays `path` until it ends, fails or the time is up.
pub fn play_file(path: &Path, options: &PlayOptions) -> Result<PlayReport, AudioError> {
    let mut engine = Engine::new()?;
    engine.set_volume(options.volume);
    engine.set_normalization(options.normalize);
    let events = engine.events();
    engine.load(path, false)?;
    if let Some(seek) = options.seek {
        engine.seek(seek);
    }
    let from = engine.position();
    let start = Instant::now();
    engine.play();

    let limit = Duration::from_secs_f64(options.seconds.max(0.0));
    let mut started_after = None;
    let mut outcome = None;
    while start.elapsed() < limit && outcome.is_none() {
        if started_after.is_none() && engine.position() > from {
            started_after = Some(start.elapsed());
        }
        if let Ok(event) = events.recv_timeout(Duration::from_millis(2))
            && event != AudioEvent::DeviceChanged
        {
            outcome = Some(event);
        }
    }
    let report = PlayReport {
        duration: engine.duration(),
        position: engine.position(),
        started_after,
        outcome,
    };
    engine.pause();
    std::thread::sleep(Duration::from_millis(80));
    Ok(report)
}
