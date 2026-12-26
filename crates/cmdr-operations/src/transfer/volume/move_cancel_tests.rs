//! Cancelling a move, on both paths: nothing half-transferred survives, and the
//! `write-cancelled` event always reaches the frontend.
//!
//! The cancel path used to return `Err(Cancelled)` without emitting the event,
//! which left the FE dialog open forever. Each test here pins one shape: cancel
//! before any source is touched (cross-volume and same-volume), and cancel
//! mid-move, where every landed copy stays at the destination and every
//! original no barrier proved stays at the source (never neither), and cancel
//! while a Stop-mode clash is on screen (both paths).
//!
//! Shared fixtures and the `CancelAfterFirstSink` double live in
//! `volume/move_test_support.rs` (`super::test_support`).

use super::super::move_same::move_within_same_volume_with_progress;
use super::test_support::{CancelAfterFirstSink, config_default, make_state, make_volumes};
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::CancelRollbackOutcome;
use cmdr_fs::app_path;
use cmdr_fs::volume::InMemoryVolume;
use std::path::Path;
use std::path::PathBuf;

/// Cancellation between sources stops further transfers and emits `write-cancelled`.
/// This was a latent bug pre-M1-step-4: the cancel path returned `Err(Cancelled)`
/// but never emitted the event, leaving the FE dialog open. Fixed inline.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_volume_move_cancel_between_sources_emits_cancelled_event() {
    let engine = TestOperations::new();
    let (source, dest) = make_volumes();
    source.create_file(app_path!("/a.txt"), b"alpha").await.unwrap();
    source.create_file(app_path!("/b.txt"), b"bravo").await.unwrap();
    source.create_file(app_path!("/c.txt"), b"charlie").await.unwrap();

    let events = Arc::new(CollectorEventSink::new());
    let state = make_state(&engine);
    // Pre-cancel before the loop runs: every iteration sees the cancel at the
    // top check. Uses the existing convention in `volume/copy_tests/` of a
    // direct `set_for_test` for the simulated cancel; the public-path
    // `cancel_write_operation` requires the state to be in the cache, which
    // the outer wrapper (not under test here) is responsible for.
    state.intent().set_for_test(crate::OperationIntent::Stopped); // Stopped

    let result = move_volumes_with_progress(
        events.clone(),
        &OperationId::from_wire("op-move-cancel"),
        &state,
        Arc::clone(&source),
        &crate::testing::app_paths_of(&[
            PathBuf::from("/a.txt"),
            PathBuf::from("/b.txt"),
            PathBuf::from("/c.txt"),
        ]),
        Arc::clone(&dest),
        &crate::testing::app_path_of(Path::new("/")),
        &config_default(),
    )
    .await;

    assert!(matches!(
        result,
        Err(WriteFailure {
            error: WriteOperationError::Cancelled { .. },
            ..
        })
    ));

    // Nothing transferred (cancel before any iteration).
    assert!(source.exists(app_path!("/a.txt")).await);
    assert!(source.exists(app_path!("/b.txt")).await);
    assert!(source.exists(app_path!("/c.txt")).await);
    assert!(!dest.exists(app_path!("/a.txt")).await);

    // The critical assertion: write-cancelled was emitted. Pre-fix this would
    // be empty.
    let cancelled = events.cancelled.lock().unwrap();
    assert_eq!(cancelled.len(), 1, "expected exactly one write-cancelled event");
    assert_eq!(
        cancelled[0].rollback.outcome,
        CancelRollbackOutcome::NotRolledBack,
        "move has no rollback"
    );
    assert_eq!(cancelled[0].operation_type, WriteOperationType::Move);
}

