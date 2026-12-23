//! Moving duplicate files to the Trash and recording ghosts.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use mp_core::store::{Ghost, Store};
use mp_core::{Duplicate, Track};
use trash::macos::{DeleteMethod, TrashContextExtMacos};

use crate::{index, scan};

/// Moves one file to the macOS Trash, without scripting the Finder.
pub fn system_trash(path: &Path) -> io::Result<()> {
    let mut context = trash::TrashContext::new();
    context.set_delete_method(DeleteMethod::NsFileManager);
    context.delete(path).map_err(io::Error::other)
}

/// The copy is still the file the scan saw, and the kept file is another,
/// existing file.
fn safe(d: &Duplicate) -> bool {
    let (Ok(copy), Ok(kept)) = (
        fs::symlink_metadata(&d.path),
        fs::symlink_metadata(&d.linked_to),
    ) else {
        return false;
    };
    copy.is_file()
        && kept.is_file()
        // One file under two names: a record pointing at itself, two spellings
        // on a case-insensitive disk, or a hard link.
        && (copy.dev(), copy.ino()) != (kept.dev(), kept.ino())
        && copy.len() == d.size
}

/// Trashes each copy whose kept file exists, using `trash` (never a delete).
/// Returns the paths that were trashed; the others were left alone.
///
/// Each record survives as a ghost. The ghost is written first, so a failure
/// never loses it; the next scan drops the ghost of a file that stayed.
pub fn trash_duplicates(
    data_dir: &Path,
    duplicates: &[Duplicate],
    trash: &dyn Fn(&Path) -> io::Result<()>,
) -> io::Result<Vec<PathBuf>> {
    let _lock = scan::lock();
    let store = Store::open(data_dir.to_path_buf())?;
    let library = index::load(data_dir);
    let cache = index::load_cache(data_dir);

    let eligible: Vec<&Duplicate> = duplicates.iter().filter(|d| safe(d)).collect();
    let ghosts = eligible
        .iter()
        .map(|d| {
            let fallback = Track {
                path: d.path.clone(),
                title: d.title.clone(),
                artist: d.artist.clone(),
                size: d.size,
                ..Track::default()
            };
            let known = library.as_ref().and_then(|l| l.get_by_path(&d.path));
            let art_fp = cache.get(&d.path).and_then(|e| e.tags.art_fp.clone());
            Ghost::from_track(known.unwrap_or(&fallback), d.linked_to.clone(), art_fp)
        })
        .collect();
    store.record_ghosts(ghosts)?;

    let mut trashed = Vec::new();
    // Files that now are the only copy of something trashed.
    let mut keep: HashSet<&Path> = HashSet::new();
    for d in eligible {
        // Checked again: an earlier step may have removed the kept file.
        if !keep.contains(d.path.as_path()) && safe(d) && trash(&d.path).is_ok() {
            keep.insert(&d.linked_to);
            trashed.push(d.path.clone());
        }
    }
    Ok(trashed)
}
