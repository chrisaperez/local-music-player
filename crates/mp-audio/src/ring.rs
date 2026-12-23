//! The path from the engine thread to the audio callback: an `rtrb` ring of
//! interleaved device-rate samples, plus a few atomics.
//!
//! A seek or a new file does not clear the ring from the writing side. It
//! records the current write count in [`Counters::discard_until`] and the
//! callback drops everything older, so stale audio stops within one callback.
//!
//! [`Renderer::render`] is the audio callback. It never locks, allocates, does
//! I/O or logs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::normalizer::Compressor;

/// Seconds of audio the engine keeps queued.
const QUEUED_S: f64 = 0.4;
/// Time taken to fade in or out, so play, pause and volume do not click.
const FADE_S: f32 = 0.008;

/// Settings the callback reads. They outlive any one stream.
pub struct Controls {
    pub playing: AtomicBool,
    pub normalize: AtomicBool,
    volume: AtomicU32,
}

impl Controls {
    pub fn new() -> Self {
        Self {
            playing: AtomicBool::new(false),
            normalize: AtomicBool::new(false),
            volume: AtomicU32::new(1.0f32.to_bits()),
        }
    }

    pub fn set_volume(&self, gain: f32) {
        let gain = if gain.is_finite() { gain } else { 0.0 };
        self.volume
            .store(gain.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }
}

/// Sample counts of one ring, since it was made.
#[derive(Default)]
pub struct Counters {
    /// Taken out by the callback, played or dropped.
    pub read: AtomicU64,
    /// Everything written before this count is stale.
    pub discard_until: AtomicU64,
}

/// The engine thread's end of the ring.
pub struct Feeder {
    producer: rtrb::Producer<f32>,
    pub counters: Arc<Counters>,
    pub written: u64,
    channels: usize,
    target: usize,
}

/// The callback's end of the ring.
pub struct Renderer {
    consumer: rtrb::Consumer<f32>,
    controls: Arc<Controls>,
    counters: Arc<Counters>,
    compressor: Compressor,
    channels: usize,
    read: u64,
    seen_discard: u64,
    gain: f32,
    step: f32,
}

pub fn ring(sample_rate: u32, channels: usize, controls: Arc<Controls>) -> (Feeder, Renderer) {
    let target = (QUEUED_S * f64::from(sample_rate)) as usize * channels;
    // Twice the target, so new audio fits while stale audio is still waiting.
    let (producer, consumer) = rtrb::RingBuffer::new(target * 2);
    let counters = Arc::new(Counters::default());
    let compressor = Compressor::new(
        sample_rate,
        channels,
        controls.normalize.load(Ordering::Relaxed),
    );
    let feeder = Feeder {
        producer,
        counters: counters.clone(),
        written: 0,
        channels,
        target,
    };
    let renderer = Renderer {
        consumer,
        controls,
        counters,
        compressor,
        channels,
        read: 0,
        seen_discard: 0,
        gain: 0.0,
        step: 1.0 / (FADE_S * sample_rate as f32),
    };
    (feeder, renderer)
}

impl Feeder {
    /// Samples that may be pushed now, in whole frames.
    pub fn room(&self) -> usize {
        let oldest_wanted = self
            .counters
            .read
            .load(Ordering::Acquire)
            .max(self.counters.discard_until.load(Ordering::Relaxed));
        let queued = self.written.saturating_sub(oldest_wanted) as usize;
        let room = self
            .target
            .saturating_sub(queued)
            .min(self.producer.slots());
        room - room % self.channels
    }

    /// Pushes as much of `samples` as there is room for and returns how much.
    pub fn push(&mut self, samples: &[f32]) -> usize {
        let count = self.room().min(samples.len());
        let (pushed, _) = self.producer.push_partial_slice(&samples[..count]);
        self.written += pushed.len() as u64;
        pushed.len()
    }

    /// Marks everything queued as stale.
    pub fn discard(&self) {
        self.counters
            .discard_until
            .store(self.written, Ordering::Release);
    }

