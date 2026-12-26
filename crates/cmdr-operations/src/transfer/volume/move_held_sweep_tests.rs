//! A cross-volume move's held sweeps (#1148): the originals wait for one device
//! barrier per batch, ❌ never one per top-level source, and a stop keeps every
//! original no barrier has proven yet (`held_sweeps.rs`).
//!
//! Each cell sets the operation's barrier interval (`state.barriers`) to pick
//! its batches: `Duration::MAX` makes the whole move one batch closed by the
//! final barrier, `Duration::ZERO` closes a batch after every source.
#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume`, POSIX modes, or errnos (windows-port plan, tasks 35 and 36).

use cmdr_fs::app_path;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use super::super::faulty_volume::{FaultyOp, FaultyVolume};
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use cmdr_fs::volume::{InMemoryVolume, VolumeError};

fn state_with_barrier_interval(engine: &TestOperations, interval: Duration) -> Arc<WriteOperationState> {
    let mut state = engine.new_operation_state(Duration::from_millis(50));
    state.barriers = cmdr_fs::durable::DeviceBarriers::with_interval(interval);
    Arc::new(state)
}

fn volume(name: &str) -> Arc<InMemoryVolume> {
    Arc::new(InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000))
}

/// `count` loose files named `/f00.txt`, `/f01.txt`, … on `source`.
async fn loose_files(source: &InMemoryVolume, count: usize) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for i in 0..count {
        let path = PathBuf::from(format!("/f{i:02}.txt"));
        source
            .create_file(&crate::testing::app_path_of(&path), b"loose")
            .await
            .unwrap();
        paths.push(path);
    }
    paths
}

async fn run_move(
    state: &Arc<WriteOperationState>,
    events: &Arc<CollectorEventSink>,
    source: Arc<dyn Volume>,
    sources: &[PathBuf],
    dest: Arc<dyn Volume>,
) -> Result<(), WriteFailure> {
    move_volumes_with_progress(
        Arc::clone(events) as Arc<dyn OperationEventSink>,
        &OperationId::from_wire("op-held-sweeps"),
        state,
        source,
        &crate::testing::app_paths_of(sources),
        dest,
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig::default(),
    )
    .await
}

/// The LAST `source_removed` each source got, which is its verdict.
fn last_removed(events: &CollectorEventSink, source: &str) -> Option<bool> {
    events
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .rev()
        .find(|event| event.source_path == source)
        .map(|event| event.source_removed)
}

fn refused(path: &str) -> VolumeError {
    VolumeError::PermissionDenied {
        path: path.to_string(),
        raw_os_error: None,
    }
}

fn refused_barrier() -> VolumeError {
    VolumeError::IoError {
        message: "simulated device barrier refusal".into(),
        raw_os_error: Some(libc::EIO),
    }
}

/// The whole point of #1148: a move of N loose files used to pay N barriers
/// (~60 ms each on a spinning disk). Within one interval they share ONE.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn n_loose_files_share_one_barrier_within_an_interval() {
    const FILES: usize = 40;
    let engine = TestOperations::new();
    let source = volume("Source");
    let sources = loose_files(&source, FILES).await;
    let dest_inner = volume("Dest");
    let dest = FaultyVolume::wrapping(Arc::clone(&dest_inner)).arc();
    let events = Arc::new(CollectorEventSink::new());

    run_move(
        &state_with_barrier_interval(&engine, Duration::MAX),
        &events,
        Arc::clone(&source) as Arc<dyn Volume>,
        &sources,
        Arc::clone(&dest) as Arc<dyn Volume>,
    )
    .await
    .expect("the move completes");

    assert_eq!(dest.calls_to(FaultyOp::FlushWrites), 1, "one barrier, not one per file");
    for path in &sources {
        assert!(
            dest_inner.exists(&crate::testing::app_path_of(path)).await,
            "{} landed",
            path.display()
        );
        assert!(
            !source.exists(&crate::testing::app_path_of(path)).await,
            "{} moved",
            path.display()
        );
        assert_eq!(last_removed(&events, &path.display().to_string()), Some(true));
    }
}

/// The interval paces the batches: a barrier closes one whenever the interval
/// has gone by, so a long move keeps sweeping as it goes rather than holding
/// every original to the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_barrier_interval_paces_the_batches() {
    let engine = TestOperations::new();
    let source = volume("Source");
    let sources = loose_files(&source, 5).await;
    let dest = FaultyVolume::wrapping(volume("Dest")).arc();

    run_move(
        &state_with_barrier_interval(&engine, Duration::ZERO),
        &Arc::new(CollectorEventSink::new()),
        Arc::clone(&source) as Arc<dyn Volume>,
        &sources,
        Arc::clone(&dest) as Arc<dyn Volume>,
    )
    .await
    .expect("the move completes");

    // One per source, and none at the end: nothing was still held.
    assert_eq!(dest.calls_to(FaultyOp::FlushWrites), 5);
}

