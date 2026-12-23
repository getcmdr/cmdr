//! Index-derived expected totals for write operations.
//!
//! Looks up pre-aggregated `dir_stats` for a set of source paths so the FE
//! can render a real progress bar from second one of a scan, before the
//! foolproof re-scan finishes. The re-scan still runs and the verified
//! totals replace these when complete.
//!
//! Returns `None` if the index isn't covering all sources: partial totals
//! would be misleading.
//!
//! The cost is per distinct PARENT folder, not per source: a selection is
//! usually siblings, and ⌘A on 200,000 files paid ~10 SQLite reads each (a
//! `resolve_path` walk plus a row read) before the scan preview's walk could
//! start (#1951). Each parent resolves once; a crowded one lists its children
//! in one query, a sparse one looks its few names up.

use crate::indexing::paths::app_text::native_text;
use std::collections::HashMap;
use std::path::PathBuf;

use rusqlite::Connection;

use super::enrichment::get_read_pool;
use crate::indexing::paths::routing::root_mount_root;
use crate::indexing::store::{self, EntryRow, IndexStore, normalize_for_comparison};
use crate::indexing::transports::smb::watch::index_relative_path;
use cmdr_fs::firmlinks;

/// Aggregate "what the scan is expected to find" totals, sourced from the
/// index's pre-computed `dir_stats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExpectedTotals {
    /// How many files the sources contain, in total.
    pub files: u64,
    /// How many logical bytes they contain, in total.
    pub bytes: u64,
}

/// Below this many sources in one folder, look each name up; at or above it,
/// list the folder once (when the folder isn't much bigger than the selection).
const LIST_CHILDREN_FROM: usize = 32;

/// List a folder's children only when it holds at most this many times the
/// selected names: picking 100 files out of a 1M-entry folder must not read
/// 1M rows.
const LIST_CHILDREN_MAX_RATIO: usize = 4;

/// `dir_stats` reads per batch query, well under SQLite's bound-parameter cap.
const DIR_STATS_BATCH: usize = 500;

/// Look up index-derived expected totals for a set of source paths.
///
/// Returns `None` when the index isn't available, or when any source isn't
/// covered (directory not yet indexed, missing `dir_stats`, or file without a
/// recorded `logical_size`). A partial total would underrepresent the
/// denominator and let the progress bar shoot past 100%; better to fall back
/// to a tally-only display.
pub fn expected_totals_for_sources(sources: &[PathBuf]) -> Option<ExpectedTotals> {
    let pool = get_read_pool()?;
    pool.with_conn(|conn| sum_expected_totals(conn, sources, root_mount_root().as_deref()))
        .ok()?
}

/// Pure implementation: given a SQLite connection and source paths, sum the
/// expected totals. Returns `None` for empty input or if any source isn't
/// covered. Split out so tests can use a temp DB without the global read pool.
/// `boot_root` is where the index is mounted, `None` for `/` (`routing::root_mount_root`).
pub(crate) fn sum_expected_totals(
    conn: &Connection,
    sources: &[PathBuf],
    boot_root: Option<&str>,
) -> Option<ExpectedTotals> {
    if sources.is_empty() {
        return None;
    }
    let mut totals = ExpectedTotals::default();
    let mut directories: Vec<i64> = Vec::new();
    for (parent, names) in group_by_parent(sources, boot_root)? {
        let Some(parent) = parent else {
            // The volume root itself, which has no parent to group under.
            directories.push(store::resolve_path(conn, "/").ok().flatten()?);
            continue;
        };
        for entry in entries_named(conn, &parent, &names)? {
            if entry.is_directory && !entry.is_symlink {
                directories.push(entry.id);
            } else {
                // File or symlink: count as one item. Symlinks contribute their
                // own size, never the target's, matching what the walker does.
                totals = add(
                    totals,
                    ExpectedTotals {
                        files: 1,
                        bytes: entry.logical_size?,
                    },
                )?;
            }
        }
    }
    for chunk in directories.chunks(DIR_STATS_BATCH) {
        for stats in IndexStore::get_dir_stats_batch_by_ids(conn, chunk).ok()? {
            let stats = stats?;
            // A source whose subtree is incomplete (`min_subtree_epoch == 0`) only
            // has a lower-bound size, not a real total. Treat it like an unindexed
            // source and return `None`, so write-op progress denominators never use
            // a lower bound and overshoot 100%.
            if stats.min_subtree_epoch == 0 {
                return None;
            }
            totals = add(
                totals,
                ExpectedTotals {
                    files: stats.recursive_file_count,
                    bytes: stats.recursive_logical_size,
                },
            )?;
        }
    }
    Some(totals)
}

