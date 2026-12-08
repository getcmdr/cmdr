//! Tests for `VisibleRows::archive_set_first_part`: which row Enter on a later RAR part
//! opens the set from.

use super::listing_id::ListingId;
use super::testing::{TestEngine, TestListing, TestListingGuard};
use cmdr_fs::entry::FileEntry;

fn make_entry(name: &str, is_dir: bool) -> FileEntry {
    FileEntry::test_row(name, format!("/dir/{}", name), is_dir, false)
}

fn listing(tag: &str, entries: Vec<FileEntry>) -> TestListingGuard {
    TestListing::new()
        .volume("test")
        .path("/dir")
        .entries(entries)
        .insert(&TestEngine::new(), tag)
}

fn files(tag: &str, names: &[&str]) -> TestListingGuard {
    listing(tag, names.iter().map(|name| make_entry(name, false)).collect())
}

fn first_part(guard: &TestListingGuard, name: &str, include_hidden: bool) -> Option<FileEntry> {
    guard
        .engine()
        .with_rows(&ListingId::new(guard.id()), include_hidden, |rows| {
            rows.archive_set_first_part(name).cloned()
        })
        .unwrap()
}

fn first_part_path(guard: &TestListingGuard, name: &str) -> Option<String> {
    first_part(guard, name, true).map(|entry| entry.path.wire().into_owned())
}

#[test]
fn a_later_part_finds_its_first_part_in_both_naming_schemes() {
    let listing = files(
        "first-part-both-schemes",
        &[
            "movie.part1.rar",
            "movie.part2.rar",
            "movie.part3.rar",
            "backup.rar",
            "backup.r00",
            "backup.r01",
        ],
    );

    assert_eq!(
        first_part_path(&listing, "movie.part2.rar").as_deref(),
        Some("/dir/movie.part1.rar")
    );
    assert_eq!(
        first_part_path(&listing, "movie.part3.rar").as_deref(),
        Some("/dir/movie.part1.rar")
    );
    assert_eq!(
        first_part_path(&listing, "backup.r01").as_deref(),
        Some("/dir/backup.rar")
    );
    // The real row, so the caller's Enter policy sees what the listing says of it.
    assert!(first_part(&listing, "backup.r00", true).is_some_and(|entry| entry.is_archive));
}

#[test]
fn a_set_missing_its_first_part_answers_nothing() {
    // Today's behavior stays: the caller opens the later part as a plain file.
    let listing = files(
        "first-part-missing",
        &["movie.part2.rar", "movie.part3.rar", "backup.r00"],
    );

    assert_eq!(first_part_path(&listing, "movie.part2.rar"), None);
    assert_eq!(first_part_path(&listing, "backup.r00"), None);
}

#[test]
fn a_name_that_is_no_later_part_answers_nothing() {
    let listing = files("first-part-not-a-part", &["movie.part1.rar", "notes.txt"]);

    assert_eq!(first_part_path(&listing, "movie.part1.rar"), None);
    assert_eq!(first_part_path(&listing, "notes.txt"), None);
}

#[test]
fn the_first_part_keeps_the_later_parts_padding() {
    let listing = files(
        "first-part-padding",
        &["movie.part1.rar", "movie.part01.rar", "movie.part02.rar"],
    );

    assert_eq!(
        first_part_path(&listing, "movie.part02.rar").as_deref(),
        Some("/dir/movie.part01.rar")
    );
}

#[test]
fn a_first_part_spelled_in_another_case_is_not_it() {
    // A set's parts share one spelling, and this picks a row to act on, so a
    // look-alike never stands in for the first part.
    let listing = files("first-part-recased", &["Movie.part1.rar", "movie.part2.rar"]);
    assert_eq!(first_part_path(&listing, "movie.part2.rar"), None);
}

#[test]
fn a_folder_named_like_the_first_part_is_not_it() {
    let listing = listing(
        "first-part-is-a-folder",
        vec![make_entry("backup.rar", true), make_entry("backup.r00", false)],
    );

    assert_eq!(first_part_path(&listing, "backup.r00"), None);
}

#[test]
fn a_first_part_the_pane_hides_is_not_there() {
    let mut hidden = make_entry("backup.rar", false);
    hidden.is_hidden = true;
    let listing = listing("first-part-hidden", vec![hidden, make_entry("backup.r00", false)]);

    assert!(first_part(&listing, "backup.r00", false).is_none());
    assert!(first_part(&listing, "backup.r00", true).is_some());
}