/// A barrier refused mid-move: the batch it covered stays in both places with
/// today's typed error, what earlier barriers proved is gone from the source,
/// and nothing after it was touched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_barrier_refused_mid_move_keeps_its_batch() {
    let engine = TestOperations::new();
    let source = volume("Source");
    let sources = loose_files(&source, 5).await;
    let dest_inner = volume("Dest");
    let dest = FaultyVolume::wrapping(Arc::clone(&dest_inner))
        .failing_call(FaultyOp::FlushWrites, 3, refused_barrier())
        .arc();
    let events = Arc::new(CollectorEventSink::new());

    let failure = run_move(
        &state_with_barrier_interval(&engine, Duration::ZERO),
        &events,
        Arc::clone(&source) as Arc<dyn Volume>,
        &sources,
        Arc::clone(&dest) as Arc<dyn Volume>,
    )
    .await
    .expect_err("a refused barrier stops the move");

    assert!(dest.fault_fired(FaultyOp::FlushWrites));
    match &failure.error {
        WriteOperationError::SourceNotRemoved { path, landed_at, cause } => {
            assert_eq!(path, "/f02.txt");
            assert_eq!(landed_at, "/f02.txt");
            assert!(
                !matches!(**cause, WriteOperationError::SourceNotRemoved { .. }),
                "the cause is the destination's refusal: {cause:?}"
            );
        }
        other => panic!("expected SourceNotRemoved, got {other:?}"),
    }
    for moved in ["/f00.txt", "/f01.txt"] {
        assert!(
            !source
                .exists(AppPath::from_normalized(moved).expect("a canonical path"))
                .await,
            "{moved}: a held barrier proved it"
        );
        assert!(
            dest_inner
                .exists(AppPath::from_normalized(moved).expect("a canonical path"))
                .await
        );
    }
    assert!(
        source.exists(app_path!("/f02.txt")).await,
        "the unproven original stays"
    );
    assert!(dest_inner.exists(app_path!("/f02.txt")).await, "beside its landed copy");
    assert_eq!(last_removed(&events, "/f02.txt"), Some(false));
    for untouched in ["/f03.txt", "/f04.txt"] {
        assert!(
            source
                .exists(AppPath::from_normalized(untouched).expect("a canonical path"))
                .await
        );
        assert!(
            !dest_inner
                .exists(AppPath::from_normalized(untouched).expect("a canonical path"))
                .await,
            "{untouched}: never started"
        );
    }
}

/// The closing barrier refused: EVERY original of the batch stays, and the
/// error names the batch's first source.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_closing_barrier_keeps_the_whole_batch() {
    let engine = TestOperations::new();
    let source = volume("Source");
    let sources = loose_files(&source, 4).await;
    let dest_inner = volume("Dest");
    let dest = FaultyVolume::wrapping(Arc::clone(&dest_inner))
        .failing_call(FaultyOp::FlushWrites, 1, refused_barrier())
        .arc();
    let events = Arc::new(CollectorEventSink::new());

    let failure = run_move(
        &state_with_barrier_interval(&engine, Duration::MAX),
        &events,
        Arc::clone(&source) as Arc<dyn Volume>,
        &sources,
        Arc::clone(&dest) as Arc<dyn Volume>,
    )
    .await
    .expect_err("a refused barrier stops the move");

    assert!(dest.fault_fired(FaultyOp::FlushWrites));
    assert!(
        matches!(&failure.error, WriteOperationError::SourceNotRemoved { path, .. } if path == "/f00.txt"),
        "{:?}",
        failure.error
    );
    for path in &sources {
        assert!(
            source.exists(&crate::testing::app_path_of(path)).await,
            "{}: unproven, so kept",
            path.display()
        );
        assert!(
            dest_inner.exists(&crate::testing::app_path_of(path)).await,
            "{}: its copy landed",
            path.display()
        );
        assert_eq!(last_removed(&events, &path.display().to_string()), Some(false));
    }
}

