//! What a LIVE watch on a gitdir answers to each way git writes one, and which of those are
//! worth a recompute. Hand-run on macOS (`cmdr_fs::testing::watch_answers`).

use cmdr_fs::testing::watch_answers::{Folders, Heard};

use super::*;

/// A bare-bones gitdir and what the watch on it says.
struct Watched {
    git_dir: PathBuf,
    scope: WatchScope,
    heard: Heard<notify::Event>,
    _debouncer: Debouncer<RecommendedWatcher, NoCache>,
    _folders: Folders,
}

impl Watched {
    fn new(label: &str) -> Self {
        let folders = Folders::new(label);
        let git_dir = folders.watched.join(".git");
        std::fs::create_dir_all(git_dir.join("refs").join("heads")).expect("create the gitdir");
        std::fs::write(git_dir.join("HEAD"), b"ref: refs/heads/main\n").expect("write HEAD");
        let scope = WatchScope::of(&folders.watched);
        let (tx, reports) = std::sync::mpsc::channel();
        let debouncer = debouncer_on(scope.watched_dir(), move |result| {
            for event in result.expect("no watch error") {
                let _ = tx.send(event.event);
            }
        })
        .expect("the watch arms");
        Self {
            heard: Heard::on(&git_dir, reports, |event: &notify::Event| event.paths.clone()),
            git_dir,
            scope,
            _debouncer: debouncer,
            _folders: folders,
        }
    }

    /// What was said since the last look that's worth a recompute.
    fn worth_a_recompute(&mut self) -> Vec<notify::Event> {
        let mut heard = self.heard.up_to_now();
        heard.retain(|event| is_repo_state_change(&self.scope, event));
        heard
    }

    /// Whether anything since the last look is worth a recompute.
    fn recomputes(&mut self) -> bool {
        !self.worth_a_recompute().is_empty()
    }

    /// git's write dance: a lock file, renamed over the real one.
    fn write_through_a_lock(&self, name: &str, content: &[u8]) {
        let lock = self.git_dir.join(format!("{name}.lock"));
        std::fs::write(&lock, content).expect("write the lock");
        std::fs::rename(&lock, self.git_dir.join(name)).expect("rename it over");
    }
}

#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn every_way_git_writes_its_state_is_worth_a_recompute() {
    let mut watched = Watched::new("git-answers");
    let branch = watched.git_dir.join("refs").join("heads").join("feature");

    for round in ["first", "after a rename took the old inode"] {
        watched.write_through_a_lock("HEAD", round.as_bytes());
        assert!(watched.recomputes(), "a swapped HEAD, {round}");
    }
    std::fs::write(&branch, b"0123\n").expect("create a branch");
    assert!(watched.recomputes(), "a new branch");
    std::fs::write(&branch, b"4567\n").expect("move the branch");
    assert!(watched.recomputes(), "a moved branch");
    std::fs::remove_file(&branch).expect("delete the branch");
    assert!(watched.recomputes(), "a deleted branch");

    // `git branch -m`, across a folder of refs git makes on the way.
    let nested = watched.git_dir.join("refs").join("heads").join("topic");
    std::fs::create_dir(&nested).expect("create the refs folder");
    assert!(watched.recomputes(), "a new refs folder");
}

/// A recompute READS the gitdir, so a read that counted would trigger the next one.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn reading_the_gitdir_and_git_holding_a_lock_are_not() {
    let mut watched = Watched::new("git-answers-read");
    let lock = watched.git_dir.join("index.lock");

    let read = |git_dir: &Path| {
        std::fs::read(git_dir.join("HEAD")).expect("read HEAD");
        let refs = cmdr_fs::dir_read::read_dir(git_dir.join("refs")).expect("list the refs");
        assert_eq!(refs.count(), 1, "the heads");
    };
    // Windows can still have news of the writes that made the gitdir, and the first read brings
    // it (its CI, 2026-12-24). It's a second round of reads that would feed itself.
    read(&watched.git_dir);
    let first = watched.worth_a_recompute();

    read(&watched.git_dir);
    std::fs::write(&lock, b"x").expect("take the lock");
    std::fs::remove_file(&lock).expect("give it back");

    let second = watched.worth_a_recompute();
    assert!(second.is_empty(), "{second:?} after {first:?}");
}
