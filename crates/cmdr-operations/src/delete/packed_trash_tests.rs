//! "Move into the archive" where there's a trash: a file that changed since the compress read it
//! stays, and the rest goes to the trash.
//!
//! The cells run the two operations the app runs, and really trash, so each holds a
//! [`TrashCleanup`].
#![cfg(unix)] // Windows' bin is `trash/platform/windows/`'s to test.

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_operation_log::types::Initiator;

use super::packed_sweep_tests::{ActOn, Cell, LOCAL, append_to, counts};
use crate::OperationEventSink;
use crate::testing::{TrashCleanup, app_path_of};
use crate::types::{SourceItemOutcome, WriteCompleteEvent, WriteOperationConfig, WriteOperationPhase};

/// Trashes `sources` as the originals of compress `packed_by`, as the frontend does.
async fn trash(cell: &Cell, sources: &[AppPathBuf], packed_by: &str) -> (WriteCompleteEvent, Arc<ActOn>) {
    let events = ActOn::quiet();
    cell.engine
        .trash_files_start(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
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
        .expect("start the trash");
    (events.completed().await, events)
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
        assert_eq!(done.files_processed, 4, "{archive}");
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
    assert_eq!(done.files_processed, 0);
    let outcomes = events.inner.source_items_done.lock_ignore_poison();
    assert_eq!(outcomes.len(), 2);
    assert!(outcomes.iter().all(|event| !event.source_removed));
    assert_eq!(outcomes[0].outcome, SourceItemOutcome::Skipped, "the picked file");
}

/// Nothing changed, so a folder goes in one piece, and with it what turned up in it since: Undo
/// brings back both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_nothing_changed_in_goes_whole() {
    let cell = Cell::new();
    cell.write("docs/a.txt", b"aaaa");
    cell.write("docs/sub/b.txt", b"bb");
    let docs: PathBuf = cell.local("docs");
    let _cleanup = TrashCleanup::of(&[&docs]);
    let sources = [app_path_of(&docs)];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    cell.write("docs/new.txt", b"new");

    let (done, events) = trash(&cell, &sources, &packed_by).await;

    assert!(!docs.exists());
    assert_eq!(done.files_processed, 1);
    assert_eq!(reported(&events), [(sources[0].wire().into_owned(), true)]);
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
    assert_eq!(done.files_processed, 0);
    assert_eq!(counts(done.appeared_during_move), (0, 0, 1));
}
