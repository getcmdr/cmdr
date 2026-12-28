//! Row-space reads: every index here is a row of the pane asking, never a
//! position in the listing's entries, which no caller sees.

use std::collections::{HashMap, HashSet};

use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::RwLockIgnorePoison;

use crate::compare::{CompareDirectoriesMode, CompareDirectoriesResult};
use crate::fuzzy_jump::FuzzyJumpError;
use crate::listing_id::ListingId;
use crate::stats::ListingStats;
use crate::visible_rows::VisibleRows;
use crate::{DeleteSelection, FilesAround, ListingLookupError, PaneSelection, RowBeside, RowSpan, SelectionSnapshot};

use super::Listings;

impl Listings {
    /// The rows `span` covers, as many as the pane has.
    pub fn file_range(
        &self,
        id: &ListingId,
        span: RowSpan,
        include_hidden: bool,
    ) -> Result<Vec<FileEntry>, ListingLookupError> {
        self.inner.get_file_range(id, span, include_hidden)
    }

    /// The row named `name`, or a unique look-alike spelling of it: where the
    /// cursor lands.
    pub fn find_file_index(
        &self,
        id: &ListingId,
        name: &str,
        include_hidden: bool,
    ) -> Result<Option<usize>, ListingLookupError> {
        self.inner.find_file_index(id, name, include_hidden)
    }

    /// The rows of the names found, by name.
    pub fn find_file_indices(
        &self,
        id: &ListingId,
        names: &[String],
        include_hidden: bool,
    ) -> Result<HashMap<String, usize>, ListingLookupError> {
        self.inner.find_file_indices(id, names, include_hidden)
    }

    /// The row before or after the one named `name`, read against one snapshot.
    pub fn file_beside(
        &self,
        id: &ListingId,
        name: &str,
        side: RowBeside,
        include_hidden: bool,
    ) -> Result<Option<FileEntry>, ListingLookupError> {
        self.inner.get_file_beside(id, name, side, include_hidden)
    }

    /// The nearest files (no folders) before and after the one named `name`, among the rows its
    /// pane shows. A file that's gone stands at `last_row`, the row it was last on.
    /// `among` keeps it to the files of those names.
    pub fn files_around(
        &self,
        id: &ListingId,
        name: &str,
        last_row: usize,
        among: Option<&HashSet<String>>,
    ) -> Result<FilesAround, ListingLookupError> {
        self.inner.files_around(id, name, last_row, among)
    }

    /// The entry on row `row`.
    pub fn file_at(
        &self,
        id: &ListingId,
        row: usize,
        include_hidden: bool,
    ) -> Result<Option<FileEntry>, ListingLookupError> {
        self.inner.get_file_at(id, row, include_hidden)
    }

    /// The pane's totals, and the selection's when `selected` is given (in backend rows).
    pub fn stats(
        &self,
        id: &ListingId,
        include_hidden: bool,
        selected: Option<&PaneSelection>,
    ) -> Result<ListingStats, ListingLookupError> {
        self.inner.get_listing_stats(id, include_hidden, selected)
    }

    /// The paths and counts of the selected rows, only while the pane's rows
    /// are still the committed ones (`expected_sequence`, and the pane's own
    /// hidden-files setting).
    pub fn selection_snapshot(
        &self,
        id: &ListingId,
        include_hidden: bool,
        selected: &[usize],
        expected_sequence: u64,
    ) -> Result<SelectionSnapshot, ListingLookupError> {
        self.inner
            .get_selection_snapshot(id, include_hidden, selected, expected_sequence)
    }

    /// The entries on the selected rows, under the same guard as
    /// [`selection_snapshot`](Self::selection_snapshot).
    pub fn selection_entries(
        &self,
        id: &ListingId,
        include_hidden: bool,
        selected: &[usize],
        expected_sequence: u64,
    ) -> Result<Vec<FileEntry>, ListingLookupError> {
        self.inner
            .get_selection_entries(id, include_hidden, selected, expected_sequence)
    }

    /// The delete dialog's input (every path, the counts, a short preview), under
    /// the same guard as [`selection_snapshot`](Self::selection_snapshot).
    pub fn delete_selection(
        &self,
        id: &ListingId,
        include_hidden: bool,
        selected: &[usize],
        expected_sequence: u64,
        preview_limit: usize,
    ) -> Result<DeleteSelection, ListingLookupError> {
        self.inner
            .get_delete_selection(id, include_hidden, selected, expected_sequence, preview_limit)
    }

    /// The names on the selected rows (every row with `None`), under the same
    /// guard as [`selection_snapshot`](Self::selection_snapshot).
    pub fn selection_names(
        &self,
        id: &ListingId,
        include_hidden: bool,
        selected: Option<&[usize]>,
        expected_sequence: u64,
    ) -> Result<Vec<String>, ListingLookupError> {
        self.inner
            .get_selection_names(id, include_hidden, selected, expected_sequence)
    }

    /// Every entry the listing holds, hidden and scratch rows included, as an
    /// owned copy.
    pub fn entries(&self, id: &ListingId) -> Result<Vec<FileEntry>, ListingLookupError> {
        // Every entry, so no scratch reconcile: that only decides which are rows.
        let cache = self.inner.cache.read_ignore_poison();
        let listing = cache.get(id).ok_or_else(|| ListingLookupError::gone(id))?;
        listing.touch();
        Ok(listing.entries().to_vec())
    }

    /// Runs `f` over the rows the pane shows, for a host feature that lays them
    /// out (Brief columns). It runs under the cache read lock, so it must be
    /// quick and ❌ must never call back into the engine.
    pub fn with_rows<R>(
        &self,
        id: &ListingId,
        include_hidden: bool,
        f: impl FnOnce(&VisibleRows<'_>) -> R,
    ) -> Result<R, ListingLookupError> {
        let cache = self.inner.reconciled_cache(&[id]);
        let listing = cache.get(id).ok_or_else(|| ListingLookupError::gone(id))?;
        Ok(f(&listing.rows(include_hidden)))
    }

    /// Which rows each pane marks against the other (⇧F2).
    pub fn compare_directories(
        &self,
        left: (&ListingId, bool),
        right: (&ListingId, bool),
        mode: CompareDirectoriesMode,
    ) -> Result<CompareDirectoriesResult, ListingLookupError> {
        self.inner.compare_directories(left.0, left.1, right.0, right.1, mode)
    }

    /// The row of the best fuzzy match for `query` (type-to-jump).
    pub fn fuzzy_find_first_match(
        &self,
        id: &ListingId,
        query: &str,
        include_hidden: bool,
    ) -> Result<Option<usize>, FuzzyJumpError> {
        self.inner.fuzzy_find_first_match_in_listing(id, query, include_hidden)
    }
}
