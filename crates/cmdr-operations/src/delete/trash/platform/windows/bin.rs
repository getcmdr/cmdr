//! Whether a drive's Recycle Bin can take an item, asked before the Shell is.
//!
//! Whether the drive keeps a bin at all is `cmdr_local::recycle_bin`'s answer, the same one
//! the volume's `has_trash` and the volume list read, so the refusal can't disagree with what
//! the UI offered (#1332). What's left here is per item: the bin's size limit.
//!
//! ❗ The Shell announces a FILE too big for the bin as a recycle (`PreDeleteItem` with
//! `TSF_DELETE_RECYCLE_IF_POSSIBLE`), then deletes it for good and reports success with no
//! bin item, so the sink's veto never sees it. So a file is weighed here first, against
//! the bin's size limit as Explorer's own setting stores it. (verified on Windows 10 22H2,
//! NTFS, `windows_tests.rs` on the builder, 2026-11-21: a 64 GiB sparse file on `C:`, whose
//! bin holds 5,831 MB, came back `PostDeleteItem` `0x00270008` with no new item and was
//! gone from disk and from the bin; a folder holding it fell back to its children, which
//! the sink vetoed.)
//!
//! Weighed twice: before the Shell is asked, and again as the Shell announces the recycle
//! (`shell.rs`): a file still being written grows, the limit is a setting anyone can change,
//! and a call takes a while to get there. A change in the instant after that still gets by.

use cmdr_fs::disk as fs;
use std::path::Path;

use cmdr_local::recycle_bin::drive_bin;

use super::super::super::super::super::types::TrashRefusalKind;

/// What the drive's Recycle Bin would do with an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Bin {
    /// It takes it.
    Takes,
    /// The drive keeps none (`cmdr_local::recycle_bin`), so the Shell would delete it for good.
    KeepsNone,
    /// The item is bigger than the bin's limit, so the Shell would delete it for good.
    PastLimit,
    /// The item can't be read, so nobody knows whether it's a file past the limit.
    Unread,
}

impl Bin {
    /// The reason the UI words for an item the bin doesn't take.
    pub(super) fn refusal(self) -> TrashRefusalKind {
        match self {
            Self::KeepsNone => TrashRefusalKind::NoTrashForVolume,
            Self::PastLimit => TrashRefusalKind::PastBinLimit,
            Self::Takes | Self::Unread => TrashRefusalKind::Other,
        }
    }
}

/// How many entries [`folder_is_past_limit`] looks at. It runs after a refusal the person waits
/// on, and only decides which words they read.
const MOST_WEIGHED: usize = 100_000;

/// Whether the folder at `plain` holds more than its drive's bin takes: what tells a folder that's
/// too big from a damaged bin, since the Shell refuses both alike. `false` for anything but a
/// folder, and when that can't be told ([`MOST_WEIGHED`] entries without passing the limit).
/// A link counts as itself, ❌ never as what it leads to.
pub(super) fn folder_is_past_limit(plain: &Path) -> bool {
    let Some(limit) = drive_bin(plain).and_then(|bin| bin.limit_bytes()) else {
        return false;
    };
    let is_folder = |meta: &fs::Metadata| meta.is_dir() && !meta.file_type().is_symlink();
    if !fs::symlink_metadata(plain).is_ok_and(|meta| is_folder(&meta)) {
        return false;
    }
    let (mut bytes, mut seen) = (0_u64, 0);
    let mut folders = vec![plain.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = cmdr_fs::dir_read::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MOST_WEIGHED {
                return false;
            }
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if is_folder(&meta) {
                folders.push(entry.path());
            } else {
                bytes = bytes.saturating_add(meta.len());
            }
            if bytes > limit {
                return true;
            }
        }
    }
    false
}

/// What the bin of the drive holding `plain` does with the item there, as it is now. A folder
/// is the Shell's to weigh: it falls back to the folder's children, and the sink vetoes that.
pub(super) fn verdict(plain: &Path) -> Bin {
    let Some(bin) = drive_bin(plain) else {
        return Bin::KeepsNone;
    };
    // ❗ Never read a failed look as "a folder": a file would skip its weighing.
    let Ok(meta) = fs::symlink_metadata(plain) else {
        return Bin::Unread;
    };
    if !meta.is_file() {
        return Bin::Takes;
    }
    // At the limit still recycles, past it doesn't (verified on Windows 10 22H2:
    // a 5,831 MiB file into a 5,831 MB bin landed, one 1 MiB bigger was deleted for good).
    match bin.limit_bytes() {
        Some(limit) if meta.len() <= limit => Bin::Takes,
        _ => Bin::PastLimit,
    }
}

/// The bin's limit for the drive holding `plain`, for a test to step past.
#[cfg(test)]
pub(super) fn limit_of(plain: &Path) -> Option<u64> {
    drive_bin(plain)?.limit_bytes()
}