fn add(a: ExpectedTotals, b: ExpectedTotals) -> Option<ExpectedTotals> {
    Some(ExpectedTotals {
        files: a.files.checked_add(b.files)?,
        bytes: a.bytes.checked_add(b.bytes)?,
    })
}

/// The sources' normalized index paths, grouped by parent folder (`None` for
/// the root itself), each group's names in source order. A repeated source
/// stays repeated, so it counts as often as it was given. `None` when a source is
/// off the disk mounted at `boot_root`.
fn group_by_parent(sources: &[PathBuf], boot_root: Option<&str>) -> Option<HashMap<Option<String>, Vec<String>>> {
    let mut groups: HashMap<Option<String>, Vec<String>> = HashMap::new();
    for source in sources {
        let normalized = firmlinks::normalize_path(&native_text(source));
        let normalized = match boot_root {
            None => normalized,
            Some(root) => index_relative_path(root, &normalized)?,
        };
        let trimmed = normalized.trim_end_matches('/');
        match trimmed.rsplit_once('/') {
            Some((parent, name)) if !name.is_empty() => {
                let parent = if parent.is_empty() { "/" } else { parent };
                groups
                    .entry(Some(parent.to_string()))
                    .or_default()
                    .push(name.to_string());
            }
            // `/` (trimmed to ""), or a relative path the index can't hold: the
            // root, or nothing. A relative name resolves to nothing below.
            _ if trimmed.is_empty() => groups.entry(None).or_default().push(String::new()),
            _ => groups.entry(Some(String::new())).or_default().push(trimmed.to_string()),
        }
    }
    Some(groups)
}

