//! Cancel and Pause while a copy into a zip still plans: the walk over what's picked asks at every
//! item, as every other walk does, so a big folder stops where it is instead of being walked to
//! its end first, and a cancelled one never reads as done.

use super::super::test_support::park_holds_at;
use super::test_support::*;
use cmdr_local::LocalVolume;
use cmdr_operation_log::types::OperationId;

const WAIT: Duration = Duration::from_secs(5);

/// How many files the picked folder holds: enough that a walk that goes on shows.
const FILES: usize = 12;

/// `a.zip` holding `d/f00.txt` to `d/f11.txt`, and a folder `src/d` with the same names.
fn a_folder_that_clashes_whole(tmp: &Path) -> (PathBuf, PathBuf) {
    let archive = tmp.join("a.zip");
    let names: Vec<String> = (0..FILES).map(|n| format!("d/f{n:02}.txt")).collect();
    let entries: Vec<(&str, &[u8])> = names.iter().map(|name| (name.as_str(), b"OLD".as_slice())).collect();
    write_multi_zip(&archive, &entries);
    let src_root = tmp.join("src");
    std::fs::create_dir_all(src_root.join("d")).expect("mkdir src");
    for name in &names {
        std::fs::write(src_root.join(name), b"NEW").expect("write a source");
    }
    (archive, src_root)
}

/// Starts a move of `src/d` into `archive` and waits until its walk is held at the tick `sink`
/// gates.
async fn start_move_into(
    engine: &TestOperations,
    sink: &Arc<PhaseGateSink>,
    archive: &Path,
    src_root: &Path,
    conflict: ConflictResolution,
) -> OperationId {
    let start = engine
        .route_archive_copy_into(
            Arc::clone(sink) as Arc<dyn OperationEventSink>,
            Arc::new(LocalVolume::local_folder(
                "src",
                src_root.to_path_buf(),
                crate::host::testing::pane_order_host(),
            )),
            vec![src_root.join("d")],
            archive.to_path_buf(),
            unique_lane_id(),
            conflict,
            0,
            true,
            None,
            None,
        )
        .await
        .expect("the move starts");
    wait_until_async(WAIT, "the walk to report", || sink.entered()).await;
    OperationId::from_wire(start.operation_id)
}

fn walk_ticks(sink: &PhaseGateSink) -> usize {
    sink.inner
        .progress
        .lock_ignore_poison()
        .iter()
        .filter(|event| event.phase == WriteOperationPhase::Scanning)
        .count()
}

/// The walk used to go on to its end, one stat per file, before the rewrite noticed the cancel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_during_the_walk_ends_it_there_and_says_cancelled() {
    for conflict in [
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
        ConflictResolution::Stop,
    ] {
        let engine = TestOperations::new();
        let tmp = tempfile::tempdir().expect("tempdir");
        let (archive, src_root) = a_folder_that_clashes_whole(tmp.path());
        let before = std::fs::read(&archive).expect("read the zip");
        let sink = PhaseGateSink::new_nth(WriteOperationPhase::Scanning, 2);

        let op_id = start_move_into(&engine, &sink, &archive, &src_root, conflict).await;
        engine.cancel_write_operation(&op_id, false);
        sink.release();
        wait_until_async(WAIT, "the move to settle", || {
            !sink.inner.settled.lock_ignore_poison().is_empty()
        })
        .await;

        assert_eq!(
            sink.inner.cancelled.lock_ignore_poison().len(),
            1,
            "{conflict:?}: it says it was cancelled"
        );
        assert!(
            sink.inner.complete.lock_ignore_poison().is_empty(),
            "{conflict:?}: ❌ never that it's done"
        );
        assert!(
            sink.inner.errors.lock_ignore_poison().is_empty(),
            "{conflict:?}: ❌ nor that something went wrong"
        );
        assert!(
            sink.inner.conflicts.lock_ignore_poison().is_empty(),
            "{conflict:?}: a stopped move asks nothing"
        );
        assert_eq!(walk_ticks(&sink), 2, "{conflict:?}: the walk stops at the next item");
        assert_eq!(
            std::fs::read(&archive).expect("read the zip"),
            before,
            "{conflict:?}: the zip is as it was"
        );
        for n in 0..FILES {
            assert!(
                src_root.join(format!("d/f{n:02}.txt")).exists(),
                "{conflict:?}: every source stays"
            );
        }
    }
}

/// The cancel lands on the last item, past the walk's own check for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_on_the_walks_last_item_still_says_cancelled() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let (archive, src_root) = a_folder_that_clashes_whole(tmp.path());
    // The folder, then its files.
    let sink = PhaseGateSink::new_nth(WriteOperationPhase::Scanning, 1 + FILES);

    let op_id = start_move_into(&engine, &sink, &archive, &src_root, ConflictResolution::Skip).await;
    engine.cancel_write_operation(&op_id, false);
    sink.release();
    wait_until_async(WAIT, "the move to settle", || {
        !sink.inner.settled.lock_ignore_poison().is_empty()
    })
    .await;

    assert_eq!(sink.inner.cancelled.lock_ignore_poison().len(), 1);
    assert!(sink.inner.complete.lock_ignore_poison().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_during_the_walk_parks_it_until_the_resume() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let (archive, src_root) = a_folder_that_clashes_whole(tmp.path());
    let sink = PhaseGateSink::new_nth(WriteOperationPhase::Scanning, 2);

    let op_id = start_move_into(&engine, &sink, &archive, &src_root, ConflictResolution::Skip).await;
    assert!(engine.pause_write_operation(&op_id), "it pauses");
    sink.release();
    let parked = park_holds_at(|| walk_ticks(&sink) as u64, "a paused walk goes nowhere").await;
    assert_eq!(parked, 2);

    assert!(engine.resume_write_operation(&op_id), "it resumes");
    wait_until_async(WAIT, "the move to finish", || {
        !sink.inner.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(walk_ticks(&sink), 1 + FILES, "and the walk goes to its end");
}
