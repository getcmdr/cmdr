//! A type replacement removes only what the person reviewed, and starts only when both entries
//! fit side by side (#2350).

use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::store::{open_read_connection, read_operation_items, reconstruct_dir_path};
use cmdr_operation_log::types::{Initiator, OperationId, SkipReason};

use super::SyncSide::{Left, Right};
use super::replacement_test_support::{PLACE, Shape, Swap, WORLDS, World, copy_into, unreadable};
use super::test_support::{Rig, in_memory, in_replacement, settled, verdict_for};
use super::{SyncDeleteHow, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::types::{KeptAsideReason, SourceItemOutcome, WriteErrorEvent, WriteOperationError};

/// The one name in the old entry's folder that isn't one of `known`: where the run set it aside.
async fn aside_name(swap: &Swap) -> String {
    let names = swap.names().await;
    let aside = names.iter().find(|name| name.contains(".cmdr-temp-"));
    aside
        .unwrap_or_else(|| panic!("nothing is set aside: {names:?}"))
        .clone()
}

/// A file that turned up in the old folder since the review holds the whole replacement back:
/// nothing the person reviewed goes either, since nothing would come in its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_turned_up_before_the_run_keeps_the_whole_folder() {
    for world in WORLDS {
        let what = format!("{world:?}");
        let swap = Swap::new(world, Shape::FileForAFolder).await;
        swap.rig
            .file(swap.to, "photos/deep/new.txt", b"nobody reviewed me")
            .await;

        let (events, _) = swap.rig.run(swap.steps.clone()).await;

        assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{what}");
        swap.assert_old_is_there(&what).await;
        swap.assert_reads("photos/deep/new.txt", b"nobody reviewed me", &what)
            .await;
        assert_eq!(swap.names().await, [PLACE], "{what}");
        assert_eq!(
            verdict_for(&events, &swap.rig.path(swap.to, "photos/deep")),
            Some((SourceItemOutcome::Skipped, Some(SkipReason::DirNotEmpty))),
            "{what}"
        );
        assert_eq!(
            verdict_for(&events, &swap.rig.path(swap.from, PLACE)),
            Some((SourceItemOutcome::Skipped, Some(SkipReason::TargetChanged))),
            "{what}"
        );
    }
}

/// A reviewed file saved over since the review holds the whole replacement back too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_changed_before_the_run_keeps_the_whole_folder() {
    for world in WORLDS {
        let what = format!("{world:?}");
        let swap = Swap::new(world, Shape::FileForAFolder).await;
        swap.rig.file(swap.to, "photos/one.jpg", b"saved over since").await;

        let (events, _) = swap.rig.run(swap.steps.clone()).await;

        assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{what}");
        swap.assert_reads("photos/one.jpg", b"saved over since", &what).await;
        swap.assert_reads("photos/deep/two.jpg", b"old two", &what).await;
        assert_eq!(
            verdict_for(&events, &swap.rig.path(swap.to, "photos/one.jpg")),
            Some((SourceItemOutcome::Skipped, Some(SkipReason::TargetChanged))),
            "{what}"
        );
    }
}

/// A file that turns up in the old folder while its replacement is on the way survives: the
/// reviewed files go, and it's kept beside the replacement.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_turns_up_during_the_run_is_kept_beside_the_replacement() {
    for world in WORLDS {
        let what = format!("{world:?}");
        let mut swap = Swap::new(world, Shape::FileForAFolder).await;
        let held = swap.hold_the_last_file();
        let (events, _) = swap.rig.start(swap.steps.clone()).await;
        held.reached().await;
        let aside = aside_name(&swap).await;
        swap.rig
            .file(swap.to, &format!("{aside}/deep/new.txt"), b"nobody reviewed me")
            .await;
        held.release();
        settled(&events).await;

        assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{what}");
        swap.assert_new_is_there(&what).await;
        assert_eq!(swap.names().await, [PLACE, "photos (recovered)"], "{what}");
        swap.assert_reads("photos (recovered)/deep/new.txt", b"nobody reviewed me", &what)
            .await;
        assert_eq!(
            swap.rig.read(swap.to, "photos (recovered)/one.jpg").await,
            None,
            "{what}"
        );
        assert_eq!(
            swap.rig.read(swap.to, "photos (recovered)/deep/two.jpg").await,
            None,
            "{what}"
        );
    }
}

