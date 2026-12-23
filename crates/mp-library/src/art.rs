//! Cover extraction and cache. File names match
//! the original Electron app's, so a copied `artcache/` is reused.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

const IMAGE_EXTS: [&str; 6] = ["jpg", "jpeg", "png", "webp", "gif", "bmp"];
const ART_EXTS: [&str; 4] = ["jpg", "png", "webp", "gif"];

pub(crate) fn sha1_hex(bytes: &[u8]) -> String {
    Sha1::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Changes whenever the image bytes do.
pub fn fingerprint(data: &[u8]) -> String {
    let mut hex = sha1_hex(data);
    hex.truncate(8);
    hex
}

fn base(album_key: &str) -> String {
    let mut hex = sha1_hex(album_key.as_bytes());
    hex.truncate(16);
    hex
}

/// The album key art is filed under: album artist and album joined by NUL.
pub fn album_key(album_artist: &str, album: &str) -> String {
    format!("{album_artist}\0{album}")
}

fn cache_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("artcache")
}

fn ext_for(mime: &str) -> &'static str {
    if mime.contains("png") {
        "png"
    } else if mime.contains("webp") {
        "webp"
    } else if mime.contains("gif") {
        "gif"
    } else {
        "jpg"
    }
}

/// Writes an embedded picture to the cache unless it is already there. With
/// `prune`, a newly written file removes the album's other variants.
pub fn save_embedded(
    data_dir: &Path,
    album_key: &str,
    data: &[u8],
    mime: &str,
    prune: bool,
) -> io::Result<PathBuf> {
    let dir = cache_dir(data_dir);
    fs::create_dir_all(&dir)?;
    let base = base(album_key);
    let name = format!("{base}-{}.{}", fingerprint(data), ext_for(mime));
    let file = dir.join(&name);
    if file.is_file() {
        return Ok(file);
    }
    write_atomic(&file, data)?;
    if prune {
        for entry in fs::read_dir(&dir)?.flatten() {
            let other = entry.file_name();
            let other = other.to_string_lossy();
            let ext = other.rsplit('.').next().unwrap_or("");
            if *other != name && other.starts_with(&base) && ART_EXTS.contains(&ext) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(file)
}

/// Cached art for this album and this exact image.
pub fn cached_path(data_dir: &Path, album_key: &str, fp: &str) -> Option<PathBuf> {
    let dir = cache_dir(data_dir);
    let base = base(album_key);
    ART_EXTS
        .iter()
        .map(|ext| dir.join(format!("{base}-{fp}.{ext}")))
        .find(|f| f.is_file())
}

/// A cover image in the track's folder (cover/folder/front/album, else any).
pub fn find_folder_image(dir: &Path) -> Option<PathBuf> {
    let mut images: Vec<String> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| {
            Path::new(name)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| IMAGE_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
        })
        .collect();
    // Node lists a folder in byte order.
    images.sort();
    let preferred = images.iter().find(|name| {
        let lower = name.to_lowercase();
        ["cover", "folder", "front", "album"]
            .iter()
            .any(|word| lower.contains(word))
    });
    preferred.or_else(|| images.first()).map(|n| dir.join(n))
}

/// Writes through a temporary file that no other thread shares.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes)
        .and_then(|()| fs::rename(&tmp, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
}
