//! 76 px and 336 px square thumbnails, written at scan time.

use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, PoisonError};

use image::ImageReader;
use image::codecs::jpeg::JpegEncoder;

use crate::art::{sha1_hex, write_atomic};

pub const ROW_SIZE: u32 = 76;
pub const CARD_SIZE: u32 = 336;

/// Pixels that may be decoded at once: a 4000 px cover takes about 100 MB.
const BUDGET: u64 = 16_000_000;

static DECODING: Mutex<u64> = Mutex::new(0);
static DECODED: Condvar = Condvar::new();

/// A share of [`BUDGET`], given back on drop. An image bigger than all of it
/// is decoded alone.
struct Share(u64);

impl Share {
    fn take(pixels: u64) -> Self {
        let share = pixels.min(BUDGET);
        let mut used = DECODING.lock().unwrap_or_else(PoisonError::into_inner);
        while *used + share > BUDGET {
            used = DECODED.wait(used).unwrap_or_else(PoisonError::into_inner);
        }
        *used += share;
        Self(share)
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        *DECODING.lock().unwrap_or_else(PoisonError::into_inner) -= self.0;
        DECODED.notify_all();
    }
}

/// Where the thumbnail of `art_path` is, or would be. Does not touch the disk.
pub fn thumbnail_path(data_dir: &Path, art_path: &Path, size: u32) -> PathBuf {
    let mut name = sha1_hex(art_path.as_os_str().as_encoded_bytes());
    name.truncate(16);
    data_dir.join("thumbs").join(format!("{name}-{size}.jpg"))
}

/// Both thumbnails exist and are no older than the art.
fn fresh(data_dir: &Path, art_path: &Path) -> bool {
    let modified = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    let Some(art) = modified(art_path) else {
        return false;
    };
    [ROW_SIZE, CARD_SIZE]
        .iter()
        .all(|&s| modified(&thumbnail_path(data_dir, art_path, s)).is_some_and(|t| t >= art))
}

/// Writes whatever thumbnails of `art_path` are missing or stale. Both are
/// center-cropped to a square.
pub fn ensure(data_dir: &Path, art_path: &Path) -> io::Result<()> {
    if fresh(data_dir, art_path) {
        return Ok(());
    }
    let invalid = |e: image::ImageError| io::Error::new(io::ErrorKind::InvalidData, e);
    let open = || ImageReader::open(art_path)?.with_guessed_format();
    let (width, height) = open()?.into_dimensions().map_err(invalid)?;
    let _share = Share::take(u64::from(width) * u64::from(height));
    let art = open()?.decode().map_err(invalid)?;
    let side = art.width().min(art.height());
    // Cropping copies, and most covers are square already.
    let square = if art.width() == art.height() {
        art
    } else {
        art.crop_imm(
            (art.width() - side) / 2,
            (art.height() - side) / 2,
            side,
            side,
        )
    };
    let card = square.thumbnail_exact(CARD_SIZE, CARD_SIZE);
    drop(square);
    let row = card.thumbnail_exact(ROW_SIZE, ROW_SIZE);
    fs::create_dir_all(data_dir.join("thumbs"))?;
    for (image, size) in [(card, CARD_SIZE), (row, ROW_SIZE)] {
        let mut out = Cursor::new(Vec::new());
        image
            .into_rgb8()
            .write_with_encoder(JpegEncoder::new_with_quality(&mut out, 88))
            .map_err(invalid)?;
        write_atomic(&thumbnail_path(data_dir, art_path, size), out.get_ref())?;
    }
    Ok(())
}
