//! A run that deletes finds out before its first delete whether everything fits, both entries of a
//! type replacement side by side included (#2350). ❗ A run that would fit is never turned away, nor
//! one whose sides can't say.

use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::symlink;
use cmdr_fs::volume::Volume;

use super::SyncSide::{Left, Right};
use super::replacement_test_support::{PLACE, copy_into, unreadable};
use super::staged_volume_test_support::StagedVolume;
use super::test_support::{Rig, in_memory};
use super::{SyncDeleteHow, SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::types::WriteOperationError;

/// A step copying `rel` to the right, of `size` bytes as far as the plan knows.
async fn sized_copy(rig: &Rig, rel: &str, size: u64) -> SyncStep {
    let mut step = copy_into(rig, Left, rel).await;
    if let SyncStep::Copy {
        size_hint, replacement, ..
    } = &mut step
    {
        *size_hint = Some(size);
        *replacement = rel.starts_with(PLACE).then(|| PLACE.to_string());
    }
    step
}

async fn sized_delete(rig: &Rig, rel: &str, size: u64) -> SyncStep {
    sized_delete_on(rig, Right, rel, size).await
}

async fn sized_delete_on(rig: &Rig, side: SyncSide, rel: &str, size: u64) -> SyncStep {
    let mut step = rig.delete(side, rel, SyncDeleteHow::Permanent).await;
    if let SyncStep::Delete {
        size_hint, replacement, ..
    } = &mut step
    {
        *size_hint = Some(size);
        *replacement = rel.starts_with(PLACE).then(|| PLACE.to_string());
    }
    step
}

/// Before the first delete, the run finds out whether everything fits, counting the time when
/// both entries are there and the room the plain deletes make.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_side_too_small_for_both_entries_refuses_before_anything_goes() {
    // Free, the extra file's bytes, the old entry's, the new one's, and whether it fits.
    for (free, extra, old, new, fits) in [
        (1_000, 0, 5_000, 900, true),
        // The old entry's room isn't free while the new one lands.
        (1_000, 0, 5_000, 1_100, false),
        // A plain delete runs first, so what it frees counts.
        (1_000, 200, 5_000, 1_100, true),
        (1_000, 50, 5_000, 1_100, false),
    ] {
        let what = format!("{free} free, {extra} extra, {old} old, {new} new");
        let right = in_memory("Right").with_space_info(1_000_000, free);
        let rig = Rig::with(in_memory("Left"), right).await;
        rig.file(Left, "photos/a.jpg", b"new").await;
        rig.file(Right, PLACE, b"the old file").await;
        rig.file(Right, "extra.txt", b"extra").await;
        let steps = vec![
            sized_delete(&rig, "extra.txt", extra).await,
            sized_delete(&rig, PLACE, old).await,
            sized_copy(&rig, "photos/a.jpg", new).await,
        ];

        let (events, _) = rig.run(steps).await;

        assert_eq!(rig.read(Right, "extra.txt").await.is_none(), fits, "{what}");
        assert_eq!(rig.read(Right, PLACE).await.is_none(), fits, "{what}");
        assert_eq!(rig.read(Right, "photos/a.jpg").await.is_some(), fits, "{what}");
        let errors = events.errors.lock_ignore_poison();
        if fits {
            assert!(errors.is_empty(), "{what}: {errors:?}");
        } else {
            assert!(
                matches!(errors[0].error, WriteOperationError::InsufficientSpace { required, available, .. }
                    if available == free && required == new - extra),
                "{what}: {errors:?}"
            );
        }
    }
}

/// One share of 1,000 free bytes as both sides, or two volumes with room of their own.
async fn rig_with_room(left: u64, right: u64) -> Rig {
    Rig::with(
        in_memory("Left").with_space_info(1_000_000, left),
        in_memory("Right").with_space_info(1_000_000, right),
    )
    .await
}

