//! "Move into the archive" where there's a trash: a file that changed since the compress read it
//! stays, and the rest goes to the trash.
//!
//! The cells run the two operations the app runs, and really trash, so each holds a
//! [`TrashCleanup`].
#![cfg(unix)] // Windows' bin is `trash/platform/windows/`'s to test.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_operation_log::types::{Initiator, RollbackState};

use super::packed_archive_tests::undo;
use super::packed_sweep_tests::{ActOn, Cell, LOCAL, append_to, counts, set_modified, went_and_kept};
use super::packed_trash::trash_originals_through;
use super::trash::FinderFallback;
use crate::OperationEventSink;
use crate::mutation_error::MutationError;
use crate::testing::{TestOperationLog, TestOperations, TrashCleanup, app_path_of};
use crate::trash_landing::TrashLanding;
use crate::types::{
    SourceItemOutcome, TrashRefusalKind, WriteCompleteEvent, WriteOperationConfig, WriteOperationPhase,
};

/// Trashes `sources` as the originals of compress `packed_by`, as the frontend does.
async fn trash(cell: &Cell, sources: &[AppPathBuf], packed_by: &str) -> (WriteCompleteEvent, Arc<ActOn>) {
    let events = ActOn::quiet();
    let done = trash_with(cell, sources, packed_by, &events).await;
    (done, events)
}

async fn trash_with(cell: &Cell, sources: &[AppPathBuf], packed_by: &str, events: &Arc<ActOn>) -> WriteCompleteEvent {
    start_trash(cell, sources, packed_by, events).await;
    events.completed().await
}

async fn start_trash(cell: &Cell, sources: &[AppPathBuf], packed_by: &str, events: &Arc<ActOn>) -> String {
    cell.engine
        .trash_files_start(
            Arc::clone(events) as Arc<dyn OperationEventSink>,
            sources.to_vec(),
            None,
            WriteOperationConfig {
                packed_by: Some(packed_by.to_string()),
                progress_interval_ms: 0,
                ..WriteOperationConfig::default()
            },
            Initiator::User,
            None,
        )
        .await
        .expect("start the trash")
        .operation_id
}

/// Every source the trash reported on, with whether it's gone.
fn reported(events: &ActOn) -> Vec<(String, bool)> {
    let done = events.inner.source_items_done.lock_ignore_poison();
    done.iter()
        .map(|event| (event.source_path.clone(), event.source_removed))
        .collect()
}

/// ❗ The log in it grew while it was packed, so the archive lacks its last lines. It stays, with
/// the folders it's in, and everything else goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_grew_while_it_was_packed_stays_out_of_the_trash() {
    for archive in ["out.zip", "out.7z"] {
        let cell = Cell::new();
        let grown = cell.write("docs/sub/live.log", b"line");
        let going = [
            cell.write("docs/a.txt", b"aaaa"),
            cell.write("docs/sub/b.txt", b"bb"),
            cell.write("docs/other/c.txt", b"c"),
            cell.write("note.txt", b"note"),
        ];
        let _cleanup = TrashCleanup::of(&[&going[0], &going[1], &cell.local("docs/other"), &going[3]]);
        let events = ActOn::new(WriteOperationPhase::Compressing, append_to(&grown, b" and line"));
        let sources = [app_path_of(&cell.local("docs")), app_path_of(&going[3])];
        let packed_by = cell
            .compress_as(archive, OsJunkFiles::Include, LOCAL, &sources, &events)
            .await;

        let (done, events) = trash(&cell, &sources, &packed_by).await;

        assert_eq!(std::fs::read(&grown).expect("kept"), b"line and line", "{archive}");
        for gone in &going {
            assert!(!gone.exists(), "{archive}: {} goes", gone.display());
        }
        assert!(
            !cell.local("docs/other").exists(),
            "{archive}: an untouched folder goes whole"
        );
        assert_eq!(went_and_kept(&done), (4, 1), "{archive}");
        assert!(done.refused.is_none(), "{archive}: {:?}", done.refused);
        assert!(
            done.appeared_during_move.is_none(),
            "{archive}: nothing is said about it"
        );
        assert!(
            reported(&events).contains(&(sources[0].wire().into_owned(), false)),
            "{archive}: the folder is reported as still there"
        );
    }
}

