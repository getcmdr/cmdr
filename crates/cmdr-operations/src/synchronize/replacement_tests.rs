//! However a run ends, the old entry of a type replacement or its full replacement is there
//! under its name (#2350): on the local disk, a server, and an object store, both ways round.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_operation_log::types::{Initiator, OperationId};

use super::SyncSide::Right;
use super::replacement_test_support::{Shape, Swap, World, full, unreadable};
use super::test_support::{WAIT, settled};
use crate::carry::carry;
use crate::event_sinks::CollectorEventSink;
use crate::in_flight_temps::{self, ItemKind, Ledger, VolumeHome};
use crate::testing::TestOperations;
use crate::transfer::outage_volume_test_support::RenameDrop;
use crate::transfer::volume::{DisplacedDestination, displace_destination_as};
use crate::types::{KeptLeftover, RecoveredOriginal, WriteOperationError};

/// What stopped the run, and what it says it kept under another name.
fn stopped_by(events: &CollectorEventSink) -> (WriteOperationError, Vec<RecoveredOriginal>) {
    let errors = events.errors.lock_ignore_poison();
    assert_eq!(errors.len(), 1, "one terminal event, and it says what stopped the run");
    match errors[0].error.clone() {
        WriteOperationError::OriginalsKeptAside { cause, recovered } => (*cause, recovered),
        error => (error, Vec::new()),
    }
}

