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

/// A held op with a footprint of its own, on `lane`.
fn hold_touching(engine: &TestOperations, label: &str, footprint: Footprint) -> Held {
    let id = OperationId::from_wire(label);
    let (started_tx, started) = oneshot::channel();
    let (release, release_rx) = oneshot::channel();
    let mut touching = descriptor(&id, vec!["lane"]);
    touching.footprint = footprint;
    engine.manager().spawn_managed(
        touching,
        engine.new_state(),
        gated_deferred(id.clone(), started_tx, release_rx),
    );
    Held { id, started, release }
}

fn copy_of(source: &str, into: &str) -> Footprint {
    Footprint::transfer(vec![source.to_string()], false, into.to_string())
}

/// The first of several copies into `/dst`, running, and one more waiting behind it.
async fn copies_into_one_folder(engine: &TestOperations, waiting: &[(&str, &str)]) -> (Held, Vec<Held>) {
    let mut running = hold_touching(engine, "running", copy_of("/s/big", "/dst"));
    runs(&mut running).await;
    let waiting = waiting
        .iter()
        .map(|(label, source)| hold_touching(engine, label, copy_of(source, "/dst")))
        .collect();
    (running, waiting)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_op_that_lands_the_same_name_as_one_ahead_asks_first() {
    let engine = TestOperations::new();
    let (running, mut queued) = copies_into_one_folder(&engine, &[("small", "/s/small"), ("big", "/t/big")]).await;

    assert_eq!(start(&engine, &queued[1]), StartNowOutcome::SharesFiles);
    assert_eq!(status(&engine, &queued[1]), Some(LifecycleStatus::Queued));
    assert_eq!(start(&engine, &queued[0]), StartNowOutcome::Started, "another name");
    runs(&mut queued[0]).await;
    assert_eq!(
        engine.manager().start_queued_now(&queued[1].id, true),
        StartNowOutcome::Started,
        "a person said yes"
    );
    runs(&mut queued[1]).await;
    finish(&engine, running, queued);
}

/// What waits BEHIND it can't care: it starts after this one either way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_op_waiting_behind_asks_nothing() {
    let engine = TestOperations::new();
    let (running, mut queued) = copies_into_one_folder(&engine, &[("first", "/s/a"), ("second", "/t/a")]).await;
    assert_eq!(start(&engine, &queued[0]), StartNowOutcome::Started);
    runs(&mut queued[0]).await;
    assert_eq!(
        start(&engine, &queued[1]),
        StartNowOutcome::SharesFiles,
        "now it runs ahead"
    );
    finish(&engine, running, queued);
}

/// ❗ The line can change while the paths are compared, and an agent has nobody to ask.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_moves_ahead_during_the_comparison_is_compared_too() {
    let engine = TestOperations::new();
    let (running, queued) = copies_into_one_folder(&engine, &[("asked", "/s/a"), ("behind", "/t/a")]).await;
    let mgr = engine.manager();

    let outcome = mgr.start_queued_now_between(&queued[0].id, false, || {
        mgr.move_queued(&queued[1].id, QueueMoveDirection::Earlier);
    });

    assert_eq!(outcome, StartNowOutcome::SharesFiles);
    assert_eq!(status(&engine, &queued[0]), Some(LifecycleStatus::Queued));
    finish(&engine, running, queued);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_starts_from_behind_during_the_comparison_is_compared_too() {
    let engine = TestOperations::new();
    let (running, mut queued) = copies_into_one_folder(&engine, &[("asked", "/s/a"), ("behind", "/t/a")]).await;
    let mgr = engine.manager();

    let outcome = mgr.start_queued_now_between(&queued[0].id, false, || {
        mgr.start_queued_now(&queued[1].id, true);
    });

    assert_eq!(outcome, StartNowOutcome::SharesFiles);
    runs(&mut queued[1]).await;
    finish(&engine, running, queued);
}

/// A compress whose person settled for a zip makes another file than it joined the line with.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_settles_for_another_file_during_the_comparison_is_compared_again() {
    let engine = TestOperations::new();
    let packs = |to: &str| Footprint::making(vec!["/s/x".to_string()], false, to.to_string());
    let mut running = hold_touching(&engine, "packs", packs("/dst/x.7z"));
    runs(&mut running).await;
    let queued = vec![hold_touching(&engine, "asked", copy_of("/t/x.zip", "/dst"))];
    let mgr = engine.manager();

    let outcome = mgr.start_queued_now_between(&queued[0].id, false, || {
        mgr.now_goes_to(
            &running.id,
            "/dst/x.zip".into(),
            "/dst/x.zip".into(),
            "/dst/x.zip".into(),
        );
    });

    assert_eq!(outcome, StartNowOutcome::SharesFiles);
    finish(&engine, running, queued);
}