fn no_errors(events: &CollectorEventSink, what: &str) {
    let errors = events.errors.lock_ignore_poison();
    assert!(errors.is_empty(), "{what}: {errors:?}");
}

/// Two shares of one server are one pool of room, so what a delete on one frees counts on the
/// other. Two drives that only have as much free are told apart by their size.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_a_delete_frees_on_another_share_of_the_same_server_counts() {
    for (right, fits) in [(1_000, true), (999, false)] {
        let what = format!("{right} free on the right");
        let rig = rig_with_room(1_000, right).await;
        rig.file(Left, "old.bin", b"old").await;
        rig.file(Left, "new.bin", b"new").await;
        let steps = vec![
            sized_delete_on(&rig, Left, "old.bin", 5_000).await,
            sized_copy(&rig, "new.bin", 1_500).await,
        ];

        let (events, _) = rig.run(steps).await;

        assert_eq!(rig.read(Right, "new.bin").await.is_some(), fits, "{what}");
        assert_eq!(rig.read(Left, "old.bin").await.is_none(), fits, "{what}");
        assert_eq!(events.errors.lock_ignore_poison().is_empty(), fits, "{what}");
    }
}

/// One volume on both sides is one pool however often it's named.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_volume_on_both_sides_is_one_pool() {
    for (frees, fits) in [(600, true), (400, false)] {
        let what = format!("a delete frees {frees}");
        let mut rig = rig_with_room(1_000, 0).await;
        rig.right = Arc::clone(&rig.left);
        rig.right_id = "left";
        rig.mkdir(Right, "").await;
        rig.file(Left, "old.bin", b"old").await;
        rig.file(Left, "new.bin", b"new").await;
        let steps = vec![
            sized_delete_on(&rig, Left, "old.bin", frees).await,
            sized_copy(&rig, "new.bin", 1_500).await,
        ];

        let (events, _) = rig.run(steps).await;

        assert_eq!(rig.read(Right, "new.bin").await.is_some(), fits, "{what}");
        assert_eq!(events.errors.lock_ignore_poison().is_empty(), fits, "{what}");
    }
}

/// A replacement that's held back writes nothing, so its size stops nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_that_is_held_back_needs_no_room() {
    let rig = Rig::local_mem_with(in_memory("Right").with_space_info(1_000_000, 1_000)).await;
    symlink("no-such-target", rig.native(Left, PLACE)).expect("a broken link");
    rig.file(Left, "new.bin", b"new").await;
    rig.file(Right, PLACE, b"the old file").await;
    rig.file(Right, "extra.txt", b"extra").await;
    let steps = vec![
        sized_delete(&rig, "extra.txt", 5).await,
        sized_copy(&rig, "new.bin", 10).await,
        sized_delete(&rig, PLACE, 12).await,
        sized_copy(&rig, PLACE, 5_000).await,
    ];

    let (events, _) = rig.run(steps).await;

    no_errors(&events, "held back");
    assert!(rig.read(Right, "new.bin").await.is_some());
    assert_eq!(rig.read(Right, PLACE).await.as_deref(), Some(&b"the old file"[..]));
}

/// A side that won't say how much room it has stops nothing: each copy asks for itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_side_that_wont_say_stops_nothing() {
    let mut rig = rig_with_room(1_000, 1_000).await;
    rig.file(Left, "photos/a.jpg", b"new").await;
    rig.file(Right, PLACE, b"the old file").await;
    let steps = vec![
        sized_delete(&rig, PLACE, 12).await,
        sized_copy(&rig, "photos/a.jpg", 5_000).await,
    ];
    let refusal = unreadable(&rig.path(Right, ""));
    let right = StagedVolume::over(Arc::clone(&rig.right)).failing_space(refusal);
    rig.right = Arc::new(right) as Arc<dyn Volume>;
    rig.engine.volumes().register("right", Arc::clone(&rig.right));

    let (events, _) = rig.run(steps).await;

    no_errors(&events, "no answer");
    assert!(rig.read(Right, "photos/a.jpg").await.is_some());
}
