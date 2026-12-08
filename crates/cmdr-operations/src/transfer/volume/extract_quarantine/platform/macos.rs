//! macOS: Gatekeeper's `com.apple.quarantine` xattr. `ditto -x`, bsdtar, and Archive
//! Utility copy it onto every file AND folder they extract (verified for the first two,
//! `docs/notes/transfer-metadata-experiments-2026-10-11.md` § "The quirks").

use std::path::Path;

use cmdr_fs::log_private::LogPrivate;

pub(crate) const MARK_XATTR: &str = cmdr_fs::metadata::QUARANTINE_XATTR;

pub(crate) const MARKS_FOLDERS: bool = true;

pub(crate) fn read_archive_mark(archive: &Path) -> Option<Vec<u8>> {
    match crate::local_disk::read_xattr(archive, MARK_XATTR) {
        Ok(value) => value,
        Err(e) => {
            log::debug!(
                target: "copy",
                "extract quarantine: couldn't read it from {} ({e}); extracting without one",
                LogPrivate::file_path(archive),
            );
            None
        }
    }
}
