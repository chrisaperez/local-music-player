//! Symphonia decoding to stereo `f32` at the file's own rate, with Opus through
//! the libopus adapter.
//!
//! Four things in symphonia 0.6.1 are worked around here:
//! - Opus timestamps and lengths include the pre-skip, which the decoder has
//!   already removed from the audio;
//! - the MP4 reader cannot seek once it has reached the end of the file, so the
//!   file is reopened first;
//! - a cut-off MP3 (and some other files) just ends early with no error, so the
//!   decoded length is compared with the length the file declares;
//! - an MP3 with no header gets a guessed length, and the reader trims away all
//!   audio past it, so the frames are counted instead and the trim is undone.

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use mp_core::AudioError;
use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};
use symphonia_adapter_libopus::OpusDecoder;

/// Decoding starts this far before a seek target, so that codecs with memory
/// between packets (Opus, MP3) have settled by the time audio is kept.
const PREROLL_S: f64 = 0.3;
/// This many undecodable packets in a row means the file is broken.
const MAX_BAD_PACKETS: u32 = 64;

static CODECS: LazyLock<CodecRegistry> = LazyLock::new(|| {
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder::<OpusDecoder>();
    codecs
});

/// What one call of [`Source::next`] produced.
pub enum Step {
    /// Audio is in the output buffer (which may be empty), at this sample rate.
    Audio(u32),
    /// The file played out.
    End,
    /// The file cannot be played further.
    Failed(String),
}

struct Opened {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: TimeBase,
    /// Opus pre-skip in seconds: how far timestamps run ahead of the audio.
    lead: Option<f64>,
    duration: Option<f64>,
}

pub struct Source {
    path: PathBuf,
    opened: Opened,
    /// Whether `duration` comes from the file rather than from a guess.
    length_declared: bool,
    /// Set once the reader has ended or errored: reopen before seeking.
    exhausted: bool,
    skip_until: Option<f64>,
    /// Media time just past the last decoded frame.
    end_time: f64,
    has_decoded: bool,
    bad_packets: u32,
    decoded: Vec<f32>,
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn seconds(time_base: TimeBase, ticks: i64) -> f64 {
    ticks as f64 * f64::from(time_base.numer.get()) / f64::from(time_base.denom.get())
}

fn open_error(path: &Path, error: &std::io::Error) -> AudioError {
    if error.kind() == ErrorKind::NotFound {
        AudioError::NotFound(path.to_path_buf())
    } else {
        AudioError::Io(error.to_string())
    }
}

fn open(path: &Path) -> Result<Opened, AudioError> {
    let ext = extension(path);
    if ext == "wma" {
        return Err(AudioError::Unsupported(ext));
    }
    let file = File::open(path).map_err(|e| open_error(path, &e))?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(&ext);
    let format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| AudioError::Decode(e.to_string()))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| AudioError::Decode("no audio track".into()))?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| AudioError::Decode("no audio track".into()))?;
    let decoder = CODECS
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| AudioError::Unsupported(format!("{ext}: {e}")))?;
    let time_base = track
        .time_base
        .ok_or_else(|| AudioError::Decode("no time base".into()))?;
    let lead = (params.codec == CODEC_ID_OPUS)
        .then(|| seconds(time_base, i64::from(track.delay.unwrap_or(0))));
    let duration = track
        .duration
        .map(|d| seconds(time_base, d.get() as i64))
        .or_else(|| Some(track.num_frames? as f64 / f64::from(params.sample_rate?)))
        .map(|d| d - lead.unwrap_or(0.0))
        .filter(|d| *d > 0.0);
    Ok(Opened {
        track_id: track.id,
        format,
        decoder,
        time_base,
        lead,
        duration,
    })
}

