//! Tags across the row changes that read none: a full re-read, an added file, and a changed
//! one. The `TagReader` is a scripted fake (`FakeTags`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::entry::{FileEntry, TagRef};
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::InMemoryVolume;
use cmdr_sort::{DirectorySortMode, SortColumn, SortOrder};

use super::fact_sweep::{ListingWants, TAG_CHUNK, TagsState};
use super::testing::{FakeTags, TestEngine, TestListing, TestListingGuard, request, unique_listing_id};
use super::{PaneMarks, RefreshOutcome};

const WANT_TAGS: ListingWants = ListingWants { tags: true };

fn row(name: &str) -> FileEntry {
    FileEntry::test_row(name, format!("/{name}"), false, false)
}

/// A pane on `/` of a volume holding `names`, opened wanting tags and with all of them read.
async fn settled_pane(tags: &Arc<FakeTags>, names: &[&str]) -> (TestEngine, TestListingGuard) {
    let engine = TestEngine::builder().tags(Arc::clone(tags) as _).build();
    let entries = names.iter().map(|name| row(name)).collect();
    engine
        .volumes
        .register("vol", Arc::new(InMemoryVolume::with_entries("Test Volume", entries)));
    let id = unique_listing_id("tag-rows");
    let listing = TestListingGuard::adopt(&engine, id.clone());
    let mut open = request(&id, "vol", "/");
    open.wants = WANT_TAGS;
    super::testing::read_to_end(&engine, &open).await.expect("read");
    wait_until_async(Duration::from_secs(5), "the sweep settles", || {
        state(&listing) == TagsState::Settled
    })
    .await;
    (engine, listing)
}

fn state(listing: &TestListingGuard) -> TagsState {
    listing.with_listing(|l| l.tag_sweep.state)
}

fn tags_of(listing: &TestListingGuard, name: &str) -> Vec<String> {
    let entries = listing.entries();
    let entry = entries.iter().find(|e| e.name == *name).expect("the row is there");
    entry.tags.iter().map(|tag| tag.name.clone()).collect()
}

