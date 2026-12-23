//! What discovery and [`repo_info`] answer for a repository on disk: whether
//! there's a repo at all, which branch HEAD is on, and whether the worktree is
//! dirty.
//!
//! Standard init+commit fixtures go through [`Fixture`] (in-process gix); the
//! handful of cells that need a bare repo, a detached HEAD, or a linked
//! worktree still shell out via [`git_cli`], because gix exposes no public API
//! for those (verified on gix 0.87, 2026-09-05).

#![cfg(test)]

use std::path::{Path, PathBuf};

use crate::path_status::path_status;
use crate::repo::{RepoCache, repo_info};
use crate::status::list_status;
use crate::test_fixtures::{Fixture, cleanup, discover_repo, git_cli, temp_dir};
use cmdr_fs::volume::git_error::FriendlyGitErrorKind;

fn temp(name: &str) -> PathBuf {
    temp_dir("repo", name)
}

/// Initialize a repo at `dir` and land an `initial` commit on `main`. Drops the
/// fixture; subsequent operations open the repo fresh as needed.
fn init_repo_with_commit(dir: &Path) {
    let mut f = Fixture::init(dir.to_path_buf());
    f.commit_file("README.md", b"hello\n", "initial");
}

#[test]
fn discover_real_dot_git() {
    let dir = temp("discover_real");
    init_repo_with_commit(&dir);
    let (handle, root) = discover_repo(&dir).expect("discover");
    assert_eq!(root.canonicalize().unwrap(), dir.canonicalize().unwrap());
    let info = repo_info(&handle, &root).unwrap();
    assert_eq!(info.branch.as_deref(), Some("main"));
    assert!(!info.unborn);
    cleanup(&dir);
}

#[test]
fn discover_no_repo() {
    let dir = temp("no_repo");
    let err = discover_repo(&dir).unwrap_err();
    assert_eq!(err.kind, FriendlyGitErrorKind::NotARepo);
    cleanup(&dir);
}

#[test]
fn discover_empty_mkdir_only() {
    // A literal `mkdir .git` is a malformed repo. gix surfaces it as an
    // open error; we map it to NotARepo / Corrupt either way (no panic).
    let dir = temp("mkdir_only");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    let result = discover_repo(&dir);
    assert!(result.is_err(), "expected error for empty mkdir .git");
    cleanup(&dir);
}

#[test]
fn discover_bare_repo_rejected() {
    let dir = temp("bare");
    // `gix::init_bare` is the obvious choice but the rest of this test
    // is unaffected by where the bare init comes from; keep the
    // shell-out for parity with how a user would create one.
    git_cli(&dir, &["init", "-q", "--bare"]);
    let err = discover_repo(&dir).unwrap_err();
    assert_eq!(err.kind, FriendlyGitErrorKind::BareRepo);
    cleanup(&dir);
}

#[test]
fn discover_unborn_head() {
    // Fresh `git init` – HEAD points at refs/heads/main but no commit yet.
    let dir = temp("unborn");
    // The fixture sets up the same `HEAD -> refs/heads/main` symbolic
    // reference; no commit needed for the unborn case.
    drop(Fixture::init(dir.clone()));
    let (handle, root) = discover_repo(&dir).expect("discover");
    let info = repo_info(&handle, &root).unwrap();
    assert!(info.unborn);
    assert_eq!(info.branch.as_deref(), Some("main"));
    assert!(!info.is_dirty);
    cleanup(&dir);
}

#[test]
fn repo_info_dirty_with_modified_file() {
    let dir = temp("dirty");
    init_repo_with_commit(&dir);
    std::fs::write(dir.join("README.md"), "changed\n").unwrap();
    let (handle, root) = discover_repo(&dir).unwrap();
    let info = repo_info(&handle, &root).unwrap();
    assert!(info.is_dirty);
    cleanup(&dir);
}

