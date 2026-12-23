//! Move to the Trash, never delete.

use std::io;
use std::path::Path;

use ::trash::TrashContext;
use ::trash::macos::{DeleteMethod, TrashContextExtMacos};

/// Moves a file or folder to the Trash. A symlink is trashed itself, not its
/// target. Fails, leaving the file in place, if the volume has no Trash.
pub fn move_to_trash(path: &Path) -> io::Result<()> {
    // Reports a missing file as `NotFound`.
    path.symlink_metadata()?;
    let mut context = TrashContext::default();
    // The crate's default drives Finder by AppleScript, which asks the user for
    // permission to control it. This is the call Electron's `trashItem` makes.
    context.set_delete_method(DeleteMethod::NsFileManager);
    context.delete(path).map_err(io::Error::other)
}