/// Symphonia guesses the length of an MP3 with no Xing, Info or VBRI header
/// from its first few frames, which is far off for variable bit rates.
fn mp3_declares_length(path: &Path) -> bool {
    let read = || -> std::io::Result<bool> {
        let mut file = File::open(path)?;
        let mut head = [0; 10];
        file.read_exact(&mut head)?;
        let mut start = 0;
        if &head[..3] == b"ID3" {
            let size = head[6..10]
                .iter()
                .fold(0u64, |n, &b| n << 7 | u64::from(b & 0x7f));
            start = 10 + size + if head[5] & 0x10 != 0 { 10 } else { 0 };
        }
        file.seek(SeekFrom::Start(start))?;
        let mut first = Vec::new();
        file.take(4096).read_to_end(&mut first)?;
        // The header sits inside the first frame, after any padding.
        let frame = first.iter().position(|&b| b == 0xff).unwrap_or(0);
        Ok(first[frame..]
            .windows(4)
            .take(64)
            .any(|w| w == b"Xing" || w == b"Info" || w == b"VBRI"))
    };
    read().unwrap_or(false)
}

/// The true length of an MP3, from walking all its frame headers.
fn count_length(path: &Path) -> Option<f64> {
    let mut opened = open(path).ok()?;
    let mut ticks = 0;
    while let Ok(Some(packet)) = opened.format.next_packet() {
        // The duration stays whole even where the reader marks a trim.
        ticks += packet.dur.get();
    }
    (ticks > 0).then(|| seconds(opened.time_base, ticks as i64))
}

/// Turns a panic inside a third-party demuxer or decoder into an error.
fn guarded<T>(work: impl FnOnce() -> T) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|_| "the decoder crashed on this file".into())
}

impl Source {
    pub fn open(path: &Path) -> Result<Self, AudioError> {
        let mut opened = guarded(|| open(path)).map_err(AudioError::Decode)??;
        let length_declared = extension(path) != "mp3" || mp3_declares_length(path);
        if !length_declared {
            let counted = guarded(|| count_length(path)).map_err(AudioError::Decode)?;
            opened.duration = counted.or(opened.duration);
        }
        Ok(Self {
            path: path.to_path_buf(),
            opened,
            length_declared,
            exhausted: false,
            skip_until: None,
            end_time: 0.0,
            has_decoded: false,
            bad_packets: 0,
            decoded: Vec::new(),
        })
    }

    /// Length in seconds, if the file says or it can be worked out.
    pub fn duration(&self) -> Option<f64> {
        self.opened.duration
    }

    /// Whether any audio has come out of this file.
    pub fn has_decoded(&self) -> bool {
        self.has_decoded
    }

    /// Makes the next audio from [`next`](Self::next) start at `target` seconds.
    pub fn seek(&mut self, target: f64) -> Result<(), String> {
        guarded(|| self.seek_inner(target))?
    }

    fn reopen(&mut self) -> Result<(), String> {
        let duration = self.opened.duration;
        self.opened = open(&self.path).map_err(|e| e.to_string())?;
        self.opened.duration = duration;
        self.exhausted = false;
        Ok(())
    }

    fn seek_inner(&mut self, target: f64) -> Result<(), String> {
        if self.exhausted {
            self.reopen()?;
        }
        let from = Time::try_from_secs_f64((target - PREROLL_S).max(0.0))
            .ok_or_else(|| "seek out of range".to_string())?;
        let to = SeekTo::Time {
            time: from,
            track_id: Some(self.opened.track_id),
        };
        match self.opened.format.seek(SeekMode::Accurate, to) {
            Ok(_) => self.opened.decoder.reset(),
            // Unseekable or cut short: decode from the start up to the target.
            Err(_) => self.reopen()?,
        }
        self.skip_until = Some(target);
        self.end_time = 0.0;
        self.bad_packets = 0;
        Ok(())
    }

    /// Decodes the next packet into `out` as interleaved stereo.
    pub fn next(&mut self, out: &mut Vec<f32>) -> Step {
        out.clear();
        guarded(|| self.next_inner(out)).unwrap_or_else(Step::Failed)
    }

    /// The reader stopped, cleanly (`error` is `None`) or not.
    fn finished(&mut self, error: Option<Error>) -> Step {
        self.exhausted = true;
        if !self.has_decoded {
            return Step::Failed(match error {
                Some(e) => e.to_string(),
                None => "no audio in this file".into(),
            });
        }
        // `None` when the length is unknown or only guessed.
        let short_by = self
            .opened
            .duration
            .filter(|_| self.length_declared)
            .map(|d| d - self.end_time.max(self.skip_until.unwrap_or(0.0)));
        let cut_short = short_by.map(|s| s > (self.opened.duration.unwrap_or(0.0) * 0.01).max(1.0));
        match (cut_short, error) {
            (Some(true), _) => Step::Failed("the file is cut short".into()),
            // All the declared audio is there; trailing junk does not matter.
            (Some(false), _) | (None, None) => Step::End,
            (None, Some(e)) => Step::Failed(e.to_string()),
        }
    }

