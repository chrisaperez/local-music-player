//! The engine thread. It owns the stream, the open file and the resampler,
//! keeps the ring topped up and raises every event.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use mp_core::{AudioError, AudioEvent};

use crate::decode::{Source, Step};
use crate::normalizer::LOOKAHEAD_S;
use crate::output::Output;
use crate::resample::{CHANNELS, Resampler};
use crate::ring::{Controls, Counters};

/// How long the stream keeps running after a pause or the end, so the fade and
/// the normalizer's delayed audio get out.
const STOP_AFTER: Duration = Duration::from_millis(60);
const DEVICE_RETRY: Duration = Duration::from_secs(1);

pub enum Command {
    Load {
        source: Box<Source>,
        autoplay: bool,
        done: Sender<Result<(), AudioError>>,
    },
    /// Drop the current file, after a load that failed.
    Unload {
        done: Sender<()>,
    },
    Play,
    Pause,
    Seek {
        seconds: f64,
        done: Sender<()>,
    },
    DeviceChanged,
    DeviceLost,
    Shutdown,
}

/// Where playback is, in a form any thread can turn into seconds.
#[derive(Default)]
pub struct Status {
    /// The ring being played, if a device is open.
    counters: Option<Arc<Counters>>,
    /// Sample count at which the audio starting at `time` was written.
    start: u64,
    time: f64,
    samples_per_second: f64,
    duration: Option<f64>,
}

impl Status {
    pub fn position(&self) -> f64 {
        let played = self.counters.as_ref().map_or(0, |c| {
            c.read.load(Ordering::Acquire).saturating_sub(self.start)
        });
        if played == 0 {
            return self.time;
        }
        // The normalizer holds audio back briefly.
        let heard = (played as f64 / self.samples_per_second - LOOKAHEAD_S).max(0.0);
        let position = self.time + heard;
        self.duration.map_or(position, |d| position.min(d))
    }

    pub fn duration(&self) -> Option<f64> {
        self.duration
    }
}

pub fn lock(status: &Mutex<Status>) -> MutexGuard<'_, Status> {
    status.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The loaded file and how far through it we are.
struct Loaded {
    source: Box<Source>,
    /// Set when there is nothing more to decode: the event still to be raised.
    outcome: Option<AudioEvent>,
    /// The event has been raised.
    finished: bool,
}

pub struct Worker {
    commands: Receiver<Command>,
    command_sender: Sender<Command>,
    events: Sender<AudioEvent>,
    /// A second handle, to discard the previous file's events.
    old_events: Receiver<AudioEvent>,
    controls: Arc<Controls>,
    status: Arc<Mutex<Status>>,
    output: Option<Output>,
    loaded: Option<Loaded>,
    resampler: Option<Resampler>,
    /// Decoded stereo audio at the file's rate.
    decoded: Vec<f32>,
    /// Resampled stereo audio.
    resampled: Vec<f32>,
    /// Audio in the device's layout, waiting for room in the ring.
    pending: Vec<f32>,
    pushed: usize,
    stop_at: Option<Instant>,
    retry_at: Option<Instant>,
}

impl Worker {
    pub fn new(
        commands: Receiver<Command>,
        command_sender: Sender<Command>,
        events: Sender<AudioEvent>,
        old_events: Receiver<AudioEvent>,
        controls: Arc<Controls>,
        status: Arc<Mutex<Status>>,
    ) -> Self {
        // Without a device now, `load` tries again.
        let output = Output::open(controls.clone(), command_sender.clone())
            .map_err(|error| eprintln!("[audio] no output device: {error}"))
            .ok();
        Self {
            commands,
            command_sender,
            events,
            old_events,
            controls,
            status,
            output,
            loaded: None,
            resampler: None,
            decoded: Vec::new(),
            resampled: Vec::new(),
            pending: Vec::new(),
            pushed: 0,
            stop_at: None,
            retry_at: None,
        }
    }

    pub fn run(mut self) {
        loop {
            let command = if self.fill() {
                self.commands.try_recv().ok()
            } else {
                self.commands.recv_timeout(self.nap()).ok()
            };
            match command {
                Some(Command::Shutdown) => return,
                Some(command) => self.handle(command),
                None => {}
            }
            self.report();
            self.housekeeping();
        }
    }