/// Cancel mid-move (after some sources copied): every landed copy stays at the
/// destination, and so does every original no barrier proved yet, so a file is
/// in both places or only at its source, ❌ never neither. The cancel counts every
/// picked item still in its old place, the ones it never got to included
/// (`held_sweeps.rs`): that's what the person finds there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_volume_move_cancel_mid_batch_keeps_the_held_originals() {
    let engine = TestOperations::new();
    let (source, dest) = make_volumes();
    for name in ["a", "b", "c", "d", "e"] {
        source
            .create_file(
                &crate::testing::app_path_buf(&format!("/{}.txt", name)),
                name.as_bytes(),
            )
            .await
            .unwrap();
    }

    // One batch for the whole move, so the cancel always finds it held.
    let mut state = engine.new_operation_state(std::time::Duration::ZERO);
    state.barriers = cmdr_fs::durable::DeviceBarriers::with_interval(std::time::Duration::MAX);
    let state = Arc::new(state);
    let events = Arc::new(CancelAfterFirstSink {
        inner: CollectorEventSink::new(),
        intent: state.intent().clone(),
    });
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    };

    let result = move_volumes_with_progress(
        events.clone(),
        &OperationId::from_wire("op-move-cancel-mid"),
        &state,
        Arc::clone(&source),
        &crate::testing::app_paths_of(&[
            PathBuf::from("/a.txt"),
            PathBuf::from("/b.txt"),
            PathBuf::from("/c.txt"),
            PathBuf::from("/d.txt"),
            PathBuf::from("/e.txt"),
        ]),
        Arc::clone(&dest),
        &crate::testing::app_path_of(Path::new("/")),
        &config,
    )
    .await;

    assert!(matches!(
        result,
        Err(WriteFailure {
            error: WriteOperationError::Cancelled { .. },
            ..
        })
    ));

    // At least one copied, but not all five.
    let mut copied = 0;
    for name in ["a", "b", "c", "d", "e"] {
        let p = format!("/{}.txt", name);
        if dest
            .exists(AppPath::from_normalized(&p).expect("a canonical path"))
            .await
        {
            copied += 1;
        }
        // Copied or not, no barrier proved it, so the original stays.
        assert!(
            source
                .exists(AppPath::from_normalized(&p).expect("a canonical path"))
                .await,
            "{p}: the original must stay"
        );
    }
    assert!((1..5).contains(&copied), "expected a partial move (1..5), got {copied}");

    let cancelled = events.inner.cancelled.lock().unwrap();
    assert_eq!(cancelled.len(), 1);
    assert_eq!(
        cancelled[0].rollback.originals_still_in_place.map(|kept| kept.count),
        Some(5),
        "all five are still in place, whether their copy landed or not"
    );
    assert_eq!(cancelled[0].files_processed, 0, "so none of them moved");
}

