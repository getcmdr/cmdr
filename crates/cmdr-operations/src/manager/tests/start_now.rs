//! "Start now": a waiting operation starts beside whatever holds its lanes, and
//! the lanes stay with their holders by the ordinary rules afterwards.

use super::reorder::{Held, finish, hold, line, order_of};
use super::*;

fn status(engine: &TestOperations, held: &Held) -> Option<LifecycleStatus> {
    engine.manager().lifecycle_status(&held.id)
}

fn start(engine: &TestOperations, held: &Held) -> StartNowOutcome {
    engine.manager().start_queued_now(&held.id, false)
}

/// Waits until `held`'s deferred start ran.
async fn runs(held: &mut Held) {
    tokio::time::timeout(WAIT, &mut held.started)
        .await
        .expect("the operation starts")
        .expect("started signal");
}

/// Lets `held` settle, and waits for the admission pass its settle runs, which
/// walked the whole line.
async fn settle(engine: &TestOperations, held: Held) {
    let mgr = engine.manager();
    let passes = mgr.admission_pass_count();
    let _ = held.release.send(());
    wait_until_async(WAIT, "it settles and its admission pass completes", || {
        mgr.lifecycle_status(&held.id).is_none() && mgr.admission_pass_count() > passes
    })
    .await;
}

/// ❗ The trap: the started one gives back only its own place on the lane, so the
/// next in line still waits for the one that held the lane all along.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_third_op_does_not_start_when_the_one_started_now_ends() {
    let engine = TestOperations::new();
    let (running, mut queued) = line(&engine, 2).await;
    let mut third = queued.pop().expect("two queued");
    let mut second = queued.pop().expect("two queued");

    assert_eq!(start(&engine, &second), StartNowOutcome::Started);
    runs(&mut second).await;
    settle(&engine, second).await;

    assert_eq!(status(&engine, &running), Some(LifecycleStatus::Running));
    assert_eq!(
        status(&engine, &third),
        Some(LifecycleStatus::Queued),
        "the first one still holds the lane"
    );

    settle(&engine, running).await;
    runs(&mut third).await;
    let _ = third.release.send(());
}

/// The mirror: the first one ends while the started one is still on the lane.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_third_op_waits_for_the_one_started_now_too() {
    let engine = TestOperations::new();
    let (running, mut queued) = line(&engine, 2).await;
    let mut third = queued.pop().expect("two queued");
    let mut second = queued.pop().expect("two queued");
    assert_eq!(start(&engine, &second), StartNowOutcome::Started);
    runs(&mut second).await;

    settle(&engine, running).await;
    assert_eq!(status(&engine, &third), Some(LifecycleStatus::Queued));

    settle(&engine, second).await;
    runs(&mut third).await;
    let _ = third.release.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_starts_beside_a_running_op_and_leaves_the_line_as_it_was() {
    let engine = TestOperations::new();
    let (running, mut queued) = line(&engine, 3).await;
    let before = order_of(engine.manager());
    let emits = engine.manager().emit_count();

    assert_eq!(start(&engine, &queued[1]), StartNowOutcome::Started);

    runs(&mut queued[1]).await;
    assert_eq!(engine.manager().emit_count(), emits + 1, "the windows hear of it once");
    assert_eq!(status(&engine, &running), Some(LifecycleStatus::Running));
    assert_eq!(status(&engine, &queued[1]), Some(LifecycleStatus::Running));
    assert_eq!(status(&engine, &queued[0]), Some(LifecycleStatus::Queued));
    assert_eq!(status(&engine, &queued[2]), Some(LifecycleStatus::Queued));
    assert_eq!(order_of(engine.manager()), before);

    let started = queued.remove(1);
    settle(&engine, started).await;
    finish(&engine, running, queued);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_starts_beside_a_paused_op_which_stays_paused() {
    let engine = TestOperations::new();
    let (running, mut queued) = line(&engine, 1).await;
    assert_eq!(engine.manager().set_paused(&running.id, true), PauseOutcome::Applied);

    assert_eq!(start(&engine, &queued[0]), StartNowOutcome::Started);

    runs(&mut queued[0]).await;
    assert_eq!(status(&engine, &running), Some(LifecycleStatus::Paused));
    let started = queued.remove(0);
    settle(&engine, started).await;
    assert_eq!(status(&engine, &running), Some(LifecycleStatus::Paused));
    finish(&engine, running, queued);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn any_number_of_waiting_ops_start_one_after_the_other() {
    let engine = TestOperations::new();
    let (running, mut queued) = line(&engine, 5).await;

    for held in &mut queued {
        assert_eq!(start(&engine, held), StartNowOutcome::Started);
        runs(held).await;
    }

    assert_eq!(engine.manager().lane_use_snapshot().get("lane"), Some(&6));
    for held in queued {
        settle(&engine, held).await;
    }
    settle(&engine, running).await;
    assert!(
        engine.manager().lane_use_snapshot().is_empty(),
        "every place is given back"
    );
}

/// A started op's free lanes are taken like any other's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_holds_its_other_lanes_too() {
    let engine = TestOperations::new();
    let mut first = hold(&engine, "first", vec!["x"]);
    runs(&mut first).await;
    let mut both = hold(&engine, "both", vec!["x", "y"]);
    assert_eq!(start(&engine, &both), StartNowOutcome::Started);
    runs(&mut both).await;

    let mut on_y = hold(&engine, "on-y", vec!["y"]);
    assert_eq!(status(&engine, &on_y), Some(LifecycleStatus::Queued));

    settle(&engine, both).await;
    runs(&mut on_y).await;
    let _ = on_y.release.send(());
    let _ = first.release.send(());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_waiting_op_starts_now() {
    let engine = TestOperations::new();
    let (running, queued) = line(&engine, 1).await;
    let emits = engine.manager().emit_count();

    assert_eq!(start(&engine, &running), StartNowOutcome::NotQueued);
    assert_eq!(
        engine
            .manager()
            .start_queued_now(&OperationId::from_wire("no-such-op"), true),
        StartNowOutcome::NotQueued
    );
    assert_eq!(engine.manager().emit_count(), emits);
    finish(&engine, running, queued);
}

/// Nothing starts under an eject, however it was asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_keeps_waiting_while_its_drive_is_being_ejected() {
    let engine = TestOperations::new();
    let (running, queued) = line(&engine, 0).await;
    let stick = test_volume_id("vol-stick");
    let id = OperationId::from_wire("on-the-stick");
    let (started_tx, started) = oneshot::channel();
    let (release, release_rx) = oneshot::channel();
    let mut on_stick = descriptor(&id, vec!["lane"]);
    on_stick.volume_ids = vec![stick.clone()];
    engine.manager().spawn_managed(
        on_stick,
        engine.new_state(),
        gated_deferred(id.clone(), started_tx, release_rx),
    );
    let mut held = Held { id, started, release };
    engine.volumes().set_ejecting(&stick, true);

    assert_eq!(start(&engine, &held), StartNowOutcome::DriveEjecting);
    assert_eq!(status(&engine, &held), Some(LifecycleStatus::Queued));

    engine.volumes().set_ejecting(&stick, false);
    assert_eq!(start(&engine, &held), StartNowOutcome::Started);
    runs(&mut held).await;
    let _ = held.release.send(());
    finish(&engine, running, queued);
}
