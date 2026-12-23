//! The volume normalizer: a compressor with the parameters of the Electron
//! app's `DynamicsCompressorNode`, including the make-up gain the browser adds.
//!
//! The static curve and make-up gain follow Chromium's compressor. The envelope
//! is a plain attack/release follower, simpler than the browser's.
//!
//! [`Compressor::process`] runs in the audio callback: all memory is allocated
//! in [`Compressor::new`].

const THRESHOLD_DB: f32 = -24.0;
const KNEE_DB: f32 = 30.0;
const RATIO: f32 = 12.0;
const ATTACK_S: f32 = 0.003;
const RELEASE_S: f32 = 0.25;
/// How far the signal is held back so the gain can fall before a peak arrives.
pub const LOOKAHEAD_S: f64 = 0.006;
/// Time taken to fade the effect in or out when it is toggled.
const TOGGLE_S: f32 = 0.02;

fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn lin_to_db(lin: f32) -> f32 {
    20.0 * lin.log10()
}

/// Input level to output level, both linear.
#[derive(Clone, Copy)]
struct Curve {
    threshold: f32,
    k: f32,
    knee_end: f32,
    knee_end_in_db: f32,
    knee_end_out_db: f32,
}

impl Curve {
    fn new() -> Self {
        let threshold = db_to_lin(THRESHOLD_DB);
        let knee_end = db_to_lin(THRESHOLD_DB + KNEE_DB);
        let knee = |x: f32, k: f32| threshold + (1.0 - (-k * (x - threshold)).exp()) / k;

        // Find the knee sharpness whose slope (in dB) at the knee's end is 1/ratio.
        let (mut low, mut high, mut k) = (0.1f32, 10_000.0f32, 5.0f32);
        let (x, x2) = (knee_end, knee_end * 1.001);
        for _ in 0..15 {
            let slope =
                (lin_to_db(knee(x2, k)) - lin_to_db(knee(x, k))) / (lin_to_db(x2) - lin_to_db(x));
            if slope < 1.0 / RATIO {
                high = k;
            } else {
                low = k;
            }
            k = (low * high).sqrt();
        }

        Self {
            threshold,
            k,
            knee_end,
            knee_end_in_db: THRESHOLD_DB + KNEE_DB,
            knee_end_out_db: lin_to_db(knee(knee_end, k)),
        }
    }

    fn apply(&self, x: f32) -> f32 {
        if x < self.threshold {
            x
        } else if x < self.knee_end {
            self.threshold + (1.0 - (-self.k * (x - self.threshold)).exp()) / self.k
        } else {
            let over = lin_to_db(x) - self.knee_end_in_db;
            db_to_lin(self.knee_end_out_db + over / RATIO)
        }
    }

    fn makeup(&self) -> f32 {
        (1.0 / self.apply(1.0)).powf(0.6)
    }
}

pub struct Compressor {
    curve: Curve,
    makeup: f32,
    attack: f32,
    release: f32,
    envelope: f32,
    /// 0 is bypass, 1 is fully on.
    mix: f32,
    mix_step: f32,
    channels: usize,
    delay: Vec<f32>,
    at: usize,
}

impl Compressor {
    pub fn new(sample_rate: u32, channels: usize, on: bool) -> Self {
        let rate = sample_rate as f32;
        let curve = Curve::new();
        let frames = ((LOOKAHEAD_S * f64::from(sample_rate)) as usize).max(1);
        Self {
            curve,
            makeup: curve.makeup(),
            attack: 1.0 - (-1.0 / (ATTACK_S * rate)).exp(),
            release: 1.0 - (-1.0 / (RELEASE_S * rate)).exp(),
            envelope: 1.0,
            mix: if on { 1.0 } else { 0.0 },
            mix_step: 1.0 / (TOGGLE_S * rate),
            channels,
            delay: vec![0.0; frames * channels],
            at: 0,
        }
    }

    /// Forgets the delayed audio, for a seek or a new file.
    pub fn reset(&mut self) {
        self.delay.fill(0.0);
        self.envelope = 1.0;
    }

    /// Processes interleaved frames in place. The delay applies even when off,
    /// so toggling never skips or repeats audio.
    pub fn process(&mut self, data: &mut [f32], on: bool) {
        let target_mix = if on { 1.0 } else { 0.0 };
        for frame in data.chunks_exact_mut(self.channels) {
            let peak = frame.iter().fold(0.0f32, |p, s| p.max(s.abs()));
            let wanted = if peak > self.curve.threshold {
                self.curve.apply(peak) / peak
            } else {
                1.0
            };
            let speed = if wanted < self.envelope {
                self.attack
            } else {
                self.release
            };
            self.envelope += (wanted - self.envelope) * speed;
            self.mix += (target_mix - self.mix).clamp(-self.mix_step, self.mix_step);
            let gain = 1.0 + self.mix * (self.envelope * self.makeup - 1.0);

            let held = &mut self.delay[self.at..self.at + self.channels];
            for (sample, slot) in frame.iter_mut().zip(held) {
                let delayed = std::mem::replace(slot, *sample);
                *sample = (delayed * gain).clamp(-1.0, 1.0);
            }
            self.at = (self.at + self.channels) % self.delay.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Peak output level of a steady sine at `level`, after the envelope settles.
    fn settled_peak(level: f32, on: bool) -> f32 {
        let mut compressor = Compressor::new(48_000, 1, on);
        let mut data: Vec<f32> = (0..96_000)
            .map(|i| level * (i as f32 * std::f32::consts::TAU * 440.0 / 48_000.0).sin())
            .collect();
        compressor.process(&mut data, on);
        data[48_000..].iter().fold(0.0, |p, s| p.max(s.abs()))
    }

    #[test]
    fn off_is_an_exact_delayed_copy() {
        let mut compressor = Compressor::new(48_000, 2, false);
        let input: Vec<f32> = (0..2_000).map(|i| (i % 100) as f32 / 101.0).collect();
        let mut data = input.clone();
        compressor.process(&mut data, false);
        let delay = 288 * 2;
        assert!(data[..delay].iter().all(|&s| s == 0.0));
        assert_eq!(data[delay..], input[..input.len() - delay]);
    }

    #[test]
    fn narrows_the_gap_between_loud_and_quiet() {
        let (loud, quiet) = (settled_peak(0.9, true), settled_peak(0.02, true));
        // The static curve gives 0.0305 and 0.728; release ripple adds a little.
        assert!(
            (quiet - 0.0305).abs() < 0.001,
            "lifted by make-up gain: {quiet}"
        );
        assert!((0.72..0.76).contains(&loud), "turned down: {loud}");
        assert!(
            (settled_peak(0.5, false) - 0.5).abs() < 1e-3,
            "off is unity"
        );
    }

    #[test]
    fn curve_is_continuous_and_rising() {
        let curve = Curve::new();
        let mut last = 0.0;
        for i in 1..=2_000 {
            let out = curve.apply(i as f32 / 1_000.0);
            assert!(out > last && out - last < 0.0011, "at {i}: {last} -> {out}");
            last = out;
        }
        let makeup_db = lin_to_db(curve.makeup());
        assert!((3.0..15.0).contains(&makeup_db), "make-up {makeup_db} dB");
    }
}