    fn next_inner(&mut self, out: &mut Vec<f32>) -> Step {
        if self.exhausted {
            return Step::End;
        }
        let mut packet = loop {
            match self.opened.format.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.opened.track_id => break packet,
                Ok(Some(_)) => {}
                Ok(None) => return self.finished(None),
                Err(error) => return self.finished(Some(error)),
            }
        };
        if !self.length_declared {
            packet.trim_end = Default::default();
        }
        let time_base = self.opened.time_base;
        let mut start = seconds(time_base, packet.pts.get())
            + seconds(time_base, packet.trim_start.get() as i64);
        let length = seconds(time_base, packet.dur.get() as i64);
        let buffer = match self.opened.decoder.decode(&packet) {
            Ok(buffer) => buffer,
            Err(Error::DecodeError(why)) => {
                self.bad_packets += 1;
                if self.bad_packets > MAX_BAD_PACKETS {
                    self.exhausted = true;
                    return Step::Failed(format!("cannot decode: {why}"));
                }
                return Step::Audio(0);
            }
            Err(error) => return self.finished(Some(error)),
        };
        self.bad_packets = 0;
        let rate = buffer.spec().rate();
        let channels = buffer.spec().channels().count();
        let frames = buffer.frames();
        if frames == 0 || rate == 0 || channels == 0 {
            return Step::Audio(0);
        }
        buffer.copy_to_vec_interleaved(&mut self.decoded);
        if let Some(lead) = self.opened.lead {
            // A new decoder cuts the pre-skip from its first packet itself.
            start += (length - frames as f64 / f64::from(rate)).max(0.0) - lead;
        }
        self.has_decoded = true;
        self.end_time = start + frames as f64 / f64::from(rate);

        let mut first = 0;
        if let Some(target) = self.skip_until {
            first = ((target - start) * f64::from(rate)).round().max(0.0) as usize;
            if first >= frames {
                return Step::Audio(0);
            }
            self.skip_until = None;
        }
        to_stereo(&self.decoded[first * channels..], channels, out);
        Step::Audio(rate)
    }
}

/// The result of decoding a whole file without playing it.
#[derive(Debug)]
pub struct DecodeCheck {
    /// Length the file declares or allows to be guessed, in seconds.
    pub declared: Option<f64>,
    /// Where the decoded audio stopped, in seconds.
    pub decoded: f64,
    /// False for an MP3 with no header, whose length was counted or guessed.
    pub length_declared: bool,
    /// Why the engine would report `Failed`; `None` means `Ended`.
    pub failed: Option<String>,
}

/// Decodes `path` to the end the way the engine does, with no audio device.
pub fn decode_check(path: &Path) -> Result<DecodeCheck, AudioError> {
    let mut source = Source::open(path)?;
    let mut out = Vec::new();
    let failed = loop {
        match source.next(&mut out) {
            Step::Audio(_) => {}
            Step::End => break None,
            Step::Failed(why) => break Some(why),
        }
    };
    Ok(DecodeCheck {
        declared: source.duration(),
        decoded: source.end_time,
        length_declared: source.length_declared,
        failed,
    })
}