/// Saved over, replaced, or grown after the archive was made: the trash may run minutes later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_changed_after_the_compress_stays_out_of_the_trash() {
    let cell = Cell::new();
    let grown = cell.write("live.log", b"line");
    let saved = cell.write("docs/draft.txt", b"first");
    let _cleanup = TrashCleanup::of(&[&grown, &cell.local("docs")]);
    let sources = [app_path_of(&grown), app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    append_to(&grown, b" and line")();
    std::fs::write(&saved, b"final").expect("save over");

    let (done, events) = trash(&cell, &sources, &packed_by).await;

    assert_eq!(std::fs::read(&grown).expect("kept"), b"line and line");
    assert_eq!(std::fs::read(&saved).expect("kept"), b"final");
    assert_eq!(went_and_kept(&done), (0, 2));
    let outcomes = events.inner.source_items_done.lock_ignore_poison();
    assert_eq!(outcomes.len(), 2);
    assert!(outcomes.iter().all(|event| !event.source_removed));
    assert_eq!(outcomes[0].outcome, SourceItemOutcome::Skipped, "the picked file");
}

/// Nothing changed, so a folder goes in one piece. What Finder or Explorer left in it by showing it goes
/// along: it isn't a file of the person's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_nothing_changed_in_goes_whole() {
    let cell = Cell::new();
    cell.write("docs/a.txt", b"aaaa");
    cell.write("docs/sub/b.txt", b"bb");
    std::fs::create_dir(cell.local("docs/empty")).expect("mkdir");
    let docs: PathBuf = cell.local("docs");
    let _cleanup = TrashCleanup::of(&[&docs]);
    let sources = [app_path_of(&docs)];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    cell.write("docs/sub/.DS_Store", b"view");

    let (done, events) = trash(&cell, &sources, &packed_by).await;

    assert!(!docs.exists());
    assert_eq!(went_and_kept(&done), (1, 0));
    assert!(done.appeared_during_move.is_none());
    assert_eq!(reported(&events), [(sources[0].wire().into_owned(), true)]);
}

/// What can happen to `docs/a.txt`, or beside it, while `docs/b.txt` stays as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Grown,
    /// As long as before, with the old date put back, as `rsync -t` does.
    Rewritten,
    /// By another file that looks the same.
    Replaced,
    /// A link took its place.
    Linked,
    /// A folder took its place.
    Folder,
    NewFile,
    NewFolder,
    NewLink,
}

impl Change {
    const ALL: [Self; 8] = [
        Self::Grown,
        Self::Rewritten,
        Self::Replaced,
        Self::Linked,
        Self::Folder,
        Self::NewFile,
        Self::NewFolder,
        Self::NewLink,
    ];

    /// Makes it happen in the folder `docs`.
    fn make(self, docs: &Path) {
        let a = docs.join("a.txt");
        let date = std::fs::metadata(&a).expect("a.txt").modified().expect("a date");
        let elsewhere = docs.with_file_name("elsewhere.txt");
        std::fs::write(&elsewhere, b"AAAA").expect("write");
        set_modified(&elsewhere, date);
        match self {
            Self::Grown => append_to(&a, b" and more")(),
            Self::Rewritten => {
                std::fs::write(&a, b"AAAA").expect("save over");
                set_modified(&a, date);
            }
            Self::Replaced => std::fs::rename(&elsewhere, &a).expect("replace"),
            Self::Linked => {
                std::fs::remove_file(&a).expect("rm");
                std::os::unix::fs::symlink(&elsewhere, &a).expect("link");
            }
            Self::Folder => {
                std::fs::remove_file(&a).expect("rm");
                std::fs::create_dir(&a).expect("mkdir");
            }
            Self::NewFile => std::fs::write(docs.join("new"), b"new").expect("write"),
            Self::NewFolder => std::fs::create_dir(docs.join("new")).expect("mkdir"),
            Self::NewLink => std::os::unix::fs::symlink(&elsewhere, docs.join("new")).expect("link"),
        }
    }
}

/// When it happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    /// The compress has planned the file, and not read it.
    BeforeItsRead,
    AfterTheCompress,
    /// The first original is on its way out.
    WhileTheyGo,
}

/// ❗ Nothing goes that the archive doesn't hold as it is now, whatever happened to it and whenever: to
/// the trash or for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_change_goes_with_the_originals_whenever_it_happens() {
    for to_trash in [true, false] {
        for change in Change::ALL {
            for when in [When::BeforeItsRead, When::AfterTheCompress, When::WhileTheyGo] {
                // The compress can't read a folder as the file it planned, so it makes no archive.
                if (change, when) != (Change::Folder, When::BeforeItsRead) {
                    keeps_what_changed(to_trash, change, when).await;
                }
            }
        }
    }
}

