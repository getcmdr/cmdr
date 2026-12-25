//! The quick filter's tag half: which rows a tag, or a tag and a name, keeps; what a tag nobody
//! has does; the fallback while `tag:` is still being typed; and how rows come and go as their
//! tags change under a filter.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::entry::{FileEntry, TagRef};
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::InMemoryVolume;

use super::diff::DiffChangeType;
use super::fact_sweep::{ListingWants, TagsState};
use super::path_index::lookup_probe;
use super::quick_filter::NameFilterResult;
use super::testing::{
    FakeTags, TestEngine, TestListing, TestListingGuard, hold_diffs, pending_changes, request, unique_listing_id,
};
use super::visible_rows::scan_probe;
use super::{ListingTag, OnNoMatch, PaneFilter, PaneMarks, PaneSelection, RefreshOutcome};

fn tagged(name: &str, tags: &[(&str, u8)]) -> FileEntry {
    let mut row = FileEntry::test_row(name, format!("/test/{name}"), false, false);
    row.tags = refs(tags);
    row
}

fn refs(tags: &[(&str, u8)]) -> Vec<TagRef> {
    tags.iter()
        .map(|(name, color)| TagRef {
            name: (*name).to_string(),
            color: *color,
        })
        .collect()
}

/// blue-report, both, plain, red-report, red-notes, to-do: one row per kind of match.
fn pane() -> TestListingGuard {
    TestListing::new()
        .include_hidden(false)
        .entries(vec![
            tagged("blue-report", &[("Blue", 4)]),
            tagged("both", &[("Red", 6), ("Blue", 4)]),
            tagged("plain", &[]),
            tagged("red-notes", &[("red", 6)]),
            tagged("red-report", &[("Red", 6)]),
            tagged("to-do", &[("To do", 3)]),
        ])
        .insert(&TestEngine::new(), "row-filter")
}

fn filter(name: &str, tags: &[&str]) -> PaneFilter {
    PaneFilter {
        name: name.to_string(),
        tags: tags.iter().map(|tag| (*tag).to_string()).collect(),
        name_fallback: None,
    }
}

fn set(listing: &TestListingGuard, asked: &PaneFilter, on_no_match: OnNoMatch) -> NameFilterResult {
    listing
        .engine()
        .set_name_filter_guarded(listing.id(), asked, false, PaneMarks::default(), on_no_match, None)
        .expect("listing is cached")
}

fn shown(listing: &TestListingGuard) -> Vec<String> {
    listing.with_listing(|l| l.pane_rows().iter().map(|e| e.listed_name().into_owned()).collect())
}

#[test]
fn any_of_the_tags_keeps_a_row_in_any_case() {
    let listing = pane();

    set(&listing, &filter("", &["RED"]), OnNoMatch::Refuse);
    assert_eq!(shown(&listing), ["both", "red-notes", "red-report"]);

    let result = set(&listing, &filter("", &["blue", "to do"]), OnNoMatch::Refuse);
    assert_eq!(shown(&listing), ["blue-report", "both", "to-do"]);
    assert_eq!(result.total_count, 3);
    assert!(result.unknown_tags.is_empty());
}

#[test]
fn a_tag_and_a_name_have_to_match_both() {
    let listing = pane();

    set(&listing, &filter("report", &["red"]), OnNoMatch::Refuse);

    assert_eq!(shown(&listing), ["red-report"]);
}

#[test]
fn a_tag_no_row_carries_is_ignored_and_named() {
    let listing = pane();

    let all = set(&listing, &filter("", &["re"]), OnNoMatch::Refuse);
    assert!(all.accepted);
    assert_eq!(all.total_count, 6, "part of a name filters nothing");
    assert_eq!(all.unknown_tags, ["re"]);

    let red = set(&listing, &filter("", &["red", "bl"]), OnNoMatch::Refuse);
    assert_eq!(red.total_count, 3);
    assert_eq!(red.unknown_tags, ["bl"]);

    let by_name = set(&listing, &filter("report", &["teal"]), OnNoMatch::Refuse);
    assert_eq!(shown(&listing), ["blue-report", "red-report"]);
    assert_eq!(by_name.unknown_tags, ["teal"]);
}

