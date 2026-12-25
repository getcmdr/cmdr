//! What a LIVE watch on Downloads answers to each kind of change, and what surfaces as a
//! download. Hand-run on macOS (`cmdr_fs::testing::watch_answers`); `watcher_test.rs` covers
//! the same pipeline on scripted batches.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use cmdr_fs::testing::watch_answers::{Folders, Heard};
use notify::event::Flag;
use notify::{Event, EventKind, RecommendedWatcher};
use notify_debouncer_full::{DebounceEventResult, DebouncedEvent, Debouncer, NoCache};

use super::watcher::{BatchHandler, Classification, arm_debouncer, classify_event, translate_debounced};
use super::{IgnoreSet, is_eligible};

/// A Downloads folder and what the watch says.
struct Downloads {
    folders: Folders,
    heard: Heard<DebouncedEvent>,
    _debouncer: Debouncer<RecommendedWatcher, NoCache>,
}

impl Downloads {
    fn new(label: &str) -> Self {
        let folders = Folders::new(label);
        let (tx, reports) = std::sync::mpsc::channel();
        let handler: BatchHandler = Arc::new(move |result: DebounceEventResult| {
            match result {
                Ok(events) => events.into_iter().for_each(|event| drop(tx.send(event))),
                // Windows can put a deleted folder either way.
                Err(_) => drop(tx.send(DebouncedEvent::new(
                    Event::new(EventKind::Other).set_flag(Flag::Rescan),
                    Instant::now(),
                ))),
            }
        });
        let debouncer = arm_debouncer(&folders.watched, handler).expect("the watch arms");
        Self {
            heard: Heard::on(&folders.watched, reports, |event: &DebouncedEvent| event.paths.clone()),
            folders,
            _debouncer: debouncer,
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folders.watched.join(name)
    }

    /// What surfaced as a download since the last look.
    fn surfaced(&mut self) -> Vec<PathBuf> {
        let ignored = IgnoreSet::new(self.folders.watched.clone());
        let mut surfaced: Vec<PathBuf> = self
            .heard
            .up_to_now()
            .iter()
            .flat_map(translate_debounced)
            .filter_map(
                |summary| match classify_event(&summary, &ignored, &|path: &Path| is_eligible(path)) {
                    Classification::Emit(path) => Some(path),
                    _ => None,
                },
            )
            .collect();
        surfaced.dedup();
        surfaced
    }
}

#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn a_file_that_lands_surfaces_and_one_that_changes_or_leaves_does_not() {
    let mut downloads = Downloads::new("downloads-answers");
    let (file, away) = (downloads.file("a.zip"), downloads.folders.outside.join("a.zip"));

    fs::write(&file, b"one").expect("create");
    assert_eq!(downloads.surfaced(), std::slice::from_ref(&file), "a create");
    fs::write(&file, b"two").expect("change");
    // FSEvents ORs a young file's flags together, so a change can arrive as a create there.
    if !cfg!(target_os = "macos") {
        assert_eq!(downloads.surfaced(), [] as [PathBuf; 0], "a change");
    }
    fs::rename(&file, &away).expect("move out");
    assert_eq!(downloads.surfaced(), [] as [PathBuf; 0], "a move out");
    fs::rename(&away, &file).expect("move in");
    assert_eq!(downloads.surfaced(), std::slice::from_ref(&file), "a move in");
    fs::remove_file(&file).expect("delete");
    assert_eq!(downloads.surfaced(), [] as [PathBuf; 0], "a delete");
}

/// A browser names the finished file by renaming its partial one.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn a_finished_partial_surfaces_under_its_final_name_only() {
    let mut downloads = Downloads::new("downloads-answers-partial");
    let (partial, done) = (downloads.file("b.zip.crdownload"), downloads.file("b.zip"));

    fs::write(&partial, b"half").expect("start");
    assert_eq!(downloads.surfaced(), [] as [PathBuf; 0], "a partial file");
    fs::rename(&partial, &done).expect("finish");
    assert_eq!(downloads.surfaced(), [done], "a finished one");
}

/// notify-debouncer-full 0.8 reports the removal that 0.7 dropped. It isn't a download.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn a_file_that_lands_and_goes_at_once_does_not_surface() {
    let mut downloads = Downloads::new("downloads-answers-blink");
    let file = downloads.file("c.zip");

    fs::write(&file, b"x").expect("create");
    fs::remove_file(&file).expect("delete");

    assert_eq!(downloads.surfaced(), [] as [PathBuf; 0]);
}

/// A new folder's own files are watched too, and Downloads itself going surfaces nothing.
#[cfg_attr(target_os = "macos", ignore = "arms a real FSEvents stream: run by hand")]
#[test]
fn a_file_in_a_new_folder_surfaces_and_the_root_going_does_not() {
    let mut downloads = Downloads::new("downloads-answers-tree");
    let (folder, root) = (downloads.file("extracted"), downloads.folders.watched.clone());
    fs::create_dir(&folder).expect("create a folder");
    downloads.heard.up_to_now();
    let file = folder.join("d.zip");
    fs::write(&file, b"x").expect("create in it");
    assert_eq!(downloads.surfaced(), [file]);

    cmdr_fs::dir_read::remove_dir_all(&root).expect("delete the root");
    let gone = downloads
        .heard
        .next_where(|event| event.need_rescan() || (event.paths.contains(&root) && event.kind.is_remove()));
    let ignored = IgnoreSet::new(root);
    for summary in translate_debounced(&gone) {
        assert!(matches!(
            classify_event(&summary, &ignored, &|path: &Path| is_eligible(path)),
            Classification::Dropped
        ));
    }
}
