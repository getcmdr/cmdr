//! Windows: `ReplaceFileW`, which gives the new file the old one's access list, attributes, and
//! named streams. A plain rename would leave the temp's own access list, which lets in the current
//! user alone, on a file that others (`SYSTEM`, a backup account) could read before.

use std::fs::{File, Metadata};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use cmdr_fs::disk::{self, openable};
use cmdr_fs::staging;
use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

/// The new file is this user's either way, and [`replace`] carries the access list.
#[expect(clippy::unnecessary_wraps, reason = "the other systems can refuse")]
pub(crate) fn keep_owner(_file: &File, _like: &Metadata) -> io::Result<()> {
    Ok(())
}

/// The old file goes to a name of its own first. ❗ Without one, a replacement that fails halfway
/// (`ERROR_UNABLE_TO_MOVE_REPLACEMENT`) has already deleted it.
pub(crate) fn replace(new: &Path, old: &Path) -> io::Result<()> {
    let aside = staging::temp_sibling_path(old);
    let wide =
        |path: &Path| -> io::Result<Vec<u16>> { Ok(openable(path)?.as_os_str().encode_wide().chain([0]).collect()) };
    let (new_wide, old_wide, aside_wide) = (wide(new)?, wide(old)?, wide(&aside)?);
    // SAFETY: all three are NUL-terminated UTF-16 strings that outlive the call, and the last two
    // pointers are reserved and must be null.
    let replaced = unsafe {
        ReplaceFileW(
            old_wide.as_ptr(),
            new_wide.as_ptr(),
            aside_wide.as_ptr(),
            0,
            ptr::null(),
            ptr::null(),
        )
    };
    if replaced == 0 {
        let err = io::Error::last_os_error();
        super::put_back(&aside, old);
        return Err(err);
    }
    let _ = disk::remove_file(&aside); // Best effort: the next write clears it.
    Ok(())
}
