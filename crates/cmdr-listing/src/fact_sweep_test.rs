//! The tag sweep, the first-load hold, and the re-sort hold, driven through an engine whose
//! `TagReader` is a scripted fake (`FakeTags`).

use crate::testing::unique_listing_id;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::entry::{FileEntry, TagRef};
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{InMemoryVolume, ListingPhase};
use cmdr_sort::{DirectorySortMode, SortColumn, SortOrder};

use super::fact_sweep::{ListingWants, TAG_CHUNK, TagsState};
use super::lookup_error::ListingLookupError;
use super::testing::{FakeTags, TestEngine, TestListing, TestListingGuard, request};
use super::{ListingId, Listings, PaneMarks};

fn row(name: &str) -> FileEntry {
    FileEntry::test_row(name, format!("/test/{name}"), false, false)
}

fn rows(count: usize) -> Vec<FileEntry> {
    (0..count).map(|i| row(&format!("file_{i:05}.txt"))).collect()
}

fn engine_with(tags: &Arc<FakeTags>) -> TestEngine {
    TestEngine::builder().tags(Arc::clone(tags) as _).build()
}

fn insert(engine: &TestEngine, entries: Vec<FileEntry>, sort_by: SortColumn) -> TestListingGuard {
    TestListing::new()
        .path("/test")
        .sort(sort_by, SortOrder::Ascending, DirectorySortMode::LikeFiles)
        .entries(entries)
        .insert(engine, "fact-sweep")
}

fn state(listing: &TestListingGuard) -> TagsState {
    listing.with_listing(|l| l.tag_sweep.state)
}

async fn settled(listing: &TestListingGuard) {
    wait_until_async(Duration::from_secs(5), "the sweep settles", || {
        state(listing) == TagsState::Settled
    })
    .await;
}

