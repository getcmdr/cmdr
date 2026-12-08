//! Windows: the Mark of the Web, the archive's `Zone.Identifier` alternate data stream.
//! Explorer's "Extract all" copies a downloaded zip's mark onto every file it extracts
//! and onto no folder, so SmartScreen and Office's Protected View still check what came
//! out of it. The local disk writes it back as that stream
//! (`cmdr_fs::metadata`'s Windows `write_xattrs`).

use std::io::Read as _;
use std::path::Path;

use cmdr_fs::log_private::LogPrivate;

pub(crate) const MARK_XATTR: &str = cmdr_fs::metadata::MARK_OF_THE_WEB_XATTR;

pub(crate) const MARKS_FOLDERS: bool = false;

/// A real mark is a few lines of INI. One past this is read no further, and the files
/// get the plain Internet-zone mark instead: still marked, never a memory sink.
const MARK_CAP: u64 = 64 * 1024;
const INTERNET_ZONE_MARK: &[u8] = b"[ZoneTransfer]\r\nZoneId=3\r\n";

pub(crate) fn read_archive_mark(archive: &Path) -> Option<Vec<u8>> {
    let mut stream_path = archive.as_os_str().to_owned();
    // allowed-std-join: a stream name on the local archive's own native path, not a child
    stream_path.push(":");
    // allowed-std-join: a stream name on the local archive's own native path, not a child
    stream_path.push(MARK_XATTR);
    let file = match std::fs::File::open(&stream_path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log::debug!(
                target: "copy",
                "extract mark: couldn't read the Mark of the Web of {} ({e}); extracting without one",
                LogPrivate::file_path(archive),
            );
            return None;
        }
    };
    let mut value = Vec::new();
    if let Err(e) = file.take(MARK_CAP + 1).read_to_end(&mut value) {
        log::debug!(
            target: "copy",
            "extract mark: the Mark of the Web of {} didn't read ({e}); marking the Internet zone",
            LogPrivate::file_path(archive),
        );
        return Some(INTERNET_ZONE_MARK.to_vec());
    }
    if value.len() as u64 > MARK_CAP {
        return Some(INTERNET_ZONE_MARK.to_vec());
    }
    Some(value)
}