/// Mono is doubled. Surround is folded down assuming the usual WAV order
/// (left, right, centre, LFE, then left and right surrounds).
fn to_stereo(input: &[f32], channels: usize, out: &mut Vec<f32>) {
    match channels {
        1 => out.extend(input.iter().flat_map(|&s| [s, s])),
        2 => out.extend_from_slice(input),
        _ => {
            const SIDE: f32 = std::f32::consts::FRAC_1_SQRT_2;
            for frame in input.chunks_exact(channels) {
                let (mut left, mut right) = (frame[0], frame[1]);
                for (i, &sample) in frame.iter().enumerate().skip(2) {
                    let centre = channels != 4 && i == 2;
                    let lfe = channels >= 6 && i == 3;
                    if lfe {
                        continue;
                    }
                    if centre {
                        left += SIDE * sample;
                        right += SIDE * sample;
                    } else if i % 2 == usize::from(channels == 5) {
                        left += SIDE * sample;
                    } else {
                        right += SIDE * sample;
                    }
                }
                out.push(left.clamp(-1.0, 1.0));
                out.push(right.clamp(-1.0, 1.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{write_mp3, write_opus, write_vbr_mp3, write_wav};

    /// Decodes to the end. Returns the samples and the failure, if any.
    fn drain(source: &mut Source) -> (Vec<f32>, Option<String>) {
        let (mut all, mut out) = (Vec::new(), Vec::new());
        loop {
            match source.next(&mut out) {
                Step::Audio(_) => all.extend_from_slice(&out),
                Step::End => return (all, None),
                Step::Failed(why) => return (all, Some(why)),
            }
        }
    }

    #[test]
    fn decodes_and_seeks_to_the_exact_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ramp.wav");
        write_wav(&path, 8_000, 2, 3.0);
        let mut source = Source::open(&path).unwrap();
        assert_eq!(source.duration(), Some(3.0));
        let (all, failed) = drain(&mut source);
        assert_eq!((all.len(), failed), (48_000, None));
        // Seeking after the end, and backwards, lands on the same samples.
        for target in [2.0, 0.5] {
            source.seek(target).unwrap();
            let (rest, failed) = drain(&mut source);
            assert_eq!(failed, None);
            assert_eq!(rest, all[(target * 8_000.0) as usize * 2..]);
        }
    }

    #[test]
    fn opus_length_and_seek_leave_out_the_pre_skip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.opus");
        write_opus(&path);
        let mut source = Source::open(&path).unwrap();
        let frames = 48_000 - 312;
        assert_eq!(source.duration(), Some(f64::from(frames) / 48_000.0));
        let (all, failed) = drain(&mut source);
        assert_eq!((all.len(), failed), (frames as usize * 2, None));
        source.seek(0.5).unwrap();
        assert_eq!(drain(&mut source).0.len(), (frames as usize - 24_000) * 2);
    }

    /// Symphonia guesses this file at a third of its length.
    #[test]
    fn a_headerless_vbr_mp3_plays_to_its_real_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vbr.mp3");
        write_vbr_mp3(&path);
        let mut source = Source::open(&path).unwrap();
        let frames = 240 * 1152;
        assert_eq!(source.duration(), Some(f64::from(frames) / 44_100.0));
        let (all, failed) = drain(&mut source);
        assert_eq!((all.len(), failed), (frames as usize * 2, None));
        // Past the guess, and after the reader has been reopened.
        source.seek(5.0).unwrap();
        let (rest, failed) = drain(&mut source);
        assert_eq!(failed, None);
        assert_eq!(rest.len(), (frames as usize - 5 * 44_100) * 2);
        assert_eq!(source.duration(), Some(f64::from(frames) / 44_100.0));
    }

    #[test]
    fn a_cut_off_file_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cut.wav");
        write_wav(&path, 8_000, 1, 6.0);
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(file.metadata().unwrap().len() / 2).unwrap();
        let mut source = Source::open(&path).unwrap();
        let (all, failed) = drain(&mut source);
        assert!(!all.is_empty());
        assert!(failed.is_some(), "a half file must not look finished");
        // Seeking past the cut fails too, without panicking.
        source.seek(4.0).unwrap();
        assert!(drain(&mut source).1.is_some());
    }

    #[test]
    fn bad_input_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none.flac");
        assert!(matches!(
            Source::open(&missing),
            Err(AudioError::NotFound(_))
        ));
        let wma = dir.path().join("song.WMA");
        assert_eq!(
            Source::open(&wma).err(),
            Some(AudioError::Unsupported("wma".into()))
        );
        for (name, bytes) in [("empty.flac", Vec::new()), ("junk.mp3", vec![7; 5_000])] {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            assert!(matches!(Source::open(&path), Err(AudioError::Decode(_))));
        }
    }

    #[test]
    fn knows_whether_an_mp3_declares_its_length() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp3");
        write_mp3(&path, false);
        assert!(!mp3_declares_length(&path));
        write_mp3(&path, true);
        assert!(mp3_declares_length(&path));
    }
}
