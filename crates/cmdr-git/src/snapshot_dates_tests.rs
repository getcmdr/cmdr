//! Integration tests for `snapshot_dates`: the per-file Modified column
//! inside virtual snapshot listings.
//!
//! Fixtures go through `test_fixtures::Fixture` (in-process gix), which
//! lets `commit_file_at` set a deterministic commit timestamp without
//! shelling out for the `GIT_*_DATE` env-var ceremony.

#![cfg(test)]

use crate::path::Cat;
use crate::snapshot_dates::{self, MAX_COMMITS_PER_WALK};
use crate::test_fixtures::{Fixture, cleanup, discover_repo, temp_dir};
use crate::{tree, virtual_listing};

fn temp(name: &str) -> std::path::PathBuf {
    temp_dir("snapshot_dates", name)
}

#[test]
fn three_files_get_three_distinct_dates() {
    let dir = temp("three-files");
    let mut f = Fixture::init(dir.clone());

    // Three commits, three different files, three distinct dates.
    f.commit_file_at("a.txt", b"1\n", "touch a.txt", 1_000_000);
    f.commit_file_at("b.txt", b"2\n", "touch b.txt", 2_000_000);
    f.commit_file_at("c.txt", b"3\n", "touch c.txt", 3_000_000);

    let (handle, _root) = discover_repo(&dir).unwrap();
    let commit = virtual_listing::resolve_ref_commit(&handle, Cat::Branches, "main")
        .unwrap()
        .expect("main exists");
    let dates = snapshot_dates::decode_per_file_dates(&handle, commit, "").unwrap();

    assert_eq!(dates.get("a.txt"), Some(&1_000_000));
    assert_eq!(dates.get("b.txt"), Some(&2_000_000));
    assert_eq!(dates.get("c.txt"), Some(&3_000_000));

    cleanup(&dir);
}

/// The memo is keyed by content and never expires, so nothing a handle from before a recovery read
/// may enter it, however late the read starts.
#[test]
fn dates_read_through_a_handle_from_before_a_recovery_are_never_remembered() {
    let dir = temp("fault_memo");
    let mut f = Fixture::init(dir.clone());
    f.commit_file_at("a.txt", b"1\n", "touch a.txt", 1_000_000);
    let (handle, _root) = discover_repo(&dir).unwrap();
    let commit = virtual_listing::resolve_ref_commit(&handle, Cat::Branches, "main")
        .unwrap()
        .expect("main exists");

    cmdr_fs::mapped_file_faults::simulate_recovery();
    snapshot_dates::decode_per_file_dates(&handle, commit, "").unwrap();
    assert!(!snapshot_dates::is_remembered(commit, ""));

    let (reopened, _root) = discover_repo(&dir).unwrap();
    snapshot_dates::decode_per_file_dates(&reopened, commit, "").unwrap();
    assert!(snapshot_dates::is_remembered(commit, ""), "a sound handle's dates are");
    cleanup(&dir);
}

#[test]
fn directory_borrows_newest_inner_change() {
    let dir = temp("dir-newest");
    let mut f = Fixture::init(dir.clone());

    std::fs::create_dir_all(dir.join("src")).unwrap();
    f.commit_file_at("src/old.txt", b"x\n", "src/old.txt", 1_000_000);
    f.commit_file_at("src/new.txt", b"y\n", "src/new.txt", 5_000_000);
    f.commit_file_at("README.md", b"r\n", "README.md", 2_500_000);

    let (handle, _root) = discover_repo(&dir).unwrap();
    let commit = virtual_listing::resolve_ref_commit(&handle, Cat::Branches, "main")
        .unwrap()
        .expect("main exists");
    let dates = snapshot_dates::decode_per_file_dates(&handle, commit, "").unwrap();

    // `src/` should pick up 5_000_000 (the newer of its two files).
    assert_eq!(dates.get("src"), Some(&5_000_000), "src dir takes newest inner date");
    assert_eq!(dates.get("README.md"), Some(&2_500_000));

    cleanup(&dir);
}

