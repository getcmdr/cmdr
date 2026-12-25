//! What a LIVE watch on a viewed file's folder answers to each kind of change, and which of
//! those reach the viewer. Hand-run on macOS (`cmdr_fs::testing::watch_answers`).

use cmdr_fs::testing::watch_answers::{Folders, Heard};
use notify_debouncer_full::notify::EventKind;
use notify_debouncer_full::notify::event::Flag;

use super::*;

/// A folder holding `app.log` and what the watch says about it.
struct Tailed {
    folders: Folders,
    log: PathBuf,
    heard: Heard<Event>,
    _debouncer: Debouncer<RecommendedWatcher, NoCache>,
}

fn lost_events() -> Event {
    Event::new(EventKind::Other).set_flag(Flag::Rescan)
}

impl Tailed {
    fn new(label: &str) -> Self {
        let folders = Folders::new(label);
        let log = folders.watched.join("app.log");
        fs::write(&log, b"one\n").expect("write the log");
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
            heard: Heard::on(&folders.watched, reports, |event: &Event| event.paths.clone()),
            folders,
            log,
            _debouncer: debouncer,
        }
    }

    /// The kinds of the events since the last look that name the log, in order.
    fn said(&mut self) -> Vec<EventKind> {
        let heard = self.heard.up_to_now();
        heard
            .iter()
            .filter(|event| concerns(event, &self.log))
            .map(|event| event.kind)
            .collect()
    }
}

/// A log's whole life: appended to, rotated away, made anew, deleted.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn every_change_to_the_file_reaches_the_viewer() {
    use std::io::Write as _;

    let mut tailed = Tailed::new("viewer-answers");
    let (log, rotated) = (tailed.log.clone(), tailed.folders.watched.join("app.log.1"));

    let mut file = fs::OpenOptions::new().append(true).open(&log).expect("open");
    file.write_all(b"two\n").expect("append");
    if cfg!(any(windows, target_os = "macos")) {
        // NTFS and macOS report an append once the writer closes the file.
        drop(file);
        assert!(!tailed.said().is_empty(), "an append");
    } else {
        assert!(!tailed.said().is_empty(), "an append, the writer still holding it open");
    }

    fs::rename(&log, &rotated).expect("rotate");
    assert!(!tailed.said().is_empty(), "a rename away");
    fs::write(&log, b"new\n").expect("create");
    assert!(!tailed.said().is_empty(), "a create");
    fs::rename(&rotated, &log).expect("rename back");
    assert!(!tailed.said().is_empty(), "a rename over it");
    fs::remove_file(&log).expect("delete");
    let said = tailed.said();
    assert!(matches!(said.last(), Some(EventKind::Remove(_))), "a delete: {said:?}");

    fs::write(&log, b"blink\n").expect("create");
    fs::remove_file(&log).expect("delete at once");
    let said = tailed.said();
    assert!(matches!(said.last(), Some(EventKind::Remove(_))), "a blink: {said:?}");
}

/// The folder around the file going takes the file with it, and that's heard, as are events
/// the OS lost, which name no file at all.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn the_folder_going_and_lost_events_reach_the_viewer() {
    let mut tailed = Tailed::new("viewer-answers-root");
    let log = tailed.log.clone();
    assert!(concerns(&lost_events(), &log));

    cmdr_fs::dir_read::remove_dir_all(&tailed.folders.watched).expect("delete the folder");

    tailed.heard.next_where(|event| concerns(event, &log));
}

/// The viewer reads what it tails, so a read that came back as news would wake it for every
/// line it takes in. inotify reports opens.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn reading_the_file_never_reaches_the_viewer() {
    let mut tailed = Tailed::new("viewer-answers-read");

    fs::read(&tailed.log).expect("read");

    assert_eq!(tailed.said(), []);
}