#[test]
fn a_tag_only_a_hidden_row_carries_is_unknown() {
    let listing = TestListing::new()
        .include_hidden(false)
        .entries(vec![
            FileEntry {
                is_hidden: true,
                ..tagged(".secret", &[("Green", 2)])
            },
            tagged("plain", &[]),
        ])
        .insert(&TestEngine::new(), "row-filter-hidden");

    let result = set(&listing, &filter("", &["green"]), OnNoMatch::Apply);

    assert_eq!(result.unknown_tags, ["green"]);
    assert_eq!(shown(&listing), ["plain"]);
}

#[test]
fn the_fallback_name_filters_when_the_whole_one_matches_nothing() {
    let listing = pane();
    let asked = PaneFilter {
        name_fallback: Some(String::new()),
        ..filter("tag", &[])
    };

    let result = set(&listing, &asked, OnNoMatch::Refuse);

    assert!(result.accepted, "typing `tag` goes on");
    assert!(result.used_fallback);
    assert_eq!(result.total_count, 6);

    let kept_part = PaneFilter {
        name_fallback: Some("report".into()),
        ..filter("report t", &["red"])
    };
    assert!(set(&listing, &kept_part, OnNoMatch::Refuse).used_fallback);
    assert_eq!(shown(&listing), ["red-report"]);
}

#[test]
fn the_fallback_stays_out_of_the_way_when_the_name_matches() {
    let listing = pane();
    let asked = PaneFilter {
        name_fallback: Some(String::new()),
        ..filter("t", &[])
    };

    let result = set(&listing, &asked, OnNoMatch::Refuse);

    assert!(!result.used_fallback);
    assert_eq!(
        shown(&listing),
        ["blue-report", "both", "red-notes", "red-report", "to-do"]
    );
}

#[test]
fn a_filter_nothing_matches_is_refused_after_both_rules_or_applied() {
    let listing = pane();
    set(&listing, &filter("notes", &[]), OnNoMatch::Refuse);

    let refused = set(&listing, &filter("notes", &["blue"]), OnNoMatch::Refuse);
    assert!(!refused.accepted);
    assert_eq!(shown(&listing), ["red-notes"], "the filter before it stays");

    let hopeless = PaneFilter {
        name_fallback: Some("zzz".into()),
        ..filter("zzz t", &[])
    };
    assert!(!set(&listing, &hopeless, OnNoMatch::Refuse).accepted);

    let picked = set(&listing, &filter("notes", &["blue"]), OnNoMatch::Apply);
    assert!(picked.accepted);
    assert_eq!(picked.total_count, 0);
}

#[test]
fn the_cursor_and_the_selection_follow_the_rows_a_tag_keeps() {
    let listing = pane();

    let result = listing
        .engine()
        .set_name_filter_guarded(
            listing.id(),
            &filter("", &["red"]),
            false,
            PaneMarks {
                cursor_filename: Some("red-report"),
                selection: Some(&PaneSelection::rows([0, 1, 4])),
            },
            OnNoMatch::Refuse,
            None,
        )
        .expect("listing is cached");

    assert_eq!(result.new_cursor_index, Some(2));
    assert_eq!(result.new_selected_indices, [0, 2], "blue-report left the selection");
}

#[test]
fn a_tag_change_adds_and_removes_the_row_under_a_tag_filter() {
    let listing = pane();
    set(&listing, &filter("", &["red"]), OnNoMatch::Refuse);
    hold_diffs(listing.engine(), listing.id());
    let inner = &listing.engine().inner;

    inner.apply_tags_to_listing(listing.id(), vec![("/test/plain".into(), refs(&[("Red", 6)]))]);
    inner.apply_tags_to_listing(listing.id(), vec![("/test/both".into(), refs(&[("Blue", 4)]))]);
    inner.apply_tags_to_listing(listing.id(), vec![("/test/to-do".into(), refs(&[]))]);

    let changes: Vec<_> = pending_changes(listing.engine(), listing.id())
        .into_iter()
        .map(|c| (c.change_type, c.entry.listed_name().into_owned(), c.index))
        .collect();
    assert_eq!(
        changes,
        [
            (DiffChangeType::Add, "plain".to_string(), 1),
            (DiffChangeType::Remove, "both".to_string(), 0),
        ],
        "and a row the filter hides on both sides says nothing"
    );
    assert_eq!(shown(&listing), ["plain", "red-notes", "red-report"]);
}

