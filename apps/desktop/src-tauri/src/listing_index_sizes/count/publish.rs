//! Putting a count's readings where the pane reads them: the listing cache first,
//! then `listing-index-sizes-changed`, exactly like the drive index's, so the
//! size cell, its hourglass, the status bar, and a size sort need no new path.

use cmdr_fs::volume::ListingProgress;
use cmdr_index::store::DirStats;

use super::jobs;
use crate::listing_index_sizes::refresh::RowSizes;
use crate::listing_index_sizes::{FolderSizes, ListingIndexSizesChanged};
use cmdr_listing::{IndexSizes, ListingId};

pub(super) type Sink<'a> = &'a (dyn Fn(ListingIndexSizesChanged) + Sync);

/// Where a folder's count stands, for its reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Walk {
    /// Being walked: the running total, with the hourglass.
    Running,
    /// Done and everything read: the exact size.
    Done,
    /// Stopped, or done with parts it couldn't read: a lower bound, no hourglass.
    Partial,
}

pub(super) fn reading(folder: &str, progress: ListingProgress, physical: u64, walk: Walk) -> DirStats {
    DirStats {
        path: folder.to_string(),
        recursive_size: progress.bytes,
        recursive_physical_size: physical,
        recursive_file_count: progress.files as u64,
        recursive_dir_count: progress.dirs as u64,
        recursive_has_symlinks: false,
        recursive_size_pending: walk == Walk::Running,
        recursive_size_pending_changes_in: None,
        recursive_size_complete: walk == Walk::Done,
        recursive_size_stale: false,
        shown_size: Default::default(),
    }
}

/// What a cache write found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wrote {
    /// The folder's row took the reading.
    Row,
    /// The listing is open but no longer holds the folder.
    NoRow,
    /// The listing is gone: its pane moved on.
    NoListing,
}

pub(super) fn listing_is_open(listing_id: &str) -> bool {
    crate::listing_host::listings().contains(&ListingId::new(listing_id))
}

/// Writes `stats` onto the folder's cached row, then sends it to the pane. The
/// row's size is the count's from here on (`jobs::mark_manual`).
pub(super) fn publish(listing_id: &str, folder: &str, stats: DirStats, sink: Sink<'_>) -> Wrote {
    // A reading replaces every index field, so it needs nothing from the row it lands on.
    let wrote = write_to_cache(
        listing_id,
        folder,
        RowSizes::default().after(Some(&stats)).index_sizes(),
    );
    if wrote == Wrote::Row {
        jobs::mark_manual(listing_id, folder);
        sink(ListingIndexSizesChanged {
            listing_id: listing_id.to_string(),
            full: false,
            folders: vec![FolderSizes {
                path: folder.to_string(),
                stats: Some(stats),
            }],
            current_dir_changed: false,
            current_dir: None,
        });
    }
    wrote
}

/// Puts back the sizes a row showed before the count touched it (a walk that
/// never ran, or couldn't read the folder). The pane re-reads its window from the
/// cache (`full`), since "no size" isn't a reading an event can carry.
pub(super) fn restore(listing_id: &str, folder: &str, before: RowSizes, before_manual: bool, sink: Sink<'_>) {
    if before_manual {
        jobs::mark_manual(listing_id, folder);
    } else {
        jobs::unmark_manual(listing_id, folder);
    }
    if write_to_cache(listing_id, folder, before.index_sizes()) == Wrote::Row {
        sink(ListingIndexSizesChanged {
            listing_id: listing_id.to_string(),
            full: true,
            folders: Vec::new(),
            current_dir_changed: false,
            current_dir: None,
        });
    }
}

fn write_to_cache(listing_id: &str, folder: &str, sizes: IndexSizes) -> Wrote {
    match crate::listing_host::listings()
        .update_index_sizes(&ListingId::new(listing_id), &[(folder.to_string(), sizes)])
    {
        Ok(0) => Wrote::NoRow,
        Ok(_) => Wrote::Row,
        Err(_) => Wrote::NoListing,
    }
}
