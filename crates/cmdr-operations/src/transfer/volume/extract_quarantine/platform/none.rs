//! Linux and the browser: no download mark to carry.

use std::path::Path;

pub(crate) const MARK_XATTR: &str = cmdr_fs::metadata::QUARANTINE_XATTR;

pub(crate) const MARKS_FOLDERS: bool = false;

pub(crate) fn read_archive_mark(_archive: &Path) -> Option<Vec<u8>> {
    None
}
