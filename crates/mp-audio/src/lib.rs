//! The audio engine: symphonia decoding, rubato resampling and cpal output.
//!
//! [`Engine`] is a handle. A thread of its own decodes into a lock-free ring
//! that the audio callback reads.

mod decode;
mod engine;
mod normalizer;
mod output;
mod play;
mod resample;
mod ring;
#[cfg(test)]
mod testing;

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crossbeam_channel::{Sender, bounded, unbounded};
use mp_core::channel::Receiver;
use mp_core::{AudioError, AudioEvent, AudioOutput};

use crate::decode::Source;
use crate::engine::{Command, Status, Worker, lock};
use crate::ring::Controls;

pub use crate::decode::{DecodeCheck, decode_check};
pub use crate::play::{PlayOptions, PlayReport, play_file};

/// The real [`AudioOutput`].
pub struct Engine {
    commands: Sender<Command>,
    events: Receiver<AudioEvent>,
    controls: Arc<Controls>,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
}

fn stopped() -> AudioError {
    AudioError::Device("the audio engine has stopped".into())
}

impl Engine {
    /// Starts the engine, silent until something is loaded. The output device
    /// is opened on the engine's thread, so this does not wait for it: it takes
    /// tens of milliseconds and the window should not. A `load` or `seek` sent
    /// meanwhile waits its turn, and `load` reports a device that will not open.
    pub fn new() -> Result<Self, AudioError> {
        let (commands, command_receiver) = unbounded();
        let (event_sender, events) = unbounded();
        let controls = Arc::new(Controls::new());
        let status = Arc::new(Mutex::new(Status::default()));

        let worker = (
            command_receiver,
            commands.clone(),
            event_sender,
            events.clone(),
            controls.clone(),
            status.clone(),
        );
        let thread = std::thread::Builder::new()
            .name("mp-audio".into())
            .spawn(move || {
                let (receiver, sender, event_sender, events, controls, status) = worker;
                Worker::new(receiver, sender, event_sender, events, controls, status).run();
            })
            .map_err(|e| AudioError::Device(e.to_string()))?;

        Ok(Self {
            commands,
            events,
            controls,
            status,
            thread: Some(thread),
        })
    }

    fn send(&self, command: Command) {
        // Fails only if the engine thread is gone, and then there is no audio.
        let _ = self.commands.send(command);
    }
}

impl AudioOutput for Engine {
    fn load(&mut self, path: &Path, autoplay: bool) -> Result<(), AudioError> {
        match Source::open(path) {
            Ok(source) => {
                let (done, result) = bounded(1);
                self.send(Command::Load {
                    source: Box::new(source),
                    autoplay,
                    done,
                });
                result.recv().map_err(|_| stopped())?
            }
            Err(error) => {
                let (done, unloaded) = bounded(1);
                self.send(Command::Unload { done });
                let _ = unloaded.recv();
                Err(error)
            }
        }
    }

    fn play(&mut self) {
        self.send(Command::Play);
    }

    fn pause(&mut self) {
        self.send(Command::Pause);
    }

    fn seek(&mut self, seconds: f64) {
        // Waits, so that `position` is right as soon as this returns.
        let (done, seeked) = bounded(1);
        self.send(Command::Seek { seconds, done });
        let _ = seeked.recv();
    }

    fn set_volume(&mut self, gain: f32) {
        self.controls.set_volume(gain);
    }

    fn set_normalization(&mut self, on: bool) {
        self.controls.normalize.store(on, Ordering::Relaxed);
    }

    fn position(&self) -> f64 {
        lock(&self.status).position()
    }

    fn duration(&self) -> Option<f64> {
        lock(&self.status).duration()
    }

    fn events(&self) -> Receiver<AudioEvent> {
        self.events.clone()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::thread::sleep;
    use std::time::Duration;

    use super::*;

    /// Sends what cpal would on a device change, without changing any setting.
    #[test]
    #[ignore = "needs an audio device"]
    fn rebuilding_the_stream_keeps_position_and_playback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        testing::write_wav(&path, 44_100, 2, 10.0);
        let mut engine = Engine::new().unwrap();
        engine.set_volume(0.0);
        let events = engine.events();
        engine.load(&path, true).unwrap();
        sleep(Duration::from_millis(500));

        for command in [Command::DeviceChanged, Command::DeviceLost] {
            let before = engine.position();
            engine.send(command);
            sleep(Duration::from_millis(500));
            let moved = engine.position() - before;
            assert!((0.3..0.55).contains(&moved), "moved {moved}");
        }
        assert_eq!(events.try_recv(), Ok(AudioEvent::DeviceChanged));
        assert!(events.try_recv().is_err());

        engine.pause();
        sleep(Duration::from_millis(100));
        let held = engine.position();
        engine.send(Command::DeviceChanged);
        sleep(Duration::from_millis(300));
        assert!((engine.position() - held).abs() < 0.001);
    }
}
