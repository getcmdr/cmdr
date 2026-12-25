//! Tests for hidden file filtering.
//!
//! These tests verify that the `include_hidden` parameter correctly filters
//! files starting with "." from directory listings.

use super::testing::{TestEngine, TestListing, TestListingGuard};
use crate::RowSpan;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_sort::{DirectorySortMode, SortColumn, SortOrder};
use std::sync::Arc;

/// Creates a test entry with the given name.
fn make_entry(name: &str, is_dir: bool) -> FileEntry {
    FileEntry {
        size: if is_dir { None } else { Some(100) },
        modified_at: Some(1_700_000_000),
        created_at: Some(1_700_000_000),
        permissions: if is_dir { 0o755 } else { 0o644 },
        owner: "testuser".to_string(),
        group: "staff".to_string(),
        ..FileEntry::test_row(name, format!("/{}", name), is_dir, false)
    }
}

/// Creates a test fixture with a mix of hidden and visible files.
fn create_test_volume() -> Arc<InMemoryVolume> {
    let entries = vec![
        make_entry(".hidden_dir", true),
        make_entry(".hidden_file", false),
        make_entry(".gitignore", false),
        make_entry("Documents", true),
        make_entry("Downloads", true),
        make_entry("file.txt", false),
        make_entry("readme.md", false),
    ];
    Arc::new(InMemoryVolume::with_entries("TestVolume", entries))
}

/// Caches `entries` under a unique listing id, owned by the caller: the guard
/// tears the entry down on drop, including when an assertion panics first.
fn insert_test_listing(tag: &str, entries: Vec<FileEntry>) -> TestListingGuard {
    TestListing::new()
        .volume("test")
        .path("/")
        .entries(entries)
        .insert(&TestEngine::new(), tag)
}

// ============================================================================
// Tests for get_total_count with include_hidden
// ============================================================================

#[tokio::test]
async fn test_get_total_count_with_hidden_includes_all() {
    let volume = create_test_volume();

    // Manually insert into listing cache (simulating list_directory_start)
    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-total-count-hidden", entries);

    let count = listing.engine().inner.get_total_count(listing.id(), true).unwrap();

    // All 7 entries should be counted
    assert_eq!(count, 7, "Should count all entries including hidden");
}

#[tokio::test]
async fn test_get_total_count_without_hidden_excludes_dot_files() {
    let volume = create_test_volume();

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-total-count-no-hidden", entries);

    let count = listing.engine().inner.get_total_count(listing.id(), false).unwrap();

    // Only 4 visible entries: Documents, Downloads, file.txt, readme.md
    assert_eq!(count, 4, "Should only count non-hidden entries");
}

// ============================================================================
// Tests for get_file_range with include_hidden
// ============================================================================

