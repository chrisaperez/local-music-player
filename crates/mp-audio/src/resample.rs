//! Streaming rubato resampling of stereo audio to the device rate.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler as _};

/// Frames are stereo everywhere between the decoder and the device mapping.
pub const CHANNELS: usize = 2;
const CHUNK: usize = 1024;

pub struct Resampler {
    pub input_rate: u32,
    pub output_rate: u32,
    /// `None` when the rates match.
    fft: Option<Fft<f32>>,
    pending: Vec<f32>,
    scratch: Vec<f32>,
    /// Output frames still to drop: the filter's delay.
    skip: usize,
    frames_in: u64,
    frames_out: u64,
}

impl Resampler {
    pub fn new(input_rate: u32, output_rate: u32) -> Result<Self, String> {
        let fft = if input_rate == output_rate {
            None
        } else {
            let fft = Fft::new(
                input_rate as usize,
                output_rate as usize,
                CHUNK,
                CHANNELS,
                FixedSync::Input,
            )
            .map_err(|e| format!("cannot resample {input_rate} Hz to {output_rate} Hz: {e}"))?;
            Some(fft)
        };
        let scratch = fft
            .as_ref()
            .map_or(Vec::new(), |f| vec![0.0; f.output_frames_max() * CHANNELS]);
        let skip = fft.as_ref().map_or(0, |f| f.output_delay());
        Ok(Self {
            input_rate,
            output_rate,
            fft,
            pending: Vec::new(),
            scratch,
            skip,
            frames_in: 0,
            frames_out: 0,
        })
    }

    pub fn reset(&mut self) {
        if let Some(fft) = &mut self.fft {
            fft.reset();
            self.skip = fft.output_delay();
        }
        self.pending.clear();
        self.frames_in = 0;
        self.frames_out = 0;
    }

    /// Appends the resampled form of `input` to `out`. Some audio is held back
    /// until more arrives or [`finish`](Self::finish) is called.
    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        self.frames_in += (input.len() / CHANNELS) as u64;
        if self.fft.is_none() {
            out.extend_from_slice(input);
            return Ok(());
        }
        self.pending.extend_from_slice(input);
        let mut used = 0;
        loop {
            let need = self.fft.as_ref().map_or(0, |f| f.input_frames_next()) * CHANNELS;
            if self.pending.len() - used < need {
                break;
            }
            self.chunk(used, None, out)?;
            used += need;
        }
        self.pending.drain(..used);
        Ok(())
    }

    /// Flushes what is held back at the end of a stream.
    pub fn finish(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        let Some(fft) = &self.fft else { return Ok(()) };
        let need = fft.input_frames_next();
        let expected =
            (self.frames_in * u64::from(self.output_rate)).div_ceil(u64::from(self.input_rate));
        let mut left = self.pending.len() / CHANNELS;
        self.pending.resize(need * CHANNELS, 0.0);
        while self.frames_out < expected {
            self.chunk(0, Some(left), out)?;
            left = 0;
        }
        // The last chunk is padded with silence: cut back to the true length.
        let extra = (self.frames_out - expected) as usize * CHANNELS;
        out.truncate(out.len().saturating_sub(extra));
        self.pending.clear();
        Ok(())
    }

    /// Runs one chunk of `pending`, starting at sample `from`.
    fn chunk(
        &mut self,
        from: usize,
        partial_frames: Option<usize>,
        out: &mut Vec<f32>,
    ) -> Result<(), String> {
        let Some(fft) = &mut self.fft else {
            return Ok(());
        };
        let need = fft.input_frames_next();
        let room = self.scratch.len() / CHANNELS;
        let input =
            InterleavedSlice::new(&self.pending[from..from + need * CHANNELS], CHANNELS, need)
                .map_err(|e| e.to_string())?;
        let mut output = InterleavedSlice::new_mut(&mut self.scratch, CHANNELS, room)
            .map_err(|e| e.to_string())?;
        let indexing = Indexing {
            input_offset: 0,
            output_offset: 0,
            partial_len: partial_frames,
            active_channels_mask: None,
        };
        let (_, produced) = fft
            .process_into_buffer(&input, &mut output, Some(&indexing))
            .map_err(|e| e.to_string())?;
        let dropped = self.skip.min(produced);
        self.skip -= dropped;
        out.extend_from_slice(&self.scratch[dropped * CHANNELS..produced * CHANNELS]);
        self.frames_out += (produced - dropped) as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One second of a 1 kHz sine, fed in uneven pieces.
    fn run(from: u32, to: u32) -> Vec<f32> {
        let input: Vec<f32> = (0..from)
            .flat_map(|i| {
                let s = 0.5 * (i as f32 * std::f32::consts::TAU * 1000.0 / from as f32).sin();
                [s, s]
            })
            .collect();
        let mut resampler = Resampler::new(from, to).unwrap();
        let mut out = Vec::new();
        for piece in input.chunks(3_001 * CHANNELS) {
            resampler.push(piece, &mut out).unwrap();
        }
        resampler.finish(&mut out).unwrap();
        out
    }

    #[test]
    fn keeps_length_pitch_level_and_timing() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (96_000, 48_000)] {
            let out = run(from, to);
            assert_eq!(out.len(), to as usize * CHANNELS, "{from} -> {to}");
            for (i, frame) in out.chunks(2).enumerate().skip(200).take(to as usize - 400) {
                let ideal = 0.5 * (i as f32 * std::f32::consts::TAU * 1000.0 / to as f32).sin();
                assert!((frame[0] - ideal).abs() < 0.01, "{from} -> {to} at {i}");
            }
        }
    }
}
