//! A rescan whose own folder is gone.
//!
//! A big delete floods macOS, which drops events and says so at `/`, where the answer is
//! at most one sweep a day. The removal of the deleted tree's own root can be among the
//! dropped ones, and then nothing else says the tree is gone: the rescans the burst queued
//! inside it find no folder to list, and a walk only reaps what a listing doesn't mention.
//! So the walk that finds nothing asks the disk how far up "nothing" goes (#2020).
//!
//! ❗ A delete needs a definite answer, twice: "not found" for the folder itself, and a
//! whole listing of its parent that doesn't hold it. A permission wall, an I/O error, or a
//! parent that won't list keeps the rows. The drive's own presence and its root are asked
//! last, by the gate every event delete goes through ([`deletes::send_event_batch`]).

use std::path::Path;

use rusqlite::Connection;

use super::super::dir_read::{child_is_absent, read_fs_children};
use crate::indexing::IndexPathSpace;
use crate::indexing::deletes;
use crate::indexing::hold::VolumeWork;
use crate::indexing::paths::app_text::{local_path, native_text};
use crate::indexing::paths::path_prefix::compute_parent_path;
use crate::indexing::store::IndexStore;
use crate::indexing::writer::{IndexWriter, WriteMessage};
use cmdr_fs::dir_read::lstat_listed;
use cmdr_fs::log_private::LogPrivate;

/// Take the deleted tree `root` was in out of the index, when `root` is gone from disk.
/// Returns how many trees went: one or none.
///
/// Costs one `lstat` for a root that's there, which is nearly all of them. ⚠️ Called when
/// the walk is over: a delete during one could leave its later rows without a parent.
pub(super) fn reap_a_vanished_root(
    root: &Path,
    space: &IndexPathSpace,
    conn: &Connection,
    writer: &IndexWriter,
    work: &VolumeWork,
) -> u64 {
    let Some(gone) = topmost_missing(&space.absolute(&native_text(root)), &space.volume_root_string()) else {
        return 0;
    };
    // The row before the listing, as every diff reads them.
    let Ok(Some(id)) = space.resolve_abs(conn, &gone) else {
        return 0;
    };
    let Ok(Some(row)) = IndexStore::get_entry_by_id(conn, id) else {
        return 0;
    };
    let parent = compute_parent_path(&gone);
    let Some(listing) = local_path(&parent).and_then(|parent| read_fs_children(&parent, space)) else {
        return 0;
    };
    if !listing.complete || listing.children.iter().any(|child| child.name == row.name) {
        return 0;
    }
    log::debug!(
        "MustScanSubDirs: {} is gone from disk; taking it out of the index",
        LogPrivate::dir_path(&gone)
    );
    let delete = if row.is_directory {
        WriteMessage::DeleteSubtreeById(id)
    } else {
        WriteMessage::DeleteEntryById(id)
    };
    deletes::send_event_batch(vec![delete], work, space, writer);
    1
}

/// The highest folder on the way up from `path` that's missing, with a folder that exists
/// right above it. `None` when `path` is there, when the disk won't say, or when even the
/// volume's root is missing: that's a drive that left or was renamed, ❌ never a deletion.
fn topmost_missing(path: &str, volume_root: &str) -> Option<String> {
    let mut missing: Option<String> = None;
    let mut current = path.to_string();
    loop {
        match lstat_listed(&local_path(&current)?) {
            Ok(stat) if stat.metadata().is_dir() => return missing,
            Ok(_) => return None,
            Err(e) if child_is_absent(&e) => {}
            Err(_) => return None,
        }
        if current == volume_root {
            return None;
        }
        let parent = compute_parent_path(&current);
        if parent.is_empty() || parent == current {
            return None;
        }
        missing = Some(std::mem::replace(&mut current, parent));
    }
}