#[test]
fn repo_info_detached_head() {
    let dir = temp("detached");
    init_repo_with_commit(&dir);
    // gix has no public "detach HEAD" API; one CLI call is fine on top
    // of an otherwise gix-built fixture.
    git_cli(&dir, &["checkout", "-q", "--detach"]);
    let (handle, root) = discover_repo(&dir).unwrap();
    let info = repo_info(&handle, &root).unwrap();
    assert!(info.branch.is_none());
    assert!(info.detached_sha.is_some());
    assert_eq!(info.detached_sha.as_ref().unwrap().len(), 7);
    cleanup(&dir);
}

#[test]
fn repo_info_no_upstream() {
    let dir = temp("no_upstream");
    init_repo_with_commit(&dir);
    let (handle, root) = discover_repo(&dir).unwrap();
    let info = repo_info(&handle, &root).unwrap();
    assert!(info.upstream.is_none());
    assert!(info.ahead.is_none());
    assert!(info.behind.is_none());
    cleanup(&dir);
}

#[test]
fn discover_gitlink_for_linked_worktree() {
    let main = temp("worktree_main");
    init_repo_with_commit(&main);
    let linked = main
        .parent()
        .unwrap()
        .join(format!("cmdr_git_test_worktree_linked_{}", std::process::id()));
    let _ = cmdr_fs::dir_read::remove_dir_all(&linked);
    // `git worktree add` has no gix-side public API; keep CLI.
    git_cli(
        &main,
        &["worktree", "add", "-q", linked.to_str().unwrap(), "-b", "feature"],
    );
    // The linked worktree's `.git` is a file (gitlink), not a dir.
    let dot_git = linked.join(".git");
    assert!(dot_git.is_file(), "linked worktree .git should be a file");
    let (handle, root) = discover_repo(&linked).expect("discover gitlink");
    let info = repo_info(&handle, &root).unwrap();
    assert_eq!(info.branch.as_deref(), Some("feature"));
    cleanup(&main);
    cleanup(&linked);
}

/// `repo_info` reads the worktree fresh on every call, which is what makes a
/// watcher report worth acting on: the same handle answers "clean" before an
/// edit, "dirty" after it, and "clean" again once the edit is committed.
#[test]
fn repo_info_recomputes_after_commit() {
    let dir = temp("recompute");
    let mut f = Fixture::init(dir.clone());
    f.commit_file("README.md", b"hello\n", "initial");

    let (handle, root) = discover_repo(&dir).unwrap();
    let before = repo_info(&handle, &root).unwrap();
    assert!(!before.is_dirty);

    // Make a change and commit. Both branch state and dirtiness should update.
    std::fs::write(dir.join("README.md"), "second\n").unwrap();
    let dirty = repo_info(&handle, &root).unwrap();
    assert!(dirty.is_dirty);

    f.commit_file("README.md", b"second\n", "second");
    let after = repo_info(&handle, &root).unwrap();
    assert!(!after.is_dirty);
    cleanup(&dir);
}

/// What `refs`' packed-refs mmap threshold is set to. gix exposes only the setter, which answers
/// the previous value, so it's read through a clone.
pub(crate) fn packed_refs_mmap_threshold(handle: &crate::repo::RepoHandle) -> u64 {
    handle.refs.clone().set_packed_buffer_mmap_threshold(0)
}

#[test]
fn a_repo_on_the_startup_disk_keeps_mapping_a_big_packed_refs() {
    let dir = temp("startup_disk_mmap");
    init_repo_with_commit(&dir);
    let (handle, _) = discover_repo(&dir).unwrap();
    // gix never maps packed-refs on Windows, where a mapping would lock the file (verified on
    // Windows 10 22H2, gix's default read there, 2026-11-18).
    let gix_default = if cfg!(windows) { u64::MAX } else { 32 * 1024 };
    assert_eq!(
        packed_refs_mmap_threshold(&handle),
        gix_default,
        "gix's own threshold: the startup disk can't go away under a mapping"
    );
    cleanup(&dir);
}

