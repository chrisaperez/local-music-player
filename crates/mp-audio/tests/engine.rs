//! The engine against the real output device, at volume 0 so nothing is heard.
//! Needs a device, so ignored by default:
//! `cargo test -p mp-audio --test engine -- --ignored`

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use mp_audio::Engine;
use mp_core::{AudioError, AudioEvent, AudioOutput};

/// A silent 16-bit mono WAV.
fn wav(path: &Path, rate: u32, seconds: u32) -> PathBuf {
    let data = rate * seconds * 2;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + data).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend([1, 0, 1, 0]);
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2).to_le_bytes());
    bytes.extend([2, 0, 16, 0]);
    bytes.extend(b"data");
    bytes.extend(data.to_le_bytes());
    bytes.resize(bytes.len() + data as usize, 0);
    std::fs::write(path, bytes).unwrap();
    path.to_path_buf()
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
#[ignore = "needs an audio device"]
fn transport_position_and_events() {
    let dir = tempfile::tempdir().unwrap();
    let long = wav(&dir.path().join("long.wav"), 44_100, 10);
    let short = wav(&dir.path().join("short.wav"), 96_000, 1);

    let mut engine = Engine::new().unwrap();
    engine.set_volume(0.0);
    let events = engine.events();

    // Loaded but not playing: nothing moves.
    engine.load(&long, false).unwrap();
    assert_eq!(engine.duration(), Some(10.0));
    sleep(ms(300));
    assert_eq!(engine.position(), 0.0);

    // Position follows the clock.
    engine.play();
    sleep(ms(1_000));
    let at = engine.position();
    assert!((0.8..1.05).contains(&at), "after 1 s: {at}");

    // Pause holds the position.
    engine.pause();
    sleep(ms(100));
    let held = engine.position();
    sleep(ms(400));
    assert_eq!(engine.position(), held);

    // Seek is reported at once, paused or playing, and carries on from there.
    engine.seek(7.0);
    assert_eq!(engine.position(), 7.0);
    engine.play();
    sleep(ms(500));
    let at = engine.position();
    assert!((7.35..7.55).contains(&at), "0.5 s after seek: {at}");
    for target in [2.0, 9.0, 0.5, 4.0] {
        engine.seek(target);
        assert_eq!(engine.position(), target);
    }
    sleep(ms(200));
    assert!((4.0..4.25).contains(&engine.position()));
    assert!(events.try_recv().is_err());

    // Playing to the end raises one `Ended`; play then starts over.
    engine.load(&short, true).unwrap();
    let started = Instant::now();
    assert_eq!(events.recv_timeout(ms(3_000)), Ok(AudioEvent::Ended));
    assert!((ms(900)..ms(1_300)).contains(&started.elapsed()));
    assert!(engine.position() > 0.98);
    assert!(events.recv_timeout(ms(300)).is_err());
    engine.play();
    sleep(ms(300));
    assert!(engine.position() < 0.5);

    // Seeking to the end ends the track, but only once it is playing.
    engine.load(&long, false).unwrap();
    engine.seek(99.0);
    assert!(events.recv_timeout(ms(300)).is_err());
    engine.play();
    assert_eq!(events.recv_timeout(ms(1_000)), Ok(AudioEvent::Ended));

    // A new load drops an `Ended` that was not yet received.
    engine.load(&short, true).unwrap();
    sleep(ms(1_400));
    assert_eq!(events.len(), 1);
    engine.load(&long, true).unwrap();
    assert!(events.recv_timeout(ms(300)).is_err());

    // A failed load leaves nothing loaded.
    let missing = dir.path().join("gone.flac");
    assert!(matches!(
        engine.load(&missing, true),
        Err(AudioError::NotFound(_))
    ));
    assert_eq!(engine.duration(), None);
    assert_eq!(engine.position(), 0.0);
    engine.play();
    sleep(ms(200));
    assert_eq!(engine.position(), 0.0);

    // A file cut in half fails once what is there has played.
    let cut = wav(&dir.path().join("cut.wav"), 48_000, 4);
    let file = std::fs::OpenOptions::new().write(true).open(&cut).unwrap();
    file.set_len(48_000 * 2).unwrap();
    engine.load(&cut, true).unwrap();
    let event = events.recv_timeout(ms(3_000));
    assert!(matches!(event, Ok(AudioEvent::Failed(_))), "{event:?}");
}
