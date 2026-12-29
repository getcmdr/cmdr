//! Tests for `files_around`: going through a pane's files one at a time.

use std::collections::HashSet;

use cmdr_fs::entry::FileEntry;

use super::testing::{TestEngine, TestListing, TestListingGuard, publish_replacement};
use super::{DirectorySortMode, OnNoMatch, PaneFilter, PaneMarks, SortColumn, SortOrder};

/// `dir/` makes a folder, anything else a file.
fn make_entry(name: &str) -> FileEntry {
    match name.strip_suffix('/') {
        Some(folder) => FileEntry::test_row(folder, format!("/dir/{folder}"), true, false),
        None => FileEntry::test_row(name, format!("/dir/{name}"), false, false),
    }
}

fn entries(names: &[&str]) -> Vec<FileEntry> {
    names.iter().copied().map(make_entry).collect()
}

fn listing(tag: &str, names: &[&str], include_hidden: bool) -> TestListingGuard {
    TestListing::new()
        .volume("test")
        .path("/dir")
        .include_hidden(include_hidden)
        .entries(entries(names))
        .insert(&TestEngine::new(), tag)
}

/// The file before `name`, its row, and the file after it.
fn around(guard: &TestListingGuard, name: &str, last_row: usize) -> (Option<String>, usize, Option<String>) {
    around_among(guard, name, last_row, None)
}

/// The same, among the files of `names` alone.
fn around_among(
    guard: &TestListingGuard,
    name: &str,
    last_row: usize,
    names: Option<&HashSet<String>>,
) -> (Option<String>, usize, Option<String>) {
    let around = guard.engine().files_around(guard.id(), name, last_row, names).unwrap();
    let name_of = |entry: Option<FileEntry>| entry.map(|entry| entry.listed_name().into_owned());
    (name_of(around.previous), around.row, name_of(around.next))
}

fn some(name: &str) -> Option<String> {
    Some(name.to_string())
}

#[test]
fn folders_are_passed_over_on_either_side() {
    let listing = listing("steps-folders", &["a.txt", "folder/", "other/", "b.txt", "c.txt"], true);

    assert_eq!(around(&listing, "a.txt", 0), (None, 0, some("b.txt")));
    assert_eq!(around(&listing, "b.txt", 3), (some("a.txt"), 3, some("c.txt")));
}

#[test]
fn there_is_nothing_past_either_end() {
    // The folder on top is no file, so `a.txt` is the first one.
    let listing = listing("steps-ends", &["folder/", "a.txt", "b.txt"], true);

    assert_eq!(around(&listing, "a.txt", 1), (None, 1, some("b.txt")));
    assert_eq!(around(&listing, "b.txt", 2), (some("a.txt"), 2, None));
}

#[test]
fn hidden_files_follow_the_pane() {
    let names = &["a.txt", ".hidden.txt", "b.txt"];
    let without = listing("steps-hidden-off", names, false);
    let with = listing("steps-hidden-on", names, true);

    assert_eq!(around(&without, "a.txt", 0).2, some("b.txt"));
    assert_eq!(around(&with, "a.txt", 0).2, some(".hidden.txt"));
}

#[test]
fn the_order_is_the_one_the_pane_was_sorted_into_since() {
    let listing = listing("steps-resort", &["a.txt", "b.txt", "c.txt"], true);
    assert_eq!(around(&listing, "b.txt", 1), (some("a.txt"), 1, some("c.txt")));

    listing
        .engine()
        .resort(
            listing.id(),
            (SortColumn::Name, SortOrder::Descending, DirectorySortMode::LikeFiles),
            true,
            PaneMarks::default(),
            None,
        )
        .unwrap();

    assert_eq!(around(&listing, "b.txt", 1), (some("c.txt"), 1, some("a.txt")));
}

#[test]
fn a_deleted_file_stands_at_the_row_it_was_on() {
    let listing = listing("steps-deleted", &["a.txt", "b.txt", "c.txt", "d.txt"], true);
    publish_replacement(listing.engine(), listing.id(), entries(&["a.txt", "c.txt", "d.txt"]), 0);

    // `c.txt` moved up into `b.txt`'s row, so it's the next one, not one too far.
    assert_eq!(around(&listing, "b.txt", 1), (some("a.txt"), 1, some("c.txt")));
}

/// Narrowing the pane while the viewer is open: the file on screen keeps its place among the
/// rows that are left, ❌ not its old row number, which is past most of them by now.
#[test]
fn a_file_the_quick_filter_left_out_stands_where_it_would_be() {
    let listing = listing(
        "steps-filtered",
        &["a.txt", "b.jpg", "c.txt", "d.txt", "e.txt", "f.jpg", "g.jpg"],
        true,
    );
    let only_photos = PaneFilter {
        name: "jpg".to_string(),
        ..PaneFilter::default()
    };
    listing
        .engine()
        .set_name_filter_guarded(
            listing.id(),
            &only_photos,
            true,
            PaneMarks::default(),
            OnNoMatch::Refuse,
            None,
        )
        .unwrap();

    assert_eq!(around(&listing, "e.txt", 4), (some("b.jpg"), 1, some("f.jpg")));
}

#[test]
fn a_file_hidden_since_stands_where_it_would_be() {
    let listing = listing("steps-hidden-since", &[".a", ".b", ".c", "d.txt", "e.txt"], true);
    listing
        .engine()
        .set_include_hidden(listing.id(), false, None, PaneMarks::default())
        .unwrap();

    assert_eq!(around(&listing, ".c", 2), (None, 0, some("d.txt")));
}

#[test]
fn from_the_deleted_last_file_the_way_back_is_still_there() {
    let listing = listing("steps-deleted-last", &["a.txt", "b.txt", "c.txt"], true);
    publish_replacement(listing.engine(), listing.id(), entries(&["a.txt"]), 0);

    // Row 2 is past the end by now.
    assert_eq!(around(&listing, "c.txt", 2), (some("a.txt"), 1, None));
}

#[test]
fn a_folder_with_no_files_has_none_around() {
    let listing = listing("steps-no-files", &["folder/", "other/"], true);

    assert_eq!(around(&listing, "gone.txt", 1), (None, 1, None));
}

#[test]
fn among_named_files_the_rest_are_passed_over() {
    let listing = listing(
        "steps-among",
        &["a.jpg", "b.txt", "c.jpg", "folder/", "d.txt", "e.jpg", "f.txt"],
        true,
    );
    // The folder's name in the set doesn't make it a file.
    let photos: HashSet<String> = ["a.jpg", "c.jpg", "e.jpg", "folder"].map(String::from).into();
    let around = |name, row| around_among(&listing, name, row, Some(&photos));

    assert_eq!(around("a.jpg", 0), (None, 0, some("c.jpg")));
    assert_eq!(around("c.jpg", 2), (some("a.jpg"), 2, some("e.jpg")));
    // `f.txt` comes after it, and isn't one of them.
    assert_eq!(around("e.jpg", 5), (some("c.jpg"), 5, None));
}
