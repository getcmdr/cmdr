//! What a repo's `status.showUntrackedFiles` does to the status column, and that Cmdr reads
//! it from every place git does.

#![cfg(test)]

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::repo::RepoHandle;
use crate::status::{EntryStatusCode, invalidate_status_cache, list_status};
use crate::test_fixtures::{Fixture, cleanup, discover_repo, git_cli, temp_dir};

/// A repo with one edited tracked file, an untracked file, and an untracked folder.
fn repo(name: &str) -> PathBuf {
    let dir = temp_dir("untracked", name);
    let mut fixture = Fixture::init(dir.clone());
    fixture.commit_file("README.md", b"hello\n", "initial");
    write(&dir.join("README.md"), "changed\n");
    write(&dir.join("notes.txt"), "x\n");
    write(&dir.join("scratch").join("a.txt"), "x\n");
    dir
}

fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().expect("a file sits in a folder")).expect("make the folder");
    std::fs::write(path, content).expect("write the file");
}

fn statuses(handle: &RepoHandle, dir: &Path) -> Vec<(String, EntryStatusCode)> {
    let entries = list_status(handle, dir).expect("status");
    entries.into_iter().map(|e| (e.relative_path, e.code)).collect()
}

fn tracked_only() -> Vec<(String, EntryStatusCode)> {
    vec![("README.md".into(), EntryStatusCode::Modified)]
}

fn everything() -> Vec<(String, EntryStatusCode)> {
    vec![
        ("README.md".into(), EntryStatusCode::Modified),
        ("notes.txt".into(), EntryStatusCode::Untracked),
        ("scratch/a.txt".into(), EntryStatusCode::Untracked),
    ]
}

#[test]
fn a_repo_that_hides_untracked_files_lists_tracked_changes_only() {
    // Every spelling git reads as "no".
    for value in ["no", "false", "off", "0", "No"] {
        let dir = repo("hides");
        git_cli(&dir, &["config", "status.showUntrackedFiles", value]);
        let (handle, _root) = discover_repo(&dir).expect("repo");
        assert_eq!(statuses(&handle, &dir), tracked_only(), "showUntrackedFiles={value}");
        cleanup(&dir);
    }
}

/// Unset, and every value but "no", list one mark per untracked file. `normal` is git's own
/// default, so writing it down can't mean something else than leaving it out.
#[test]
fn a_repo_that_shows_untracked_files_lists_each_one() {
    for value in [None, Some("normal"), Some("all"), Some("true"), Some("not-a-mode")] {
        let dir = repo("shows");
        if let Some(value) = value {
            git_cli(&dir, &["config", "status.showUntrackedFiles", value]);
        }
        let (handle, _root) = discover_repo(&dir).expect("repo");
        assert_eq!(statuses(&handle, &dir), everything(), "showUntrackedFiles={value:?}");
        cleanup(&dir);
    }
}

/// A person turns the setting on while a slow, noisy status column is in front of them. The
/// `.git` watcher drops the cached status then, and the next walk has to read the setting
/// again: the open handle holds the config of when it was opened.
#[test]
fn a_change_of_the_setting_reaches_an_open_repo() {
    let dir = repo("changes");
    let (handle, root) = discover_repo(&dir).expect("repo");
    assert_eq!(statuses(&handle, &dir), everything());

    git_cli(&dir, &["config", "status.showUntrackedFiles", "no"]);
    invalidate_status_cache(&root);
    assert_eq!(statuses(&handle, &dir), tracked_only());
    cleanup(&dir);
}

/// The other way around: a repo opened while the setting was "no" has no folder walk set up,
/// so taking the setting away has to bring one back.
#[test]
fn removing_the_setting_reaches_an_open_repo() {
    let dir = repo("removed");
    git_cli(&dir, &["config", "status.showUntrackedFiles", "no"]);
    let (handle, root) = discover_repo(&dir).expect("repo");
    assert_eq!(statuses(&handle, &dir), tracked_only());

    git_cli(&dir, &["config", "--unset", "status.showUntrackedFiles"]);
    invalidate_status_cache(&root);
    assert_eq!(statuses(&handle, &dir), everything());
    cleanup(&dir);
}