async fn keeps_what_changed(to_trash: bool, change: Change, when: When) {
    let case = format!("{change:?}, {when:?}, to the trash: {to_trash}");
    let cell = Cell::new();
    let first = cell.write("first.txt", b"first");
    cell.write("docs/a.txt", b"aaaa");
    let untouched = cell.write("docs/b.txt", b"bbbb");
    let docs = cell.local("docs");
    let _cleanup = TrashCleanup::of(&[&first, &docs, &docs.join("a.txt"), &untouched]);
    let sources = [app_path_of(&first), app_path_of(&docs)];
    let changes_in = |phase: WriteOperationPhase, now: bool| {
        let docs = docs.clone();
        match now {
            true => ActOn::new(phase, move || change.make(&docs)),
            false => ActOn::quiet(),
        }
    };
    let compressing = changes_in(WriteOperationPhase::Compressing, when == When::BeforeItsRead);
    let packed_by = cell.compress(LOCAL, &sources, &compressing).await;
    if when == When::AfterTheCompress {
        change.make(&docs);
    }

    let while_they_go = when == When::WhileTheyGo;
    let done = if to_trash {
        // Its first progress comes once `first.txt` went.
        let events = changes_in(WriteOperationPhase::Trashing, while_they_go);
        trash_with(&cell, &sources, &packed_by, &events).await
    } else {
        let events = changes_in(WriteOperationPhase::Deleting, while_they_go);
        cell.start_delete(LOCAL, &sources, &packed_by, &events).await;
        events.completed().await
    };

    let is_new = matches!(change, Change::NewFile | Change::NewFolder | Change::NewLink);
    let kept = docs.join(if is_new { "new" } else { "a.txt" });
    assert!(std::fs::symlink_metadata(&kept).is_ok(), "{case}: it stays");
    assert!(!untouched.exists() && !first.exists(), "{case}: the rest goes");
    assert_eq!(
        docs.join("a.txt").exists(),
        !is_new,
        "{case}: a.txt goes unless it changed"
    );
    if to_trash {
        assert!(done.refused.is_none(), "{case}: {:?}", done.refused);
        assert!(done.appeared_during_move.is_none(), "{case}: nothing is said about it");
        let stayed = done.top_level_skipped.expect("the folder stayed");
        assert_eq!((stayed.files, stayed.folders), (0, 1), "{case}");
    } else {
        // Something under a file's name that isn't one turned up there, in the delete's words.
        let (appeared, changed, unproven) = counts(done.appeared_during_move);
        assert_eq!((appeared + changed, unproven), (1, 0), "{case}");
    }
}

/// A pause can last for hours, so an item is looked at once it's over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_saved_while_the_trash_is_paused_stays() {
    let cell = Cell::new();
    let paths = ["first.txt", "draft.txt"].map(|name| cell.write(name, b"some"));
    let sources = paths.clone().map(|path| app_path_of(&path));
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    let state = Arc::new(cell.engine.new_operation_state(Duration::ZERO));
    let events = ActOn::quiet();

    let (events_in, picked) = (Arc::clone(&events), paths.to_vec());
    let trash = move || {
        let to_trash = |source: &Path| {
            std::fs::remove_file(source).expect("rm");
            state.pause_gate.pause();
            let (state, draft) = (Arc::clone(&state), picked[1].clone());
            std::thread::spawn(move || {
                std::fs::write(draft, b"SOME").expect("save over");
                state.pause_gate.resume();
            });
            Ok(TrashLanding::Unreported)
        };
        let finder = FinderFallback::Off;
        trash_originals_through(&to_trash, &*events_in, "op", &state, picked.clone(), &packed_by, finder)
    };
    tokio::task::spawn_blocking(trash).await.expect("join").expect("trash");

    let done = events.completed().await;
    assert_eq!(paths.map(|path| path.exists()), [false, true]);
    assert_eq!(went_and_kept(&done), (1, 1));
}

/// A file whose date can't show a save may hold something newer, and the completion says that it stayed
/// for that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_nothing_can_vouch_for_stays_out_of_the_trash_and_says_so() {
    let cell = Cell::new();
    let ahead = cell.write("docs/ahead.txt", b"aaaa");
    set_modified(&ahead, SystemTime::now() + Duration::from_secs(3600));
    let other = cell.write("docs/b.txt", b"bbbb");
    let _cleanup = TrashCleanup::of(&[&cell.local("docs"), &ahead, &other]);
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;

    let (done, _) = trash(&cell, &sources, &packed_by).await;

    assert!(ahead.exists() && !other.exists());
    assert_eq!(counts(done.appeared_during_move), (0, 0, 1));
}

/// Undone, deleted, or written over: without the archive the originals are the only copy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn originals_whose_archive_is_gone_or_changed_stay_out_of_the_trash() {
    for gone in [true, false] {
        let cell = Cell::new();
        let file = cell.write("docs/a.txt", b"aaaa");
        let _cleanup = TrashCleanup::of(&[&cell.local("docs")]);
        let sources = [app_path_of(&cell.local("docs"))];
        let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
        match gone {
            true => std::fs::remove_file(cell.local("out.zip")).expect("rm"),
            false => std::fs::write(cell.local("out.zip"), b"something else").expect("write"),
        }

        let (done, _) = trash(&cell, &sources, &packed_by).await;

        assert!(file.exists(), "gone: {gone}");
        assert_eq!(went_and_kept(&done), (0, 1), "gone: {gone}");
        let left = done.appeared_during_move.expect("what stayed is news");
        assert!(left.archive_unconfirmed, "gone: {gone}");
    }
}