/// A Cancel while the move is still copying, with no landed original waiting for its sweep: a
/// plain Cancel, which has nothing to say about removing originals. ❌ Not even because an earlier
/// folder stands, for a clash the person skipped in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_copying_never_says_it_was_removing_the_originals() {
    /// Cancels at the second verdict of the first source: its sweep is over, and the next copy
    /// hasn't started.
    struct CancelOnceSwept {
        inner: CancelAfterFirstSink,
        verdicts: AtomicUsize,
    }
    impl OperationEventSink for CancelOnceSwept {
        fn emit_source_item_done(&self, _e: crate::types::WriteSourceItemDoneEvent) {
            if self.verdicts.fetch_add(1, Ordering::SeqCst) == 1 {
                self.inner.intent.set_for_test(crate::OperationIntent::Stopped);
            }
        }
        fn emit_cancelled(&self, e: WriteCancelledEvent) {
            self.inner.emit_cancelled(e);
        }
        fn emit_settled(&self, _e: crate::types::WriteSettledEvent) {}
        fn emit_progress(&self, _e: crate::types::WriteProgressEvent) {}
        fn emit_complete(&self, e: WriteCompleteEvent) {
            self.inner.emit_complete(e);
        }
        fn emit_error(&self, e: crate::types::WriteErrorEvent) {
            self.inner.emit_error(e);
        }
        fn emit_conflict(&self, _e: crate::ArmedConflict) {}
        fn emit_conflict_resolved(&self, _e: crate::types::WriteConflictResolvedEvent) {}
        fn emit_scan_progress(&self, _e: crate::types::ScanProgressEvent) {}
        fn emit_scan_conflict(&self, _c: crate::types::ConflictInfo) {}
        fn emit_dry_run_complete(&self, _r: crate::types::DryRunResult) {}
    }

    let engine = TestOperations::new();
    let (source, dest) = make_volumes();
    for volume in [&source, &dest] {
        volume.create_directory(app_path!("/kept")).await.unwrap();
        volume
            .create_file(app_path!("/kept/taken.txt"), b"taken")
            .await
            .unwrap();
    }
    source.create_file(app_path!("/kept/new.txt"), b"new").await.unwrap();
    source.create_file(app_path!("/next.txt"), b"next").await.unwrap();
    // A barrier after every source, so none waits for its sweep.
    let mut state = engine.new_operation_state(std::time::Duration::ZERO);
    state.barriers = cmdr_fs::durable::DeviceBarriers::with_interval(std::time::Duration::ZERO);
    let state = Arc::new(state);
    let events = Arc::new(CancelOnceSwept {
        inner: CancelAfterFirstSink {
            inner: CollectorEventSink::new(),
            intent: state.intent().clone(),
        },
        verdicts: AtomicUsize::new(0),
    });

    let ended = move_volumes_with_progress(
        events.clone(),
        &OperationId::from_wire("op-move-cancel-copying"),
        &state,
        Arc::clone(&source),
        &crate::testing::app_paths_of(&[PathBuf::from("/kept"), PathBuf::from("/next.txt")]),
        Arc::clone(&dest),
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig {
            conflict_resolution: crate::types::ConflictResolution::Skip,
            ..VolumeCopyConfig::default()
        },
    )
    .await;

    assert!(ended.is_err());
    assert!(
        source.exists(app_path!("/kept/taken.txt")).await,
        "the skipped one stays"
    );
    assert!(!source.exists(app_path!("/kept/new.txt")).await, "its folder was swept");
    assert!(
        !dest.exists(app_path!("/next.txt")).await,
        "and the next copy never started"
    );
    let cancelled = events.inner.inner.cancelled.lock().unwrap();
    assert_eq!(cancelled.len(), 1);
    assert!(
        cancelled[0].rollback.originals_still_in_place.is_none(),
        "{:?}",
        cancelled[0].rollback
    );
}

/// Pre-cancel same-volume move: nothing renamed, `write-cancelled` emitted.
/// Pins the same latent-bug fix as the cross-volume variant.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_volume_move_cancel_emits_cancelled_event() {
    let engine = TestOperations::new();
    let volume: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("V").with_space_info(10_000_000, 10_000_000));
    volume.create_file(app_path!("/a.txt"), b"alpha").await.unwrap();
    volume.create_file(app_path!("/b.txt"), b"bravo").await.unwrap();
    volume.create_directory(app_path!("/dst")).await.unwrap();

    let events = Arc::new(CollectorEventSink::new());
    let state = make_state(&engine);
    state.intent().set_for_test(crate::OperationIntent::Stopped); // Stopped

    let result = move_within_same_volume_with_progress(
        events.clone(),
        &OperationId::from_wire("op-same-move-cancel"),
        &state,
        Arc::clone(&volume),
        &crate::testing::app_paths_of(&[PathBuf::from("/a.txt"), PathBuf::from("/b.txt")]),
        &crate::testing::app_path_of(Path::new("/dst")),
        &VolumeCopyConfig::default(),
    )
    .await;

    assert!(matches!(result, Err(WriteOperationError::Cancelled { .. })));

    // Nothing renamed.
    assert!(volume.exists(app_path!("/a.txt")).await);
    assert!(volume.exists(app_path!("/b.txt")).await);
    assert!(!volume.exists(app_path!("/dst/a.txt")).await);

    let cancelled = events.cancelled.lock().unwrap();
    assert_eq!(cancelled.len(), 1, "expected exactly one write-cancelled event");
    assert_eq!(cancelled[0].rollback.outcome, CancelRollbackOutcome::NotRolledBack);
}

