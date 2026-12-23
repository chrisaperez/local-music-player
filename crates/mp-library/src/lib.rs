//! The music library on disk: scan, native index, cover art and thumbnails,
//! tags, duplicates and ghosts.
//!
//! Nothing here may run on the UI thread except [`thumbs::thumbnail_path`],
//! which is pure.
//!
//! # How to call it
//!
//! At launch, show the saved index, then scan in the background and swap in
//! what arrives:
//!
//! ```no_run
//! use mp_library::{index, scan};
//! # let (root, data_dir) = (std::path::PathBuf::new(), std::path::PathBuf::new());
//! // On a loader thread: a few milliseconds. `None` on the first ever launch.
//! let saved = index::load(&data_dir);
//! // `artist_aliases` and `imported_paths` come from settings.json.
//! let events = scan::spawn(scan::ScanOptions::new(root, data_dir.clone()));
//! for event in events {
//!     match event {
//!         // Only when there was no index: rows so far. No duplicates or ghosts
//!         // yet, but the ids are final.
//!         scan::ScanEvent::Partial(library) => { /* show, send LibraryChanged */ }
//!         // The full result, already saved as the new index. Reload every
//!         // store that `healed` flags.
//!         scan::ScanEvent::Done { library, healed, warnings } => {}
//!         // Nothing changed on disk. Keep what is shown.
//!         scan::ScanEvent::Failed(message) => {}
//!     }
//! }
//! ```
//!
//! The channel is closed after `Done` or `Failed`. Scans, imports and trashing
//! take one lock, so a second call waits for the first.
//!
//! Pass the data folder as an absolute path, spelled the same way every time:
//! art paths and thumbnail names are derived from it.
//!
//! # Memory
//!
//! A first scan reads every cover. macOS's allocator keeps those large freed
//! blocks resident (about 400 MB after a 4,600 track scan) unless the process
//! *starts* with `MallocLargeCache=0` (then under 50 MB). The app should set it
//! in its `Info.plist` (`LSEnvironment`) or re-exec itself with it.
//!
//! # Art
//!
//! [`Track::art_path`](mp_core::Track) is the full-size cover; never decode it
//! for a list. Use [`thumbs::thumbnail_path`] with [`thumbs::ROW_SIZE`] (76) or
//! [`thumbs::CARD_SIZE`] (336). The JPEG is written before the track is
//! published; if it is missing (undecodable cover) show the placeholder. A
//! folder image can change without changing its path, so drop cached textures
//! when a new library arrives. For a playlist cover call [`thumbs::ensure`]
//! off the UI thread first.
//!
//! # Other operations (all off the UI thread)
//!
//! * Drag and drop: [`scan::import_paths`], then [`scan::merge`] into the
//!   current library, and add the dropped paths to `importedPaths`.
//! * Tag editor: [`tags::read_tags`], [`tags::write_tags`], then scan again.
//! * Duplicates: [`duplicates::trash_duplicates`] with
//!   [`duplicates::system_trash`] after the user confirms, then scan again.

pub mod art;
pub mod duplicates;
mod genres;
mod guard;
pub mod index;
mod raw;
pub mod scan;
pub mod tags;
pub mod thumbs;
