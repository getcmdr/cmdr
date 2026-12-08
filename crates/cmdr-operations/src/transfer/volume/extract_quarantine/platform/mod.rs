//! Picks this OS's download mark: its xattr name, how it's read off an archive, and
//! whether an extract puts it on folders too.

use std::path::Path;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(any(target_os = "linux", target_family = "wasm"), path = "none.rs")]
mod imp;

const _: &str = MARK_XATTR;
const _: bool = MARKS_FOLDERS;
const _: fn(&Path) -> Option<Vec<u8>> = read_archive_mark;

/// The name the mark travels under among a stream's xattrs, so the destination puts
/// it on with the rest (`cmdr_fs::metadata::apply_staged`).
pub(super) use imp::MARK_XATTR;

/// Whether the OS's own extractor marks the folders it creates as well as the files.
pub(super) use imp::MARKS_FOLDERS;

/// The mark on the local archive file at native `archive`, or `None` when it carries none or
/// the read failed (logged): an extract without a mark is today's behavior.
pub(super) use imp::read_archive_mark;
