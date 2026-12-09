//! Pure type mapping: a sync-service stat into `FileEntry`.
use cmdr_fs::app_path::Namer;
use cmdr_fs::entry::{FileEntry, NotARow};

use crate::sync::{SyncEntryKind, SyncStat};

/// Builds a [`FileEntry`] from one stat answer.
///
/// ❗ `app_path` is the APP spelling, prefix and all (`adb://R58M1/sdcard/a.txt`),
/// ❌ never the bare device path: a pane passes an entry's path straight back,
/// and a scheme-free `/sdcard/a.txt` resolves to the Mac's boot disk.
/// `AdbVolume::to_app_path` is where it is made. A symlink is reported as a
/// symlink; whether it points at a directory is the caller's to settle with a
/// following `stat` ([`with_link_target`]), because the sync service's listing
/// is an `lstat`.
pub(super) fn stat_to_file_entry(name: &str, app_path: &str, stat: &SyncStat) -> Result<FileEntry, NotARow> {
    let kind = stat.kind();
    let is_directory = kind == SyncEntryKind::Directory;
    let is_symlink = kind == SyncEntryKind::Symlink;
    let mut entry = FileEntry::from_native_text(name, app_path, Namer::Bytes, is_directory, is_symlink)?;
    entry.size = if is_directory { None } else { Some(stat.size) };
    entry.modified_at = u64::try_from(stat.mtime).ok();
    // The whole `st_mode`, file-type bits included (as a local listing has it),
    // so a walker can skip a FIFO, socket, or device without opening it.
    // Copies carry only the low nine bits (`landed_mode`).
    entry.permissions = stat.mode & 0o177_777;
    Ok(entry)
}

/// Folds what a symlink points at into its entry, so a link to a folder
/// navigates like one instead of showing as a file.
pub(super) fn with_link_target(entry: &mut FileEntry, target: &SyncStat) {
    if target.kind() == SyncEntryKind::Directory {
        entry.is_directory = true;
        entry.size = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fifo_keeps_its_file_type_bits_beside_its_mode() {
        // A walker that can't tell a FIFO from an empty file opens it, and a
        // `RECV` of a FIFO waits until something writes into it.
        let stat = SyncStat {
            mode: 0o010_644,
            size: 0,
            size_is_exact: true,
            mtime: 0,
            errno: None,
        };
        let entry = stat_to_file_entry("pipe", "adb://s/pipe", &stat).expect("a plain row");
        assert_eq!(entry.permissions & 0o170_000, 0o010_000);
        assert_eq!(entry.permissions & 0o7777, 0o644, "the mode still travels");
    }
}
