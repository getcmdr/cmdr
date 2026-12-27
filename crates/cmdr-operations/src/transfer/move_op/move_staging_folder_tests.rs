//! What a staged move leaves of its `.cmdr-staging-…` folder: nothing, whether it skipped
//! something, or landed everything and then couldn't prove it.

use std::fs;

use super::test_support::{move_with_staging, run_cross_fs_move};
use super::*;
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::host::SinkDecorator;
use crate::state::OperationIntent;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, WriteOperationConfig, WriteOperationPhase, WriteProgressEvent};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_operation_log::types::OperationId;

/// `from` and `to`, each holding `album/one.txt`: `mine` and `theirs`.
fn two_albums(name: &str) -> (TestDir, PathBuf, PathBuf) {
    let dir = TestDir::new(name);
    let (from, to) = (dir.join("from"), dir.join("to"));
    for (side, bytes) in [(&from, "mine"), (&to, "theirs")] {
        fs::create_dir_all(side.join("album")).unwrap();
        fs::write(side.join("album").join("one.txt"), bytes).unwrap();
    }
    (dir, from, to)
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn a_finished_staged_move_that_skips_inside_a_folder_leaves_no_staging_folder() {
    let engine = TestOperations::new();
    let (_dir, from, to) = two_albums("staged-skip");
    let album = from.join("album");
    fs::write(album.join("two.txt"), "two").unwrap();

    let events = run_cross_fs_move(
        &engine,
        std::slice::from_ref(&album),
        &to,
        ConflictResolution::Skip,
        "op-staged-skip",
    )
    .unwrap();

    assert_eq!(names_in(&to), ["album"], "a hidden staging folder stays");
    assert_eq!(
        names_in(&album),
        ["one.txt"],
        "the skipped original stays, the other one moved"
    );
    assert_eq!(text(&album.join("one.txt")), "mine");
    assert_eq!(text(&to.join("album").join("one.txt")), "theirs");
    assert_eq!(text(&to.join("album").join("two.txt")), "two");
    let complete = events.complete.lock_ignore_poison();
    assert_eq!((complete[0].files_processed, complete[0].files_skipped), (2, 1));
}

/// A skipped folder is a copy with everything in it, levels down from the one that was picked.
#[test]
fn a_folder_skipped_deep_inside_a_staged_move_takes_its_whole_copy_along() {
    let engine = TestOperations::new();
    let (_dir, from, to) = two_albums("staged-skip-folder");
    let nested = from.join("album").join("raw").join("day");
    fs::create_dir_all(nested.join("deep")).unwrap();
    fs::write(nested.join("deep").join("shot.txt"), "shot").unwrap();
    fs::create_dir_all(to.join("album").join("raw")).unwrap();
    fs::write(to.join("album").join("raw").join("day"), "a file in the way").unwrap();

    run_cross_fs_move(
        &engine,
        &[from.join("album")],
        &to,
        ConflictResolution::Skip,
        "op-staged-skip-folder",
    )
    .unwrap();

    assert_eq!(names_in(&to), ["album"], "a hidden staging folder stays");
    assert_eq!(
        text(&nested.join("deep").join("shot.txt")),
        "shot",
        "the original stays"
    );
    assert_eq!(text(&to.join("album").join("raw").join("day")), "a file in the way");
}

/// Everything landed and the originals stay, since the flush couldn't prove it: the empty staging
/// folder goes all the same, whatever the move skipped before.
#[cfg(unix)] // The flush's errno.
#[test]
fn a_staged_move_whose_flush_failed_leaves_no_staging_folder() {
    let engine = TestOperations::new();
    let (_dir, from, to) = two_albums("staged-flush");
    fs::write(from.join("new.txt"), "new").unwrap();
    let failing = to.clone();
    let _log = crate::durability::test_hook::record(move |dir| {
        (dir == failing).then(|| Err(std::io::Error::from_raw_os_error(libc::EIO)))
    });

    let result = run_cross_fs_move(
        &engine,
        &[from.join("album"), from.join("new.txt")],
        &to,
        ConflictResolution::Skip,
        "op-staged-flush",
    );

    assert!(
        matches!(result, Err(WriteOperationError::MoveNotConfirmed { .. })),
        "the flush refused: {:?}",
        result.map(drop)
    );
    assert_eq!(names_in(&to), ["album", "new.txt"], "a hidden staging folder stays");
    assert_eq!(names_in(&from), ["album", "new.txt"], "the originals stay");
    assert_eq!(text(&from.join("album").join("one.txt")), "mine");
}

/// Cancels, keeping what landed, at the first sign that the originals are being removed.
struct CancelsWhileRemoving {
    inner: Arc<CollectorEventSink>,
    state: Arc<WriteOperationState>,
}

impl SinkDecorator for CancelsWhileRemoving {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_progress(&self, event: WriteProgressEvent) {
        if event.phase == WriteOperationPhase::Deleting {
            self.state.intent().set_for_test(OperationIntent::Stopped);
        }
        self.inner.emit_progress(event);
    }
}

/// Everything landed but what it skipped, and the cancel comes while the originals go: the ones
/// that didn't land stay, and the staging folder goes.
#[test]
fn a_staged_move_stopped_while_it_removes_its_originals_leaves_no_staging_folder() {
    let engine = TestOperations::new();
    let (_dir, from, to) = two_albums("staged-stop-deleting");
    fs::write(from.join("album").join("two.txt"), "two").unwrap();
    let state = Arc::new(engine.new_operation_state(std::time::Duration::ZERO));
    let inner = Arc::new(CollectorEventSink::new());
    let events = CancelsWhileRemoving {
        inner: Arc::clone(&inner),
        state: Arc::clone(&state),
    };
    let config = WriteOperationConfig {
        conflict_resolution: ConflictResolution::Skip,
        ..WriteOperationConfig::default()
    };

    let result = move_with_staging(
        &events,
        &OperationId::from_wire("op-staged-stop"),
        &state,
        &[from.join("album")],
        &to,
        &config,
        0,
    );

    assert!(
        matches!(result, Err(WriteOperationError::Cancelled { .. })),
        "{result:?}"
    );
    assert_eq!(inner.cancelled.lock_ignore_poison().len(), 1, "one `write-cancelled`");
    assert_eq!(names_in(&to), ["album"], "a hidden staging folder stays");
    assert_eq!(text(&to.join("album").join("two.txt")), "two");
    assert_eq!(text(&from.join("album").join("one.txt")), "mine");
}

/// Two folders of one name from two places, so the second one is staged apart: its folder in there
/// empties and goes like the rest, and every original that met something stays.
#[test]
fn a_skip_inside_the_second_folder_of_one_name_leaves_no_staging_folder() {
    let engine = TestOperations::new();
    let (dir, from, to) = two_albums("staged-skip-apart");
    let other = dir.join("other").join("album");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("one.txt"), "other").unwrap();
    fs::write(other.join("new.txt"), "new").unwrap();

    run_cross_fs_move(
        &engine,
        &[from.join("album"), other.clone()],
        &to,
        ConflictResolution::Skip,
        "op-staged-apart",
    )
    .unwrap();

    assert_eq!(names_in(&to), ["album"], "a hidden staging folder stays");
    assert_eq!(
        names_in(&other),
        ["one.txt"],
        "what landed left, what met something stays"
    );
    assert_eq!(text(&other.join("one.txt")), "other");
    assert_eq!(text(&from.join("album").join("one.txt")), "mine");
    assert_eq!(text(&to.join("album").join("one.txt")), "theirs");
    assert_eq!(text(&to.join("album").join("new.txt")), "new");
}