/// A reviewed file that won't go once the replacement is in: it's kept, and the run says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_file_that_wont_go_is_kept_beside_the_replacement() {
    for world in WORLDS {
        let what = format!("{world:?}");
        let mut swap = Swap::new(world, Shape::FileForAFolder).await;
        let refusal = unreadable(&swap.rig.path(swap.to, "photos/deep/two.jpg"));
        // An object store sets a folder aside file by file, each a copy and a delete, so there
        // the refusal comes earlier and the old entry goes back.
        if world == World::ObjectStore {
            continue;
        }
        swap.stage(swap.to, |staged, _| staged.failing_delete_of("two.jpg", refusal));

        let (events, _) = swap.rig.run(swap.steps.clone()).await;

        assert_eq!(events.errors.lock_ignore_poison().len(), 1, "{what}");
        swap.assert_new_is_there(&what).await;
        assert_eq!(swap.names().await, [PLACE, "photos (recovered)"], "{what}");
        swap.assert_reads("photos (recovered)/deep/two.jpg", b"old two", &what)
            .await;
    }
}

/// A cancel while the old entry is on its way out: the replacement is complete, so it stays, and
/// nothing more is removed. What's left of the old entry is kept beside it, and the run says where.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_during_the_clean_up_removes_nothing_more() {
    for world in WORLDS {
        let what = format!("{world:?}");
        let mut swap = Swap::new(world, Shape::FileForAFolder).await;
        let first = "two.jpg";
        // An object store deletes each file as it sets the folder aside, so the hold is the other
        // worlds' alone.
        if world == World::ObjectStore {
            continue;
        }
        let held = swap.stage(swap.to, |staged, _| staged.holding_delete_of(first));
        let (events, started) = swap.rig.start(swap.steps.clone()).await;
        held.reached().await;

        let id = OperationId::from_wire(started.operation_id);
        swap.rig.engine.cancel_write_operation(&id, false);
        held.release();
        settled(&events).await;

        swap.assert_new_is_there(&what).await;
        assert_eq!(swap.names().await, [PLACE, "photos (recovered)"], "{what}");
        swap.assert_reads("photos (recovered)/one.jpg", b"old one", &what).await;
        let cancelled = events.cancelled.lock_ignore_poison().clone();
        assert_eq!(cancelled.len(), 1, "{what}");
        let kept = swap.kept("photos (recovered)", KeptAsideReason::LeftOfReplaced);
        assert_eq!(cancelled[0].rollback.recovered, kept, "{what}");
    }
}

/// History names what a replacement removed by its own path, ❌ never where it was set aside, and
/// undoing a run whose old entry came back leaves that entry alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_knows_the_old_entry_by_its_own_name() {
    let swap = Swap::new(World::Server, Shape::FileForAFolder).await;
    let (_, started) = swap.rig.run(swap.steps.clone()).await;
    let mut removed = Vec::new();
    swap.rig.log.writer().flush_blocking().expect("the journal flushes");
    let log = open_read_connection(swap.rig.log.db()).expect("the log");
    for id in &started.part_operation_ids {
        for row in read_operation_items(&log, id, 100).expect("rows") {
            if row.dest_name.is_none() {
                let folder = reconstruct_dir_path(&log, row.source_dir_id).expect("a row's folder");
                removed.push(format!("{folder}/{}", row.source_name));
            }
        }
    }
    removed.sort();
    assert_eq!(removed, ["/R/photos/deep/two.jpg", "/R/photos/one.jpg"]);

    let swap = Swap::new(World::Local, Shape::FolderForAFile).await;
    swap.rig
        .file(swap.from, "photos/deep/b.jpg", b"edited since the review")
        .await;
    let (_, started) = swap.rig.run(swap.steps.clone()).await;
    let ids: Vec<OperationId> = started
        .part_operation_ids
        .iter()
        .cloned()
        .map(OperationId::from_wire)
        .collect();
    swap.rig.log.writer().flush_blocking().expect("the journal flushes");
    let events = Arc::new(CollectorEventSink::new());
    let undone = swap.rig.engine.undo_operations(&ids, Initiator::User, events).await;
    assert_eq!(undone.restored, 0, "nothing at those names is the run's: {undone:?}");
    swap.assert_put_back("after the undo").await;
}

/// A replacement whose old entry goes into the dated folder runs as it did: the old entry is there
/// under its own name, for History to put back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_dated_folder_still_gets_the_old_entry_under_its_own_name() {
    let mut swap = Swap::new(World::Server, Shape::FileForAFolder).await;
    for step in &mut swap.steps {
        if let SyncStep::Delete { how, .. } = step {
            *how = SyncDeleteHow::MoveAside {
                folder_rel_path: "kept".into(),
            };
        }
    }

    let (events, _) = swap.rig.run(swap.steps.clone()).await;

    assert_eq!(events.complete.lock_ignore_poison().len(), 1);
    swap.assert_new_is_there("the dated folder").await;
    swap.assert_reads("kept/photos/deep/two.jpg", b"old two", "the dated folder")
        .await;
    assert_eq!(swap.names().await, ["kept", PLACE]);
}

