//! Reading a listing's tags for the filter: it waits for every row, says how far it is, and ends
//! when nobody wants them.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::ListingPhase;

use super::fact_sweep::{ListingWants, TAG_CHUNK};
use super::testing::{FakeTags, TestEngine, TestListing, TestListingGuard};
use super::{ListingLookupError, ListingTag, Listings};

const WANT_TAGS: ListingWants = ListingWants { tags: true };

fn pane(tags: &Arc<FakeTags>, rows: usize) -> (TestEngine, TestListingGuard) {
    let engine = TestEngine::builder().tags(Arc::clone(tags) as _).build();
    let rows = (0..rows)
        .map(|i| FileEntry::test_row(&format!("{i:05}"), format!("/test/{i:05}"), false, false))
        .collect();
    let listing = TestListing::new().entries(rows).insert(&engine, "tag-counts");
    (engine, listing)
}

type Read = tokio::task::JoinHandle<Result<Vec<ListingTag>, ListingLookupError>>;

/// Starts the read and returns once it waits on the sweep.
async fn waiting_read(engine: &TestEngine, listing: &TestListingGuard) -> Read {
    let read = tokio::spawn({
        let (engine, id) = (Listings::clone(engine), listing.id().clone());
        async move { engine.tags(&id, true).await }
    });
    wait_until_async(Duration::from_secs(5), "the read waits", || {
        listing.with_listing(|l| l.tag_sweep.readers == 1)
    })
    .await;
    read
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_waits_for_every_row_and_reports_progress() {
    let tags = FakeTags::gated();
    tags.tag("/test/00000", &[("Red", 6)]);
    tags.tag(&format!("/test/{:05}", TAG_CHUNK), &[("Red", 6), ("Later", 0)]);
    let (engine, listing) = pane(&tags, TAG_CHUNK + 1);
    engine.set_wants(listing.id(), WANT_TAGS).expect("cached");
    let read = waiting_read(&engine, &listing).await;

    tags.release(1);
    wait_until_async(Duration::from_secs(5), "the first chunk is reported", || {
        engine
            .events
            .phases
            .lock()
            .unwrap()
            .iter()
            .any(|(_, phase)| matches!(phase, ListingPhase::ReadingTags { done: 500, total: 501 }))
    })
    .await;
    assert!(!read.is_finished(), "one row is still unread");
    tags.release(1);

    let found = read.await.expect("joined").expect("read");
    let found: Vec<_> = found.iter().map(|tag| (tag.name.as_str(), tag.count)).collect();
    assert_eq!(found, [("Later", 1), ("Red", 2)]);
    assert_eq!(listing.with_listing(|l| l.tag_sweep.readers), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_ends_as_superseded_once_nobody_wants_the_tags() {
    let tags = FakeTags::gated();
    let (engine, listing) = pane(&tags, 3);
    engine.set_wants(listing.id(), WANT_TAGS).expect("cached");
    let read = waiting_read(&engine, &listing).await;

    engine.set_wants(listing.id(), ListingWants::default()).expect("cached");

    let outcome = read.await.expect("joined");
    assert!(
        matches!(outcome, Err(ListingLookupError::Superseded { .. })),
        "{outcome:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_reads_nothing_when_no_pane_said_it_wants_them() {
    let tags = FakeTags::new();
    let (engine, listing) = pane(&tags, 3);

    let outcome = engine.tags(listing.id(), true).await;

    assert!(
        matches!(outcome, Err(ListingLookupError::Superseded { .. })),
        "{outcome:?}"
    );
    assert!(tags.chunk_sizes().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_that_closes_ends_the_read_as_gone() {
    let tags = FakeTags::gated();
    let (engine, listing) = pane(&tags, 3);
    engine.set_wants(listing.id(), WANT_TAGS).expect("cached");
    let read = waiting_read(&engine, &listing).await;

    engine.end(listing.id());

    let outcome = read.await.expect("joined");
    assert!(matches!(outcome, Err(ListingLookupError::Gone { .. })), "{outcome:?}");
}