#[tokio::test]
async fn test_get_file_range_with_hidden_returns_all() {
    let volume = create_test_volume();

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-range-hidden", entries);

    let range = listing
        .engine()
        .inner
        .get_file_range(listing.id(), RowSpan { start: 0, count: 10 }, true)
        .unwrap();

    assert_eq!(range.len(), 7, "Should return all 7 entries");

    // Verify hidden files are present
    let names: Vec<String> = range.iter().map(|e| e.name.wire().into_owned()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    assert!(names.contains(&".hidden_dir"), "Should include .hidden_dir");
    assert!(names.contains(&".hidden_file"), "Should include .hidden_file");
    assert!(names.contains(&".gitignore"), "Should include .gitignore");
}

#[tokio::test]
async fn test_get_file_range_without_hidden_excludes_dot_files() {
    let volume = create_test_volume();

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-range-no-hidden", entries);

    let range = listing
        .engine()
        .inner
        .get_file_range(listing.id(), RowSpan { start: 0, count: 10 }, false)
        .unwrap();

    assert_eq!(range.len(), 4, "Should return only 4 visible entries");

    // Verify hidden files are NOT present
    let names: Vec<String> = range.iter().map(|e| e.name.wire().into_owned()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    assert!(!names.contains(&".hidden_dir"), "Should not include .hidden_dir");
    assert!(!names.contains(&".hidden_file"), "Should not include .hidden_file");
    assert!(!names.contains(&".gitignore"), "Should not include .gitignore");

    // Verify visible files ARE present
    assert!(names.contains(&"Documents"), "Should include Documents");
    assert!(names.contains(&"file.txt"), "Should include file.txt");
}

#[tokio::test]
async fn test_get_file_range_pagination_respects_hidden_filter() {
    let volume = create_test_volume();

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-range-pagination", entries);

    // Get first 2 visible entries
    let page1 = listing
        .engine()
        .inner
        .get_file_range(listing.id(), RowSpan { start: 0, count: 2 }, false)
        .unwrap();
    // Get next 2 visible entries
    let page2 = listing
        .engine()
        .inner
        .get_file_range(listing.id(), RowSpan { start: 2, count: 2 }, false)
        .unwrap();

    assert_eq!(page1.len(), 2, "First page should have 2 entries");
    assert_eq!(page2.len(), 2, "Second page should have 2 entries");

    // Verify no hidden files in either page
    for entry in page1.iter().chain(page2.iter()) {
        assert!(
            !entry.name.wire().starts_with('.'),
            "Found hidden file {} in non-hidden listing",
            entry.name.wire()
        );
    }
}

// ============================================================================
// Tests for find_file_index with include_hidden
// ============================================================================

#[tokio::test]
async fn test_find_file_index_hidden_file_with_hidden_enabled() {
    let volume = create_test_volume();

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-find-hidden-enabled", entries);

    let index = listing
        .engine()
        .inner
        .find_file_index(listing.id(), ".gitignore", true)
        .unwrap();

    assert!(index.is_some(), "Should find .gitignore with hidden enabled");
}

#[tokio::test]
async fn test_find_file_index_hidden_file_with_hidden_disabled() {
    let volume = create_test_volume();

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-find-hidden-disabled", entries);

    let index = listing
        .engine()
        .inner
        .find_file_index(listing.id(), ".gitignore", false)
        .unwrap();

    assert!(index.is_none(), "Should NOT find .gitignore with hidden disabled");
}

#[tokio::test]
async fn test_find_file_index_visible_file_index_changes_with_hidden_setting() {
    let volume = create_test_volume();

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-find-visible-index-changes", entries);

    // Find "Documents" with hidden enabled (should be after hidden dirs)
    let index_with_hidden = listing
        .engine()
        .inner
        .find_file_index(listing.id(), "Documents", true)
        .unwrap();
    // Find "Documents" with hidden disabled (should be at the start)
    let index_without_hidden = listing
        .engine()
        .inner
        .find_file_index(listing.id(), "Documents", false)
        .unwrap();

    // With hidden files, hidden dirs come first, then Documents
    assert!(
        index_with_hidden.unwrap() > 0,
        "Documents should not be first when hidden dirs are shown"
    );
    // Without hidden files, Documents should be first (or early)
    assert_eq!(
        index_without_hidden.unwrap(),
        0,
        "Documents should be first when hidden files are excluded"
    );
}

// ============================================================================
// Tests for get_file_at with include_hidden
// ============================================================================

#[tokio::test]
async fn test_get_file_at_index_0_with_hidden_enabled() {
    let volume = create_test_volume();

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-at-0-hidden", entries);

    let entry = listing.engine().inner.get_file_at(listing.id(), 0, true).unwrap();

    // With hidden enabled, first entry should be a hidden dir (sorted alphabetically)
    let entry = entry.expect("Should have entry at index 0");
    assert!(
        entry.name.wire().starts_with('.'),
        "First entry with hidden enabled should be a hidden file, got {}",
        entry.name.wire()
    );
}

#[tokio::test]
async fn test_get_file_at_index_0_with_hidden_disabled() {
    let volume = create_test_volume();

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-at-0-no-hidden", entries);

    let entry = listing.engine().inner.get_file_at(listing.id(), 0, false).unwrap();

    // With hidden disabled, first entry should be Documents (first visible dir)
    let entry = entry.expect("Should have entry at index 0");
    assert!(
        !entry.name.wire().starts_with('.'),
        "First entry with hidden disabled should NOT be a hidden file"
    );
    assert_eq!(entry.name, "Documents", "First visible entry should be Documents");
}

// ============================================================================
// `is_hidden` beyond the dot convention
// ============================================================================

/// What a `UF_HIDDEN`-flagged or root `/.hidden`-listed local entry looks like
/// once `LocalPosixVolume` builds it: `is_hidden` is `true`, but the name
/// carries no dot. `visible_rows` (behind `get_total_count`/`get_file_range`)
/// and `fuzzy_jump`'s pane-facing `find_first_match` both key off
/// `FileEntry::is_hidden`, never the name, so a pane's row count and its
/// type-to-jump must agree on whether this entry is showing.
#[tokio::test]
async fn test_visible_rows_and_fuzzy_jump_agree_on_a_non_dot_hidden_entry() {
    let hidden_no_dot = FileEntry {
        is_hidden: true,
        ..FileEntry::test_row("secret_folder", "/secret_folder", true, false)
    };
    let entries = vec![hidden_no_dot, make_entry("visible.txt", false)];
    let volume = Arc::new(InMemoryVolume::with_entries("TestVolume", entries));

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-non-dot-hidden-agree", entries);

    assert_eq!(
        listing.engine().inner.get_total_count(listing.id(), false).unwrap(),
        1,
        "the hidden, dotless entry is excluded from the row count"
    );
    assert_eq!(
        listing
            .engine()
            .inner
            .fuzzy_find_first_match_in_listing(listing.id(), "secret", false)
            .unwrap(),
        None,
        "the hidden, dotless entry is excluded from the fuzzy jump"
    );

    assert_eq!(
        listing.engine().inner.get_total_count(listing.id(), true).unwrap(),
        2,
        "the entry is counted once hidden files are shown"
    );
    assert!(
        listing
            .engine()
            .inner
            .fuzzy_find_first_match_in_listing(listing.id(), "secret", true)
            .unwrap()
            .is_some(),
        "the entry becomes fuzzy-matchable once hidden files are shown"
    );
}

// ============================================================================
// Edge cases
// ============================================================================

#[tokio::test]
async fn test_directory_with_only_hidden_files() {
    let entries = vec![
        make_entry(".bashrc", false),
        make_entry(".profile", false),
        make_entry(".zshrc", false),
    ];
    let volume = Arc::new(InMemoryVolume::with_entries("AllHidden", entries));

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-all-hidden", entries);

    let count_with = listing.engine().inner.get_total_count(listing.id(), true).unwrap();
    let count_without = listing.engine().inner.get_total_count(listing.id(), false).unwrap();
    let range_without = listing
        .engine()
        .inner
        .get_file_range(listing.id(), RowSpan { start: 0, count: 10 }, false)
        .unwrap();

    assert_eq!(count_with, 3, "All 3 hidden files should be counted");
    assert_eq!(count_without, 0, "No visible files to count");
    assert!(range_without.is_empty(), "No visible files to return");
}

#[tokio::test]
async fn test_directory_with_no_hidden_files() {
    let entries = vec![make_entry("Documents", true), make_entry("file.txt", false)];
    let volume = Arc::new(InMemoryVolume::with_entries("NoHidden", entries));

    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-no-hidden", entries);

    let count_with = listing.engine().inner.get_total_count(listing.id(), true).unwrap();
    let count_without = listing.engine().inner.get_total_count(listing.id(), false).unwrap();

    assert_eq!(count_with, 2, "Both files should be counted");
    assert_eq!(count_without, 2, "Both files should be counted (none are hidden)");
}

// ============================================================================
// Tests for find_file_indices (batch name→index lookup)
// ============================================================================

#[tokio::test]
async fn test_find_file_indices_basic_lookup() {
    let volume = create_test_volume();
    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-find-indices-basic", entries);

    let names = vec!["Documents".to_string(), "file.txt".to_string()];
    let result = listing
        .engine()
        .inner
        .find_file_indices(listing.id(), &names, true)
        .unwrap();

    assert_eq!(result.len(), 2);
    assert!(result.contains_key("Documents"));
    assert!(result.contains_key("file.txt"));
    // Indices must match the singular find_file_index
    // (We already tested the volume has these entries)
}

#[tokio::test]
async fn test_find_file_indices_hidden_filtering() {
    let volume = create_test_volume();
    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-find-indices-hidden", entries);

    let names = vec![
        ".gitignore".to_string(),
        "Documents".to_string(),
        ".hidden_file".to_string(),
    ];

    let with_hidden = listing
        .engine()
        .inner
        .find_file_indices(listing.id(), &names, true)
        .unwrap();
    let without_hidden = listing
        .engine()
        .inner
        .find_file_indices(listing.id(), &names, false)
        .unwrap();

    assert_eq!(with_hidden.len(), 3, "All 3 found when hidden included");
    assert_eq!(without_hidden.len(), 1, "Only Documents found when hidden excluded");
    assert!(without_hidden.contains_key("Documents"));
}

#[tokio::test]
async fn test_find_file_indices_names_not_in_listing() {
    let volume = create_test_volume();
    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-find-indices-missing", entries);

    let names = vec!["nonexistent.txt".to_string(), "also_missing".to_string()];
    let result = listing
        .engine()
        .inner
        .find_file_indices(listing.id(), &names, true)
        .unwrap();

    assert!(result.is_empty(), "No names should be found");
}

#[tokio::test]
async fn test_find_file_indices_empty_names() {
    let volume = create_test_volume();
    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-find-indices-empty", entries);

    let names: Vec<String> = vec![];
    let result = listing
        .engine()
        .inner
        .find_file_indices(listing.id(), &names, true)
        .unwrap();

    assert!(result.is_empty(), "Empty input should produce empty output");
}

#[tokio::test]
async fn test_find_file_indices_duplicate_names_in_input() {
    let volume = create_test_volume();
    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-find-indices-dupes", entries);

    let names = vec!["file.txt".to_string(), "file.txt".to_string(), "Documents".to_string()];
    let result = listing
        .engine()
        .inner
        .find_file_indices(listing.id(), &names, true)
        .unwrap();

    // Duplicates in input collapse to one key in output
    assert_eq!(result.len(), 2);
    assert!(result.contains_key("file.txt"));
    assert!(result.contains_key("Documents"));
}

#[tokio::test]
async fn test_find_file_indices_consistent_with_find_file_index() {
    let volume = create_test_volume();
    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-find-indices-consistent", entries);

    let names = vec!["Documents".to_string(), "file.txt".to_string(), "readme.md".to_string()];
    let batch = listing
        .engine()
        .inner
        .find_file_indices(listing.id(), &names, false)
        .unwrap();

    for name in &names {
        let single = listing
            .engine()
            .inner
            .find_file_index(listing.id(), name, false)
            .unwrap();
        assert_eq!(
            batch.get(name.as_str()).copied(),
            single,
            "Batch and single must agree for '{}'",
            name
        );
    }
}

// ============================================================================
// What the sequence says about the rows
// ============================================================================

/// The pane takes an answer at the sequence it already had as its rows standing still, and keeps an
/// agent's row numbers good (`pane-row-state.ts::changeView`, #2284). So whatever can move a row counts up.
/// The quick filter's half: `name_filter_test.rs::a_filter_change_names_the_sequence_its_rows_start_at`.
#[tokio::test]
async fn a_view_change_keeps_the_sequence_only_when_it_moved_no_row() {
    let volume = create_test_volume();
    let entries = volume.list_directory(volume.root(), None).await.unwrap();
    let listing = insert_test_listing("test-view-change-sequence", entries);
    let engine = &listing.engine().inner;
    let show = |hidden: bool| {
        engine
            .set_listing_include_hidden(listing.id(), hidden, None, None, None)
            .expect("listing is cached")
            .sequence
    };

    let shown = show(true);
    assert_eq!(show(true), shown, "the same rows");
    let without = show(false);
    assert!(without > shown, "the hidden files went");
    assert_eq!(show(false), without, "the same rows");

    let sorted = engine
        .resort_listing(
            listing.id(),
            SortColumn::Name,
            SortOrder::Descending,
            DirectorySortMode::LikeFiles,
            None,
            false,
            None,
            None,
        )
        .expect("listing is cached")
        .sequence;
    assert!(sorted > without, "a sort moves rows");
}