/// A store that sets a folder aside file by file, stopped by a file it won't move: everything
/// comes back, nothing of the replacement lands, and the run says what refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_wont_go_aside_whole_comes_back_whole() {
    let mut swap = Swap::new(World::ObjectStore, Shape::FileForAFolder).await;
    let refusal = unreadable(&swap.rig.path(swap.to, "photos/deep/two.jpg"));
    let refused = swap.stage(swap.to, |staged, _| staged.failing_rename_of("two.jpg", refusal));

    let (events, _) = swap.rig.run(swap.steps.clone()).await;

    refused.reached().await;
    let errors = events.errors.lock_ignore_poison().clone();
    assert!(
        matches!(
            errors[..],
            [WriteErrorEvent {
                error: WriteOperationError::PermissionDenied { .. },
                ..
            }]
        ),
        "{errors:?}"
    );
    swap.assert_put_back("a refused file").await;
}

/// A cancel while a store moves the old folder aside, file by file: it comes back whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_halfway_through_the_set_aside_brings_the_folder_back() {
    let mut swap = Swap::new(World::ObjectStore, Shape::FileForAFolder).await;
    // The first file on the way: the top folder's own go before the ones deeper down.
    let held = swap.stage(swap.to, |staged, _| staged.holding_rename_of("one.jpg"));
    let (events, started) = swap.rig.start(swap.steps.clone()).await;
    held.reached().await;

    let id = OperationId::from_wire(started.operation_id);
    swap.rig.engine.cancel_write_operation(&id, false);
    held.release();
    settled(&events).await;

    let cancelled = events.cancelled.lock_ignore_poison().clone();
    assert_eq!(cancelled.len(), 1);
    assert_eq!(cancelled[0].rollback.recovered, []);
    swap.assert_put_back("half set aside").await;
}

/// One of the replacement's files changed at its source since the review, so it's left out and
/// the replacement isn't whole: the old entry comes back, and the run goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_missing_a_file_that_changed_brings_the_old_entry_back() {
    for world in WORLDS {
        let what = format!("{world:?}");
        let swap = Swap::new(world, Shape::FolderForAFile).await;
        swap.rig
            .file(swap.from, "photos/deep/b.jpg", b"edited since the review")
            .await;

        let (events, _) = swap.rig.run(swap.steps.clone()).await;

        assert_eq!(events.complete.lock_ignore_poison().len(), 1, "{what}");
        swap.assert_put_back(&what).await;
        for (side, rel) in [
            (swap.to, PLACE),
            (swap.from, "photos/a.jpg"),
            (swap.from, "photos/deep/b.jpg"),
        ] {
            assert_eq!(
                verdict_for(&events, &swap.rig.path(side, rel)),
                Some((SourceItemOutcome::Skipped, Some(SkipReason::Drift))),
                "{what}: {rel}"
            );
        }
        let complete = events.complete.lock_ignore_poison()[0].clone();
        assert_eq!(complete.files_skipped, 3, "{what}");
        assert_eq!(complete.kept_aside, swap.unfinished(), "{what}");
    }
}

/// Two replacements, stopped during the second: the first is finished and stays, and only the
/// second's old entry comes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_keeps_the_replacements_that_are_finished() {
    let mut swap = Swap::new(World::Server, Shape::FolderForAFile).await;
    swap.rig.file(swap.from, "first", b"new first").await;
    swap.rig.file(swap.to, "first/old.txt", b"old first").await;
    let rig = &swap.rig;
    let mut steps = vec![
        in_replacement(rig.delete(swap.to, "first", SyncDeleteHow::Permanent).await, "first"),
        in_replacement(
            rig.delete(swap.to, "first/old.txt", SyncDeleteHow::Permanent).await,
            "first",
        ),
        in_replacement(copy_into(rig, swap.from, "first").await, "first"),
    ];
    steps.extend(swap.steps.clone());
    let held = swap.hold_the_last_file();
    let (events, started) = swap.rig.start(steps).await;
    held.reached().await;

    let id = OperationId::from_wire(started.operation_id);
    swap.rig.engine.cancel_write_operation(&id, false);
    held.release();
    settled(&events).await;

    swap.assert_reads("first", b"new first", "the finished one").await;
    swap.assert_old_is_there("the unfinished one").await;
    assert_eq!(swap.names().await, ["first", PLACE, "photos (unfinished)"]);
}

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
    let mut step = rig.delete(Right, rel, SyncDeleteHow::Permanent).await;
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