    /// Whether the callback has taken everything that was written.
    pub fn drained(&self) -> bool {
        self.counters.read.load(Ordering::Acquire) >= self.written
    }
}

impl Renderer {
    pub fn render(&mut self, out: &mut [f32]) {
        let discard = self.counters.discard_until.load(Ordering::Acquire);
        if discard != self.seen_discard {
            self.seen_discard = discard;
            self.compressor.reset();
            self.gain = 0.0;
        }
        if self.read < discard {
            let stale = ((discard - self.read) as usize).min(self.consumer.slots());
            if let Ok(chunk) = self.consumer.read_chunk(stale) {
                chunk.commit_all();
                self.read += stale as u64;
            }
        }

        let playing = self.controls.playing.load(Ordering::Relaxed);
        let mut filled = 0;
        if self.read >= discard && (playing || self.gain > 0.0) {
            let available = out.len().min(self.consumer.slots());
            let available = available - available % self.channels;
            let (taken, _) = self.consumer.pop_partial_slice(&mut out[..available]);
            filled = taken.len();
            self.read += filled as u64;
        }
        out[filled..].fill(0.0);

        self.compressor
            .process(out, self.controls.normalize.load(Ordering::Relaxed));

        let target = if playing { self.controls.volume() } else { 0.0 };
        for frame in out.chunks_exact_mut(self.channels) {
            self.gain += (target - self.gain).clamp(-self.step, self.step);
            for sample in frame {
                *sample *= self.gain;
            }
        }

        self.counters.read.store(self.read, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn playing() -> Arc<Controls> {
        let controls = Arc::new(Controls::new());
        controls.playing.store(true, Ordering::Relaxed);
        controls
    }

    /// Renders `blocks` blocks of 512 stereo frames and returns the last one.
    fn render(renderer: &mut Renderer, blocks: usize) -> Vec<f32> {
        let mut out = vec![9.0; 1024];
        for _ in 0..blocks {
            renderer.render(&mut out);
        }
        out
    }

    #[test]
    fn discard_drops_old_audio_in_one_callback() {
        let (mut feeder, mut renderer) = ring(RATE, 2, playing());
        assert_eq!(feeder.push(&vec![0.25; 100_000]), 38_400);
        assert_eq!(feeder.room(), 0);
        render(&mut renderer, 4);
        feeder.discard();
        assert_eq!(feeder.room(), 38_400, "room for new audio at once");
        feeder.push(&vec![-0.25; 38_400]);
        let out = render(&mut renderer, 1);
        assert!(
            out.iter().all(|&s| s <= 0.0),
            "no old audio after a discard"
        );
        assert_eq!(render(&mut renderer, 1)[1023], -0.25);
        assert!(!feeder.drained());
    }

    #[test]
    fn pause_fades_out_then_holds_the_queue() {
        let controls = playing();
        let (mut feeder, mut renderer) = ring(RATE, 2, controls.clone());
        feeder.push(&vec![0.5; 38_400]);
        render(&mut renderer, 3);
        controls.playing.store(false, Ordering::Relaxed);
        render(&mut renderer, 2);
        let read = feeder.counters.read.load(Ordering::Relaxed);
        assert!(render(&mut renderer, 3).iter().all(|&s| s == 0.0));
        assert_eq!(feeder.counters.read.load(Ordering::Relaxed), read);
    }

    #[test]
    fn volume_and_underrun() {
        let controls = playing();
        controls.set_volume(0.5);
        let (mut feeder, mut renderer) = ring(RATE, 2, controls);
        feeder.push(&[0.5; 4000]);
        assert_eq!(render(&mut renderer, 2)[1023], 0.25);
        assert!(render(&mut renderer, 8).iter().all(|&s| s == 0.0));
        assert!(feeder.drained());
    }

    #[test]
    fn the_callback_never_touches_the_heap() {
        let controls = playing();
        controls.normalize.store(true, Ordering::Relaxed);
        let (mut feeder, mut renderer) = ring(RATE, 2, controls.clone());
        feeder.push(&vec![0.9; 38_400]);
        let mut out = vec![0.0; 1024];
        let before = crate::testing::heap_calls();
        for block in 0..200 {
            if block == 10 {
                feeder.discard();
            }
            if block == 20 {
                controls.playing.store(false, Ordering::Relaxed);
            }
            renderer.render(&mut out);
        }
        assert_eq!(crate::testing::heap_calls(), before);
    }
}
