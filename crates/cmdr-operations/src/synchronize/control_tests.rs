//! Pause and cancel on a running synchronize run: a click on the run's id
//! reaches whichever part is running, and the run stops or parks between items.

use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_operation_log::types::OperationId;

use super::SyncSide::{Left, Right};
use super::test_support::{Rig, WAIT, in_memory, settled};
use crate::event_sinks::CollectorEventSink;
use crate::types::SourceItemOutcome;

const ITEMS: usize = 6;

/// A run of `ITEMS` copies, each in a folder of its own (so each is its own
/// batch) from a left volume whose every read takes a while.
async fn slow_rig() -> (Rig, Vec<super::SyncStep>) {
    let rig = Rig::with(
        in_memory("Left").with_read_chunk_delay(Duration::from_millis(150)),
        in_memory("Right"),
    )
    .await;
    let mut steps = Vec::new();
    for i in 0..ITEMS {
        let rel = format!("f{i}/item.txt");
        rig.file(Left, &rel, b"bytes").await;
        steps.push(rig.copy(Left, &rel, false).await);
    }
    (rig, steps)
}

fn done_count(events: &CollectorEventSink) -> usize {
    events
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .filter(|e| e.outcome == SourceItemOutcome::Done)
        .count()
}

async fn copied(rig: &Rig) -> usize {
    let mut n = 0;
    for i in 0..ITEMS {
        if rig.read(Right, &format!("f{i}/item.txt")).await.is_some() {
            n += 1;
        }
    }
    n
}

/// A cancel mid-run stops before the next item, keeps what's done, and ends on
/// one `write-cancelled` and one `write-settled`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_mid_run_stops_before_the_next_item() {
    let (rig, steps) = slow_rig().await;
    let (events, started) = rig.start(steps).await;
    wait_until_async(WAIT, "the first item to land", || done_count(&events) >= 1).await;

    rig.engine
        .cancel_write_operation(&OperationId::from_wire(started.operation_id.clone()), false);
    settled(&events).await;

    assert_eq!(events.cancelled.lock_ignore_poison().len(), 1, "one write-cancelled");
    assert!(events.complete.lock_ignore_poison().is_empty());
    assert!(events.errors.lock_ignore_poison().is_empty());
    assert_eq!(events.settled.lock_ignore_poison().len(), 1);
    let landed = copied(&rig).await;
    assert!(
        (1..ITEMS).contains(&landed),
        "stopped partway, kept what landed: {landed}"
    );
    assert_eq!(done_count(&events), landed, "every landed item was reported done");
}

/// A pause parks the run between items (nothing new lands while paused), and a
/// resume finishes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_parks_the_run_and_a_resume_finishes_it() {
    let (rig, steps) = slow_rig().await;
    let (events, started) = rig.start(steps).await;
    let id = OperationId::from_wire(started.operation_id.clone());
    wait_until_async(WAIT, "the first item to land", || done_count(&events) >= 1).await;

    rig.engine.pause_operation(&id);
    // Whatever was mid-copy finishes its chunk and parks.
    // allowed-test-sleep: the pause's settle window is the subject; nothing to wait on
    tokio::time::sleep(Duration::from_millis(400)).await;
    let parked_at = copied(&rig).await;
    // allowed-test-sleep: proving nothing lands during a stretch of pause IS the subject
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(copied(&rig).await, parked_at, "nothing lands while paused");
    assert!(parked_at < ITEMS, "paused before the end");
    assert!(events.settled.lock_ignore_poison().is_empty());

    rig.engine.resume_operation(&id);
    settled(&events).await;

    assert_eq!(events.complete.lock_ignore_poison().len(), 1);
    assert_eq!(copied(&rig).await, ITEMS);
    assert_eq!(done_count(&events), ITEMS);
}