/// The same through a real local destination: a file's sync that refuses
/// doesn't fail its write (the bytes are there), so its copy counts and lands,
/// and the batch's closing `flush_writes` is what answers it. The batch's
/// originals all stay. (That refusal used to be logged and nothing else, so
/// the move deleted them.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_the_drive_refuses_keeps_the_whole_batch() {
    let engine = TestOperations::new();
    let source = volume("Source");
    let sources = loose_files(&source, 4).await;
    let dest_dir = cmdr_fs::testing::TestDir::new("held-sweep-sync-fails");
    let dest = Arc::new(
        cmdr_local::LocalPosixVolume::local_folder(
            "Dest",
            dest_dir.to_path_buf(),
            crate::host::testing::pane_order_host(),
        )
        .with_barrier_interval(Duration::MAX),
    );
    // Under the staged temp's name, which starts with the final one.
    dest.barriers().script_syncs(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("f02.txt"))
            .then(|| std::io::Error::from_raw_os_error(libc::EIO))
    });
    let events = Arc::new(CollectorEventSink::new());

    let failure = run_move(
        &state_with_barrier_interval(&engine, Duration::MAX),
        &events,
        Arc::clone(&source) as Arc<dyn Volume>,
        &sources,
        Arc::clone(&dest) as Arc<dyn Volume>,
    )
    .await
    .expect_err("an unconfirmed sync stops the move");

    assert!(
        matches!(&failure.error, WriteOperationError::SourceNotRemoved { path, .. } if path == "/f00.txt"),
        "{:?}",
        failure.error
    );
    for path in &sources {
        assert!(
            source.exists(&crate::testing::app_path_of(path)).await,
            "{}: unproven, so kept",
            path.display()
        );
        assert!(
            dest_dir.join(path.strip_prefix("/").unwrap()).is_file(),
            "{}: landed",
            path.display()
        );
        assert_eq!(last_removed(&events, &path.display().to_string()), Some(false));
    }
}

/// A sweep that refuses one original mid-batch stops there: what it already
/// swept is gone, and the rest of the batch stays in both places.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_sweep_keeps_the_rest_of_its_batch() {
    let engine = TestOperations::new();
    let source_inner = volume("Source");
    let sources = loose_files(&source_inner, 3).await;
    let source = FaultyVolume::wrapping(Arc::clone(&source_inner))
        .failing_call_at(FaultyOp::Delete, "/f01.txt", 1, refused("/f01.txt"))
        .arc();
    let dest = volume("Dest");
    let events = Arc::new(CollectorEventSink::new());

    let failure = run_move(
        &state_with_barrier_interval(&engine, Duration::MAX),
        &events,
        Arc::clone(&source) as Arc<dyn Volume>,
        &sources,
        Arc::clone(&dest) as Arc<dyn Volume>,
    )
    .await
    .expect_err("a refused source delete stops the move");

    assert!(source.fault_fired(FaultyOp::Delete));
    assert!(
        matches!(&failure.error, WriteOperationError::SourceNotRemoved { path, .. } if path == "/f01.txt"),
        "{:?}",
        failure.error
    );
    assert!(
        !source_inner.exists(app_path!("/f00.txt")).await,
        "swept before the refusal"
    );
    for kept in ["/f01.txt", "/f02.txt"] {
        assert!(
            source_inner
                .exists(AppPath::from_normalized(kept).expect("a canonical path"))
                .await,
            "{kept}: still at the source"
        );
        assert!(
            dest.exists(AppPath::from_normalized(kept).expect("a canonical path"))
                .await,
            "{kept} landed"
        );
        assert_eq!(last_removed(&events, kept), Some(false));
    }
}

/// Moves three loose files whose third can't be read, with `dest` as the
/// destination, and returns the copy's failure.
async fn move_with_an_unreadable_third_file(
    engine: &TestOperations,
    source_inner: &Arc<InMemoryVolume>,
    dest: &Arc<FaultyVolume<InMemoryVolume>>,
) -> WriteFailure {
    let sources = loose_files(source_inner, 3).await;
    let source = FaultyVolume::wrapping(Arc::clone(source_inner))
        .failing_call_at(FaultyOp::OpenReadStream, "/f02.txt", 1, refused("/f02.txt"))
        .arc();
    let failure = run_move(
        &state_with_barrier_interval(engine, Duration::MAX),
        &Arc::new(CollectorEventSink::new()),
        Arc::clone(&source) as Arc<dyn Volume>,
        &sources,
        Arc::clone(dest) as Arc<dyn Volume>,
    )
    .await
    .expect_err("the unreadable file fails the move");
    assert!(source.fault_fired(FaultyOp::OpenReadStream));
    assert!(
        !matches!(
            failure.error,
            WriteOperationError::SourceNotRemoved { .. } | WriteOperationError::Cancelled { .. }
        ),
        "the copy's own failure is the one reported: {:?}",
        failure.error
    );
    failure
}

/// A copy that fails mid-move still finishes the landed copies before it: they
/// had nothing to do with the failure, so the closing barrier proves them and
/// their originals go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_copy_still_sweeps_the_sources_held_before_it() {
    let engine = TestOperations::new();
    let source_inner = volume("Source");
    let dest = FaultyVolume::wrapping(volume("Dest")).arc();

    move_with_an_unreadable_third_file(&engine, &source_inner, &dest).await;

    assert_eq!(dest.calls_to(FaultyOp::FlushWrites), 1, "one closing barrier");
    for moved in ["/f00.txt", "/f01.txt"] {
        assert!(
            !source_inner
                .exists(AppPath::from_normalized(moved).expect("a canonical path"))
                .await,
            "{moved}: proven, so moved"
        );
        assert!(
            dest.exists(AppPath::from_normalized(moved).expect("a canonical path"))
                .await,
            "{moved} landed"
        );
    }
    assert!(
        source_inner.exists(app_path!("/f02.txt")).await,
        "the unreadable one stays"
    );
}