/// The index rows for `names` in the folder at `parent`, or `None` when the
/// folder or any one name isn't indexed.
fn entries_named(conn: &Connection, parent: &str, names: &[String]) -> Option<Vec<EntryRow>> {
    if parent.is_empty() {
        return None;
    }
    let parent_id = store::resolve_path(conn, parent).ok().flatten()?;
    if names.len() >= LIST_CHILDREN_FROM {
        let cap = names.len().saturating_mul(LIST_CHILDREN_MAX_RATIO);
        let probe = i64::try_from(cap.saturating_add(1)).unwrap_or(i64::MAX);
        if IndexStore::count_children_capped(parent_id, conn, probe).ok()? <= cap {
            let mut by_name: HashMap<String, EntryRow> = HashMap::new();
            for row in IndexStore::list_children_on(parent_id, conn).ok()? {
                by_name.entry(normalize_for_comparison(&row.name)).or_insert(row);
            }
            return names
                .iter()
                .map(|name| by_name.get(&normalize_for_comparison(name)).cloned())
                .collect();
        }
    }
    names
        .iter()
        .map(|name| {
            let id = IndexStore::resolve_component(conn, parent_id, name).ok().flatten()?;
            IndexStore::get_entry_by_id(conn, id).ok().flatten()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexing::store::{DirStatsById, IndexStore, ROOT_ID};
    use rusqlite::Connection;
    use tempfile::TempDir;

    /// Open a fresh write connection backed by a temp DB file. Returns the
    /// connection plus the `TempDir` (kept alive by the caller).
    fn open_test_conn() -> (Connection, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test-index.db");
        // `open` initializes the schema and root sentinel.
        let _store = IndexStore::open(&db_path).unwrap();
        let conn = IndexStore::open_write_connection(&db_path).unwrap();
        (conn, dir)
    }

    fn insert_dir(conn: &Connection, parent_id: i64, name: &str) -> i64 {
        IndexStore::insert_entry_v2(conn, parent_id, name, true, false, None, None, None, None).unwrap()
    }

    fn insert_file(conn: &Connection, parent_id: i64, name: &str, size: Option<u64>) -> i64 {
        IndexStore::insert_entry_v2(conn, parent_id, name, false, false, size, size, None, None).unwrap()
    }

    /// Upsert stats for a fully-covered (exact) directory: `min_subtree_epoch > 0`.
    fn upsert_stats(conn: &Connection, id: i64, files: u64, bytes: u64) {
        upsert_stats_with_epoch(conn, id, files, bytes, 1);
    }

    /// Upsert stats with an explicit `min_subtree_epoch` (0 = incomplete subtree).
    fn upsert_stats_with_epoch(conn: &Connection, id: i64, files: u64, bytes: u64, min_subtree_epoch: u64) {
        IndexStore::upsert_dir_stats_by_id(
            conn,
            &[DirStatsById {
                entry_id: id,
                recursive_logical_size: bytes,
                recursive_physical_size: bytes,
                recursive_file_count: files,
                recursive_dir_count: 0,
                recursive_has_symlinks: false,
                min_subtree_epoch,
            }],
        )
        .unwrap();
    }

    #[test]
    fn empty_input_returns_none() {
        let (conn, _dir) = open_test_conn();
        assert_eq!(sum_expected_totals(&conn, &[], None), None);
    }

    #[test]
    fn single_indexed_dir_returns_dir_stats() {
        let (conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        let alice_id = insert_dir(&conn, users_id, "test_user_4");
        upsert_stats(&conn, alice_id, 42, 1024 * 1024);

        let totals = sum_expected_totals(&conn, &[PathBuf::from("/Users/test_user_4")], None).unwrap();
        assert_eq!(totals.files, 42);
        assert_eq!(totals.bytes, 1024 * 1024);
    }

    #[test]
    fn single_indexed_file_counts_as_one_item() {
        let (conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        insert_file(&conn, users_id, "readme.md", Some(500));

        let totals = sum_expected_totals(&conn, &[PathBuf::from("/Users/readme.md")], None).unwrap();
        assert_eq!(totals.files, 1);
        assert_eq!(totals.bytes, 500);
    }

    #[test]
    fn mixed_files_and_dirs_sum() {
        let (conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        let alice_id = insert_dir(&conn, users_id, "test_user_4");
        upsert_stats(&conn, alice_id, 100, 5000);
        insert_file(&conn, users_id, "note.txt", Some(200));

        let totals = sum_expected_totals(
            &conn,
            &[PathBuf::from("/Users/test_user_4"), PathBuf::from("/Users/note.txt")],
            None,
        )
        .unwrap();
        assert_eq!(totals.files, 101);
        assert_eq!(totals.bytes, 5200);
    }

    #[test]
    fn missing_path_returns_none() {
        let (conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        let alice_id = insert_dir(&conn, users_id, "test_user_4");
        upsert_stats(&conn, alice_id, 1, 1);

        let totals = sum_expected_totals(
            &conn,
            &[
                PathBuf::from("/Users/test_user_4"),
                PathBuf::from("/Users/never-indexed"),
            ],
            None,
        );
        assert_eq!(totals, None);
    }

    #[test]
    fn incomplete_subtree_source_returns_none() {
        // A directory with stats but `min_subtree_epoch == 0` is partially
        // scanned: `recursive_logical_size` is only a lower bound, not a real
        // total. It must behave exactly like an unindexed source (return `None`)
        // so a write-op progress denominator never uses the lower bound and
        // overshoots 100%.
        let (conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        let alice_id = insert_dir(&conn, users_id, "test_user_4");
        upsert_stats_with_epoch(&conn, alice_id, 42, 1024 * 1024, 0);

        let totals = sum_expected_totals(&conn, &[PathBuf::from("/Users/test_user_4")], None);
        assert_eq!(totals, None);
    }

    #[test]
    fn dir_without_stats_returns_none() {
        let (conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        insert_dir(&conn, users_id, "test_user_4");

        let totals = sum_expected_totals(&conn, &[PathBuf::from("/Users/test_user_4")], None);
        assert_eq!(totals, None);
    }

    /// The write engine names sources as the machine does, and the boot disk's index on
    /// Windows starts at the drive. Unstripped, no source was ever found there, so every
    /// copy, move, and delete on `C:` started with no total to measure against.
    #[test]
    fn sources_on_a_boot_disk_with_a_drive_letter_are_found() {
        let (conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        let documents_id = insert_dir(&conn, users_id, "Documents");
        upsert_stats(&conn, documents_id, 42, 1024);
        insert_file(&conn, users_id, "note.txt", Some(200));

        let documents = PathBuf::from("C:/Users/Documents");
        assert_eq!(
            sum_expected_totals(
                &conn,
                &[documents.clone(), PathBuf::from("C:/Users/note.txt")],
                Some("C:/")
            ),
            Some(ExpectedTotals { files: 43, bytes: 1224 })
        );
        // One source this index doesn't hold, and the bar would run against part of the job.
        for elsewhere in [
            "D:/Users/note.txt",
            "//testnas/Users/note.txt",
            "//testnas/c$/Users/note.txt",
            "/Users/note.txt",
            "C:Users/note.txt",
        ] {
            assert_eq!(
                sum_expected_totals(&conn, &[documents.clone(), PathBuf::from(elsewhere)], Some("C:/")),
                None,
                "{elsewhere} isn't in this index"
            );
        }
    }

    /// Counts every statement `conn` runs from here on.
    fn count_statements(conn: &mut Connection) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let count = std::sync::Arc::new(AtomicUsize::new(0));
        let seen = std::sync::Arc::clone(&count);
        conn.trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |_: rusqlite::trace::TraceEvent<'_>| {
                seen.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
        count
    }

    /// ⌘A on 200,000 siblings used to cost ~10 reads each before the walk could
    /// start (#1951). The cost is per parent folder: a crowded one is one listing.
    #[test]
    fn siblings_cost_per_parent_not_per_source() {
        let (mut conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        let big_id = insert_dir(&conn, users_id, "big");
        let sources: Vec<PathBuf> = (0..2_000)
            .map(|i| {
                insert_file(&conn, big_id, &format!("file-{i}.txt"), Some(10));
                PathBuf::from(format!("/Users/big/file-{i}.txt"))
            })
            .collect();

        let count = count_statements(&mut conn);
        let totals = sum_expected_totals(&conn, &sources, None).unwrap();
        assert_eq!(
            totals,
            ExpectedTotals {
                files: 2_000,
                bytes: 20_000
            }
        );
        let statements = count.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            (1..10).contains(&statements),
            "{statements} statements for 2,000 siblings" // allowed-pluralize-noun: always several, the bound is 1..10
        );
    }

    /// A few names picked out of a crowded folder don't read the whole folder.
    #[test]
    fn a_sparse_pick_in_a_crowded_folder_looks_names_up() {
        let (conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        let big_id = insert_dir(&conn, users_id, "big");
        for i in 0..1_000 {
            insert_file(&conn, big_id, &format!("file-{i}.txt"), Some(1));
        }
        // Above the listing threshold, but the folder is 25× the pick.
        let sources: Vec<PathBuf> = (0..40)
            .map(|i| PathBuf::from(format!("/Users/big/file-{i}.txt")))
            .collect();
        assert_eq!(
            sum_expected_totals(&conn, &sources, None),
            Some(ExpectedTotals { files: 40, bytes: 40 })
        );
    }

    /// One unindexed name among many listed siblings still makes the whole answer unknown.
    #[test]
    fn a_listed_folder_missing_one_name_returns_none() {
        let (conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        let mut sources = Vec::new();
        for i in 0..100 {
            insert_file(&conn, users_id, &format!("f-{i}"), Some(1));
            sources.push(PathBuf::from(format!("/Users/f-{i}")));
        }
        sources.push(PathBuf::from("/Users/not-indexed"));
        assert_eq!(sum_expected_totals(&conn, &sources, None), None);
    }

    /// More folders than one `dir_stats` batch holds, across two parents.
    #[test]
    fn many_folders_sum_across_batches() {
        let (conn, _dir) = open_test_conn();
        let a_id = insert_dir(&conn, ROOT_ID, "a");
        let b_id = insert_dir(&conn, ROOT_ID, "b");
        let mut sources = Vec::new();
        for (parent_id, parent) in [(a_id, "a"), (b_id, "b")] {
            for i in 0..(DIR_STATS_BATCH / 2 + 10) {
                let id = insert_dir(&conn, parent_id, &format!("d-{i}"));
                upsert_stats(&conn, id, 2, 3);
                sources.push(PathBuf::from(format!("/{parent}/d-{i}")));
            }
        }
        let n = sources.len() as u64;
        assert_eq!(
            sum_expected_totals(&conn, &sources, None),
            Some(ExpectedTotals {
                files: 2 * n,
                bytes: 3 * n
            })
        );
    }

    #[test]
    fn file_without_logical_size_returns_none() {
        let (conn, _dir) = open_test_conn();
        let users_id = insert_dir(&conn, ROOT_ID, "Users");
        insert_file(&conn, users_id, "no-size.bin", None);

        let totals = sum_expected_totals(&conn, &[PathBuf::from("/Users/no-size.bin")], None);
        assert_eq!(totals, None);
    }
}