#[test]
fn a_filter_stays_when_the_last_row_loses_its_tag() {
    let listing = pane();
    set(&listing, &filter("", &["to do"]), OnNoMatch::Refuse);

    listing
        .engine()
        .inner
        .apply_tags_to_listing(listing.id(), vec![("/test/to-do".into(), Vec::new())]);
    assert!(shown(&listing).is_empty());

    let again = set(&listing, &filter("", &["to do", "x"]), OnNoMatch::Apply);
    assert_eq!(again.unknown_tags, ["x"], "the tag that filters now is no unknown one");
    assert!(shown(&listing).is_empty());
}

/// A pane on `/` whose tags are all read, filtered by Red with nothing else wanting tags.
async fn red_pane(tags: &Arc<FakeTags>, names: &[&str]) -> (TestEngine, TestListingGuard) {
    let engine = TestEngine::builder().tags(Arc::clone(tags) as _).build();
    let entries = names
        .iter()
        .map(|name| FileEntry::test_row(name, format!("/{name}"), false, false))
        .collect();
    engine
        .volumes
        .register("vol", Arc::new(InMemoryVolume::with_entries("Test Volume", entries)));
    let id = unique_listing_id("row-filter-red");
    let listing = TestListingGuard::adopt(&engine, id.clone());
    let mut open = request(&id, "vol", "/");
    open.wants = ListingWants { tags: true };
    super::testing::read_to_end(&engine, &open).await.expect("read");
    engine.tags(&id, true).await.expect("the tags are read");
    engine
        .set_name_filter_guarded(
            &id,
            &filter("", &["red"]),
            true,
            PaneMarks::default(),
            OnNoMatch::Refuse,
            None,
        )
        .expect("listing is cached");
    engine.set_wants(&id, ListingWants::default()).expect("cached");
    (engine, listing)
}