fn edit_of(archive: &str) -> Footprint {
    Footprint::editing(archive.to_string())
}

/// ❗ Two edits of one archive landing at the same instant could lose one, so even a person's
/// yes doesn't start the second while the first runs, or is paused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_that_rewrite_one_archive_never_run_side_by_side() {
    let engine = TestOperations::new();
    let mgr = engine.manager();
    let mut running = hold_touching(&engine, "running", edit_of("/z/a.zip"));
    runs(&mut running).await;
    let mut second = hold_touching(&engine, "second", edit_of("/z/a.zip"));
    let mut other = hold_touching(&engine, "other", edit_of("/z/b.zip"));

    for confirmed in [false, true] {
        assert_eq!(
            mgr.start_queued_now(&second.id, confirmed),
            StartNowOutcome::SameArchive
        );
    }
    mgr.set_paused(&running.id, true);
    assert_eq!(mgr.start_queued_now(&second.id, true), StartNowOutcome::SameArchive);
    assert_eq!(status(&engine, &second), Some(LifecycleStatus::Queued));
    assert_eq!(start(&engine, &other), StartNowOutcome::Started, "another archive");
    runs(&mut other).await;

    settle(&engine, running).await;
    assert_eq!(mgr.start_queued_now(&second.id, true), StartNowOutcome::Started);
    runs(&mut second).await;
    finish(&engine, second, vec![other]);
}

/// While the one ahead only waits, nothing rewrites the archive yet: that's a question about
/// their order, and the one ahead then keeps waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_archive_with_an_op_that_still_waits_is_a_question_of_order() {
    let engine = TestOperations::new();
    let mgr = engine.manager();
    let (running, mut queued) = line(&engine, 0).await;
    queued.push(hold_touching(&engine, "first", edit_of("/z/a.zip")));
    queued.push(hold_touching(&engine, "second", edit_of("/z/a.zip")));

    assert_eq!(start(&engine, &queued[1]), StartNowOutcome::SharesFiles);
    assert_eq!(mgr.start_queued_now(&queued[1].id, true), StartNowOutcome::Started);
    runs(&mut queued[1]).await;
    assert_eq!(mgr.start_queued_now(&queued[0].id, true), StartNowOutcome::SameArchive);
    finish(&engine, running, queued);
}

/// ❗ Asked under the lock that starts it: the other one starts during the comparison.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_that_starts_on_the_archive_during_the_comparison_keeps_it_waiting() {
    let engine = TestOperations::new();
    let mgr = engine.manager();
    let mut running = hold_touching(&engine, "running", copy_of("/s/big", "/dst"));
    runs(&mut running).await;
    let mut queued = vec![
        hold_touching(&engine, "asked", edit_of("/z/a.zip")),
        hold_touching(&engine, "behind", edit_of("/z/a.zip")),
    ];

    let outcome = mgr.start_queued_now_between(&queued[0].id, false, || {
        mgr.start_queued_now(&queued[1].id, true);
    });

    assert_eq!(outcome, StartNowOutcome::SameArchive);
    runs(&mut queued[1]).await;
    finish(&engine, running, queued);
}

/// ❗ Two confirmed at the same moment: one starts, the other hears why it doesn't.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_edits_of_one_archive_confirmed_at_once_start_one() {
    for _ in 0..50 {
        let engine = TestOperations::new();
        let (running, mut queued) = line(&engine, 0).await;
        queued.push(hold_touching(&engine, "one", edit_of("/z/a.zip")));
        queued.push(hold_touching(&engine, "two", edit_of("/z/a.zip")));
        let outcomes = std::thread::scope(|scope| {
            let both =
                [&queued[0].id, &queued[1].id].map(|id| scope.spawn(|| engine.manager().start_queued_now(id, true)));
            both.map(|press| press.join().expect("no panic"))
        });
        assert!(
            outcomes.contains(&StartNowOutcome::Started) && outcomes.contains(&StartNowOutcome::SameArchive),
            "{outcomes:?}"
        );
        finish(&engine, running, queued);
    }
}

