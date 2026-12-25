//! What a LIVE watch on a repo's `snapshots/` answers to each way restic changes it.
//! Hand-run on macOS (`cmdr_fs::testing::watch_answers`).

use cmdr_fs::testing::watch_answers::{Folders, Heard};

use super::*;

/// A `snapshots/` folder and what the watch says.
struct Repo {
    folders: Folders,
    heard: Heard<notify::Event>,
    _debouncer: Debouncer<RecommendedWatcher, NoCache>,
}

fn lost_events() -> notify::Event {
    notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan)
}

impl Repo {
    fn new(label: &str) -> Self {
        let folders = Folders::new(label);
        let (tx, reports) = std::sync::mpsc::channel();
        let debouncer = debouncer_on(&folders.watched, move |result| {
            match result {
                Ok(events) => events.into_iter().for_each(|event| drop(tx.send(event.event))),
                // The watch takes an error as events lost.
                Err(_) => drop(tx.send(lost_events())),
            }
        })
        .expect("the watch arms");
        Self {
            heard: Heard::on(&folders.watched, reports, |event: &notify::Event| event.paths.clone()),
            folders,
            _debouncer: debouncer,
        }
    }

    /// Whether anything since the last look is worth a re-list.
    fn relists(&mut self) -> bool {
        self.heard.up_to_now().iter().any(is_a_change)
    }
}

#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn a_snapshot_that_comes_or_goes_relists_and_a_read_does_not() {
    let mut repo = Repo::new("restic-answers");
    let (temp, snapshot) = (repo.folders.watched.join("tmp-1"), repo.folders.watched.join("0a1b"));

    std::fs::write(&temp, b"{}").expect("write the temp file");
    std::fs::rename(&temp, &snapshot).expect("name it");
    assert!(repo.relists(), "a backup");
    std::fs::read(&snapshot).expect("read");
    assert!(!repo.relists(), "our own re-list");
    std::fs::rename(&snapshot, repo.folders.outside.join("0a1b")).expect("move out");
    assert!(repo.relists(), "a move out");
    std::fs::rename(repo.folders.outside.join("0a1b"), &snapshot).expect("move in");
    assert!(repo.relists(), "a move in");
    std::fs::remove_file(&snapshot).expect("delete");
    assert!(repo.relists(), "a forget");
}

#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn a_deleted_repo_relists() {
    let mut repo = Repo::new("restic-answers-root");

    cmdr_fs::dir_read::remove_dir_all(&repo.folders.watched).expect("delete the folder");

    repo.heard.next_where(is_a_change);
}
