//! What a person sees while a store that renames no folder moves a replaced one aside and back,
//! file by file (#2350): thousands of files take minutes, so silence reads as a hang.

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;

use super::replacement_test_support::{Shape, Swap, WORLDS, World, full};
use super::test_support::settled;
use crate::event_sinks::CollectorEventSink;
use crate::types::{WriteOperationPhase, WriteProgressEvent};

/// The frames of `phase`, in order.
fn frames(events: &CollectorEventSink, phase: WriteOperationPhase) -> Vec<WriteProgressEvent> {
    let progress = events.progress.lock_ignore_poison();
    progress.iter().filter(|frame| frame.phase == phase).cloned().collect()
}

/// After a Cancel, each file that goes back is counted. Where the folder moves in one call there's
/// nothing to count, and no other phase flashes by.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bringing_an_old_folder_back_counts_its_files() {
    for world in WORLDS {
        let what = format!("{world:?}");
        let mut swap = Swap::new(world, Shape::FileForAFolder).await;
        let held = swap.hold_the_last_file();
        let (events, started) = swap.rig.start(swap.steps.clone()).await;
        held.reached().await;

        let id = OperationId::from_wire(started.operation_id);
        swap.rig.engine.cancel_write_operation(&id, false);
        held.release();
        settled(&events).await;

        swap.assert_put_back(&what).await;
        let back = frames(&events, WriteOperationPhase::RollingBack);
        let counts: Vec<(usize, usize)> = back.iter().map(|frame| (frame.files_done, frame.files_total)).collect();
        if world == World::ObjectStore {
            assert_eq!(counts, [(0, 2), (1, 2), (2, 2)], "{what}");
            assert!(
                back[1].current_file.is_some() && back[2].current_file.is_some(),
                "{what}"
            );
        } else {
            assert_eq!(counts, [], "{what}");
        }
    }
}

/// The part of an unfinished folder moves out of the way file by file too, and counts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moving_an_unfinished_folder_beside_the_old_file_counts_its_files() {
    let mut swap = Swap::new(World::ObjectStore, Shape::FolderForAFile).await;
    let held = swap.hold_the_last_file();
    let (events, started) = swap.rig.start(swap.steps.clone()).await;
    held.reached().await;

    let id = OperationId::from_wire(started.operation_id);
    swap.rig.engine.cancel_write_operation(&id, false);
    held.release();
    settled(&events).await;

    swap.assert_put_back("an object store").await;
    let back = frames(&events, WriteOperationPhase::RollingBack);
    let counts: Vec<(usize, usize)> = back.iter().map(|frame| (frame.files_done, frame.files_total)).collect();
    assert_eq!(counts, [(0, 1), (1, 1)]);
}

/// On the way aside the run's own numbers stay as they are, since no step of it is done by that,
/// and each file is named as it goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn setting_an_old_folder_aside_names_its_files() {
    let swap = Swap::new(World::ObjectStore, Shape::FileForAFolder).await;

    let (events, _) = swap.rig.run(swap.steps.clone()).await;

    let copying = frames(&events, WriteOperationPhase::Copying);
    for name in ["one.jpg", "two.jpg"] {
        let named = copying.iter().find(|frame| frame.current_file.as_deref() == Some(name));
        let named = named.unwrap_or_else(|| panic!("{name} is never named: {copying:?}"));
        assert_eq!((named.files_done, named.files_total), (0, swap.steps.len()), "{name}");
    }
    assert_eq!(frames(&events, WriteOperationPhase::RollingBack).len(), 0);
}

/// A replacement that ends on a failure doesn't either, while the old entry goes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_that_fails_counts_only_what_landed() {
    let mut swap = Swap::new(World::Server, Shape::FolderForAFile).await;
    swap.stage(swap.to, |staged, swap| staged.failing_write(swap.last_write(), full()));

    let (events, _) = swap.rig.run(swap.steps.clone()).await;

    swap.assert_put_back("a server").await;
    assert_eq!(events.errors.lock_ignore_poison().len(), 1);
    assert_only_part_is_counted(&events);
}

/// The last frame of a run that ended one file short of a folder of two.
fn assert_only_part_is_counted(events: &CollectorEventSink) {
    let copying = frames(events, WriteOperationPhase::Copying);
    let last = copying.last().expect("the run showed its progress");
    let counted: Vec<(usize, u64)> = copying.iter().map(|f| (f.files_done, f.bytes_done)).collect();
    assert!(
        last.files_done <= 1 && last.bytes_done < last.bytes_total,
        "one of the two files had landed at most: {counted:?}"
    );
}

/// Stopping a replacement never makes the bars jump: what was still to copy stays to copy, where
/// the whole folder once counted as done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_replacement_counts_only_what_landed() {
    let mut swap = Swap::new(World::Server, Shape::FolderForAFile).await;
    let held = swap.hold_the_last_file();
    let (events, started) = swap.rig.start(swap.steps.clone()).await;
    held.reached().await;

    let id = OperationId::from_wire(started.operation_id);
    swap.rig.engine.cancel_write_operation(&id, false);
    held.release();
    settled(&events).await;

    swap.assert_put_back("a server").await;
    assert_only_part_is_counted(&events);
}