/// Only an undo's journal rows know what it touches, so it asks, and so does what starts beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_asks_first_and_so_does_what_would_start_beside_one() {
    let engine = TestOperations::new();
    let mut running = hold_touching(&engine, "running", copy_of("/s/big", "/dst"));
    runs(&mut running).await;
    let mut queued = vec![
        hold_touching(&engine, "undo", Footprint::unknown()),
        hold_touching(&engine, "copy", copy_of("/s/small", "/other")),
    ];
    assert_eq!(start(&engine, &queued[0]), StartNowOutcome::MayShareFiles);
    assert_eq!(start(&engine, &queued[1]), StartNowOutcome::MayShareFiles);
    assert_eq!(
        engine.manager().start_queued_now(&queued[0].id, true),
        StartNowOutcome::Started
    );
    runs(&mut queued[0]).await;
    finish(&engine, running, queued);
}

/// ❗ Pressed twice at once, it starts once and takes one place on its lane.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pressed_twice_at_once_it_starts_once() {
    for _ in 0..50 {
        let engine = TestOperations::new();
        let (running, mut queued) = line(&engine, 1).await;
        let id = queued[0].id.clone();
        let outcomes = std::thread::scope(|scope| {
            let press = || engine.manager().start_queued_now(&id, false);
            let both = [scope.spawn(press), scope.spawn(press)];
            both.map(|press| press.join().expect("no panic"))
        });
        assert!(outcomes.contains(&StartNowOutcome::Started) && outcomes.contains(&StartNowOutcome::NotQueued));
        runs(&mut queued[0]).await;
        assert_eq!(engine.manager().lane_use_snapshot().get("lane"), Some(&2));
        settle(&engine, queued.remove(0)).await;
        settle(&engine, running).await;
        assert!(engine.manager().lane_use_snapshot().is_empty());
    }
}

/// A started op that panics gives back its own place alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_op_that_panics_gives_back_one_place() {
    let engine = TestOperations::new();
    let (running, queued) = line(&engine, 0).await;
    let id = OperationId::from_wire("panics");
    let op = id.clone();
    engine.manager().spawn_managed(
        descriptor(&id, vec!["lane"]),
        engine.new_state(),
        Box::new(move |ops: crate::Operations| {
            Box::pin(async move {
                let _guard = ManagedTaskGuard::new(ops.manager(), op);
                panic!("a panic the guard cleans up after");
            })
        }),
    );
    assert_eq!(engine.manager().start_queued_now(&id, false), StartNowOutcome::Started);
    let mgr = engine.manager();
    wait_until_async(WAIT, "the panicked op leaves the list", || {
        mgr.lifecycle_status(&id).is_none()
    })
    .await;
    assert_eq!(
        mgr.lane_use_snapshot().get("lane"),
        Some(&1),
        "the first one still holds it"
    );
    finish(&engine, running, queued);
}

/// ❗ An eject that begins while it starts sends it back in line. It held its lane for that
/// moment, so a pass that ran right then passed over the next in line, which nobody else wakes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sent_back_by_an_eject_it_lets_the_next_in_line_start() {
    let engine = Arc::new(TestOperations::new());
    let (running, mut queued) = line(&engine, 0).await;
    let stick = test_volume_id("vol-stick");
    let id = OperationId::from_wire("on-the-stick");
    let (started_tx, started) = oneshot::channel();
    let (release, release_rx) = oneshot::channel();
    let mut on_stick = descriptor(&id, vec!["lane"]);
    on_stick.volume_ids = vec![stick];
    engine.manager().spawn_managed(
        on_stick,
        engine.new_state(),
        gated_deferred(id.clone(), started_tx, release_rx),
    );
    let held = Held { id, started, release };
    let mut next = hold(&engine, "next", vec!["lane"]);

    // The first question comes before it's marked busy, the second after: the eject begins,
    // and the first op ends, between the two.
    let asked = std::sync::atomic::AtomicUsize::new(0);
    let (manager, first) = (Arc::downgrade(engine.manager()), running.id.clone());
    engine.volumes().answer_ejects_with(move |_| {
        let at = asked.fetch_add(1, Ordering::SeqCst);
        if at == 1 {
            manager.upgrade().expect("the engine lives").on_settled(&first);
        }
        at > 0
    });

    assert_eq!(start(&engine, &held), StartNowOutcome::DriveEjecting);
    assert_eq!(status(&engine, &held), Some(LifecycleStatus::Queued));
    runs(&mut next).await;
    assert_eq!(engine.manager().lane_use_snapshot().get("lane"), Some(&1));
    queued.push(held);
    let _ = next.release.send(());
    finish(&engine, running, queued);
}
