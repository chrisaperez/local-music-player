//! Small audio files made in code, for tests.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::Path;

/// A 16-bit PCM WAV holding a slow ramp, so every frame is recognisable.
pub fn write_wav(path: &Path, rate: u32, channels: u16, seconds: f64) {
    let frames = (f64::from(rate) * seconds) as u32;
    let data_len = frames * u32::from(channels) * 2;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + data_len).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(channels.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * u32::from(channels) * 2).to_le_bytes());
    bytes.extend((channels * 2).to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend(data_len.to_le_bytes());
    for frame in 0..frames {
        for _ in 0..channels {
            bytes.extend(((frame % 20_000) as i16).to_le_bytes());
        }
    }
    std::fs::write(path, bytes).unwrap();
}

/// The start of an MP3: an ID3 tag and one silent frame, with or without an
/// `Info` header in it.
pub fn write_mp3(path: &Path, info_header: bool) {
    let mut bytes = b"ID3\x04\x00\x00\x00\x00\x00\x08".to_vec();
    bytes.extend([0; 8]);
    let mut frame = vec![0; 417];
    frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
    if info_header {
        frame[36..40].copy_from_slice(b"Info");
    }
    bytes.extend(frame);
    std::fs::write(path, bytes).unwrap();
}

/// An Ogg page with its CRC (polynomial 0x04c11db7, unreflected).
fn ogg_page(flags: u8, granule: u64, seq: u32, packet: &[u8]) -> Vec<u8> {
    let mut page = b"OggS\0".to_vec();
    page.push(flags);
    page.extend(granule.to_le_bytes());
    page.extend(1u32.to_le_bytes());
    page.extend(seq.to_le_bytes());
    page.extend([0; 4]);
    page.extend([1, packet.len() as u8]);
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

/// Fifty 20 ms frames of silent mono Opus with the usual pre-skip of 312.
pub fn write_opus(path: &Path) {
    let mut head = b"OpusHead".to_vec();
    head.extend([1, 1]);
    head.extend(312u16.to_le_bytes());
    head.extend(48_000u32.to_le_bytes());
    head.extend([0, 0, 0]);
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
    std::fs::write(path, file).unwrap();
}

/// Silent variable-bit-rate MP3 with no header: 40 frames at 320 kbit/s, then
/// 200 at 64 kbit/s.
pub fn write_vbr_mp3(path: &Path) {
    let mut bytes = Vec::new();
    for (count, rate_byte, size) in [(40, 0xe0, 1044), (200, 0x50, 208)] {
        for _ in 0..count {
            let mut frame = vec![0; size];
            frame[..4].copy_from_slice(&[0xff, 0xfb, rate_byte, 0x00]);
            bytes.extend(frame);
        }
    }
    std::fs::write(path, bytes).unwrap();
}

/// Counts allocations and frees per thread, to prove the callback makes none.
struct CountingAllocator;

thread_local! {
    static HEAP_CALLS: Cell<u64> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        HEAP_CALLS.set(HEAP_CALLS.get() + 1);
        // SAFETY: the caller's contract is passed straight on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        HEAP_CALLS.set(HEAP_CALLS.get() + 1);
        // SAFETY: as above.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Allocations and frees made by this thread so far.
pub fn heap_calls() -> u64 {
    HEAP_CALLS.get()
}