/// A `._name` holds the tags of the item beside it, so it stays with one that stays, and goes after one
/// that goes: its own going would read as a change of the item.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_files_tags_stay_or_go_with_it() {
    let cell = Cell::new();
    let paths = ["._going.txt", "._staying.txt", "going.txt", "staying.txt"].map(|name| cell.write(name, b"some"));
    let _cleanup = TrashCleanup::of(&paths);
    let sources = paths.clone().map(|path| app_path_of(&path));
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    append_to(&paths[3], b" and more")();

    let (done, _) = trash(&cell, &sources, &packed_by).await;

    assert_eq!(paths.map(|path| path.exists()), [false, true, false, true]);
    assert!(done.refused.is_none(), "{:?}", done.refused);
}

/// Undo after a trash that took a folder apart puts every part back where it was, and leaves what stayed
/// alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undo_puts_the_parts_of_a_folder_back() {
    let log = TestOperationLog::opened("packed-trash-undo");
    let cell = Cell::on(TestOperations::journaling_into(&log));
    let grown = cell.write("docs/sub/live.log", b"line");
    let went = [
        cell.write("docs/a.txt", b"aaaa"),
        cell.write("docs/sub/a.txt", b"another a"),
        cell.write("docs/other/c.txt", b"c"),
    ];
    let _cleanup = TrashCleanup::of(&[&went[0], &went[1], &cell.local("docs/other")]);
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    append_to(&grown, b" and line")();
    let events = ActOn::quiet();
    let op_id = start_trash(&cell, &sources, &packed_by, &events).await;
    events.completed().await;
    assert!(went.iter().all(|file| !file.exists()), "precondition: the parts went");
    // As the person goes on working in what stayed.
    append_to(&grown, b" and line")();

    let report = undo(&cell, &log, &op_id).await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert_eq!((report.reversed, report.skipped), (3, 0), "{report:?}");
    let back = went.map(|file| std::fs::read(file).expect("it's back"));
    assert_eq!(back, [b"aaaa".to_vec(), b"another a".to_vec(), b"c".to_vec()]);
    assert_eq!(std::fs::read(&grown).expect("still there"), b"line and line and line");
}

/// What the OS refused can be sent through again ("Ask Finder"), so the record waits for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_os_refused_can_go_on_a_second_try() {
    let cell = Cell::new();
    let paths = ["fine.txt", "held.txt"].map(|name| cell.write(name, b"some"));
    let sources = paths.clone().map(|path| app_path_of(&path));
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;

    let run = |sources: Vec<PathBuf>, refuses: bool| {
        let state = Arc::new(cell.engine.new_operation_state(Duration::ZERO));
        let (events, packed_by) = (ActOn::quiet(), packed_by.clone());
        async move {
            let events_in = Arc::clone(&events);
            let trash = move || {
                let to_trash = |source: &Path| match refuses && source.ends_with("held.txt") {
                    true => Err(MutationError::TrashRefused {
                        reason: TrashRefusalKind::CloudDriveRefused,
                        codes: None,
                        detail: "no".to_string(),
                    }),
                    false => std::fs::remove_file(source)
                        .map(|()| TrashLanding::Unreported)
                        .map_err(|error| panic!("{error}")),
                };
                let finder = FinderFallback::Off;
                trash_originals_through(&to_trash, &*events_in, "op", &state, sources, &packed_by, finder)
            };
            tokio::task::spawn_blocking(trash).await.expect("join").expect("trash");
            events.completed().await
        }
    };

    let first = run(paths.to_vec(), true).await;
    assert!(
        first.refused.is_some() && paths[1].exists(),
        "precondition: one was refused"
    );
    let second = run(vec![paths[1].clone()], false).await;

    assert!(!paths[1].exists());
    assert_eq!(counts(second.appeared_during_move), (0, 0, 0));
}

/// Without a record of what was packed (the app restarted, or it's another compress's id), nothing
/// can tell which file changed, so they all stay, and the completion says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trash_naming_a_compress_nobody_remembers_keeps_everything() {
    let cell = Cell::new();
    let file = cell.write("docs/a.txt", b"aaaa");
    let _cleanup = TrashCleanup::of(&[&cell.local("docs")]);

    let (done, _) = trash(&cell, &[app_path_of(&cell.local("docs"))], "test-missing-compress").await;

    assert!(file.exists());
    assert_eq!(went_and_kept(&done), (0, 1));
    assert_eq!(counts(done.appeared_during_move), (0, 0, 1));
}
