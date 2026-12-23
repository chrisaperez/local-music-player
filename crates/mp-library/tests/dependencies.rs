//! Proves the crates chosen for the library build and work on this platform.

use std::io::Cursor;

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use mp_core::Track;
use rayon::prelude::*;
use sha1::{Digest, Sha1};

/// A tenth of a second of 8 kHz mono silence.
fn wav() -> Vec<u8> {
    let data = [0u8; 1600];
    let mut file = b"RIFF".to_vec();
    file.extend((36 + data.len() as u32).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend(1u16.to_le_bytes()); // PCM
    file.extend(1u16.to_le_bytes()); // mono
    file.extend(8_000u32.to_le_bytes());
    file.extend(16_000u32.to_le_bytes());
    file.extend(2u16.to_le_bytes());
    file.extend(16u16.to_le_bytes());
    file.extend(b"data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    file
}

#[test]
fn lofty_reads_properties() {
    let file = Probe::new(Cursor::new(wav()))
        .guess_file_type()
        .expect("readable")
        .read()
        .expect("a wav file");
    assert_eq!(file.properties().duration().as_millis(), 100);
    assert!(file.primary_tag().is_none());
}

#[test]
fn image_resizes_and_encodes() {
    let cover = image::RgbImage::new(500, 500);
    let small = image::imageops::thumbnail(&cover, 76, 76);
    let mut out = Cursor::new(Vec::new());
    small
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .expect("encodes");
    let back = image::load_from_memory(out.get_ref()).expect("decodes");
    assert_eq!(back.width(), 76);
}

#[test]
fn sha1_names_art_like_node() {
    let hex: String = Sha1::digest(b"abc")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(&hex[..16], "a9993e364706816a");
}

#[test]
fn postcard_round_trips_tracks_in_parallel() {
    let tracks: Vec<Track> = (0..100u32)
        .into_par_iter()
        .map(|i| Track {
            id: format!("t_{i}"),
            duration: i,
            year: Some(-1),
            ..Track::default()
        })
        .collect();
    let bytes = postcard::to_stdvec(&tracks).expect("serialises");
    let back: Vec<Track> = postcard::from_bytes(&bytes).expect("deserialises");
    assert_eq!(back, tracks);
}
