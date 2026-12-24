//! What a LIVE watch on the override file's folder answers to each way the file changes.
//! Hand-run on macOS (`cmdr_fs::testing::watch_answers`).

use cmdr_fs::testing::watch_answers::{Folders, Heard};

use super::*;

/// The override file, not there yet, and what the watch on its folder says.
struct Policy {
    file: PathBuf,
    heard: Heard<notify::Event>,
    folders: Folders,
    _watcher: RecommendedWatcher,
}

impl Policy {
    fn new(label: &str) -> Self {
        let folders = Folders::new(label);
        let (tx, reports) = std::sync::mpsc::channel();
        let watcher = watcher_on(&folders.watched, move |event| {
            let _ = tx.send(event.expect("no watch error"));
        })
        .expect("the watch arms");
        Self {
            file: folders.watched.join("managed-prefs.plist"),
            heard: Heard::on(&folders.watched, reports, |event: &notify::Event| event.paths.clone()),
            folders,
            _watcher: watcher,
        }
    }

    /// Whether anything since the last look re-reads the policy.
    fn refreshes(&mut self) -> bool {
        let heard = self.heard.up_to_now();
        heard.iter().any(|event| names_file(&event.paths, &self.file))
    }
}

#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn a_policy_that_comes_changes_or_goes_is_read_again() {
    let mut policy = Policy::new("policy-answers");
    let file = policy.file.clone();
    let away = policy.folders.outside.join("prefs.plist");

    std::fs::write(&file, b"one").expect("create");
    assert!(policy.refreshes(), "a create");
    std::fs::write(&file, b"two").expect("change");
    assert!(policy.refreshes(), "a change");
    std::fs::rename(&file, &away).expect("move out");
    assert!(policy.refreshes(), "a move out");
    std::fs::rename(&away, &file).expect("move in");
    assert!(policy.refreshes(), "a move in");
    std::fs::remove_file(&file).expect("delete");
    assert!(policy.refreshes(), "a delete");
    std::fs::write(&file, b"blink").expect("create");
    std::fs::remove_file(&file).expect("delete at once");
    assert!(policy.refreshes(), "a create and a delete at once");
}

/// Every refresh READS the file, and inotify reports opens: a read that counted would trigger
/// the next refresh, forever.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn reading_the_policy_does_not_read_it_again() {
    let mut policy = Policy::new("policy-answers-read");
    std::fs::write(&policy.file, b"one").expect("create");
    policy.heard.up_to_now();

    std::fs::read(&policy.file).expect("read");

    assert!(!policy.refreshes());
}
