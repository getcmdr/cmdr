//! Reading the pane's selection back: the selected rows only mean something
//! against the revision the pane applied them in.

use super::lookup_error::ListingLookupError;
use super::operations::RowSpan;
use super::testing::TestEngine;
use super::testing::{TestListing, TestListingGuard};
use cmdr_fs::entry::FileEntry;

const DIR: &str = "/test/selection";

fn entry(name: &str) -> FileEntry {
    FileEntry::test_row(name, format!("{DIR}/{name}"), false, false)
}

fn pane(tag: &str) -> TestListingGuard {
    TestListing::new()
        .path(DIR)
        .include_hidden(false)
        .entries(vec![entry("alpha.txt"), entry("charlie.txt")])
        .insert(&TestEngine::new(), tag)
}

#[test]
fn a_watcher_insert_above_the_selection_refuses_the_entries_of_the_old_rows() {
    let listing = pane("selection-entries-insert");
    // The pane applied revision 0 and selected row 1, `charlie.txt`. A file lands
    // above it before the pane hears the diff, so row 1 is now `bravo.txt`.
    listing.engine().inner.notify_added(listing.id(), entry("bravo.txt"));

    assert!(matches!(
        listing.engine().selection_entries(listing.id(), false, &[1], 0),
        Err(ListingLookupError::Changed { .. })
    ));
    let names: Vec<String> = listing
        .engine()
        .selection_entries(listing.id(), false, &[2], 1)
        .unwrap()
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect();
    assert_eq!(names, vec!["charlie.txt".to_string()]);
}

#[test]
fn the_entries_of_a_selection_row_past_the_end_are_refused() {
    let listing = pane("selection-entries-past-end");
    assert!(matches!(
        listing.engine().selection_entries(listing.id(), false, &[2], 0),
        Err(ListingLookupError::Changed { .. })
    ));
}

#[test]
fn the_entries_read_under_the_other_hidden_files_setting_are_refused() {
    let listing = pane("selection-entries-hidden");
    assert!(matches!(
        listing.engine().selection_entries(listing.id(), true, &[0], 0),
        Err(ListingLookupError::Changed { .. })
    ));
}

fn delete_pane(tag: &str) -> TestListingGuard {
    let mut file = entry("alpha.txt");
    file.size = Some(10);
    let mut folder = FileEntry::test_row("bravo", format!("{DIR}/bravo"), true, false);
    folder.recursive_size = Some(200);
    // No size of its own: the link is what goes, so its folder's recursive size never counts.
    let mut link_to_folder = FileEntry::test_row("charlie", format!("{DIR}/charlie"), true, true);
    link_to_folder.recursive_size = Some(999);
    let mut link = FileEntry::test_row("delta.txt", format!("{DIR}/delta.txt"), false, true);
    link.size = Some(4);
    let mut last = entry("echo.txt");
    last.size = Some(5);
    TestListing::new()
        .path(DIR)
        .include_hidden(false)
        .entries(vec![file, folder, link_to_folder, link, last])
        .insert(&TestEngine::new(), tag)
}

/// The rows these names sit on, in the listing's own sort.
fn rows_of(listing: &TestListingGuard, names: &[&str]) -> Vec<usize> {
    let rows = listing
        .engine()
        .file_range(listing.id(), RowSpan { start: 0, count: 100 }, false)
        .unwrap();
    names
        .iter()
        .map(|name| rows.iter().position(|row| row.name.wire() == *name).unwrap())
        .collect()
}

#[test]
fn a_delete_selection_names_every_selected_row_and_lists_only_the_preview() {
    let listing = delete_pane("delete-selection-preview");
    let selection = listing
        .engine()
        .delete_selection(
            listing.id(),
            false,
            &rows_of(&listing, &["echo.txt", "alpha.txt", "bravo", "charlie"]),
            0,
            2,
        )
        .unwrap();
    // Every selected path, in selection order: what the delete acts on, exactly.
    assert_eq!(
        selection.paths,
        vec![
            format!("{DIR}/echo.txt"),
            format!("{DIR}/alpha.txt"),
            format!("{DIR}/bravo"),
            format!("{DIR}/charlie"),
        ]
    );
    // Only the first `preview_limit` rows travel whole.
    let preview: Vec<String> = selection.preview.iter().map(|e| e.name.wire().into_owned()).collect();
    assert_eq!(preview, vec!["echo.txt".to_string(), "alpha.txt".to_string()]);
    // A link to a folder deletes as a file: only the link goes.
    assert_eq!((selection.file_count, selection.folder_count), (3, 1));
    assert_eq!(selection.symlink_count, 1);
}

#[test]
fn a_delete_selection_carries_every_items_size_or_none() {
    let listing = delete_pane("delete-selection-sizes");
    let all_sized = listing
        .engine()
        .delete_selection(
            listing.id(),
            false,
            &rows_of(&listing, &["alpha.txt", "bravo", "delta.txt"]),
            0,
            1,
        )
        .unwrap();
    assert_eq!(all_sized.item_sizes, Some(vec![10, 200, 4]));

    // `charlie` is a link to a folder with no size of its own: one missing size drops them all,
    // since trash pairs sizes with sources by position.
    let one_missing = listing
        .engine()
        .delete_selection(listing.id(), false, &rows_of(&listing, &["alpha.txt", "charlie"]), 0, 1)
        .unwrap();
    assert_eq!(one_missing.item_sizes, None);
}

#[test]
fn a_delete_selection_of_old_rows_is_refused() {
    let listing = delete_pane("delete-selection-insert");
    listing.engine().inner.notify_added(listing.id(), entry("aardvark.txt"));
    assert!(matches!(
        listing.engine().delete_selection(listing.id(), false, &[0], 0, 10),
        Err(ListingLookupError::Changed { .. })
    ));
    assert!(matches!(
        listing.engine().delete_selection(listing.id(), false, &[9], 1, 10),
        Err(ListingLookupError::Changed { .. })
    ));
}
