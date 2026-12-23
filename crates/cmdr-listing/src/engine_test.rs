//! Two engines share nothing: each owns its listings, its diff queue, and its
//! background work, and dropping one lets it go.

use crate::RowSpan;
use crate::listing_id::ListingId;
use crate::testing::test_listing_id;
use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::RwLockIgnorePoison;

use super::cached_listing::CachedListing;
use super::engine::Listings;
use super::lookup_error::ListingLookupError;
use super::pipeline::{OverlayRows, Prepared};
use cmdr_sort::{DirectorySortMode, SortColumn, SortOrder};

const DIR: &str = "/two-engines";

fn entry(name: &str) -> FileEntry {
    FileEntry::test_row(name, format!("{DIR}/{name}"), false, false)
}

/// Puts a one-row listing under `listing_id` into `engine`'s cache.
fn insert_listing(engine: &Listings, listing_id: &ListingId) {
    let inner = &engine.inner;
    let listing = CachedListing::new(
        inner,
        test_volume_id("root"),
        super::testing::app(DIR).to_owned(),
        Prepared::for_test(vec![entry("a.txt")], OverlayRows::Recounted(0)),
        true,
        SortColumn::Name,
        SortOrder::Ascending,
        DirectorySortMode::LikeFiles,
    );
    inner.cache.write_ignore_poison().insert(listing_id.clone(), listing);
}

#[test]
fn a_listing_in_one_engine_is_invisible_to_another() {
    let first = Listings::detached();
    let second = Listings::detached();
    let shared = test_listing_id("shared-id");
    insert_listing(&first, &shared);

    let rows = first
        .inner
        .get_file_range(&shared, RowSpan { start: 0, count: 10 }, true)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(matches!(
        second
            .inner
            .get_file_range(&shared, RowSpan { start: 0, count: 10 }, true),
        Err(ListingLookupError::Gone { .. })
    ));

    // A patch lands in the engine that holds the listing, and its diff queues
    // there: the other engine has neither. Held, so no flush races the read.
    first.inner.diffs.hold(&shared);
    assert!(first.inner.insert_entry_sorted(&shared, entry("b.txt")).is_some());
    assert!(second.inner.insert_entry_sorted(&shared, entry("b.txt")).is_none());
    assert_eq!(first.inner.diffs.pending_batches(&shared).len(), 1);
    assert!(second.inner.diffs.pending_batches(&shared).is_empty());
}

#[test]
fn a_dropped_engine_is_gone_even_with_its_reaper_running() {
    let engine = Listings::detached();
    engine.start_orphan_reaper();
    let weak = Arc::downgrade(&engine.inner);

    drop(engine);

    // The reaper's loop holds the engine weakly, so nothing keeps it alive.
    assert!(weak.upgrade().is_none());
}