/// The same failure on a destination whose closing barrier also refuses: the
/// held originals stay in both places, and the copy's failure is still the one
/// reported.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_copy_whose_closing_barrier_refuses_keeps_the_held_sources() {
    let engine = TestOperations::new();
    let source_inner = volume("Source");
    let dest = FaultyVolume::wrapping(volume("Dest"))
        .failing_call(FaultyOp::FlushWrites, 1, refused_barrier())
        .arc();

    move_with_an_unreadable_third_file(&engine, &source_inner, &dest).await;

    assert!(dest.fault_fired(FaultyOp::FlushWrites));
    for kept in ["/f00.txt", "/f01.txt"] {
        assert!(
            source_inner
                .exists(AppPath::from_normalized(kept).expect("a canonical path"))
                .await,
            "{kept}: still at the source, no barrier proved it"
        );
        assert!(
            dest.exists(AppPath::from_normalized(kept).expect("a canonical path"))
                .await,
            "{kept} landed"
        );
    }
}

/// Once nothing is left to copy, removing the originals is a stage of its own, so the bar doesn't
/// sit full with all of it ahead: it counts the sources that landed, from zero to all of them, and
/// moves no bytes. A sweep between two copies keeps the copy's bar, and the last source always waits
/// for the closing one, however long its copy took.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_closing_sweep_is_a_stage_of_its_own() {
    for (interval, stage) in [
        (Duration::MAX, vec![(0, 3), (1, 3), (2, 3), (3, 3), (3, 3)]),
        (Duration::ZERO, vec![(2, 3), (3, 3), (3, 3)]),
    ] {
        let engine = TestOperations::new();
        let source = volume("Source");
        let sources = loose_files(&source, 3).await;
        let mut state = engine.new_operation_state(Duration::ZERO);
        state.barriers = cmdr_fs::durable::DeviceBarriers::with_interval(interval);
        let events = Arc::new(CollectorEventSink::new());

        run_move(
            &Arc::new(state),
            &events,
            Arc::clone(&source) as Arc<dyn Volume>,
            &sources,
            volume("Dest") as Arc<dyn Volume>,
        )
        .await
        .expect("the move completes");

        let progress = events.progress.lock_ignore_poison();
        let from = progress
            .iter()
            .position(|event| event.phase == WriteOperationPhase::Deleting)
            .unwrap_or(progress.len());
        let told: Vec<_> = progress[from..]
            .iter()
            .map(|event| {
                assert_eq!(event.phase, WriteOperationPhase::Deleting, "nothing copies after it");
                assert_eq!((event.bytes_done, event.bytes_total), (0, 0));
                (event.files_done, event.files_total)
            })
            .collect();
        assert_eq!(told, stage, "every {interval:?}");
    }
}

/// One picked folder whose copy outlasts the barrier interval, the everyday move off a server: its
/// originals go in the closing stage too, where the dialog used to sit at "Moving… 100%" while they
/// went.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_folder_slower_than_the_interval_still_gets_its_closing_stage() {
    let engine = TestOperations::new();
    let source = volume("Source");
    source.create_directory(app_path!("/album")).await.unwrap();
    for path in [app_path!("/album/a.txt"), app_path!("/album/b.txt")] {
        source.create_file(path, b"loose").await.unwrap();
    }
    let mut state = engine.new_operation_state(Duration::ZERO);
    state.barriers = cmdr_fs::durable::DeviceBarriers::with_interval(Duration::ZERO);
    let events = Arc::new(CollectorEventSink::new());

    run_move(
        &Arc::new(state),
        &events,
        Arc::clone(&source) as Arc<dyn Volume>,
        &[PathBuf::from("/album")],
        volume("Dest") as Arc<dyn Volume>,
    )
    .await
    .expect("the move completes");

    assert!(!source.exists(app_path!("/album")).await, "the original is gone");
    let told: Vec<_> = (events.progress.lock_ignore_poison().iter())
        .filter(|event| event.phase == WriteOperationPhase::Deleting)
        .map(|event| (event.files_done, event.files_total))
        .collect();
    assert_eq!(told.first(), Some(&(0, 2)), "it counts files, {told:?}");
    assert!(told.contains(&(1, 2)), "and gets on inside the folder, {told:?}");
    assert_eq!(told.last(), Some(&(2, 2)), "{told:?}");
}
