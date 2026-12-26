//! Undoing a run's trash or set-aside part after the run removed the emptied folders.
//! The folder removal isn't journaled (DETAILS § "Synchronize"), so the undo meets a
//! parent that no longer exists and has to put it back before the files.

use cmdr_fs::testing::wait_until_async;
use cmdr_operation_log::types::Initiator;

use super::SyncSide::{Left, Right};
use super::staged_volume_test_support::StagedVolume;
use super::test_support::{Rig, WAIT, in_replacement, settled};
use super::{SyncDeleteHow, SyncStarted, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::target_binding::TargetExpectation;
use cmdr_operation_log::types::OperationId;
use std::sync::Arc;

/// A mirror that sets a folder's files aside and then removes the emptied folder: undoing
/// the set-aside part recreates the folder and puts every file back in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_set_aside_recreates_the_folder_the_run_removed() {
    let rig = Rig::mem_mem().await;
    rig.file(Right, "old/a.txt", b"a").await;
    rig.file(Right, "old/sub/b.txt", b"b").await;
    let aside = SyncDeleteHow::MoveAside {
        folder_rel_path: ".cmdr-sync/deleted/2026-12-05 120000".into(),
    };
    let steps = vec![
        rig.delete(Right, "old", aside.clone()).await,
        rig.delete(Right, "old/sub", aside.clone()).await,
        rig.delete(Right, "old/a.txt", aside.clone()).await,
        rig.delete(Right, "old/sub/b.txt", aside).await,
    ];
    let (_, started) = rig.run(steps).await;
    assert!(
        TargetExpectation::read(&*rig.right, &rig.path(Right, "old"))
            .await
            .is_ok_and(|live| live == TargetExpectation::Absent),
        "the run removed the emptied folder"
    );

    flushed(&rig);
    let events = Arc::new(CollectorEventSink::new());
    let undo = rig
        .engine
        .undo_operations(&ids(&started), Initiator::User, Arc::clone(&events) as _)
        .await;

    assert_eq!((undo.restored, undo.skipped), (2, 0), "{undo:?}");
    assert_eq!(rig.read(Right, "old/a.txt").await.as_deref(), Some(&b"a"[..]));
    assert_eq!(rig.read(Right, "old/sub/b.txt").await.as_deref(), Some(&b"b"[..]));
}

/// A plain copy opens the copy part before a replacement's old entry goes aside, and the replacing
/// copy then joins that part. However long lies between the two, undoing the run takes its copies
/// away first: the old folder can't come back while the new file stands at its name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_copy_before_a_replacement_leaves_the_undo_in_order() {
    let mut rig = Rig::mem_mem().await;
    rig.file(Left, "plain.txt", b"plain").await;
    rig.file(Left, "x", b"new").await;
    rig.file(Right, "x/old.txt", b"old").await;
    let aside = SyncDeleteHow::MoveAside {
        folder_rel_path: ".cmdr-sync/deleted/2026-12-05 120000".into(),
    };
    let mut replacing = rig.copy(Left, "x", false).await;
    if let SyncStep::Copy { target, .. } = &mut replacing {
        // What the plan says of a place its own delete empties.
        *target = TargetExpectation::Absent;
    }
    let steps = vec![
        in_replacement(rig.delete(Right, "x", aside.clone()).await, "x"),
        in_replacement(rig.delete(Right, "x/old.txt", aside).await, "x"),
        in_replacement(replacing, "x"),
        rig.copy(Left, "plain.txt", false).await,
    ];
    let slow = StagedVolume::over(Arc::clone(&rig.left)).holding_open(rig.path(Left, "plain.txt"), 1);
    let slow = Arc::new(slow);
    rig.left = Arc::clone(&slow) as _;
    rig.engine.volumes().register("left", Arc::clone(&rig.left));
    let (events, started) = rig.start(steps).await;
    slow.reached().await;
    // The journal's clock is whole seconds: past the next tick, the two parts open apart on it.
    let opened = crate::journal::now_secs();
    wait_until_async(WAIT, "the journal's clock to tick", || {
        crate::journal::now_secs() > opened
    })
    .await;
    slow.release();
    settled(&events).await;
    assert_eq!(rig.read(Right, "x").await.as_deref(), Some(&b"new"[..]), "replaced");

    flushed(&rig);
    let undoing = Arc::new(CollectorEventSink::new());
    let undo = rig
        .engine
        .undo_operations(&ids(&started), Initiator::User, undoing as _)
        .await;

    assert_eq!((undo.restored, undo.skipped), (3, 0), "{undo:?}");
    assert_eq!(rig.read(Right, "x/old.txt").await.as_deref(), Some(&b"old"[..]));
    assert_eq!(rig.read(Right, "plain.txt").await, None);
}

/// [`undoing_a_set_aside_recreates_the_folder_the_run_removed`] through the OS trash on the local disk (macOS only: the test holds
/// `TrashCleanup` over what it trashes).
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_trash_recreates_the_folder_the_run_removed() {
    let rig = Rig::local_mem().await;
    rig.file(Left, "old/a.txt", b"a").await;
    let native = rig.native(Left, "old/a.txt");
    let _cleanup = crate::testing::TrashCleanup::of(&[&native]);
    if !rig.left.has_trash() {
        return;
    }
    let steps = vec![
        rig.delete(Left, "old", SyncDeleteHow::Trash).await,
        rig.delete(Left, "old/a.txt", SyncDeleteHow::Trash).await,
    ];
    let (_, started) = rig.run(steps).await;
    assert!(!rig.native(Left, "old").exists(), "the run removed the emptied folder");

    flushed(&rig);
    let events = Arc::new(CollectorEventSink::new());
    let undo = rig
        .engine
        .undo_operations(&ids(&started), Initiator::User, Arc::clone(&events) as _)
        .await;

    assert_eq!((undo.restored, undo.skipped), (1, 0), "{undo:?}");
    assert_eq!(std::fs::read(&native).ok().as_deref(), Some(&b"a"[..]));
}

fn ids(started: &SyncStarted) -> Vec<OperationId> {
    started
        .part_operation_ids
        .iter()
        .map(|id| OperationId::from_wire(id.as_str()))
        .collect()
}

/// The journal's writer is a thread of its own: an undo reads rows it has written out.
fn flushed(rig: &Rig) {
    rig.log.writer().flush_blocking().expect("the journal flushes");
}
