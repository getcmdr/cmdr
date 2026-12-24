//! A UNC path or a mapped drive. NTFS marks its own links (reparse points).

use std::io;
use std::path::Path;

use crate::os_error::is_on_a_share;

pub(crate) fn may_hide_links(folder: &Path) -> bool {
    // Lossy on purpose: only the drive letter or the `\\` in front decides.
    is_on_a_share(&folder.to_string_lossy())
}

pub(crate) fn asks_for_a_link(_path: &Path) -> io::Result<bool> {
    Ok(false)
}

pub(crate) fn may_give_links_away(_folder: &Path) -> bool {
    false
}
