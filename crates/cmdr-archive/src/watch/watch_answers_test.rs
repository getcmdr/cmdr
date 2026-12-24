//! What a LIVE watch on the archive's folder answers to each kind of change, and which of
//! those count as the archive's. Hand-run on macOS (`cmdr_fs::testing::watch_answers`).

use cmdr_fs::testing::watch_answers::{Folders, Heard};
use notify_debouncer_full::notify::EventKind;
use notify_debouncer_full::notify::event::Flag;

use super::*;

/// A folder holding `bundle.zip`, and what the watch on it says.
struct Watched {
    folders: Folders,
    archive: PathBuf,
    heard: Heard<Event>,
    _debouncer: Debouncer<RecommendedWatcher, NoCache>,
}

fn lost_events() -> Event {
    Event::new(EventKind::Other).set_flag(Flag::Rescan)
}

impl Watched {
    fn new(label: &str) -> Self {
        let folders = Folders::new(label);
        let archive = folders.watched.join("bundle.zip");
        std::fs::write(&archive, b"one").expect("write the archive");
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
            archive,
            heard: Heard::on(&folders.watched, reports, |event: &Event| event.paths.clone()),
            folders,
            _debouncer: debouncer,
        }
    }

    fn beside(&self, name: &str) -> PathBuf {
        self.archive.with_file_name(name)
    }

    /// The kinds of the events since the last look that the watch refreshes for, in order.
    fn counted(&mut self) -> Vec<EventKind> {
        let heard = self.heard.up_to_now();
        heard
            .iter()
            .filter(|event| event_targets_set(event, &self.archive, &[]))
            .map(|event| event.kind)
            .collect()
    }
}

#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn every_change_to_the_archive_counts_and_a_neighbors_does_not() {
    let mut watched = Watched::new("archive-answers");
    let archive = watched.archive.clone();
    let away = watched.folders.outside.join("bundle.zip");

    std::fs::write(&archive, b"two, longer").expect("change");
    assert!(!watched.counted().is_empty(), "a rewrite");

    let temp = watched.beside("bundle.zip.tmp");
    std::fs::write(&temp, b"three").expect("write the temp file");
    assert_eq!(watched.counted(), [], "a neighbor's create");
    std::fs::rename(&temp, &archive).expect("swap it in");
    assert!(!watched.counted().is_empty(), "a swap");

    std::fs::rename(&archive, &away).expect("move out");
    assert!(!watched.counted().is_empty(), "a move out");
    std::fs::rename(&away, &archive).expect("move in");
    assert!(!watched.counted().is_empty(), "a move in");

    std::fs::remove_file(&archive).expect("delete");
    assert!(
        matches!(watched.counted().last(), Some(EventKind::Remove(_))),
        "a delete"
    );
    std::fs::write(&archive, b"four").expect("create");
    assert!(!watched.counted().is_empty(), "a create");
}

/// notify-debouncer-full 0.7 said nothing at all when a file arrived and went inside one
/// window, even when the arrival had replaced the archive a pane still shows.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn an_archive_replaced_and_deleted_at_once_counts_as_deleted() {
    let mut watched = Watched::new("archive-answers-blink");
    let from = watched.folders.outside.join("new.zip");
    std::fs::write(&from, b"two").expect("write its replacement");

    std::fs::rename(&from, &watched.archive).expect("replace");
    std::fs::remove_file(&watched.archive).expect("delete");

    let counted = watched.counted();
    assert!(matches!(counted.last(), Some(EventKind::Remove(_))), "{counted:?}");
}

/// The refresh reads the archive, and inotify reports opens: counting those re-read an open
/// archive's listing every debounce window, forever.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn reading_the_archive_never_counts() {
    let mut watched = Watched::new("archive-answers-read");

    std::fs::read(&watched.archive).expect("read");

    assert_eq!(watched.counted(), []);
}

/// The folder around the archive going takes the archive with it, and that's heard, whichever
/// way the OS puts it: a removal, or on Windows now and then an error.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn deleting_the_folder_counts_as_deleting_the_archive() {
    let mut watched = Watched::new("archive-answers-root");
    let archive = watched.archive.clone();

    cmdr_fs::dir_read::remove_dir_all(&watched.folders.watched).expect("delete the folder");

    watched
        .heard
        .next_where(|event| event_targets_set(event, &archive, &[]));
}