/// Cancelling while a Stop-mode clash is on screen ends a cross-volume move with
/// exactly one `write-cancelled`, and leaves both sides of the clash alone.
///
/// The cancel drops the clash's parked answer slot, so the resolver comes back
/// `Err(Cancelled)` rather than with a decision. That has to reach the post-loop
/// as a CANCEL: read as a failure, the move's outer wrapper only logged it, no
/// terminal event went out, and the progress dialog sat on the stale prompt until
/// the person answered it (a cross-volume move to an SMB share, Cmdr 0.51.0).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_volume_move_cancelled_at_a_conflict_prompt_emits_cancelled_event() {
    use super::super::super::conflict_responder_test_support::ConflictResponderSink;

    let engine = TestOperations::new();

    let (source, dest) = make_volumes();
    source.create_file(app_path!("/a.txt"), b"incoming").await.unwrap();
    dest.create_file(app_path!("/a.txt"), b"the user's own file")
        .await
        .unwrap();

    let op = engine.register_state("move-cancel-at-prompt", make_state(&engine));
    let events = Arc::new(ConflictResponderSink::cancelling(&engine, op.state(), op.id().as_str()));

    let result = move_volumes_with_progress(
        events.clone(),
        op.id(),
        op.state(),
        Arc::clone(&source),
        &crate::testing::app_paths_of(&[PathBuf::from("/a.txt")]),
        Arc::clone(&dest),
        &crate::testing::app_path_of(Path::new("/")),
        &config_default(),
    )
    .await;

    assert!(
        matches!(
            result.as_ref().err().map(|f| &f.error),
            Some(WriteOperationError::Cancelled { .. })
        ),
        "a cancel at the prompt ends the move as cancelled, got {result:?}"
    );
    assert_eq!(
        events.inner.conflicts.lock().unwrap().len(),
        1,
        "exactly one prompt went up"
    );
    {
        let cancelled = events.inner.cancelled.lock().unwrap();
        assert_eq!(
            cancelled.len(),
            1,
            "the FE needs exactly one write-cancelled to close on"
        );
        assert_eq!(cancelled[0].operation_type, WriteOperationType::Move);
        assert_eq!(cancelled[0].rollback.outcome, CancelRollbackOutcome::NotRolledBack);
    }
    assert!(
        events.inner.errors.lock().unwrap().is_empty(),
        "a cancel is not a failure"
    );
    assert!(
        source.exists(app_path!("/a.txt")).await,
        "the source stays where it was"
    );
    let mut stream = dest.open_read_stream(app_path!("/a.txt")).await.unwrap();
    let mut kept = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        kept.extend_from_slice(&chunk.unwrap());
    }
    assert_eq!(
        kept, b"the user's own file",
        "the clash's destination file is untouched"
    );
}

/// The same-volume twin: a rename-based move cancelled at its clash prompt also
/// reports `write-cancelled`, through the same driver arm.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_volume_move_cancelled_at_a_conflict_prompt_emits_cancelled_event() {
    use super::super::super::conflict_responder_test_support::ConflictResponderSink;

    let engine = TestOperations::new();

    let volume: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("V").with_space_info(10_000_000, 10_000_000));
    volume.create_file(app_path!("/a.txt"), b"incoming").await.unwrap();
    volume.create_directory(app_path!("/dst")).await.unwrap();
    volume
        .create_file(app_path!("/dst/a.txt"), b"the user's own file")
        .await
        .unwrap();

    let op = engine.register_state("same-move-cancel-at-prompt", make_state(&engine));
    let events = Arc::new(ConflictResponderSink::cancelling(&engine, op.state(), op.id().as_str()));

    let result = move_within_same_volume_with_progress(
        events.clone(),
        op.id(),
        op.state(),
        Arc::clone(&volume),
        &crate::testing::app_paths_of(&[PathBuf::from("/a.txt")]),
        &crate::testing::app_path_of(Path::new("/dst")),
        &VolumeCopyConfig::default(),
    )
    .await;

    assert!(
        matches!(result, Err(WriteOperationError::Cancelled { .. })),
        "a cancel at the prompt ends the move as cancelled, got {result:?}"
    );
    assert_eq!(
        events.inner.conflicts.lock().unwrap().len(),
        1,
        "exactly one prompt went up"
    );
    {
        let cancelled = events.inner.cancelled.lock().unwrap();
        assert_eq!(
            cancelled.len(),
            1,
            "the FE needs exactly one write-cancelled to close on"
        );
        assert_eq!(cancelled[0].rollback.outcome, CancelRollbackOutcome::NotRolledBack);
    }
    assert!(
        volume.exists(app_path!("/a.txt")).await,
        "the source stays where it was"
    );
}