// ── Every place git reads it from ───────────────────────────────────────────

const CHILD_REPO: &str = "CMDR_GIT_UNTRACKED_CHILD_REPO";
const CHILD_ANSWER: &str = "CMDR_GIT_UNTRACKED_CHILD_ANSWER";
const HIDE: &str = "[status]\n\tshowUntrackedFiles = no\n";

/// A repo and a home folder of its own. Git's settings outside a repo hang off environment
/// variables, which a test can't change for its own process, so a child process asks.
struct Machine {
    base: PathBuf,
    repo: PathBuf,
}

impl Machine {
    fn new(name: &str) -> Self {
        let base = temp_dir("untracked_machine", name);
        write(&base.join("home").join("empty"), "");
        write(&base.join("system-config"), "");
        Self { base, repo: repo(name) }
    }

    fn home(&self, relative: &str) -> PathBuf {
        relative
            .split('/')
            .fold(self.base.join("home"), |at, name| at.join(name))
    }

    /// `command` on this machine: its home folder and system settings, nobody else's.
    fn on_it(&self, mut command: Command) -> Command {
        command
            .env("HOME", self.base.join("home"))
            .env("GIT_CONFIG_SYSTEM", self.base.join("system-config"))
            .env_remove("GIT_CONFIG_NOSYSTEM")
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("XDG_CONFIG_HOME");
        command
    }

    /// Whether git itself lists the untracked files: the answer to match.
    fn git_shows_untracked(&self, env: &[(&str, PathBuf)]) -> bool {
        let mut git = self.on_it(Command::new("git"));
        git.current_dir(&self.repo)
            .args(["status", "--porcelain"])
            .envs(env.iter().cloned());
        let output = git.output().expect("git");
        assert!(output.status.success(), "git status answers");
        output
            .stdout
            .split(|byte| *byte == b'\n')
            .any(|line| line.starts_with(b"??"))
    }

    /// What Cmdr lists, asked in a process that lives on this machine.
    fn cmdr_lists(&self, env: &[(&str, PathBuf)]) -> String {
        let answer = self.base.join("answer");
        let _ = std::fs::remove_file(&answer);
        let mut child = self.on_it(Command::new(std::env::current_exe().expect("the test binary")));
        let status = child
            .args(["untracked_tests::the_child_that_asks_cmdr", "--exact"])
            .envs(env.iter().cloned())
            .env(CHILD_REPO, &self.repo)
            .env(CHILD_ANSWER, &answer)
            .stdout(std::process::Stdio::null())
            .status()
            .expect("the child runs");
        assert!(status.success(), "the child answers");
        std::fs::read_to_string(&answer).expect("the child wrote its answer")
    }

    fn assert_hides(&self, env: &[(&str, PathBuf)], place: &str) {
        assert!(!self.git_shows_untracked(env), "git reads the setting from {place}");
        assert_eq!(self.cmdr_lists(env), format!("{:?}", tracked_only()), "{place}");
    }

    fn assert_shows(&self, env: &[(&str, PathBuf)], place: &str) {
        assert!(self.git_shows_untracked(env), "git shows them: {place}");
        assert_eq!(self.cmdr_lists(env), format!("{:?}", everything()), "{place}");
    }

    fn clean_up(self) {
        cleanup(&self.repo);
        cleanup(&self.base);
    }
}

/// The child half of the cells below. Does nothing unless a parent set its variables.
#[test]
fn the_child_that_asks_cmdr() {
    let (Some(repo), Some(answer)) = (
        cmdr_fs::native_text::env_path(CHILD_REPO),
        cmdr_fs::native_text::env_path(CHILD_ANSWER),
    ) else {
        return;
    };
    let (handle, _root) = discover_repo(&repo).expect("repo");
    std::fs::write(answer, format!("{:?}", statuses(&handle, &repo))).expect("write the answer");
}

