//! Proves the decoding and resampling crates build and work together. Makes no
//! sound and needs no audio device.

use std::io::Cursor;

use rubato::audioadapter_buffers::owned::InterleavedOwned;
use rubato::{Fft, FixedSync, Resampler};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia_adapter_libopus::OpusDecoder;

/// Ogg pages with the Ogg CRC (polynomial 0x04c11db7, unreflected).
fn ogg_page(flags: u8, granule: u64, seq: u32, packet: &[u8]) -> Vec<u8> {
    assert!(packet.len() < 255, "one segment is enough here");
    let mut page = b"OggS\0".to_vec();
    page.push(flags);
    page.extend(granule.to_le_bytes());
    page.extend(1u32.to_le_bytes()); // stream serial
    page.extend(seq.to_le_bytes());
    page.extend([0; 4]); // checksum, filled below
    page.push(1);
    page.push(packet.len() as u8);
    page.extend(packet);
    let mut crc = 0u32;
    for &byte in &page {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            let high = crc & 0x8000_0000 != 0;
            crc <<= 1;
            if high {
                crc ^= 0x04c1_1db7;
            }
        }
    }
    page[22..26].copy_from_slice(&crc.to_le_bytes());
    page
}

/// One second of silence as Ogg Opus: 50 frames of 20 ms.
fn silent_opus() -> Vec<u8> {
    let mut head = b"OpusHead".to_vec();
    head.extend([1, 1]); // version, mono
    head.extend(0u16.to_le_bytes()); // pre-skip
    head.extend(48_000u32.to_le_bytes());
    head.extend([0, 0, 0]); // gain, mapping family
    let mut tags = b"OpusTags".to_vec();
    tags.extend(2u32.to_le_bytes());
    tags.extend(b"mp");
    tags.extend(0u32.to_le_bytes());

    let mut file = ogg_page(2, 0, 0, &head);
    file.extend(ogg_page(0, 0, 1, &tags));
    for i in 0..50u32 {
        let flags = if i == 49 { 4 } else { 0 };
        let granule = u64::from(960 * (i + 1));
        file.extend(ogg_page(flags, granule, i + 2, &[0xF8, 0xFF, 0xFE]));
    }
    file
}

#[test]
fn probes_and_decodes_opus() {
    let mut codecs = CodecRegistry::new();
    symphonia::default::register_enabled_codecs(&mut codecs);
    codecs.register_audio_decoder::<OpusDecoder>();

    let source = MediaSourceStream::new(Box::new(Cursor::new(silent_opus())), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            source,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .expect("recognised as Ogg");
    let track = format
        .default_track(TrackType::Audio)
        .expect("an audio track");
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .expect("audio parameters");
    let mut decoder = codecs
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .expect("libopus is registered");

    let mut frames = 0;
    while let Some(packet) = format.next_packet().expect("readable") {
        if packet.track_id == track_id {
            frames += decoder.decode(&packet).expect("decodes").frames();
        }
    }
    assert_eq!(frames, 48_000);
}

#[test]
fn resamples_44k1_to_48k() {
    let input = InterleavedOwned::<f32>::new(0.0, 2, 44_100);
    let mut resampler =
        Fft::<f32>::new(44_100, 48_000, 1024, 2, FixedSync::Both).expect("supported ratio");
    let len = resampler.process_all_needed_output_len(44_100);
    let mut output = InterleavedOwned::<f32>::new(0.0, 2, len);
    let (consumed, produced) = resampler
        .process_all_into_buffer(&input, &mut output, 44_100, None)
        .expect("resamples");
    assert_eq!(consumed, 44_100);
    assert!(produced >= 48_000);
}
