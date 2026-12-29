//! The files on either side of one somebody is looking at: the viewer's Next file and
//! Previous file.
//!
//! Folders and `..` are no files, so they're passed over, and which rows there are is the
//! pane's own answer (`CachedListing::pane_rows`: hidden files, scratch, quick filter). One
//! snapshot answers the lot, as `get_file_beside` does, but this also answers when the file
//! itself is gone: one that was deleted or renamed stands at the row it was last on, and one
//! the pane has filtered out or hidden since stands where it would be.
//!
//! A caller that goes through some of the files alone (the ones a person selected) names them in
//! `among`; `None` is every file.

use std::collections::HashSet;

use cmdr_fs::entry::FileEntry;

use crate::lookup_error::ListingLookupError;
use crate::visible_rows::VisibleRows;
use crate::{Inner, ListingId};

/// The nearest files before and after one of a pane's files.
#[derive(Debug, Clone)]
pub struct FilesAround {
    /// The file's own row; for one the pane no longer shows, the row that follows it.
    pub row: usize,
    /// The nearest file before it.
    pub previous: Option<FileEntry>,
    /// The nearest file after it.
    pub next: Option<FileEntry>,
}

impl FilesAround {
    fn read(rows: &VisibleRows<'_>, name: &str, last_row: usize, among: Option<&HashSet<String>>) -> Self {
        // The file's own row is on neither side. Without it, the row that moved up into its
        // place counts as after it.
        let (row, after) = match rows.row_of(name) {
            Some(row) => (row, row + 1),
            None => {
                // Still in the folder, but filtered out or hidden by now: its own place counts.
                let row = rows.place_of_left_out(name).unwrap_or_else(|| last_row.min(rows.len()));
                (row, row)
            }
        };
        let counts = |entry: &FileEntry| {
            !entry.is_directory && among.is_none_or(|names| names.contains(entry.listed_name().as_ref()))
        };
        let file = |row: usize| rows.get(row).filter(|entry| counts(entry)).cloned();
        Self {
            row,
            previous: (0..row).rev().find_map(file),
            next: (after..rows.len()).find_map(file),
        }
    }
}

impl Inner {
    /// The files around the one named `name`, last seen on `last_row`.
    pub(crate) fn files_around(
        &self,
        listing_id: &ListingId,
        name: &str,
        last_row: usize,
        among: Option<&HashSet<String>>,
    ) -> Result<FilesAround, ListingLookupError> {
        self.with_listing(listing_id, |listing| {
            FilesAround::read(&listing.pane_rows(), name, last_row, among)
        })
    }
}