/// One test per place and shape for each ending, so a red run names every one that loses the entry.
macro_rules! cells {
    ($($ending:ident in $($place:ident $world:ident),+;)+) => { $(
        mod $ending { $(
            mod $place {
                use crate::synchronize::replacement_test_support::{Shape, World};

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_folder_for_a_file() {
                    super::super::$ending(World::$world, Shape::FolderForAFile).await;
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_file_for_a_folder() {
                    super::super::$ending(World::$world, Shape::FileForAFolder).await;
                }
            }
        )+ }
    )+ };
}

cells! {
    a_finished_replacement_leaves_nothing_extra_behind in local Local, server Server, object_store ObjectStore;
    a_cancel_brings_the_old_entry_back in local Local, server Server, object_store ObjectStore;
    a_full_disk_brings_the_old_entry_back in local Local, server Server, object_store ObjectStore;
    a_retry_after_a_full_disk_finishes in local Local, server Server, object_store ObjectStore;
    an_unreadable_later_file_brings_the_old_entry_back in local Local, server Server, object_store ObjectStore;
    a_server_that_drops_brings_the_old_entry_back_with_it in server Server, object_store ObjectStore;
    a_restart_after_a_finished_replacement_keeps_it in local Local, server Server, object_store ObjectStore;
    a_restart_after_a_quit_brings_the_old_entry_back in local Local, server Server, object_store ObjectStore;
}

/// A finished replacement leaves the new entry, and nothing beside it.
async fn a_finished_replacement_leaves_nothing_extra_behind(world: World, shape: Shape) {
    let what = format!("{world:?}, {shape:?}");
    let swap = Swap::new(world, shape).await;

    let (events, _) = swap.rig.run(swap.steps.clone()).await;

    let complete = events.complete.lock_ignore_poison().clone();
    assert_eq!(complete.len(), 1, "{what}");
    assert_eq!(complete[0].kept_aside, [], "{what}");
    assert_eq!(complete[0].files_skipped, 0, "{what}");
    swap.assert_new_is_there(&what).await;
    assert_eq!(swap.names().await, ["photos"], "{what}");
}

/// A cancel while the replacement is on its way: the old entry comes back.
async fn a_cancel_brings_the_old_entry_back(world: World, shape: Shape) {
    let what = format!("{world:?}, {shape:?}");
    let mut swap = Swap::new(world, shape).await;
    let held = swap.hold_the_last_file();
    let (events, started) = swap.rig.start(swap.steps.clone()).await;
    held.reached().await;

    let id = OperationId::from_wire(started.operation_id);
    swap.rig.engine.cancel_write_operation(&id, false);
    held.release();
    settled(&events).await;

    let cancelled = events.cancelled.lock_ignore_poison().clone();
    assert_eq!(cancelled.len(), 1, "{what}");
    assert_eq!(cancelled[0].rollback.recovered, swap.unfinished(), "{what}");
    swap.assert_put_back(&what).await;
}

/// A disk that fills up at the replacement's last file: the old entry comes back.
async fn a_full_disk_brings_the_old_entry_back(world: World, shape: Shape) {
    let what = format!("{world:?}, {shape:?}");
    let mut swap = Swap::new(world, shape).await;
    swap.stage(swap.to, |staged, swap| staged.failing_write(swap.last_write(), full()));

    let (events, _) = swap.rig.run(swap.steps.clone()).await;

    let (cause, kept) = stopped_by(&events);
    assert_eq!(kept, swap.unfinished(), "{what}");
    assert!(
        matches!(cause, WriteOperationError::DestinationFull { .. }),
        "{what}: {cause:?}"
    );
    swap.assert_put_back(&what).await;
}

/// Retry runs the same plan again, against an old entry that's back as it was: this time it's
/// replaced.
async fn a_retry_after_a_full_disk_finishes(world: World, shape: Shape) {
    let what = format!("{world:?}, {shape:?}");
    let mut swap = Swap::new(world, shape).await;
    swap.stage(swap.to, |staged, swap| staged.failing_write(swap.last_write(), full()));
    swap.rig.run(swap.steps.clone()).await;

    let (events, _) = swap.rig.run(swap.steps.clone()).await;

    assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{what}");
    swap.assert_new_is_there(&what).await;
}

/// A file that can't be read, found out about only at its own copy: the old entry comes back.
async fn an_unreadable_later_file_brings_the_old_entry_back(world: World, shape: Shape) {
    let what = format!("{world:?}, {shape:?}");
    let mut swap = Swap::new(world, shape).await;
    swap.stage(swap.from, |staged, swap| {
        let (rel, nth) = swap.last_file();
        let path = swap.rig.path(swap.from, rel);
        let refusal = unreadable(&path);
        staged.failing_open(path, nth, refusal)
    });

    let (events, _) = swap.rig.run(swap.steps.clone()).await;

    let (cause, kept) = stopped_by(&events);
    assert_eq!(kept, swap.unfinished(), "{what}");
    assert!(
        matches!(cause, WriteOperationError::PermissionDenied { .. }),
        "{what}: {cause:?}"
    );
    swap.assert_put_back(&what).await;
}

/// The server drops under the replacement's last file and the person stops waiting: once it's
/// back, so is the old entry.
async fn a_server_that_drops_brings_the_old_entry_back_with_it(world: World, shape: Shape) {
    let what = format!("{world:?}, {shape:?}");
    let swap = Swap::new(world, shape).await;
    let server = Arc::clone(swap.server.as_ref().expect("a server"));
    // The sweep that a returning server gets is the ledger's, which a launch arms.
    let data_dir = TestDir::new("synchronize_swap_dropped");
    let _ = swap
        .rig
        .engine
        .stores()
        .ledger()
        .launch_in(&data_dir, &swap.rig.engine)
        .wait();
    server.drop_at_write(swap.last_write() - 1);
    let (events, started) = swap.rig.start(swap.steps.clone()).await;
    wait_until_async(WAIT, "the run to wait for the server", || {
        server.reconnect_attempts() > 0
    })
    .await;

    let id = OperationId::from_wire(started.operation_id);
    swap.rig.engine.cancel_write_operation(&id, false);
    settled(&events).await;
    server.become_reachable();
    server.reconnected_elsewhere();
    swap.rig.engine.volumes().reconnected("right");
    wait_until_async(WAIT, "the sweep to settle what waited for the server", || {
        swap.rig.engine.stores().ledger().live_paths().is_empty()
    })
    .await;

    swap.assert_put_back(&what).await;
}

/// A quit (or a crash) under the replacement's last file: the next launch brings the old entry
/// back.
async fn a_restart_after_a_quit_brings_the_old_entry_back(world: World, shape: Shape) {
    let what = format!("{world:?}, {shape:?}");
    let mut swap = Swap::new(world, shape).await;
    let data_dir = TestDir::new("synchronize_swap_quit");
    let first_run = swap.rig.engine.stores().ledger().clone();
    let _ = first_run.launch_in(&data_dir, &swap.rig.engine).wait();
    let held = swap.hold_the_last_file();
    let (_events, _) = swap.rig.start(swap.steps.clone()).await;
    held.reached().await;

    // The process dies here: the run never gets to say another word.
    first_run.die();
    let next = relaunch(&swap, &data_dir);

    swap.assert_put_back(&what).await;
    // And it says so: a folder that landed in part has a new name.
    let notices = next.events().leftovers_kept.lock_ignore_poison().clone();
    let kept: Vec<KeptLeftover> = notices.into_iter().map(|notice| notice.kept).collect();
    let undone = KeptLeftover::ReplacementUndone {
        name: "photos".into(),
        kept_name: "photos (unfinished)".into(),
    };
    let said = if shape == Shape::FolderForAFile {
        vec![undone]
    } else {
        vec![]
    };
    assert_eq!(kept, said, "{what}");
}

/// A quit once the replacement is complete, while the old entry is on its way out: the next
/// launch leaves the replacement where it is, and keeps what's left of the old one beside it.
async fn a_restart_after_a_finished_replacement_keeps_it(world: World, shape: Shape) {
    let what = format!("{world:?}, {shape:?}");
    let mut swap = Swap::new(world, shape).await;
    let data_dir = TestDir::new("synchronize_swap_finished_quit");
    let first_run = swap.rig.engine.stores().ledger().clone();
    let _ = first_run.launch_in(&data_dir, &swap.rig.engine).wait();
    // The delete that takes the old entry's last file, by the name it has while it's aside.
    let events = Arc::new(CollectorEventSink::new());
    let held = match shape {
        Shape::FolderForAFile => None,
        Shape::FileForAFolder => Some(swap.stage(swap.to, |staged, _| staged.holding_delete_of("two.jpg"))),
    };
    let Some(held) = held else {
        // A set-aside file wears a name nobody can arm ahead, so its record alone stands in for
        // the run: the kind it has once the replacement is complete.
        return a_finished_folder_is_never_taken_apart(world, &swap, &what).await;
    };
    let run = swap.rig.plan(swap.steps.clone());
    let sink = Arc::clone(&events);
    let started = swap.rig.engine.start_sync(sink, run, Initiator::User).await;
    started.expect("the run starts");
    held.reached().await;

    first_run.die();
    relaunch(&swap, &data_dir);

    swap.assert_new_is_there(&what).await;
    assert_eq!(swap.names().await, ["photos", "photos (recovered)"], "{what}");
    swap.assert_reads("photos (recovered)/deep/two.jpg", b"old two", &what)
        .await;
}

/// Both records a crash can leave between the kind change's two lines: the later one decides, so
/// the complete folder stays, and the file it replaced is kept beside it.
async fn a_finished_folder_is_never_taken_apart(world: World, swap: &Swap, what: &str) {
    let data_dir = TestDir::new("synchronize_swap_two_records");
    let engine = TestOperations::new();
    let ledger = Ledger::recording_in(&data_dir);
    let volume = swap.rig.volume(swap.to);
    let place = swap.rig.path(swap.to, "photos");
    let id = match world {
        World::Local => swap.rig.left_id,
        _ => swap.rig.right_id,
    };
    let state = engine
        .new_operation_state(std::time::Duration::ZERO)
        .with_journal_volumes(id.into(), id.into())
        .with_in_flight_ledger(ledger.clone());
    let state = Arc::new(state);
    let held = |destination| ItemKind::HeldForFolder { destination };
    let old = displace_destination_as(&state, volume, &place, false, held).await;
    let old = old.expect("set aside").expect("it was there");
    let done = ItemKind::VolumeAside {
        destination: place.clone(),
    };
    let _ = in_flight_temps::track_in(&state, VolumeHome::new(id), done, old.aside_app()).await;
    for (rel, bytes) in [("photos/a.jpg", b"new a"), ("photos/deep/b.jpg", b"new b")] {
        swap.rig.file(swap.to, rel, bytes).await;
    }

    ledger.die();
    relaunch(swap, &data_dir);

    swap.assert_new_is_there(what).await;
    assert_eq!(swap.names().await, ["photos", "photos (recovered)"], "{what}");
    swap.assert_reads("photos (recovered)", b"the old file", what).await;
}

/// An object store moves a folder aside file by file. A quit halfway leaves files at both names,
/// and the next launch gathers them under the folder's own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_gathers_a_folder_that_was_half_set_aside() {
    let swap = Swap::new(World::ObjectStore, Shape::FileForAFolder).await;
    let data_dir = TestDir::new("synchronize_swap_half_aside");
    let engine = TestOperations::new();
    let ledger = Ledger::recording_in(&data_dir);
    let id = swap.rig.right_id;
    let state = engine
        .new_operation_state(std::time::Duration::ZERO)
        .with_journal_volumes(id.into(), id.into())
        .with_in_flight_ledger(ledger.clone());
    let place = swap.rig.path(swap.to, "photos");
    let kind = ItemKind::VolumeAside {
        destination: place.clone(),
    };
    let old = DisplacedDestination::recorded(&Arc::new(state), &place, true, kind).await;
    let asked = AtomicUsize::new(0);
    let after_one = || asked.fetch_add(1, Ordering::SeqCst) >= 1;
    let stopped = carry(&**swap.rig.volume(swap.to), &place, old.aside_app(), &after_one).await;
    assert!(stopped.is_err(), "{stopped:?}");
    assert_eq!(swap.names().await.len(), 2, "it's at both names");

    ledger.die();
    relaunch(&swap, &data_dir);

    swap.assert_put_back("half set aside").await;
}