async fn reads_as(listing: &TestListingGuard, name: &str, expected: &[&str]) {
    wait_until_async(Duration::from_secs(5), "the row's tags are read", || {
        tags_of(listing, name) == expected
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_re_read_keeps_every_rows_tags_and_stays_settled() {
    let tags = FakeTags::new();
    tags.tag("/b.txt", &[("Red", 6)]);
    let (engine, listing) = settled_pane(&tags, &["a.txt", "b.txt"]).await;
    // Every later read fails, so what shows is what the re-read carried over.
    tags.fail("/a.txt", usize::MAX);
    tags.fail("/b.txt", usize::MAX);

    assert_eq!(engine.refresh(listing.id()).await, RefreshOutcome::Landed);

    assert_eq!(tags_of(&listing, "b.txt"), ["Red"]);
    assert_eq!(
        state(&listing),
        TagsState::Settled,
        "no cover over rows that kept their tags"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_re_read_sorted_by_tags_keeps_the_order() {
    let tags = FakeTags::new();
    tags.tag("/c.txt", &[("Alpha", 0)]);
    tags.tag("/b.txt", &[("Beta", 0)]);
    let (engine, listing) = settled_pane(&tags, &["a.txt", "b.txt", "c.txt"]).await;
    engine
        .resort_settled(
            listing.id(),
            (SortColumn::Tags, SortOrder::Ascending, DirectorySortMode::LikeFiles),
            true,
            PaneMarks::default(),
            None,
        )
        .await
        .expect("sorted");
    for name in ["/a.txt", "/b.txt", "/c.txt"] {
        tags.fail(name, usize::MAX);
    }

    engine.refresh(listing.id()).await;

    assert_eq!(listing.entry_names(), ["c.txt", "b.txt", "a.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_re_read_reads_the_tags_again_while_a_pane_wants_them() {
    let tags = FakeTags::new();
    tags.tag("/a.txt", &[("Red", 6)]);
    let (engine, listing) = settled_pane(&tags, &["a.txt", "b.txt"]).await;
    // Changed behind the pane's back: one row lost its tag, the other gained one.
    tags.tag("/a.txt", &[]);
    tags.tag("/b.txt", &[("Blue", 4)]);

    engine.refresh(listing.id()).await;

    reads_as(&listing, "a.txt", &[]).await;
    reads_as(&listing, "b.txt", &["Blue"]).await;
    assert_eq!(state(&listing), TagsState::Settled);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_and_a_changed_file_get_their_tags_read() {
    let tags = FakeTags::new();
    let (engine, listing) = settled_pane(&tags, &["a.txt"]).await;
    tags.tag("/new.txt", &[("Red", 6)]);
    tags.tag("/a.txt", &[("Blue", 4)]);
    let mut changed = row("a.txt");
    changed.size = Some(9);

    engine.observe_children(
        listing.id(),
        vec![
            (PathBuf::from("/new.txt"), Some(row("new.txt"))),
            (PathBuf::from("/a.txt"), Some(changed)),
        ],
    );

    reads_as(&listing, "new.txt", &["Red"]).await;
    reads_as(&listing, "a.txt", &["Blue"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_arrives_during_the_sweep_gets_its_tags_read() {
    let tags = FakeTags::gated();
    tags.tag("/test/new.txt", &[("Red", 6)]);
    let engine = TestEngine::builder().tags(Arc::clone(&tags) as _).build();
    let rows = (0..TAG_CHUNK * 2)
        .map(|i| FileEntry::test_row(format!("{i:05}.txt"), format!("/test/{i:05}.txt"), false, false))
        .collect();
    let listing = TestListing::new().entries(rows).insert(&engine, "tag-rows-sweep");
    engine.set_wants(listing.id(), WANT_TAGS).expect("cached");

    engine.directory_changed(
        &test_volume_id("root"),
        &super::testing::app_text("/test"),
        cmdr_fs::volume::DirectoryChange::Added(FileEntry::test_row("new.txt", "/test/new.txt", false, false)),
    );
    tags.release(10);

    reads_as(&listing, "new.txt", &["Red"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_re_read_reads_no_tag_when_no_pane_wants_them() {
    let tags = FakeTags::new();
    let (engine, listing) = settled_pane(&tags, &["a.txt"]).await;
    engine
        .set_wants(listing.id(), ListingWants::default())
        .expect("the listing is cached");
    let before = tags.chunk_sizes().len();

    engine.refresh(listing.id()).await;

    let queued = listing.with_listing(|l| l.tag_sweep.rows.is_empty() && !l.tag_sweep.rows.is_draining);
    assert!(queued, "nothing is queued, so nothing will be read");
    assert_eq!(tags.chunk_sizes().len(), before);
}

#[test]
fn a_re_read_row_that_brought_its_own_tags_keeps_them() {
    let red = || {
        vec![TagRef {
            name: "Red".into(),
            color: 6,
        }]
    };
    let blue = || {
        vec![TagRef {
            name: "Blue".into(),
            color: 4,
        }]
    };
    let known = [
        FileEntry {
            tags: red(),
            ..row("a.txt")
        },
        FileEntry {
            tags: red(),
            ..row("b.txt")
        },
    ];
    let mut reread = [
        FileEntry {
            tags: blue(),
            ..row("a.txt")
        },
        row("b.txt"),
        row("c.txt"),
    ];

    super::tag_rows::carry_tags(&known, &mut reread);

    assert_eq!(reread[0].tags, blue());
    assert_eq!(reread[1].tags, red());
    assert!(reread[2].tags.is_empty());
}

/// The sweep reads each row once, so a row it has read can still be another file by the time it's done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_replaced_during_the_sweep_loses_the_old_ones_tags() {
    let tags = FakeTags::gated();
    tags.tag("/00000", &[("Red", 6)]);
    let engine = TestEngine::builder().tags(Arc::clone(&tags) as _).build();
    let entries = (0..TAG_CHUNK * 2).map(|i| row(&format!("{i:05}"))).collect();
    engine
        .volumes
        .register("vol", Arc::new(InMemoryVolume::with_entries("Test Volume", entries)));
    let id = unique_listing_id("tag-rows-replaced");
    let listing = TestListingGuard::adopt(&engine, id.clone());
    super::testing::read_to_end(&engine, &request(&id, "vol", "/"))
        .await
        .expect("read");
    engine.set_wants(&id, WANT_TAGS).expect("cached");
    tags.release(1);
    reads_as(&listing, "00000", &["Red"]).await;

    // Another file takes the name, with no tag, and the folder is read again before the sweep is done.
    tags.tag("/00000", &[]);
    assert_eq!(engine.refresh(&id).await, RefreshOutcome::Landed);
    tags.release(20);

    reads_as(&listing, "00000", &[]).await;
    wait_until_async(Duration::from_secs(5), "the sweep settles", || {
        state(&listing) == TagsState::Settled
    })
    .await;
}
