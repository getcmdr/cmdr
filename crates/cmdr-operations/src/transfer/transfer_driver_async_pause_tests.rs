//! Pause gate: the async driver (`drive_transfer_serial_async`) parks between files while paused.
//!
//! The gate sits immediately AFTER the loop-top `is_cancelled` check. These
//! tests prove: (1) while paused, no further sources transfer and no further
//! progress fires; (2) resume continues to completion; (3) a cancel while paused
//! unblocks the gate and ends the loop as Cancelled; (4) pause never perturbs
//! `OperationIntent` (it stays Running).
//!
//! A per-file `Semaphore` gate makes the pause land mid-loop deterministically: the
//! transfer closure bumps `entered` and then blocks on a permit, so `entered == k`
//! proves file k already cleared the loop-top pause check (the check runs BEFORE the
//! closure). The test grants exactly the permits it wants consumed; a parked loop
//! consumes none.

use super::super::super::event_sinks::CollectorEventSink;
use super::super::super::state::OperationIntent;
use super::super::super::test_support::park_holds_at;
use super::super::super::types::WriteOperationType;
use super::test_support::{FetchFut, ResolveFut, TransferFut, copy_config, free, make_state, paths};
use super::{
    ConflictDecisionInput, PostLoopIntent, PreSkips, TransferContext, TransferOutcome, drive_transfer_serial_async,
};
use crate::testing::TestOperations;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::wait_until_async;
use cmdr_operation_log::types::OperationId;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn async_driver_parks_while_paused_then_resumes_to_completion() {
    let engine = TestOperations::new();
    let op_id = "async-pause-resume".to_string();
    let state = make_state(&engine);
    engine.register_state(&op_id, Arc::clone(&state));
    engine
        .status()
        .register(&OperationId::from_wire(&op_id), WriteOperationType::Copy, vec![]);

    let sources = paths(&["/a", "/b", "/c", "/d"]);
    let transferred = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));

    let state_drv = Arc::clone(&state);
    let op = op_id.clone();
    let transferred_drv = Arc::clone(&transferred);
    let entered_drv = Arc::clone(&entered);
    let gate_drv = Arc::clone(&gate);
    let srcs = sources.clone();
    let driver = tokio::spawn(async move {
        let sink = CollectorEventSink::new();
        let transferred_ref = &transferred_drv;
        let entered_ref = &entered_drv;
        let gate_ref = &gate_drv;
        drive_transfer_serial_async(
            &sink,
            &state_drv,
            &OperationId::from_wire(&op),
            &crate::testing::app_paths_of(&srcs),
            &crate::testing::app_path_of(Path::new("/dest")),
            4,
            0,
            &PreSkips::default(),
            &copy_config(),
            |p: &AppPath| -> FetchFut<'_> { free(p) },
            |_i: ConflictDecisionInput<'_>| -> ResolveFut<'_> { Box::pin(async { unreachable!() }) },
            |_ctx: TransferContext<'_, AppPath>| -> TransferFut<'_> {
                let t = Arc::clone(transferred_ref);
                let e = Arc::clone(entered_ref);
                let g = Arc::clone(gate_ref);
                Box::pin(async move {
                    // Enter (past the pause check), then block for the test's permit.
                    e.fetch_add(1, Ordering::SeqCst);
                    g.acquire().await.expect("gate open").forget();
                    t.fetch_add(1, Ordering::SeqCst);
                    Ok(TransferOutcome::Transferred { bytes: 0 })
                })
            },
        )
        .await
    });

    // Let /a through, then wait for /b to clear the pause check and block on the
    // gate. Now the pause is guaranteed to land while /b is mid-loop.
    gate.add_permits(1);
    wait_until_async(Duration::from_secs(5), "file /b to clear the pause check", || {
        entered.load(Ordering::SeqCst) == 2
    })
    .await;
    state.pause_gate.pause();

    // Open the budget wide. /b (already past its check) completes; /c hits the
    // pause check and PARKS, consuming no permit. The count settles at 2.
    gate.add_permits(10);
    wait_until_async(Duration::from_secs(5), "the in-flight file to drain", || {
        transferred.load(Ordering::SeqCst) == 2
    })
    .await;
    let steady = park_holds_at(
        || transferred.load(Ordering::SeqCst) as u64,
        "no further sources may transfer once the in-flight file drains and the gate parks",
    )
    .await;
    assert_eq!(steady, 2, "the op must be parked short of completion while paused");
    assert!(!driver.is_finished(), "the driver must still be parked while paused");
    // Pause is orthogonal to OperationIntent.
    assert_eq!(
        state.intent().load(),
        OperationIntent::Running,
        "pause must not touch OperationIntent"
    );

    // Resume → runs to completion.
    state.pause_gate.resume();
    let outcome = tokio::time::timeout(Duration::from_secs(5), driver)
        .await
        .expect("resumed op must complete")
        .expect("driver future must be Send");
    assert!(matches!(outcome.intent, PostLoopIntent::Completed));
    assert_eq!(
        transferred.load(Ordering::SeqCst),
        4,
        "all sources transfer after resume"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn async_driver_cancel_while_paused_unblocks_and_cancels() {
    let engine = TestOperations::new();
    let op_id = OperationId::from_wire("async-pause-cancel");
    let state = make_state(&engine);
    engine.register_state(op_id.as_str(), Arc::clone(&state));
    engine.status().register(&op_id, WriteOperationType::Copy, vec![]);

    let sources = paths(&["/a", "/b", "/c", "/d"]);
    let transferred = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));

    let state_drv = Arc::clone(&state);
    let op = op_id.clone();
    let transferred_drv = Arc::clone(&transferred);
    let entered_drv = Arc::clone(&entered);
    let gate_drv = Arc::clone(&gate);
    let srcs = sources.clone();
    let driver = tokio::spawn(async move {
        let sink = CollectorEventSink::new();
        let transferred_ref = &transferred_drv;
        let entered_ref = &entered_drv;
        let gate_ref = &gate_drv;
        drive_transfer_serial_async(
            &sink,
            &state_drv,
            &op,
            &crate::testing::app_paths_of(&srcs),
            &crate::testing::app_path_of(Path::new("/dest")),
            4,
            0,
            &PreSkips::default(),
            &copy_config(),
            |p: &AppPath| -> FetchFut<'_> { free(p) },
            |_i: ConflictDecisionInput<'_>| -> ResolveFut<'_> { Box::pin(async { unreachable!() }) },
            |_ctx: TransferContext<'_, AppPath>| -> TransferFut<'_> {
                let t = Arc::clone(transferred_ref);
                let e = Arc::clone(entered_ref);
                let g = Arc::clone(gate_ref);
                Box::pin(async move {
                    e.fetch_add(1, Ordering::SeqCst);
                    g.acquire().await.expect("gate open").forget();
                    t.fetch_add(1, Ordering::SeqCst);
                    Ok(TransferOutcome::Transferred { bytes: 0 })
                })
            },
        )
        .await
    });

    // Let /a through, wait for /b to clear the pause check, then pause. /b (past
    // its check) completes; /c parks.
    gate.add_permits(1);
    wait_until_async(Duration::from_secs(5), "file /b to clear the pause check", || {
        entered.load(Ordering::SeqCst) == 2
    })
    .await;
    state.pause_gate.pause();
    gate.add_permits(10);
    wait_until_async(Duration::from_secs(5), "the in-flight file to drain", || {
        transferred.load(Ordering::SeqCst) == 2
    })
    .await;
    let done_at_cancel = park_holds_at(
        || transferred.load(Ordering::SeqCst) as u64,
        "no further sources may transfer while paused",
    )
    .await as usize;
    assert!(done_at_cancel < 4, "not finished while paused");

    // Cancel while paused: the production cancel path flips intent AND wakes the
    // gate. Drive it through the public cancel API (never store intent directly).
    engine.cancel_write_operation(&op_id, false);

    let outcome = tokio::time::timeout(Duration::from_secs(5), driver)
        .await
        .expect("cancel-while-paused must unblock the gate and end the loop")
        .expect("driver future must be Send");
    assert!(
        matches!(outcome.intent, PostLoopIntent::Cancelled),
        "cancel wins over pause"
    );
    // The cancel is answered at the boundary the loop is already parked on:
    // `stop_or_park_async` re-reads the intent after the wake, so the woken
    // source is never started and NOTHING further transfers.
    assert_eq!(
        transferred.load(Ordering::SeqCst),
        done_at_cancel,
        "a cancel that lands while parked bails at that boundary, transferring nothing more"
    );
    assert_eq!(
        state.intent().load(),
        OperationIntent::Stopped,
        "keep-partials cancel lands on Stopped"
    );
}