async fn shows(listing: &TestListingGuard, expected: &[&str]) {
    wait_until_async(Duration::from_secs(5), "the pane's rows follow their tags", || {
        shown(listing) == expected
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_re_read_keeps_a_tag_filtered_panes_rows() {
    let tags = FakeTags::new();
    tags.tag("/a.txt", &[("Red", 6)]);
    let (engine, listing) = red_pane(&tags, &["a.txt", "b.txt"]).await;
    assert_eq!(shown(&listing), ["a.txt"]);
    // Changed behind the pane's back, on a row the filter hides.
    tags.tag("/b.txt", &[("Red", 6)]);

    assert_eq!(engine.refresh(listing.id()).await, RefreshOutcome::Landed);

    assert!(shown(&listing).contains(&"a.txt".to_string()));
    shows(&listing, &["a.txt", "b.txt"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_tagged_file_shows_up_under_a_tag_filter() {
    let tags = FakeTags::new();
    tags.tag("/a.txt", &[("Red", 6)]);
    let (engine, listing) = red_pane(&tags, &["a.txt", "b.txt"]).await;
    tags.tag("/new.txt", &[("Red", 6)]);

    engine.observe_children(
        listing.id(),
        vec![(
            std::path::PathBuf::from("/new.txt"),
            Some(FileEntry::test_row("new.txt", "/new.txt", false, false)),
        )],
    );

    shows(&listing, &["a.txt", "new.txt"]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tag_filter_wants_tags_until_it_goes() {
    let tags = FakeTags::new();
    tags.tag("/a.txt", &[("Red", 6)]);
    let (engine, listing) = red_pane(&tags, &["a.txt"]).await;
    let state = || listing.with_listing(|l| l.tag_sweep.state);
    assert_eq!(
        state(),
        TagsState::Settled,
        "the pane says no, the filter still needs them"
    );

    engine
        .set_name_filter_guarded(
            listing.id(),
            &PaneFilter::default(),
            true,
            PaneMarks::default(),
            OnNoMatch::Refuse,
            None,
        )
        .expect("cached");

    assert_eq!(state(), TagsState::NotWanted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_listing_counts_its_tags_whatever_the_filter_hides() {
    let listing = pane();
    set(&listing, &filter("", &["to do"]), OnNoMatch::Refuse);
    listing
        .engine()
        .inner
        .write_cache()
        .get_mut(listing.id())
        .expect("cached")
        .0
        .mark_tags_settled();

    let tags = listing.engine().tags(listing.id(), false).await.expect("settled");

    let tag = |name: &str, color, count| ListingTag {
        name: name.into(),
        color,
        count,
    };
    assert_eq!(tags, [tag("Blue", 4, 2), tag("Red", 6, 3), tag("To do", 3, 1)]);
}

/// A pane of `rows` files filtered by Red, which only the first one has.
fn big_red_pane(rows: usize) -> TestListingGuard {
    let entries = (0..rows)
        .map(|i| tagged(&format!("{i:05}"), if i == 0 { &[("Red", 6)] } else { &[] }))
        .collect();
    let listing = TestListing::new()
        .entries(entries)
        .insert(&TestEngine::new(), "row-filter-big");
    set(&listing, &filter("", &["red"]), OnNoMatch::Refuse);
    assert_eq!(shown(&listing), ["00000"]);
    listing
}

/// ⌘R reads every row's tags again while a filter is on, a chunk at a time under the write lock
/// every pane waits for.
#[test]
fn a_chunk_that_changes_nothing_walks_a_big_filtered_listing_once() {
    const ROWS: usize = 5_000;
    let listing = big_red_pane(ROWS);
    let updates = (1..=500).map(|i| (format!("/test/{i:05}"), Vec::new())).collect();
    let before = lookup_probe::examined();

    listing.engine().inner.apply_tags_to_listing(listing.id(), updates);

    let examined = lookup_probe::examined() - before;
    assert!(
        examined <= (ROWS + 2 * 500) as u64,
        "one map and a look per path, not a walk each: {examined}"
    );
}

#[test]
fn a_chunk_of_tag_changes_rebuilds_a_big_filtered_listings_rows_once() {
    const ROWS: usize = 5_000;
    let listing = big_red_pane(ROWS);
    hold_diffs(listing.engine(), listing.id());
    let mut updates: Vec<_> = (1..=500)
        .map(|i| (format!("/test/{i:05}"), refs(&[("Red", 6)])))
        .collect();
    updates.push(("/test/00000".into(), Vec::new()));
    let (scans, looks) = (scan_probe::examined(), lookup_probe::examined());

    listing.engine().inner.apply_tags_to_listing(listing.id(), updates);

    let scanned = scan_probe::examined() - scans;
    assert!(scanned <= 2 * ROWS as u64, "the rows before and after: {scanned}");
    let looked = lookup_probe::examined() - looks;
    assert!(looked <= (ROWS + 2 * 501) as u64, "one map: {looked}");
    let rows = shown(&listing);
    assert_eq!((rows.len(), rows[0].as_str()), (500, "00001"));
    // The changes, applied the way a pane does, give the rows it now shows.
    let changes = pending_changes(listing.engine(), listing.id());
    assert_eq!(changes.len(), 501);
    assert!(changes.iter().all(|c| match c.change_type {
        DiffChangeType::Add => rows[c.index] == c.entry.listed_name(),
        DiffChangeType::Remove => c.index == 0 && c.entry.listed_name() == "00000",
        DiffChangeType::Modify | DiffChangeType::Move => false,
    }));
}

#[test]
fn a_row_that_stays_under_a_tag_filter_is_modified_where_it_now_is() {
    let listing = pane();
    set(&listing, &filter("", &["red"]), OnNoMatch::Refuse);
    hold_diffs(listing.engine(), listing.id());

    // `both` goes, so `red-report` moves up a row, and it gains a tag at the same time.
    listing.engine().inner.apply_tags_to_listing(
        listing.id(),
        vec![
            ("/test/red-report".into(), refs(&[("Red", 6), ("Blue", 4)])),
            ("/test/both".into(), Vec::new()),
        ],
    );

    let changes: Vec<_> = pending_changes(listing.engine(), listing.id())
        .into_iter()
        .map(|c| (c.change_type, c.entry.listed_name().into_owned(), c.index))
        .collect();
    assert_eq!(
        changes,
        [
            (DiffChangeType::Modify, "red-report".to_string(), 1),
            (DiffChangeType::Remove, "both".to_string(), 0),
        ]
    );
}