/// The server drops as the old entry goes aside, whether or not it got to move it. Back again, the
/// run finds out which and finishes. Stopped meanwhile, the old entry is under its name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_drops_at_the_set_aside_loses_nothing() {
    for shape in [Shape::FolderForAFile, Shape::FileForAFolder] {
        for side in [RenameDrop::BeforeTheServerSeesIt, RenameDrop::AfterTheServerPerformsIt] {
            for comes_back in [true, false] {
                let what = format!("{shape:?}, {side:?}, comes back: {comes_back}");
                let swap = Swap::new(World::Server, shape).await;
                let server = Arc::clone(swap.server.as_ref().expect("a server"));
                let data_dir = TestDir::new("synchronize_swap_dropped_aside");
                let ledger = swap.rig.engine.stores().ledger();
                let _ = ledger.launch_in(&data_dir, &swap.rig.engine).wait();
                server.drop_at_rename_of(&swap.rig.native(swap.to, "photos"), side);
                let (events, started) = swap.rig.start(swap.steps.clone()).await;
                wait_until_async(WAIT, "the run to wait for the server", || {
                    server.reconnect_attempts() > 0
                })
                .await;

                if !comes_back {
                    let id = OperationId::from_wire(started.operation_id);
                    swap.rig.engine.cancel_write_operation(&id, false);
                    settled(&events).await;
                }
                server.become_reachable();
                server.reconnected_elsewhere();
                swap.rig.engine.volumes().reconnected("right");
                settled(&events).await;
                wait_until_async(WAIT, "every record to settle", || ledger.live_paths().is_empty()).await;

                if comes_back {
                    assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{what}");
                    swap.assert_new_is_there(&what).await;
                } else {
                    swap.assert_old_is_there(&what).await;
                }
                assert_eq!(swap.names().await, ["photos"], "{what}");
            }
        }
    }
}

/// The next launch, on the same two volumes, its sweep done.
fn relaunch(swap: &Swap, data_dir: &TestDir) -> TestOperations {
    let next = TestOperations::new();
    next.volumes().register(swap.rig.left_id, Arc::clone(&swap.rig.left));
    next.volumes().register(swap.rig.right_id, Arc::clone(&swap.rig.right));
    let _ = Ledger::for_test().launch_in(data_dir, &next).wait();
    next
}

/// A replaced entry on the right of a run is the side a server or an object store is on, so
/// the cells above cover what they say.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_replaced_entry_is_where_the_world_says() {
    for (world, local) in [
        (World::Local, true),
        (World::Server, false),
        (World::ObjectStore, false),
    ] {
        let swap = Swap::new(world, Shape::FolderForAFile).await;
        assert_eq!(swap.rig.volume(swap.to).local_path().is_some(), local, "{world:?}");
        assert_eq!(swap.to == Right, !local, "{world:?}");
        assert_eq!(
            swap.rig.volume(swap.to).renames_can_copy(),
            world == World::ObjectStore,
            "{world:?}"
        );
    }
}
