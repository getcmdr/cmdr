//! What [`path_status`] says about one path, against a real repository built with the git
//! CLI (so the index is git's own), one item per state.

use std::path::{Path, PathBuf};

use super::{PathStatus, path_status};
use crate::test_fixtures::{cleanup, discover_repo, git_cli, temp_dir};

/// A repo with a committed `README.md`, `src/lib.rs`, a `*.log` and `target/` ignore, and
/// a file whose name holds glob characters.
fn repo(name: &str) -> PathBuf {
    let dir = temp_dir("path_status", name);
    git_cli(&dir, &["init", "-q", "-b", "main"]);
    write(&dir, "README.md", "hi\n");
    write(&dir, "src/lib.rs", "fn a() {}\n");
    write(&dir, "src/main.rs", "fn main() {}\n");
    write(&dir, ".gitignore", "*.log\ntarget/\n");
    write(&dir, "star[1-9].txt", "glob\n");
    git_cli(&dir, &["add", "."]);
    git_cli(&dir, &["commit", "-q", "-m", "init"]);
    dir
}

fn write(dir: &Path, relative: &str, content: &str) {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent");
    }
    std::fs::write(path, content).expect("write");
}

fn status(dir: &Path, relative: &str, is_folder: bool) -> PathStatus {
    let (handle, _root) = discover_repo(dir).expect("repo");
    path_status(&handle, relative, is_folder).expect("status")
}

#[test]
fn a_committed_unchanged_file_is_clean_and_an_edited_one_changed() {
    let dir = repo("file");
    assert_eq!(status(&dir, "README.md", false), PathStatus::Clean);
    assert_eq!(status(&dir, "src/lib.rs", false), PathStatus::Clean);
    write(&dir, "src/lib.rs", "fn b() {}\n");
    assert_eq!(status(&dir, "src/lib.rs", false), PathStatus::Changed);
    // Its unchanged sibling stays clean: the walk is limited to the one path.
    assert_eq!(status(&dir, "src/main.rs", false), PathStatus::Clean);
    cleanup(&dir);
}

#[test]
fn a_staged_new_file_has_changes_no_commit_holds() {
    let dir = repo("staged");
    write(&dir, "new.txt", "new\n");
    git_cli(&dir, &["add", "new.txt"]);
    assert_eq!(status(&dir, "new.txt", false), PathStatus::Changed);
    cleanup(&dir);
}

#[test]
fn untracked_and_ignored_items_are_told_apart() {
    let dir = repo("untracked");
    write(&dir, "notes.txt", "x\n");
    write(&dir, "debug.log", "x\n");
    write(&dir, "target/debug/app", "x\n");
    write(&dir, "scratch/a.txt", "x\n");
    assert_eq!(status(&dir, "notes.txt", false), PathStatus::Untracked);
    assert_eq!(status(&dir, "debug.log", false), PathStatus::Ignored);
    // Under an ignored folder, whatever its own name says.
    assert_eq!(status(&dir, "target/debug/app", false), PathStatus::Ignored);
    assert_eq!(status(&dir, "target", true), PathStatus::Ignored);
    assert_eq!(status(&dir, "scratch", true), PathStatus::Untracked);
    cleanup(&dir);
}

#[test]
fn a_folder_is_clean_only_when_git_holds_all_of_it() {
    let dir = repo("folder");
    assert_eq!(status(&dir, "src", true), PathStatus::Clean);
    // Ignored files beside the tracked ones: git can't bring those back.
    write(&dir, "src/trace.log", "x\n");
    assert_eq!(status(&dir, "src", true), PathStatus::TrackedInPart);
    // An untracked file in it is work no commit holds.
    write(&dir, "src/extra.rs", "x\n");
    assert_eq!(status(&dir, "src", true), PathStatus::Changed);
    // The root holds `target/`-style leftovers too, so it's tracked in part at best.
    std::fs::remove_file(dir.join("src/extra.rs")).expect("remove");
    assert_eq!(status(&dir, "", true), PathStatus::TrackedInPart);
    std::fs::remove_file(dir.join("src/trace.log")).expect("remove");
    assert_eq!(status(&dir, "", true), PathStatus::Clean);
    cleanup(&dir);
}

#[test]
fn a_folder_named_like_a_tracked_ones_prefix_is_its_own() {
    let dir = repo("prefix");
    write(&dir, "src-old/a.rs", "x\n");
    assert_eq!(status(&dir, "src-old", true), PathStatus::Untracked);
    // And the tracked `src` isn't changed by its neighbour's untracked file.
    assert_eq!(status(&dir, "src", true), PathStatus::Clean);
    cleanup(&dir);
}

#[test]
fn glob_characters_in_a_name_are_literal() {
    let dir = repo("glob");
    // `star[1-9].txt` as a glob would also match this tracked file, edited since.
    write(&dir, "star1.txt", "x\n");
    git_cli(&dir, &["add", "star1.txt"]);
    git_cli(&dir, &["commit", "-q", "-m", "other"]);
    write(&dir, "star1.txt", "edited\n");
    assert_eq!(status(&dir, "star[1-9].txt", false), PathStatus::Clean);
    write(&dir, "star[1-9].txt", "changed\n");
    assert_eq!(status(&dir, "star[1-9].txt", false), PathStatus::Changed);
    cleanup(&dir);
}

