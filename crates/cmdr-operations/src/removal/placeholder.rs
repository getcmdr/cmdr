//! The one way to clear a name held for "Keep both".
//!
//! A ` (N)` pick on a local disk is held by an empty file Cmdr makes there
//! (`unique_name::hold_unique_name`, `transfer/volume/naming.rs`), and whatever lands on the name
//! may need it gone first. By then the file may be somebody else's: another app saved into it, or
//! put its own there.
//!
//! ❗ Two things have to hold, and each is asked by who knows it. **The caller** knows whether
//! Cmdr made a file there at all: the pick says so (`HeldName::held`, `ClaimedName::reserved_on_disk`),
//! and ❌ nothing here may be called for a name that was only probed, which is every server's.
//! **This module** looks right before the removal: only a plain file of exactly 0 bytes goes, and a
//! size nobody can tell isn't 0.

use std::path::Path;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::disk as fs;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeError};

/// Whether the name is clear of Cmdr's own empty file. ❌ On anything but `Yes`, only an act that
/// refuses a taken name may follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub(crate) enum Cleared {
    /// It is, or it was gone already.
    Yes,
    /// What's there isn't Cmdr's empty file, so it stays.
    NotOurs,
    /// The look or the removal got no clear answer, so whatever is there stays.
    CantTell,
}

/// Clears the name at `path` on this computer's disk.
pub(crate) fn clear_locally(path: &Path) -> Cleared {
    let removed = match fs::symlink_metadata(path) {
        Ok(held) if held.is_file() && held.len() == 0 => fs::remove_file(path),
        Ok(_) => return Cleared::NotOurs,
        Err(e) => Err(e),
    };
    match removed {
        Ok(()) => Cleared::Yes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Cleared::Yes,
        Err(e) => {
            log::debug!(target: "copy", "couldn't clear the held name {}: {e}", LogPrivate::file_path(path));
            Cleared::CantTell
        }
    }
}

/// Clears the name at `path` on `volume`.
pub(crate) async fn clear_on_volume(volume: &dyn Volume, path: &AppPath) -> Cleared {
    let removed = match volume.get_metadata(path).await {
        Ok(held) => match judge(&held) {
            Cleared::Yes => volume.delete(path).await,
            stays => return stays,
        },
        Err(e) => Err(e),
    };
    match removed {
        Ok(()) | Err(VolumeError::NotFound(_)) => Cleared::Yes,
        Err(e) => {
            log::debug!(
                target: "copy",
                "couldn't clear the held name {}: {e}",
                LogPrivate::file_path(path),
                e = LogError(&e)
            );
            Cleared::CantTell
        }
    }
}

/// What [`clear_on_volume`] makes of the entry it finds: `Yes` is "this may go". For the staged
/// landing, which has to put a record on disk between its look and its delete
/// (`transfer/staged_write_landing.rs::clear_the_way`).
pub(crate) fn judge(held: &FileEntry) -> Cleared {
    match held.size {
        _ if held.is_directory || held.is_symlink => Cleared::NotOurs,
        Some(0) => Cleared::Yes,
        Some(_) => Cleared::NotOurs,
        None => Cleared::CantTell,
    }
}

#[cfg(test)]
#[path = "placeholder_tests.rs"]
mod tests;