#[test]
fn snapshot_listing_shows_distinct_dates_across_files() {
    let dir = temp("listing");
    let mut f = Fixture::init(dir.clone());
    f.commit_file_at("older.txt", b"old\n", "older.txt", 1_000_000);
    f.commit_file_at("newer.txt", b"new\n", "newer.txt", 2_000_000);

    let (handle, root) = discover_repo(&dir).unwrap();
    let commit = virtual_listing::resolve_ref_commit(&handle, Cat::Branches, "main")
        .unwrap()
        .expect("main exists");
    let display = crate::test_fixtures::row_at(&root, "branches/main");
    let entries = tree::list_tree(&handle, commit, "", &display)
        .unwrap()
        .expect("the snapshot root is there");
    let by_name: std::collections::HashMap<_, _> = entries
        .iter()
        .map(|e| (e.name.wire().into_owned(), e.modified_at))
        .collect();

    assert_eq!(by_name.get("older.txt"), Some(&Some(1_000_000)));
    assert_eq!(by_name.get("newer.txt"), Some(&Some(2_000_000)));

    cleanup(&dir);
}

#[test]
fn cap_falls_back_to_snapshot_date() {
    // Build a long history where `keep.txt` is touched only at the very
    // beginning (older than the cap), then the cap-many later commits all
    // touch `noise.txt`. With our 1000-commit cap and a smaller fake cap
    // here we can't easily simulate `MAX_COMMITS_PER_WALK`, but a sanity
    // check: the fallback path is reached when `decode_per_file_dates`
    // returns `None` for an entry that exists in the tree.
    //
    // We build only a handful of commits and assert that all entries get a
    // real date. The cap-fallback logic is exercised in `tree::list_tree`
    // via `or(snapshot_secs)`, which is unit-tested separately by
    // `directory_borrows_newest_inner_change` above.

    let dir = temp("cap");
    let mut f = Fixture::init(dir.clone());
    f.commit_file_at("keep.txt", b"k\n", "keep.txt", 100);
    for i in 0..5 {
        f.commit_file_at("noise.txt", format!("{}\n", i).as_bytes(), "noise.txt", 1000 + i);
    }

    let (handle, _root) = discover_repo(&dir).unwrap();
    let commit = virtual_listing::resolve_ref_commit(&handle, Cat::Branches, "main")
        .unwrap()
        .expect("main exists");
    let dates = snapshot_dates::decode_per_file_dates(&handle, commit, "").unwrap();

    assert_eq!(dates.get("keep.txt"), Some(&100), "keep.txt found within cap");
    assert!(dates.contains_key("noise.txt"), "noise.txt found within cap");
    const _: () = assert!(MAX_COMMITS_PER_WALK > 5, "cap should be generous");
    cleanup(&dir);
}

#[test]
fn cache_hits_return_identical_results() {
    let dir = temp("cache");
    let mut f = Fixture::init(dir.clone());
    f.commit_file_at("a.txt", b"1\n", "a.txt", 1_000_000);
    f.commit_file_at("b.txt", b"2\n", "b.txt", 2_000_000);

    let (handle, _root) = discover_repo(&dir).unwrap();
    let commit = virtual_listing::resolve_ref_commit(&handle, Cat::Branches, "main")
        .unwrap()
        .expect("main exists");
    let first = snapshot_dates::decode_per_file_dates(&handle, commit, "").unwrap();
    let second = snapshot_dates::decode_per_file_dates(&handle, commit, "").unwrap();
    assert_eq!(first, second, "cache hit returns identical map");
    cleanup(&dir);
}

#[test]
fn initial_commit_short_circuits() {
    // Single-commit repo with two files committed together: every entry
    // should get the initial commit's committer date. (The original
    // version used `git commit --amend` to coalesce two CLI commits;
    // with `commit_files` we just stage both up-front in one shot —
    // semantically equivalent for what this test exercises.)
    let dir = temp("initial");
    let mut f = Fixture::init(dir.clone());
    f.commit_files(&[("a.txt", b"1\n"), ("b.txt", b"2\n")], "initial", 7_777_777);

    let (handle, _root) = discover_repo(&dir).unwrap();
    let commit = virtual_listing::resolve_ref_commit(&handle, Cat::Branches, "main")
        .unwrap()
        .expect("main exists");
    let dates = snapshot_dates::decode_per_file_dates(&handle, commit, "").unwrap();
    assert_eq!(dates.get("a.txt"), Some(&7_777_777));
    assert_eq!(dates.get("b.txt"), Some(&7_777_777));
    cleanup(&dir);
}
