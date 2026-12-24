//! What a pane's LIVE watch answers to each kind of change: inotify on Linux,
//! `ReadDirectoryChangesW` on Windows. How a hand-built batch translates:
//! `file_system/watcher_notify_test.rs`.

use std::sync::mpsc::channel;

use cmdr_fs::testing::watch_answers::{Folders, Heard};
use cmdr_listing::testing::test_listing_id;

use super::*;

/// An open folder and what its watch says.
struct Pane {
    folders: Folders,
    heard: Heard<ListingChange>,
    _stream: ListingStream,
}

impl Pane {
    fn new(label: &str) -> Self {
        let folders = Folders::new(label);
        // The pane's own spelling: `arm` crosses to the OS path and back.
        let shown = listing_spelling_of(&folders.watched);
        let (tx, reports) = channel();
        let deliver = move |changes: Vec<ListingChange>| {
            for change in changes {
                let _ = tx.send(change);
            }
        };
        let stream = arm(&shown, Duration::from_millis(200), deliver, &test_listing_id(label)).expect("the watch arms");
        Self {
            heard: Heard::on(&folders.watched, reports, path_of),
            folders,
            _stream: stream,
        }
    }

    /// A child as the OS opens it, and as the listing keys it.
    fn child(&self, name: &str) -> (PathBuf, PathBuf) {
        let native = self.folders.watched.join(name);
        let shown = listing_spelling_of(&native);
        (native, shown)
    }

    fn outside(&self, name: &str) -> PathBuf {
        self.folders.outside.join(name)
    }
}

fn path_of(change: &ListingChange) -> Vec<PathBuf> {
    match change {
        ListingChange::Structural(path) | ListingChange::Content(path) => vec![path.clone()],
        ListingChange::Rescan => Vec::new(),
    }
}

#[test]
fn every_change_to_a_child_reaches_the_pane_in_the_listings_spelling() {
    let mut pane = Pane::new("pane-answers");
    let ((a, a_shown), (b, b_shown)) = (pane.child("a.txt"), pane.child("b.txt"));
    let (a_changed, b_changed) = (
        ListingChange::Structural(a_shown.clone()),
        ListingChange::Structural(b_shown),
    );

    std::fs::write(&a, b"one").expect("create");
    assert!(pane.heard.up_to_now().contains(&a_changed), "a create");
    std::fs::write(&a, b"two, longer").expect("change");
    assert!(
        pane.heard.up_to_now().contains(&ListingChange::Content(a_shown)),
        "a change"
    );
    std::fs::rename(&a, &b).expect("rename");
    let heard = pane.heard.up_to_now();
    assert!(heard.contains(&a_changed) && heard.contains(&b_changed), "{heard:?}");
    std::fs::rename(&b, pane.outside("b.txt")).expect("move out");
    assert!(pane.heard.up_to_now().contains(&b_changed), "a move out");
    std::fs::rename(pane.outside("b.txt"), &a).expect("move in");
    assert!(pane.heard.up_to_now().contains(&a_changed), "a move in");
    std::fs::remove_file(&a).expect("delete");
    assert!(pane.heard.up_to_now().contains(&a_changed), "a delete");
}

/// notify-debouncer-full 0.7 said nothing when a file arrived and went inside one window. A
/// file that arrived over a row the pane already showed then kept its row.
#[test]
fn a_file_moved_over_a_child_and_deleted_at_once_is_heard() {
    let mut pane = Pane::new("pane-answers-blink");
    let (child, shown) = pane.child("a.txt");
    std::fs::write(&child, b"one").expect("create");
    std::fs::write(pane.outside("new.txt"), b"two").expect("write its replacement");
    pane.heard.up_to_now();

    std::fs::rename(pane.outside("new.txt"), &child).expect("replace");
    std::fs::remove_file(&child).expect("delete");

    let heard = pane.heard.up_to_now();
    assert!(heard.contains(&ListingChange::Structural(shown)), "{heard:?}");
}

#[test]
fn reading_a_child_says_nothing() {
    let mut pane = Pane::new("pane-answers-read");
    let (child, _) = pane.child("a.txt");
    std::fs::write(&child, b"one").expect("create");
    pane.heard.up_to_now();

    std::fs::read(&child).expect("read");

    assert_eq!(pane.heard.up_to_now(), []);
}

/// By naming itself, or on Windows now and then by a watcher error, which re-reads the pane
/// and finds the folder gone all the same.
#[test]
fn a_deleted_folder_is_heard() {
    let mut pane = Pane::new("pane-answers-root-deleted");
    let gone = ListingChange::Structural(listing_spelling_of(&pane.folders.watched));

    cmdr_fs::dir_read::remove_dir_all(&pane.folders.watched).expect("delete the folder");

    pane.heard
        .next_where(|change| *change == gone || *change == ListingChange::Rescan);
}

/// Linux only: `ReadDirectoryChangesW` follows its folder to the new name and says nothing.
#[cfg(target_os = "linux")]
#[test]
fn a_renamed_folder_says_so_about_itself() {
    let mut pane = Pane::new("pane-answers-root-renamed");
    let gone = ListingChange::Structural(pane.folders.watched.clone());

    std::fs::rename(&pane.folders.watched, pane.outside("elsewhere")).expect("rename the folder");

    pane.heard.next_where(|change| *change == gone);
}
