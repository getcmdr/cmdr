//! What a pane's status line counts: files, folders, and sizes, in total and for
//! the selection, over the rows the pane shows.

use cmdr_fs::entry::{FileEntry, ShownSums};
use serde::{Deserialize, Serialize};

use crate::Inner;
use crate::ListingLookupError;
use crate::PaneSelection;
use crate::listing_id::ListingId;
use crate::visible_rows::VisibleRows;

/// Statistics about a directory listing.
///
/// Each size sums one "Size display" setting's per-row value
/// (`FileEntry::shown_sizes`), so a sum is what the rows it covers show, added
/// up, and the selection's never passes the total's (#1357).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ListingStats {
    /// Not including directories.
    pub total_files: usize,
    /// How many directories the pane shows.
    pub total_dirs: usize,
    /// Total content size in bytes (files + directory recursive sizes).
    pub total_size: u64,
    /// Total on-disk size in bytes; a row with no on-disk size counts its content size.
    pub total_physical_size: u64,
    /// Total of each row's "smart" size.
    pub total_smart_size: u64,
    /// Present only if a selection was given.
    pub selected_files: Option<usize>,
    /// Present only if a selection was given.
    pub selected_dirs: Option<usize>,
    /// Content size of the selected rows. Present only if a selection was given.
    pub selected_size: Option<u64>,
    /// On-disk size of the selected rows. Present only if a selection was given.
    pub selected_physical_size: Option<u64>,
    /// "Smart" size of the selected rows. Present only if a selection was given.
    pub selected_smart_size: Option<u64>,
}

impl Inner {
    /// Gets statistics about a cached listing.
    ///
    /// Returns total file/dir counts and sizes. If `selected` is given, also returns
    /// statistics for the selected rows.
    pub(crate) fn get_listing_stats(
        &self,
        listing_id: &ListingId,
        include_hidden: bool,
        selected: Option<&PaneSelection>,
    ) -> Result<ListingStats, ListingLookupError> {
        self.with_listing(listing_id, |listing| {
            listing_stats(listing.rows(include_hidden), selected)
        })
    }
}

/// Counts and size sums over some rows.
#[derive(Default)]
struct Tally {
    files: usize,
    dirs: usize,
    sizes: ShownSums,
}

impl Tally {
    fn add(&mut self, entry: &FileEntry) {
        if entry.is_directory {
            self.dirs += 1;
        } else {
            self.files += 1;
        }
        self.sizes.add(entry.shown_sizes());
    }
}

/// The counting half of `get_listing_stats`, over one snapshot of the pane's rows.
fn listing_stats(visible: VisibleRows<'_>, selected: Option<&PaneSelection>) -> ListingStats {
    let mut total = Tally::default();
    for entry in visible.iter() {
        total.add(entry);
    }

    let selected = selected.map(|selection| selection_tally(&visible, selection));

    ListingStats {
        total_files: total.files,
        total_dirs: total.dirs,
        total_size: total.sizes.logical,
        total_physical_size: total.sizes.physical,
        total_smart_size: total.sizes.smart,
        selected_files: selected.as_ref().map(|s| s.files),
        selected_dirs: selected.as_ref().map(|s| s.dirs),
        selected_size: selected.as_ref().map(|s| s.sizes.logical),
        selected_physical_size: selected.as_ref().map(|s| s.sizes.physical),
        selected_smart_size: selected.as_ref().map(|s| s.sizes.smart),
    }
}

/// The selected rows' tally. A row counts once however often it's named, so the selection
/// stays a subset of the total (#1357): a bitmap over the rows, one pass, no sort, so an
/// unnormalized selection from the wire is as safe as a normalized one. A range is walked
/// row by row here, never expanded into a list.
fn selection_tally(visible: &VisibleRows<'_>, selection: &PaneSelection) -> Tally {
    let mut tally = Tally::default();
    match selection {
        PaneSelection::Rows { indices } => {
            let mut seen = vec![false; visible.len()];
            for &idx in indices {
                let Some(entry) = visible.get(idx) else { continue };
                if !std::mem::replace(&mut seen[idx], true) {
                    tally.add(entry);
                }
            }
        }
        PaneSelection::Range { start, end, except } => {
            let end = (*end).min(visible.len());
            let mut excluded = vec![false; end.saturating_sub(*start)];
            for &idx in except {
                if let Some(slot) = idx.checked_sub(*start).and_then(|i| excluded.get_mut(i)) {
                    *slot = true;
                }
            }
            for (offset, &skip) in excluded.iter().enumerate() {
                if skip {
                    continue;
                }
                if let Some(entry) = visible.get(start + offset) {
                    tally.add(entry);
                }
            }
        }
    }
    tally
}
