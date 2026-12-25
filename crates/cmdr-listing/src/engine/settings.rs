//! What a pane changes about how it shows a listing, and the engine-wide
//! scratch visibility.

use crate::fact_sweep::ListingWants;
use crate::host::ScratchVisibility;
use crate::listing_id::ListingId;
use crate::operations::PaneMarks;
use crate::quick_filter::NameFilterResult;
use crate::quick_filter::{OnNoMatch, PaneFilter};
use crate::{ListingLookupError, ListingTag, ResortResult};
use cmdr_sort::{DirectorySortMode, SortColumn, SortOrder};

use super::Listings;

impl Listings {
    /// Re-sorts `id` in place, asking the index for fresh folder sizes first.
    /// With `expected_sequence`, refuses when the pane's rows aren't the
    /// committed ones.
    pub fn resort(
        &self,
        id: &ListingId,
        order: (SortColumn, SortOrder, DirectorySortMode),
        include_hidden: bool,
        marks: PaneMarks<'_>,
        expected_sequence: Option<u64>,
    ) -> Result<ResortResult, ListingLookupError> {
        let (sort_by, sort_order, dir_sort_mode) = order;
        self.inner.resort_listing(
            id,
            sort_by,
            sort_order,
            dir_sort_mode,
            marks.cursor_filename,
            include_hidden,
            marks.selection,
            expected_sequence,
        )
    }

    /// Re-sorts `id` like [`resort`](Self::resort), but a sort by Tags first waits until
    /// every row's tags are read (starting the sweep when none runs), reporting
    /// `ReadingTags` progress meanwhile. A newer re-sort of the same listing replaces a
    /// waiting one with `ListingLookupError::Superseded`.
    pub async fn resort_settled(
        &self,
        id: &ListingId,
        order: (SortColumn, SortOrder, DirectorySortMode),
        include_hidden: bool,
        marks: PaneMarks<'_>,
        expected_sequence: Option<u64>,
    ) -> Result<ResortResult, ListingLookupError> {
        self.inner.hold_for_tags(id, order.0).await?;
        let result = self.resort(id, order, include_hidden, marks, expected_sequence)?;
        // Whether the listing still needs its tags follows its sort too (`fact_sweep.rs`).
        self.inner.replan_tag_sweep(id);
        Ok(result)
    }

    /// Says what the pane showing `id` wants read for its rows. Starts the tag sweep when
    /// tags are wanted and unread, and calls one off when they stop being wanted.
    pub fn set_wants(&self, id: &ListingId, wants: ListingWants) -> Result<(), ListingLookupError> {
        self.inner.set_listing_wants(id, wants)
    }

    /// The Finder tags on `id`'s rows, each with how many rows carry it, whatever the quick
    /// filter hides. Waits until every row's tags are read, reporting `ReadingTags` progress
    /// meanwhile, and answers `ListingLookupError::Superseded` once no pane wants them any more:
    /// say so first ([`set_wants`](Self::set_wants)).
    pub async fn tags(&self, id: &ListingId, include_hidden: bool) -> Result<Vec<ListingTag>, ListingLookupError> {
        self.inner.get_listing_tags(id, include_hidden).await
    }

    /// The listings in `ids` whose pane wants tags, for a watcher's re-read to skip the
    /// rest: no tag I/O unless a pane wants tags.
    pub fn wanting_tags(&self, ids: Vec<ListingId>) -> Vec<ListingId> {
        self.inner.listings_wanting_tags(ids)
    }

    /// The pane showing `id` now shows (or hides) hidden files, so its diffs
    /// speak its new rows.
    pub fn set_include_hidden(
        &self,
        id: &ListingId,
        include_hidden: bool,
        expected_sequence: Option<u64>,
        marks: PaneMarks<'_>,
    ) -> Result<ResortResult, ListingLookupError> {
        self.inner.set_listing_include_hidden(
            id,
            include_hidden,
            expected_sequence,
            marks.cursor_filename,
            marks.selection,
        )
    }

    /// Sets (or, with an empty one, clears) the pane's quick
    /// filter, and says where `marks` landed. `on_no_match` says whether a
    /// filter matching nothing is refused; with `expected_sequence`, so is a
    /// request whose rows aren't the committed ones.
    pub fn set_name_filter_guarded(
        &self,
        id: &ListingId,
        filter: &PaneFilter,
        include_hidden: bool,
        marks: PaneMarks<'_>,
        on_no_match: OnNoMatch,
        expected_sequence: Option<u64>,
    ) -> Result<NameFilterResult, ListingLookupError> {
        self.inner
            .set_listing_name_filter_guarded(id, filter, include_hidden, marks, on_no_match, expected_sequence)
    }

    /// Which scratch files the user asked to see.
    pub fn scratch_visibility(&self) -> ScratchVisibility {
        self.inner.scratch_visibility()
    }

    /// Applies the user's scratch-visibility settings to every listing from its
    /// next read on; a listing already cached reconciles lazily, at its next read
    /// or mutation (`visible_rows.rs`).
    pub fn set_scratch_visibility(&self, visibility: ScratchVisibility) {
        self.inner.scratch.set(visibility);
    }
}