#[test]
fn every_repo_caps_one_allocation_its_object_data_can_cause() {
    let dir = temp("alloc_limit");
    init_repo_with_commit(&dir);
    let (handle, _) = discover_repo(&dir).unwrap();
    let limit = handle
        .to_thread_local()
        .config_snapshot()
        .integer("gitoxide.objects.allocLimit");
    assert_eq!(
        limit,
        Some(2 * crate::tree::MAX_BLOB_BYTES as i64),
        "a size field read from a zeroed page must not size an allocation"
    );
    cleanup(&dir);
}

#[test]
fn a_recovered_mapped_page_anywhere_empties_the_repo_cache_at_the_next_lookup() {
    let dir = temp("fault_forgets");
    init_repo_with_commit(&dir);
    let cache = RepoCache::new();
    let (first, _) = cache.discover(&dir).expect("open the repo");

    cmdr_fs::mapped_file_faults::simulate_recovery();
    let (second, _) = cache.discover(&dir).expect("reopen the repo");

    assert!(
        !first.is_same_open_as(&second),
        "a handle opened before a disk went away may hold a dead mapping, so it's never handed out again"
    );
    assert_eq!(cache.len(), 1, "the reopened handle is cached as usual");
    cleanup(&dir);
}

/// The zeros a recovery put in a mapping stay there, and reading them again moves nothing. So a
/// handle from before it is refused even by an operation that starts long after.
#[test]
fn a_handle_from_before_a_recovery_answers_volume_gone_to_whatever_starts_after_it() {
    let dir = temp("fault_old_handle");
    init_repo_with_commit(&dir);
    std::fs::write(dir.join("README.md"), "edited\n").unwrap();
    let (handle, root) = discover_repo(&dir).expect("open the repo");

    cmdr_fs::mapped_file_faults::simulate_recovery();

    let gone = Some(FriendlyGitErrorKind::VolumeGone);
    assert_eq!(repo_info(&handle, &root).err().map(|e| e.kind), gone);
    assert_eq!(path_status(&handle, "README.md", false).err().map(|e| e.kind), gone);
    assert_eq!(list_status(&handle, &dir).err().map(|e| e.kind), gone);

    let (reopened, _) = discover_repo(&dir).expect("reopen the repo");
    let listed = list_status(&reopened, &dir).expect("the reopened repo answers");
    assert_eq!(
        listed.len(),
        1,
        "from a walk of its own, not from a memo of the dead handle's"
    );
    cleanup(&dir);
}

/// Another thread's lookup can move the cache on while this repo is still opening.
#[test]
fn a_repo_opened_before_a_recovery_and_cached_after_it_is_never_handed_out() {
    let dir = temp("fault_late_insert");
    init_repo_with_commit(&dir);
    let other = temp("fault_late_insert_other");
    init_repo_with_commit(&other);
    let cache = RepoCache::new();
    let (opened_before, root) = discover_repo(&dir).expect("open the repo");

    cmdr_fs::mapped_file_faults::simulate_recovery();
    cache
        .discover(&other)
        .expect("another repo's lookup sees the recovery first");
    cache.insert(root, opened_before.clone());

    let (handed_out, _) = cache.discover(&dir).expect("open it again");
    assert!(!handed_out.is_same_open_as(&opened_before));
    cleanup(&dir);
    cleanup(&other);
}

#[test]
fn a_repo_nested_in_a_cached_outer_one_answers_as_itself() {
    let outer = temp("nested_outer");
    init_repo_with_commit(&outer);
    let nested = outer.join("vendor").join("inner");
    init_repo_with_commit(&nested);
    let deep = nested.join("src").join("deeper");
    std::fs::create_dir_all(&deep).unwrap();
    let cache = RepoCache::new();
    let (_, outer_root) = cache.discover(&outer).expect("open the outer repo");

    let (_, root) = cache.discover(&deep).expect("open the nested repo by a deep path");

    assert_eq!(
        root,
        nested.canonicalize().unwrap(),
        "a nearer `.git` below the cached outer root wins over the cached handle"
    );
    let (_, again) = cache.discover(&outer.join("vendor")).expect("reopen the outer repo");
    assert_eq!(
        again, outer_root,
        "a path above the nested repo still answers as the outer one"
    );
    cleanup(&outer);
}