const WANT_TAGS: ListingWants = ListingWants { tags: true };

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_that_wants_tags_gets_every_row_swept_in_chunks_and_settled() {
    let tags = FakeTags::new();
    let total = TAG_CHUNK * 2 + 200;
    for i in 0..total {
        if i % 3 == 0 {
            tags.tag(&format!("/test/file_{i:05}.txt"), &[("Red", 6)]);
        }
    }
    let engine = engine_with(&tags);
    let listing = insert(&engine, rows(total), SortColumn::Name);
    assert_eq!(state(&listing), TagsState::NotWanted);

    engine.set_wants(listing.id(), WANT_TAGS).expect("listing is cached");
    settled(&listing).await;

    assert_eq!(tags.chunk_sizes(), [TAG_CHUNK, TAG_CHUNK, 200]);
    let entries = listing.entries();
    assert_eq!(entries.iter().filter(|e| !e.tags.is_empty()).count(), total.div_ceil(3));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_tag_is_read_until_a_pane_wants_them() {
    let tags = FakeTags::new();
    let engine = engine_with(&tags);
    let listing = insert(&engine, rows(10), SortColumn::Name);

    engine.set_wants(listing.id(), ListingWants::default()).expect("cached");
    // allowed-test-sleep: proving nothing happens needs a window to watch; there is no event to wait on
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(tags.chunk_sizes().is_empty(), "nothing wants tags");
    assert_eq!(state(&listing), TagsState::NotWanted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_that_cannot_hold_tags_is_never_swept() {
    let tags = FakeTags::unreadable();
    let engine = engine_with(&tags);
    engine.volumes.register("vol", in_memory_with(&["a.txt", "b.txt"]));
    let id = unique_listing_id("sweep-unreadable");
    let listing = TestListingGuard::adopt(&engine, id.clone());
    super::testing::read_to_end(&engine, &request(&id, "vol", "/"))
        .await
        .expect("read");

    engine.set_wants(listing.id(), WANT_TAGS).expect("cached");
    // allowed-test-sleep: proving nothing happens needs a window to watch; there is no event to wait on
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(tags.chunk_sizes().is_empty());
    assert_eq!(state(&listing), TagsState::NotWanted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_the_listing_stops_the_sweep() {
    let tags = FakeTags::gated();
    let engine = engine_with(&tags);
    let listing = insert(&engine, rows(TAG_CHUNK * 4), SortColumn::Name);

    engine.set_wants(listing.id(), WANT_TAGS).expect("cached");
    tags.release(1);
    wait_until_async(Duration::from_secs(5), "the first chunk is read", || {
        tags.chunk_sizes().len() == 1
    })
    .await;

    engine.end(listing.id());
    tags.release(10);
    // allowed-test-sleep: proving nothing happens needs a window to watch; there is no event to wait on
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert!(
        tags.chunk_sizes().len() < 4,
        "the sweep stopped, read {:?}",
        tags.chunk_sizes()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wants_turning_off_mid_sweep_calls_it_off() {
    let tags = FakeTags::gated();
    let engine = engine_with(&tags);
    let listing = insert(&engine, rows(TAG_CHUNK * 4), SortColumn::Name);
    let id = listing.id();

    engine.set_wants(id, WANT_TAGS).expect("cached");
    tags.release(1);
    wait_until_async(Duration::from_secs(5), "the first chunk is read", || {
        tags.chunk_sizes().len() == 1
    })
    .await;

    engine.set_wants(id, ListingWants::default()).expect("cached");
    assert_eq!(state(&listing), TagsState::NotWanted);
    tags.release(10);
    // allowed-test-sleep: proving nothing happens needs a window to watch; there is no event to wait on
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert!(
        tags.chunk_sizes().len() < 4,
        "the sweep stopped, read {:?}",
        tags.chunk_sizes()
    );
    assert_eq!(state(&listing), TagsState::NotWanted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wanting_tags_again_after_calling_them_off_sweeps_again() {
    let tags = FakeTags::new();
    let engine = engine_with(&tags);
    let listing = insert(&engine, rows(5), SortColumn::Name);
    let id = listing.id();

    engine.set_wants(id, WANT_TAGS).expect("cached");
    settled(&listing).await;
    engine.set_wants(id, ListingWants::default()).expect("cached");
    assert_eq!(state(&listing), TagsState::NotWanted);

    tags.tag("/test/file_00000.txt", &[("Blue", 4)]);
    engine.set_wants(id, WANT_TAGS).expect("cached");
    settled(&listing).await;

    assert_eq!(tags.chunk_sizes().len(), 2);
    assert_eq!(listing.entries()[0].tags.len(), 1);
}

fn in_memory_with(names: &[&str]) -> Arc<InMemoryVolume> {
    let entries = names.iter().map(|name| row_at_root(name)).collect();
    Arc::new(InMemoryVolume::with_entries("Test Volume", entries))
}

fn row_at_root(name: &str) -> FileEntry {
    FileEntry::test_row(name, format!("/{name}"), false, false)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_load_sorted_by_tags_reports_progress_and_completes_sorted_and_settled() {
    let tags = FakeTags::new();
    tags.tag("/zulu.txt", &[("Alpha", 0)]);
    tags.tag("/yankee.txt", &[("Beta", 0)]);
    let engine = engine_with(&tags);
    engine
        .volumes
        .register("vol", in_memory_with(&["zulu.txt", "yankee.txt", "plain.txt"]));
    let id = unique_listing_id("hold-first");
    let listing = TestListingGuard::adopt(&engine, id.clone());
    let mut req = request(&id, "vol", "/");
    req.sort_by = SortColumn::Tags;

    super::testing::read_to_end(&engine, &req).await.expect("read");

    assert_eq!(listing.entry_names(), ["zulu.txt", "yankee.txt", "plain.txt"]);
    assert_eq!(state(&listing), TagsState::Settled);
    let phases = engine.events.phases.lock().unwrap().clone();
    assert!(
        phases
            .iter()
            .any(|(_, p)| matches!(p, ListingPhase::ReadingTags { done: 3, total: 3 })),
        "{phases:?}"
    );
    let effective = engine.events.effective_sorts.lock().unwrap().clone();
    assert_eq!(effective, [(id, SortColumn::Tags)]);
    // The hold read each row once, before the pane heard "complete".
    let sequence = engine.events.sequence();
    let read = sequence.iter().position(|k| *k == "progress").expect("progress");
    let complete = sequence.iter().position(|k| *k == "complete").expect("complete");
    assert!(read < complete);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_load_sorted_by_tags_on_a_volume_without_tags_sorts_by_name_and_reads_nothing() {
    let tags = FakeTags::unreadable();
    let engine = engine_with(&tags);
    engine.volumes.register("vol", in_memory_with(&["b.txt", "a.txt"]));
    let id = unique_listing_id("hold-unreadable");
    let listing = TestListingGuard::adopt(&engine, id.clone());
    let mut req = request(&id, "vol", "/");
    req.sort_by = SortColumn::Tags;

    super::testing::read_to_end(&engine, &req).await.expect("read");

    assert_eq!(listing.entry_names(), ["a.txt", "b.txt"]);
    assert!(tags.chunk_sizes().is_empty());
    assert_eq!(
        engine.events.effective_sorts.lock().unwrap().clone(),
        [(id, SortColumn::Name)]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_that_wants_tags_on_open_starts_its_sweep_before_the_pane_hears_complete() {
    let tags = FakeTags::new();
    let engine = engine_with(&tags);
    engine.volumes.register("vol", in_memory_with(&["a.txt", "b.txt"]));
    let id = unique_listing_id("initial-wants");
    let listing = TestListingGuard::adopt(&engine, id.clone());
    let mut req = request(&id, "vol", "/");
    req.wants = WANT_TAGS;

    super::testing::read_to_end(&engine, &req).await.expect("read");
    settled(&listing).await;

    assert_eq!(tags.chunk_sizes(), [2]);
}

fn tagged_listing(tags: &Arc<FakeTags>, engine: &TestEngine) -> TestListingGuard {
    for (name, tag) in [("a.txt", "Zulu"), ("b.txt", "Alpha"), ("c.txt", "Mike")] {
        tags.tag(&format!("/test/{name}"), &[(tag, 0)]);
    }
    insert(engine, vec![row("a.txt"), row("b.txt"), row("c.txt")], SortColumn::Name)
}

async fn resort(engine: &TestEngine, listing: &TestListingGuard, by: SortColumn) -> Result<(), ListingLookupError> {
    engine
        .resort_settled(
            listing.id(),
            (by, SortOrder::Ascending, DirectorySortMode::LikeFiles),
            true,
            PaneMarks::default(),
            None,
        )
        .await
        .map(|_| ())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_re_sort_to_tags_waits_for_the_tags_then_sorts() {
    let tags = FakeTags::gated();
    let engine = engine_with(&tags);
    let listing = tagged_listing(&tags, &engine);
    let id = listing.id();

    let pending = tokio::spawn({
        let engine = Listings::clone(&engine);
        let id = id.clone();
        async move {
            engine
                .resort_settled(
                    &id,
                    (SortColumn::Tags, SortOrder::Ascending, DirectorySortMode::LikeFiles),
                    true,
                    PaneMarks::default(),
                    None,
                )
                .await
        }
    });
    // allowed-test-sleep: proving nothing happens needs a window to watch; there is no event to wait on
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!pending.is_finished(), "it holds until the tags are read");
    assert_eq!(
        listing.entry_names(),
        ["a.txt", "b.txt", "c.txt"],
        "rows stay put meanwhile"
    );

    tags.release(1);
    let result = pending.await.expect("joined").expect("sorted");

    assert_eq!(result.effective_sort_by, SortColumn::Tags);
    assert_eq!(listing.entry_names(), ["b.txt", "c.txt", "a.txt"]);
    let phases = engine.events.phases.lock().unwrap().clone();
    assert!(
        phases
            .iter()
            .any(|(_, p)| matches!(p, ListingPhase::ReadingTags { .. })),
        "{phases:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_re_sort_to_tags_on_a_settled_listing_does_not_wait() {
    let tags = FakeTags::new();
    let engine = engine_with(&tags);
    let listing = tagged_listing(&tags, &engine);
    engine.set_wants(listing.id(), WANT_TAGS).expect("cached");
    settled(&listing).await;

    resort(&engine, &listing, SortColumn::Tags).await.expect("sorted");

    assert_eq!(listing.entry_names(), ["b.txt", "c.txt", "a.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_newer_re_sort_supersedes_a_waiting_one_and_calls_off_the_sweep() {
    let tags = FakeTags::gated();
    let engine = engine_with(&tags);
    let listing = tagged_listing(&tags, &engine);
    let id = listing.id();

    let waiting = tokio::spawn({
        let engine = Listings::clone(&engine);
        let id = id.clone();
        async move {
            engine
                .resort_settled(
                    &id,
                    (SortColumn::Tags, SortOrder::Ascending, DirectorySortMode::LikeFiles),
                    true,
                    PaneMarks::default(),
                    None,
                )
                .await
        }
    });
    // allowed-test-sleep: proving nothing happens needs a window to watch; there is no event to wait on
    tokio::time::sleep(Duration::from_millis(150)).await;

    // Escape: back to the previous column.
    resort(&engine, &listing, SortColumn::Name)
        .await
        .expect("name sort answers at once");

    let outcome = waiting.await.expect("joined");
    assert!(
        matches!(outcome, Err(ListingLookupError::Superseded { .. })),
        "{outcome:?}"
    );
    assert_eq!(state(&listing), TagsState::NotWanted, "nobody wants the tags now");
    assert_eq!(listing.entry_names(), ["a.txt", "b.txt", "c.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_re_sort_on_a_listing_that_ended_says_gone() {
    let tags = FakeTags::gated();
    let engine = engine_with(&tags);
    let listing = tagged_listing(&tags, &engine);
    let id = listing.id();
    let waiting = tokio::spawn({
        let engine = Listings::clone(&engine);
        let id = id.clone();
        async move {
            engine
                .resort_settled(
                    &id,
                    (SortColumn::Tags, SortOrder::Ascending, DirectorySortMode::LikeFiles),
                    true,
                    PaneMarks::default(),
                    None,
                )
                .await
        }
    });
    // allowed-test-sleep: proving nothing happens needs a window to watch; there is no event to wait on
    tokio::time::sleep(Duration::from_millis(100)).await;
    engine.end(id);
    tags.release(1);
    let outcome = waiting.await.expect("joined");
    assert!(matches!(outcome, Err(ListingLookupError::Gone { .. })), "{outcome:?}");
    let _: &ListingId = id;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tag_change_re_places_its_row_under_tags_only() {
    let tags = FakeTags::new();
    let engine = engine_with(&tags);
    let by_tags = tagged_listing(&tags, &engine);
    engine.set_wants(by_tags.id(), WANT_TAGS).expect("cached");
    settled(&by_tags).await;
    resort(&engine, &by_tags, SortColumn::Tags).await.expect("sorted");
    assert_eq!(by_tags.entry_names(), ["b.txt", "c.txt", "a.txt"]);

    // `a.txt` gains a tag that sorts first.
    let moved = vec![(
        "/test/a.txt".to_string(),
        vec![TagRef {
            name: "Aardvark".into(),
            color: 0,
        }],
    )];
    by_tags
        .engine()
        .inner
        .apply_tags_to_listing(by_tags.id(), moved.clone());
    assert_eq!(by_tags.entry_names(), ["a.txt", "b.txt", "c.txt"]);

    // Under a Name sort the same write moves nothing.
    let by_name = insert(
        &engine,
        vec![row("a.txt"), row("b.txt"), row("c.txt")],
        SortColumn::Name,
    );
    by_name.engine().inner.apply_tags_to_listing(by_name.id(), moved);
    assert_eq!(by_name.entry_names(), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(by_name.entries()[0].tags.len(), 1);
}

/// A path whose read failed keeps the sweep from settling until one retry reads it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_read_is_retried_once_before_the_sweep_settles() {
    let tags = FakeTags::new();
    let engine = engine_with(&tags);
    let listing = tagged_listing(&tags, &engine);
    tags.fail("/test/a.txt", 1);

    resort(&engine, &listing, SortColumn::Tags).await.expect("sorted");

    assert_eq!(tags.chunk_sizes(), [3, 1], "the failed path is read again, alone");
    assert_eq!(
        listing.entry_names(),
        ["b.txt", "c.txt", "a.txt"],
        "Zulu, read on the retry"
    );
}

/// A path that fails again after its retry still lets the hold end, and stays out of every
/// update: its row keeps the tags it had, never blanked to "untagged".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_path_that_keeps_failing_settles_with_its_old_tags_after_one_retry() {
    let tags = FakeTags::new();
    let engine = engine_with(&tags);
    let mut known = row("a.txt");
    known.tags = vec![TagRef {
        name: "Alpha".into(),
        color: 0,
    }];
    tags.tag("/test/b.txt", &[("Mike", 0)]);
    let listing = insert(&engine, vec![known, row("b.txt")], SortColumn::Name);
    tags.fail("/test/a.txt", usize::MAX);

    resort(&engine, &listing, SortColumn::Tags)
        .await
        .expect("the hold ends");

    assert_eq!(tags.chunk_sizes(), [2, 1], "exactly one retry");
    assert_eq!(state(&listing), TagsState::Settled);
    assert_eq!(listing.entries()[0].tags[0].name, "Alpha", "never blanked");
    assert_eq!(listing.entry_names(), ["a.txt", "b.txt"]);
}

/// Leaving the Tags sort with no pane wanting tags calls the tags off, so the watcher stops keeping
/// them fresh AND a later Tags sort reads them again rather than trusting a stale `Settled`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_the_tags_sort_with_no_wants_calls_the_tags_off() {
    let tags = FakeTags::new();
    let engine = engine_with(&tags);
    let listing = tagged_listing(&tags, &engine);
    resort(&engine, &listing, SortColumn::Tags).await.expect("sorted");
    assert_eq!(state(&listing), TagsState::Settled);

    resort(&engine, &listing, SortColumn::Name).await.expect("sorted");

    assert_eq!(state(&listing), TagsState::NotWanted, "nobody wants the tags now");
    resort(&engine, &listing, SortColumn::Tags).await.expect("sorted");
    assert_eq!(tags.chunk_sizes(), [3, 3], "a later Tags sort reads every row again");
}