    fn playing(&self) -> bool {
        self.controls.playing.load(Ordering::Relaxed)
    }

    fn nap(&self) -> Duration {
        Duration::from_millis(if self.playing() || self.stop_at.is_some() {
            10
        } else {
            200
        })
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Load {
                source,
                autoplay,
                done,
            } => {
                let result = self.load(source, autoplay);
                let _ = done.send(result);
            }
            Command::Unload { done } => {
                self.unload();
                let _ = done.send(());
            }
            Command::Play => self.play(),
            Command::Pause => self.pause(),
            Command::Seek { seconds, done } => {
                self.seek(seconds);
                let _ = done.send(());
            }
            Command::DeviceChanged => {
                self.reopen_device();
                let _ = self.events.send(AudioEvent::DeviceChanged);
            }
            Command::DeviceLost => self.reopen_device(),
            Command::Shutdown => {}
        }
    }

    fn unload(&mut self) {
        self.controls.playing.store(false, Ordering::Relaxed);
        self.loaded = None;
        self.flush(0.0);
        lock(&self.status).duration = None;
        self.stop_at = Some(Instant::now() + STOP_AFTER);

        // A late `Ended` for the old file must not skip the new one.
        let device_changes = self
            .old_events
            .try_iter()
            .filter(|e| *e == AudioEvent::DeviceChanged)
            .count();
        for _ in 0..device_changes {
            let _ = self.events.send(AudioEvent::DeviceChanged);
        }
    }

    fn load(&mut self, source: Box<Source>, autoplay: bool) -> Result<(), AudioError> {
        self.unload();
        if self.output.is_none() {
            self.output = Some(Output::open(
                self.controls.clone(),
                self.command_sender.clone(),
            )?);
            self.flush(0.0);
        }
        lock(&self.status).duration = source.duration();
        self.loaded = Some(Loaded {
            source,
            outcome: None,
            finished: false,
        });
        if autoplay {
            self.play();
        }
        Ok(())
    }

    fn play(&mut self) {
        let Some(loaded) = &self.loaded else { return };
        // Like a media element: play after the end starts over.
        if loaded.finished {
            if matches!(loaded.outcome, Some(AudioEvent::Failed(_))) {
                return;
            }
            self.seek(0.0);
        }
        self.controls.playing.store(true, Ordering::Relaxed);
        self.stop_at = None;
        if let Some(output) = &self.output
            && output.start().is_err()
        {
            self.reopen_device();
        }
    }

    fn pause(&mut self) {
        self.controls.playing.store(false, Ordering::Relaxed);
        self.stop_at = Some(Instant::now() + STOP_AFTER);
    }

    /// Drops all queued audio; what is queued next starts at `time`.
    fn flush(&mut self, time: f64) {
        self.pending.clear();
        self.pushed = 0;
        if let Some(resampler) = &mut self.resampler {
            resampler.reset();
        }
        let mut status = lock(&self.status);
        status.time = time;
        match &self.output {
            Some(output) => {
                output.feeder.discard();
                status.counters = Some(output.feeder.counters.clone());
                status.start = output.feeder.written;
                status.samples_per_second = f64::from(output.sample_rate) * output.channels as f64;
            }
            None => status.counters = None,
        }
    }

    fn seek(&mut self, seconds: f64) {
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        let mut target = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        loaded.outcome = None;
        loaded.finished = false;
        match loaded.source.duration() {
            // Seeking to the very end ends the track.
            Some(duration) if target >= duration - 0.01 => {
                target = duration;
                loaded.outcome = Some(AudioEvent::Ended);
            }
            _ => {
                if let Err(why) = loaded.source.seek(target) {
                    loaded.outcome = Some(AudioEvent::Failed(why));
                }
            }
        }
        self.flush(target);
    }

    /// Moves to the current default device, keeping the position.
    fn reopen_device(&mut self) {
        let position = lock(&self.status).position();
        self.output = None;
        self.retry_at = None;
        match Output::open(self.controls.clone(), self.command_sender.clone()) {
            Ok(output) => {
                self.output = Some(output);
                let finished = self.loaded.as_ref().is_some_and(|l| l.finished);
                if self.loaded.is_some() && !finished {
                    self.seek(position);
                } else {
                    self.flush(position);
                }
                if self.playing()
                    && let Some(output) = &self.output
                {
                    let _ = output.start();
                }
            }
            Err(_) => {
                self.flush(position);
                self.retry_at = Some(Instant::now() + DEVICE_RETRY);
            }
        }
    }

    /// Queues more audio. Returns true if there is more to do at once.
    fn fill(&mut self) -> bool {
        let (Some(output), Some(loaded)) = (&mut self.output, &mut self.loaded) else {
            return false;
        };
        if self.pushed < self.pending.len() {
            self.pushed += output.feeder.push(&self.pending[self.pushed..]);
            if self.pushed < self.pending.len() {
                return false;
            }
        }
        if loaded.outcome.is_some() || loaded.finished || output.feeder.room() == 0 {
            return false;
        }

        self.pending.clear();
        self.pushed = 0;
        self.resampled.clear();
        let end = match loaded.source.next(&mut self.decoded) {
            Step::Audio(0) => return true,
            Step::Audio(rate) => {
                let stale = self
                    .resampler
                    .as_ref()
                    .is_none_or(|r| r.input_rate != rate || r.output_rate != output.sample_rate);
                if stale {
                    self.resampler = match Resampler::new(rate, output.sample_rate) {
                        Ok(resampler) => Some(resampler),
                        Err(why) => {
                            loaded.outcome = Some(AudioEvent::Failed(why));
                            return false;
                        }
                    };
                }
                if let Some(resampler) = &mut self.resampler
                    && let Err(why) = resampler.push(&self.decoded, &mut self.resampled)
                {
                    loaded.outcome = Some(AudioEvent::Failed(why));
                }
                None
            }
            Step::End => Some(AudioEvent::Ended),
            Step::Failed(why) => Some(AudioEvent::Failed(why)),
        };
        if let Some(event) = end {
            if let Some(resampler) = &mut self.resampler {
                // A failure here only loses the last few milliseconds.
                let _ = resampler.finish(&mut self.resampled);
            }
            loaded.outcome = Some(event);
        }
        to_device(&self.resampled, output.channels, &mut self.pending);
        self.pushed += output.feeder.push(&self.pending);
        self.pushed == self.pending.len() && loaded.outcome.is_none()
    }

    /// Raises `Ended` or `Failed` once the queued audio has been played.
    fn report(&mut self) {
        let playing = self.playing();
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        let Some(outcome) = &loaded.outcome else {
            return;
        };
        if loaded.finished {
            return;
        }
        // A file with no audio at all fails at once, even while paused.
        let hopeless = matches!(outcome, AudioEvent::Failed(_)) && !loaded.source.has_decoded();
        let played_out = playing
            && self.pushed >= self.pending.len()
            && self.output.as_ref().is_some_and(|o| o.feeder.drained());
        if !(hopeless || played_out) {
            return;
        }
        loaded.finished = true;
        let _ = self.events.send(outcome.clone());
        self.pause();
    }

    fn housekeeping(&mut self) {
        let now = Instant::now();
        if self.stop_at.is_some_and(|at| now >= at) {
            self.stop_at = None;
            if let Some(output) = &self.output {
                output.stop();
            }
        }
        if self.retry_at.is_some_and(|at| now >= at) {
            self.reopen_device();
        }
    }
}

/// Lays stereo audio out for a device with `channels` channels.
fn to_device(stereo: &[f32], channels: usize, out: &mut Vec<f32>) {
    match channels {
        CHANNELS => out.extend_from_slice(stereo),
        1 => out.extend(stereo.chunks_exact(CHANNELS).map(|f| (f[0] + f[1]) * 0.5)),
        _ => {
            for frame in stereo.chunks_exact(CHANNELS) {
                out.extend_from_slice(frame);
                out.resize(out.len() + channels - CHANNELS, 0.0);
            }
        }
    }
}