/// `status.showUntrackedFiles=no` keeps untracked files out of lists, but a card tells a person
/// git can bring a `Clean` folder back, so for that one word the folder is looked through anyway.
#[test]
fn a_folder_in_a_repo_that_hides_untracked_files_is_clean_only_when_git_holds_all_of_it() {
    let dir = repo("hides_untracked_folder");
    git_cli(&dir, &["config", "status.showUntrackedFiles", "no"]);
    assert_eq!(status(&dir, "src", true), PathStatus::Clean);
    assert_eq!(status(&dir, "", true), PathStatus::Clean);

    // The only copy of something, two folders down. Not `Changed`: its owner asked not to hear
    // about untracked files.
    write(&dir, "src/deep/er/only-copy.rs", "x\n");
    assert_eq!(status(&dir, "src", true), PathStatus::TrackedInPart);
    assert_eq!(status(&dir, "", true), PathStatus::TrackedInPart);
    cmdr_fs::dir_read::remove_dir_all(dir.join("src/deep")).expect("remove");

    // An ignored file is no more in git than an untracked one.
    write(&dir, "src/trace.log", "x\n");
    assert_eq!(status(&dir, "src", true), PathStatus::TrackedInPart);
    std::fs::remove_file(dir.join("src/trace.log")).expect("remove");

    // A neighbour's files say nothing about this folder.
    write(&dir, "src-old/a.rs", "x\n");
    write(&dir, "notes.txt", "x\n");
    assert_eq!(status(&dir, "src", true), PathStatus::Clean);

    // What git does track still shows its changes.
    write(&dir, "src/lib.rs", "fn b() {}\n");
    assert_eq!(status(&dir, "src", true), PathStatus::Changed);
    cleanup(&dir);
}

/// A folder nobody may open could hold anything, so it rules `Clean` out as well.
#[cfg(unix)]
#[test]
fn an_unreadable_folder_keeps_a_repo_that_hides_untracked_files_from_vouching() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = repo("hides_unreadable");
    git_cli(&dir, &["config", "status.showUntrackedFiles", "no"]);
    write(&dir, "src/locked/only-copy.rs", "x\n");
    let locked = dir.join("src/locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("lock");
    let answer = status(&dir, "src", true);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).expect("unlock");
    // Root reads it anyway, and finds the file: the same answer.
    assert_eq!(answer, PathStatus::TrackedInPart);
    cleanup(&dir);
}

/// Asked about one item, git's index and ignore rules answer without looking for untracked
/// files, so hiding those changes nothing.
#[test]
fn a_single_item_reads_the_same_while_the_repo_hides_untracked_files() {
    let dir = repo("hides_untracked_item");
    git_cli(&dir, &["config", "status.showUntrackedFiles", "no"]);
    write(&dir, "notes.txt", "x\n");
    write(&dir, "scratch/a.txt", "x\n");
    write(&dir, "debug.log", "x\n");
    assert_eq!(status(&dir, "README.md", false), PathStatus::Clean);
    assert_eq!(status(&dir, "notes.txt", false), PathStatus::Untracked);
    assert_eq!(status(&dir, "scratch", true), PathStatus::Untracked);
    assert_eq!(status(&dir, "debug.log", false), PathStatus::Ignored);
    write(&dir, "README.md", "edited\n");
    assert_eq!(status(&dir, "README.md", false), PathStatus::Changed);
    cleanup(&dir);
}

// ── Started from inside the repo ────────────────────────────────────────────

const CHILD_REPO: &str = "CMDR_GIT_PATH_STATUS_CHILD_REPO";

/// The child half of the cell below. Does nothing unless a parent set its variable.
#[test]
fn the_child_started_in_a_subfolder() {
    let Some(dir) = cmdr_fs::native_text::env_path(CHILD_REPO) else {
        return;
    };
    assert_eq!(status(&dir, "src/lib.rs", false), PathStatus::Changed);
    assert_eq!(status(&dir, "src", true), PathStatus::Changed);
    assert_eq!(status(&dir, "README.md", false), PathStatus::Clean);
}

/// gix reads a pathspec from the process's own folder, like git does. Cmdr started from a
/// terminal inside the repo then asked about `src/src/lib.rs`, found no change there, and
/// called an edited file one git can restore.
#[test]
fn a_path_is_read_from_the_worktree_root_wherever_cmdr_was_started() {
    let dir = repo("started_inside");
    write(&dir, "src/lib.rs", "fn b() {}\n");
    let output = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .args(["path_status::tests::the_child_started_in_a_subfolder", "--exact"])
        .current_dir(dir.join("src"))
        .env(CHILD_REPO, &dir)
        .output()
        .expect("the child runs");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    cleanup(&dir);
}