#[test]
fn the_users_own_settings_count() {
    let machine = Machine::new("user");
    machine.assert_shows(&[], "no setting anywhere");

    write(&machine.home(".gitconfig"), HIDE);
    machine.assert_hides(&[], "~/.gitconfig");
    // The repo's own word beats the user's.
    git_cli(&machine.repo, &["config", "status.showUntrackedFiles", "normal"]);
    machine.assert_shows(&[], "the repo overrides ~/.gitconfig");
    git_cli(&machine.repo, &["config", "--unset", "status.showUntrackedFiles"]);
    std::fs::remove_file(machine.home(".gitconfig")).expect("remove");

    write(&machine.home(".config/git/config"), HIDE);
    machine.assert_hides(&[], "~/.config/git/config");
    std::fs::remove_file(machine.home(".config/git/config")).expect("remove");

    write(&machine.home("elsewhere/git/config"), HIDE);
    machine.assert_hides(
        &[("XDG_CONFIG_HOME", machine.home("elsewhere"))],
        "$XDG_CONFIG_HOME/git/config",
    );
    machine.clean_up();
}

#[test]
fn the_systems_and_included_settings_count() {
    let machine = Machine::new("system");
    write(&machine.base.join("system-config"), HIDE);
    machine.assert_hides(&[], "the system's config");
    write(&machine.base.join("system-config"), "");

    write(&machine.home("hide.inc"), HIDE);
    write(&machine.home(".gitconfig"), "[include]\n\tpath = hide.inc\n");
    machine.assert_hides(&[], "a file ~/.gitconfig includes");

    // For one repo only, the way people keep per-folder settings.
    let name = machine.repo.file_name().expect("a name").to_string_lossy();
    write(
        &machine.home(".gitconfig"),
        &format!("[includeIf \"gitdir:{name}/\"]\n\tpath = hide.inc\n"),
    );
    machine.assert_hides(&[], "a file included for this repo");
    write(
        &machine.home(".gitconfig"),
        "[includeIf \"gitdir:another-repo/\"]\n\tpath = hide.inc\n",
    );
    machine.assert_shows(&[], "a file included for another repo");
    std::fs::remove_file(machine.home(".gitconfig")).expect("remove");

    git_cli(&machine.repo, &["config", "extensions.worktreeConfig", "true"]);
    git_cli(
        &machine.repo,
        &["config", "--worktree", "status.showUntrackedFiles", "no"],
    );
    machine.assert_hides(&[], "the worktree's own config");
    machine.clean_up();
}

/// Homebrew's git keeps the system-wide settings in its own prefix (`git config --system` writes
/// them there) and never reads `/etc/gitconfig`.
#[test]
fn the_system_settings_of_a_git_in_its_own_prefix_count() {
    let base = temp_dir("untracked_prefix", "homebrew");
    let empty = base.join("no-git-here");
    let prefix = base.join("prefix");
    write(&empty.join("etc").join("gitconfig"), HIDE);
    let find = || crate::repo::system_config_in_a_prefix(&[&empty, &prefix]);
    assert_eq!(find(), None, "settings no git reads don't count");
    write(&prefix.join("bin").join("git"), "");
    assert_eq!(find(), None, "a git without system-wide settings");
    write(&prefix.join("etc").join("gitconfig"), HIDE);
    let config = find().expect("the prefix's settings");
    assert_eq!(config, prefix.join("etc").join("gitconfig"));

    let dir = repo("prefix");
    let options = |options, trust| crate::repo::open_options(options, trust, Some(config.clone()));
    let handle = gix::ThreadSafeRepository::discover_opts(&dir, Default::default(), options).expect("repo");
    assert!(crate::untracked::hides_untracked_files(&handle.to_thread_local()));
    cleanup(&dir);
    cleanup(&base);
}
