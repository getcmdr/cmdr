//! The synchronize run end to end, through `start_sync`, on in-memory volumes
//! and the local disk: what lands, what's held back and why, the order, the
//! three ways a delete goes, the refusals, and what each part journals.

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{Initiator, OpKind, RollbackState, SkipReason};

use super::test_support::{Rig, in_memory, in_replacement, reasons, verdict_for, verdicts};
use super::{SyncDeleteHow, SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::target_binding::TargetExpectation;
use crate::types::{
    LostMetadata, LostMetadataClass, MetadataLeftBehind, SourceItemOutcome, WriteOperationError, WriteOperationType,
};

use SyncSide::{Left, Right};

fn done(events: &CollectorEventSink, path: &cmdr_fs::app_path::AppPath) {
    assert_eq!(
        verdict_for(events, path),
        Some((SourceItemOutcome::Done, None)),
        "{path:?}: done, got {:?}",
        verdicts(events)
    );
}

fn skipped(events: &CollectorEventSink, path: &cmdr_fs::app_path::AppPath, reason: SkipReason) {
    assert_eq!(
        verdict_for(events, path),
        Some((SourceItemOutcome::Skipped, Some(reason))),
        "{path:?}: skipped as {reason:?}, got {:?}",
        verdicts(events)
    );
}

fn completed_once(events: &CollectorEventSink) {
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "{:?}",
        events.errors.lock_ignore_poison()
    );
    assert!(events.cancelled.lock_ignore_poison().is_empty());
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "one terminal event");
    assert_eq!(complete[0].operation_type, WriteOperationType::Sync);
    assert_eq!(events.settled.lock_ignore_poison().len(), 1, "one write-settled");
}

/// New files copy both ways in one run, each reported done, under one terminal
/// event, and every progress frame is the run's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_files_copy_both_ways_in_one_run() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "a.txt", b"left a").await;
    rig.file(Left, "docs/deep/c.txt", b"left c").await;
    rig.file(Right, "b.txt", b"right b").await;
    let steps = vec![
        rig.copy(Left, "a.txt", false).await,
        rig.copy(Left, "docs/deep/c.txt", false).await,
        rig.copy(Right, "b.txt", false).await,
    ];

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "a.txt").await.as_deref(), Some(&b"left a"[..]));
    assert_eq!(
        rig.read(Right, "docs/deep/c.txt").await.as_deref(),
        Some(&b"left c"[..])
    );
    assert_eq!(rig.read(Left, "b.txt").await.as_deref(), Some(&b"right b"[..]));
    done(&events, &rig.path(Left, "a.txt"));
    done(&events, &rig.path(Left, "docs/deep/c.txt"));
    done(&events, &rig.path(Right, "b.txt"));
    let progress = events.progress.lock_ignore_poison();
    assert!(!progress.is_empty());
    assert!(progress.iter().all(|p| p.operation_type == WriteOperationType::Sync));
    assert!(
        progress.iter().all(|p| p.files_done <= p.files_total),
        "done never passes the total"
    );
}

/// An empty plan completes at once, with nothing done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_plan_completes_with_nothing_done() {
    let rig = Rig::mem_mem().await;
    let (events, started) = rig.run(Vec::new()).await;
    completed_once(&events);
    assert_eq!(events.complete.lock_ignore_poison()[0].files_processed, 0);
    assert!(started.part_operation_ids.is_empty());
    assert!(verdicts(&events).is_empty());
}

/// Something appeared where the plan saw nothing: an overwriting copy still
/// leaves it alone, because only "nothing" was agreed to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_absent_expectation_skips_a_clash_even_when_overwriting() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "x.txt", b"left").await;
    let step = rig.copy(Left, "x.txt", true).await;
    assert!(matches!(
        &step,
        SyncStep::Copy {
            target: TargetExpectation::Absent,
            ..
        }
    ));
    rig.file(Right, "x.txt", b"appeared since review").await;

    let (events, _) = rig.run(vec![step]).await;

    completed_once(&events);
    assert_eq!(
        rig.read(Right, "x.txt").await.as_deref(),
        Some(&b"appeared since review"[..])
    );
    skipped(&events, &rig.path(Left, "x.txt"), SkipReason::TargetChanged);
    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 1);
}

/// The file an overwrite would replace changed since review: it stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_target_file_is_not_overwritten() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "x.txt", b"newer left").await;
    rig.file(Right, "x.txt", b"old").await;
    let step = rig.copy(Left, "x.txt", true).await;
    rig.file(Right, "x.txt", b"edited on the right since review").await;

    let (events, _) = rig.run(vec![step]).await;

    completed_once(&events);
    assert_eq!(
        rig.read(Right, "x.txt").await.as_deref(),
        Some(&b"edited on the right since review"[..])
    );
    skipped(&events, &rig.path(Left, "x.txt"), SkipReason::TargetChanged);
}

/// The file an overwrite replaces is still what was reviewed: it's replaced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_matching_target_file_is_overwritten() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "x.txt", b"newer left").await;
    rig.file(Right, "x.txt", b"old").await;
    let step = rig.copy(Left, "x.txt", true).await;

    let (events, _) = rig.run(vec![step]).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "x.txt").await.as_deref(), Some(&b"newer left"[..]));
    done(&events, &rig.path(Left, "x.txt"));
}

/// A source changed between the plan and the run: that item is skipped as
/// drift, and the rest of the run goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_changed_since_review_is_skipped_and_the_rest_runs() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "a.txt", b"reviewed").await;
    rig.file(Left, "b.txt", b"b").await;
    rig.file(Left, "gone.txt", b"g").await;
    let steps = vec![
        rig.copy(Left, "a.txt", false).await,
        rig.copy(Left, "b.txt", false).await,
        rig.copy(Left, "gone.txt", false).await,
    ];
    rig.file(Left, "a.txt", b"rewritten after review").await;
    rig.left.delete(&rig.path(Left, "gone.txt")).await.expect("gone");

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "a.txt").await, None, "the changed source isn't copied");
    assert_eq!(rig.read(Right, "b.txt").await.as_deref(), Some(&b"b"[..]));
    skipped(&events, &rig.path(Left, "a.txt"), SkipReason::Drift);
    skipped(&events, &rig.path(Left, "gone.txt"), SkipReason::Drift);
    let gone_event = events
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .find(|e| e.source_path.ends_with("gone.txt"))
        .cloned()
        .expect("reported");
    assert!(gone_event.source_removed, "a source that left reads as gone");
    done(&events, &rig.path(Left, "b.txt"));
}

/// A type replacement, folder to file: the plan lists the copy FIRST, and the
/// run still removes the folder (its reviewed file, then the empty folder) before
/// it copies the file into its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_is_replaced_by_a_file_deletes_first() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "x", b"a file now").await;
    rig.file(Right, "x/inner.txt", b"inside the old folder").await;
    let delete = in_replacement(rig.delete(Right, "x", SyncDeleteHow::Permanent).await, "x");
    let inner = in_replacement(rig.delete(Right, "x/inner.txt", SyncDeleteHow::Permanent).await, "x");
    assert_eq!(rig.expect(Right, "x").await, TargetExpectation::Directory);
    let copy = SyncStep::Copy {
        from: Left,
        rel_path: "x".into(),
        landing_rel_path: None,
        overwrite: false,
        source: rig.fingerprint(Left, "x").await,
        // What the delete leaves.
        target: TargetExpectation::Absent,
        size_hint: None,
        replacement: Some("x".into()),
    };

    let (events, started) = rig.run(vec![copy, delete, inner]).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "x").await.as_deref(), Some(&b"a file now"[..]));
    done(&events, &rig.path(Right, "x/inner.txt"));
    done(&events, &rig.path(Right, "x"));
    done(&events, &rig.path(Left, "x"));
    assert_eq!(started.part_operation_ids.len(), 2, "a delete part, then a copy part");
}

/// A type replacement, file to folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_is_replaced_by_a_folder() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "y/z.txt", b"in the new folder").await;
    rig.file(Right, "y", b"an old file").await;
    let steps = vec![
        SyncStep::Copy {
            from: Left,
            rel_path: "y".into(),
            landing_rel_path: None,
            overwrite: false,
            source: rig.fingerprint(Left, "y").await,
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: Some("y".into()),
        },
        in_replacement(rig.delete(Right, "y", SyncDeleteHow::Permanent).await, "y"),
    ];

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(rig.expect(Right, "y").await, TargetExpectation::Directory);
    assert_eq!(
        rig.read(Right, "y/z.txt").await.as_deref(),
        Some(&b"in the new folder"[..])
    );
}

/// A type replacement whose delete is held back (the folder changed into a
/// file since review) holds back its copy too: the copy expected the empty
/// place the delete would have left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_back_delete_holds_back_its_replacement() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "x", b"left file").await;
    rig.file(Right, "x/inner.txt", b"folder").await;
    let delete = in_replacement(rig.delete(Right, "x", SyncDeleteHow::Permanent).await, "x");
    let copy = SyncStep::Copy {
        from: Left,
        rel_path: "x".into(),
        landing_rel_path: None,
        overwrite: false,
        source: rig.fingerprint(Left, "x").await,
        target: TargetExpectation::Absent,
        size_hint: None,
        replacement: Some("x".into()),
    };
    rig.right
        .delete(&rig.path(Right, "x/inner.txt"))
        .await
        .expect("emptied");
    rig.right.delete(&rig.path(Right, "x")).await.expect("removed");
    rig.file(Right, "x", b"someone put a file here").await;

    let (events, _) = rig.run(vec![delete, copy]).await;

    completed_once(&events);
    assert_eq!(
        rig.read(Right, "x").await.as_deref(),
        Some(&b"someone put a file here"[..])
    );
    skipped(&events, &rig.path(Right, "x"), SkipReason::TargetChanged);
    skipped(&events, &rig.path(Left, "x"), SkipReason::TargetChanged);
}

/// A folder's delete is never recursive: the run takes the reviewed files, and
/// the folder only once it's empty. A file that appeared since the review keeps
/// it, and the folder reads as kept, not failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_goes_only_once_empty_and_a_new_file_keeps_it() {
    let rig = Rig::mem_mem().await;
    rig.file(Right, "old/a.txt", b"reviewed").await;
    let steps = vec![
        rig.delete(Right, "old", SyncDeleteHow::Permanent).await,
        rig.delete(Right, "old/a.txt", SyncDeleteHow::Permanent).await,
    ];
    rig.file(Right, "old/new.txt", b"appeared since review").await;

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "old/a.txt").await, None);
    assert_eq!(
        rig.read(Right, "old/new.txt").await.as_deref(),
        Some(&b"appeared since review"[..])
    );
    done(&events, &rig.path(Right, "old/a.txt"));
    skipped(&events, &rig.path(Right, "old"), SkipReason::DirNotEmpty);
}

/// On the Mac's own disk a `._` file is one too: the kernel's `rmdir` would take it along.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dotted_file_alone_in_a_folder_keeps_it() {
    let rig = Rig::local_mem().await;
    rig.file(Left, "old/a.txt", b"reviewed").await;
    let steps = vec![
        rig.delete(Left, "old", SyncDeleteHow::Permanent).await,
        rig.delete(Left, "old/a.txt", SyncDeleteHow::Permanent).await,
    ];
    rig.file(Left, "old/._kept", b"the only copy").await;

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(rig.read(Left, "old/a.txt").await, None);
    assert_eq!(
        rig.read(Left, "old/._kept").await.as_deref(),
        Some(&b"the only copy"[..])
    );
    skipped(&events, &rig.path(Left, "old"), SkipReason::DirNotEmpty);
}

/// A file changed inside a folder the plan deletes: it stays (`TargetChanged`),
/// and so does its folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_file_inside_keeps_its_folder() {
    let rig = Rig::mem_mem().await;
    rig.file(Right, "old/a.txt", b"abc").await;
    let steps = vec![
        rig.delete(Right, "old", SyncDeleteHow::Permanent).await,
        rig.delete(Right, "old/a.txt", SyncDeleteHow::Permanent).await,
    ];
    rig.file(Right, "old/a.txt", b"abcdef, edited since").await;

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(
        rig.read(Right, "old/a.txt").await.as_deref(),
        Some(&b"abcdef, edited since"[..])
    );
    skipped(&events, &rig.path(Right, "old/a.txt"), SkipReason::TargetChanged);
    skipped(&events, &rig.path(Right, "old"), SkipReason::DirNotEmpty);
}

/// Folders go deepest first, whatever order the plan lists them in, and a set
/// aside or trash route takes only files: an empty folder holds nothing to keep.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn folders_go_bottom_up_after_their_files() {
    let rig = Rig::mem_mem().await;
    rig.file(Right, "old/sub/s.txt", b"s").await;
    rig.file(Right, "old/t.txt", b"t").await;
    let aside = SyncDeleteHow::MoveAside {
        folder_rel_path: ".cmdr-sync/deleted/2026-12-05 120000".into(),
    };
    let steps = vec![
        rig.delete(Right, "old", aside.clone()).await,
        rig.delete(Right, "old/sub", aside.clone()).await,
        rig.delete(Right, "old/sub/s.txt", aside.clone()).await,
        rig.delete(Right, "old/t.txt", aside).await,
    ];

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "old/sub/s.txt").await, None);
    assert!(
        TargetExpectation::read(&*rig.right, &rig.path(Right, "old"))
            .await
            .is_ok_and(|live| live == TargetExpectation::Absent),
        "{:?}",
        verdicts(&events)
    );
    assert_eq!(
        rig.read(Right, ".cmdr-sync/deleted/2026-12-05 120000/old/sub/s.txt")
            .await
            .as_deref(),
        Some(&b"s"[..])
    );
    done(&events, &rig.path(Right, "old"));
    done(&events, &rig.path(Right, "old/sub"));
}

/// Entries the plan never named (hidden ones the walk left out) keep their
/// folder: the run removes nothing it didn't review.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_holding_what_the_plan_never_named_is_kept_with_it() {
    let rig = Rig::mem_mem().await;
    rig.file(Right, "proj/.env", b"SECRET=1").await;
    rig.file(Right, "proj/.git/HEAD", b"ref").await;
    let steps = vec![rig.delete(Right, "proj", SyncDeleteHow::Permanent).await];

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "proj/.env").await.as_deref(), Some(&b"SECRET=1"[..]));
    assert_eq!(rig.read(Right, "proj/.git/HEAD").await.as_deref(), Some(&b"ref"[..]));
    skipped(&events, &rig.path(Right, "proj"), SkipReason::DirNotEmpty);
}

/// A replacement is one unit: when every copy into it changed at its source since
/// the review, the entry it would replace stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_whose_copies_all_changed_keeps_the_old_entry() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "d/a.txt", b"abc").await;
    rig.file(Right, "d", b"the old file").await;
    let steps = vec![
        in_replacement(rig.delete(Right, "d", SyncDeleteHow::Permanent).await, "d"),
        SyncStep::Copy {
            from: Left,
            rel_path: "d/a.txt".into(),
            landing_rel_path: None,
            overwrite: false,
            source: rig.fingerprint(Left, "d/a.txt").await,
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: Some("d".into()),
        },
    ];
    rig.file(Left, "d/a.txt", b"abcdef, edited since").await;

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "d").await.as_deref(), Some(&b"the old file"[..]));
    skipped(&events, &rig.path(Right, "d"), SkipReason::Drift);
    skipped(&events, &rig.path(Left, "d/a.txt"), SkipReason::Drift);
}

/// A file a folder replaces changed since the review: it stays, and the copies
/// that would land in the folder are held back (counted as skipped), not run into
/// a file and failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copies_into_a_replacement_wait_on_its_removal() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "d/a.txt", b"a").await;
    rig.file(Left, "d/b.txt", b"b").await;
    rig.file(Right, "d", b"abc").await;
    let copy = |rel: &'static str| {
        let rig = &rig;
        async move {
            SyncStep::Copy {
                from: Left,
                rel_path: rel.into(),
                landing_rel_path: None,
                overwrite: false,
                source: rig.fingerprint(Left, rel).await,
                target: TargetExpectation::Absent,
                size_hint: None,
                replacement: Some("d".into()),
            }
        }
    };
    let steps = vec![
        in_replacement(rig.delete(Right, "d", SyncDeleteHow::Permanent).await, "d"),
        copy("d/a.txt").await,
        copy("d/b.txt").await,
    ];
    rig.file(Right, "d", b"abcdef, edited since").await;

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(
        rig.read(Right, "d").await.as_deref(),
        Some(&b"abcdef, edited since"[..])
    );
    skipped(&events, &rig.path(Right, "d"), SkipReason::TargetChanged);
    skipped(&events, &rig.path(Left, "d/a.txt"), SkipReason::TargetChanged);
    skipped(&events, &rig.path(Left, "d/b.txt"), SkipReason::TargetChanged);
    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 3);
}

/// Two roots on one volume where one holds the other aren't two trees: the run
/// is refused whole, by name in any letter case.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn roots_that_overlap_on_one_volume_refuse_the_run() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "a.txt", b"a").await;
    let step = rig.copy(Left, "a.txt", false).await;
    for (left, right) in [
        ("/L", "/L/inside"),
        ("/L/inside", "/L"),
        ("/L", "/l/Inside"),
        ("/L", "/L"),
    ] {
        let mut run = rig.plan(vec![step.clone()]);
        run.right_volume_id = test_volume_id(rig.left_id);
        run.left_root = crate::testing::app_path_of(std::path::Path::new(left));
        run.right_root = crate::testing::app_path_of(std::path::Path::new(right));
        let refused = rig
            .engine
            .start_sync(Arc::new(CollectorEventSink::new()), run, Initiator::User)
            .await;
        assert!(
            matches!(refused, Err(WriteOperationError::DestinationInsideSource { .. })),
            "{left} and {right}: {refused:?}"
        );
    }
    // Siblings on one volume, and the same path on two volumes, are two trees.
    let mut run = rig.plan(vec![step.clone()]);
    run.right_volume_id = test_volume_id(rig.left_id);
    run.right_root = crate::testing::app_path_of(std::path::Path::new("/Lother"));
    assert!(
        rig.engine
            .start_sync(Arc::new(CollectorEventSink::new()), run, Initiator::User)
            .await
            .is_ok()
    );
}

/// ❗ A phone's folder is `/DCIM` in its rows and `mtp://…/DCIM` from its root: two roots that
/// overlap do so in either spelling, or a mirror deletes what it just copied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn roots_that_overlap_on_a_phone_refuse_the_run_in_either_spelling() {
    let phone = in_memory("Phone").with_root("mtp://phone/1").with_rows_from_slash();
    let rig = Rig::with(phone, in_memory("Right")).await;
    rig.file(Left, "a.txt", b"a").await;
    let step = rig.copy(Left, "a.txt", false).await;
    let at = cmdr_fs::testing::app_path_of_wire;
    let refused = async |left: &str, right: &str| {
        let mut run = rig.plan(vec![step.clone()]);
        run.right_volume_id = test_volume_id(rig.left_id);
        (run.left_root, run.right_root) = (at(left), at(right));
        let started = rig
            .engine
            .start_sync(Arc::new(CollectorEventSink::new()), run, Initiator::User);
        matches!(started.await, Err(WriteOperationError::DestinationInsideSource { .. }))
    };
    for (left, right) in [("/L", "/L"), ("/L", "/L/inside"), ("/L/inside", "/L"), ("/", "/L")] {
        let url = |inner: &str| format!("mtp://phone/1{}", inner.trim_end_matches('/'));
        assert!(refused(left, &url(right)).await, "{left} and {}", url(right));
        assert!(refused(&url(left), right).await, "{} and {right}", url(left));
    }
    assert!(!refused("/L", "mtp://phone/1/Lother").await, "siblings");
}

/// A permanent delete takes the item; a set-aside moves it into the run's
/// folder on the same volume, keeping its place under it; a delete of an item
/// that changed since review leaves it; one already gone is done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deletes_go_permanently_or_aside_and_hold_to_what_was_reviewed() {
    let rig = Rig::mem_mem().await;
    rig.file(Right, "old.txt", b"old").await;
    rig.file(Right, "kept/deep.txt", b"keep me aside").await;
    rig.file(Right, "changed.txt", b"abc").await;
    rig.file(Right, "already.txt", b"a").await;
    let aside = SyncDeleteHow::MoveAside {
        folder_rel_path: ".cmdr-sync/deleted/2026-12-05 120000".into(),
    };
    let steps = vec![
        rig.delete(Right, "old.txt", SyncDeleteHow::Permanent).await,
        rig.delete(Right, "kept/deep.txt", aside).await,
        rig.delete(Right, "changed.txt", SyncDeleteHow::Permanent).await,
        rig.delete(Right, "already.txt", SyncDeleteHow::Permanent).await,
    ];
    rig.file(Right, "changed.txt", b"abcdef, edited since").await;
    rig.right.delete(&rig.path(Right, "already.txt")).await.expect("gone");

    let (events, started) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "old.txt").await, None);
    assert_eq!(rig.read(Right, "kept/deep.txt").await, None, "set aside");
    assert_eq!(
        rig.read(Right, ".cmdr-sync/deleted/2026-12-05 120000/kept/deep.txt")
            .await
            .as_deref(),
        Some(&b"keep me aside"[..]),
        "kept under its own place in the run's folder"
    );
    assert_eq!(
        rig.read(Right, "changed.txt").await.as_deref(),
        Some(&b"abcdef, edited since"[..])
    );
    done(&events, &rig.path(Right, "old.txt"));
    done(&events, &rig.path(Right, "kept/deep.txt"));
    done(&events, &rig.path(Right, "already.txt"));
    skipped(&events, &rig.path(Right, "changed.txt"), SkipReason::TargetChanged);

    // Each kind journals as the operation it is: the set-aside is a Move, which
    // an undo puts back; the permanent delete isn't undoable.
    let conn = open_read_connection(rig.log.db()).expect("journal");
    let rows: Vec<_> = started
        .part_operation_ids
        .iter()
        .map(|id| read_operation(&conn, id).expect("read").expect("a journaled part"))
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].kind, OpKind::Delete);
    assert_eq!(rows[0].rollback_state, RollbackState::NotRollbackable);
    assert_eq!(rows[1].kind, OpKind::Move);
    assert_eq!(rows[1].rollback_state, RollbackState::Rollbackable);
}

/// A trash step on a side with no trash refuses the whole run before anything
/// is queued: the plan picks permanent or set-aside there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trash_where_there_is_none_refuses_the_run() {
    let rig = Rig::mem_mem().await;
    rig.file(Right, "old.txt", b"old").await;
    let step = rig.delete(Right, "old.txt", SyncDeleteHow::Trash).await;
    let refused = rig
        .engine
        .start_sync(
            Arc::new(CollectorEventSink::new()),
            rig.plan(vec![step]),
            Initiator::User,
        )
        .await;
    assert!(
        matches!(refused, Err(WriteOperationError::TrashNotSupported { .. })),
        "{refused:?}"
    );
    assert!(rig.read(Right, "old.txt").await.is_some());
}

/// The OS trash, for real, on the local disk (macOS: the test holds
/// `TrashCleanup` over what it trashes).
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trash_step_takes_the_item_to_the_trash_and_is_undoable() {
    let rig = Rig::local_mem().await;
    rig.file(Left, "trash me.txt", b"t").await;
    let native = rig.native(Left, "trash me.txt");
    let _cleanup = crate::testing::TrashCleanup::of(&[&native]);
    if !rig.left.has_trash() {
        return;
    }
    let step = rig.delete(Left, "trash me.txt", SyncDeleteHow::Trash).await;

    let (events, started) = rig.run(vec![step]).await;

    completed_once(&events);
    assert!(!native.exists());
    let conn = open_read_connection(rig.log.db()).expect("journal");
    let row = read_operation(&conn, &started.part_operation_ids[0])
        .expect("read")
        .expect("journaled");
    assert_eq!(row.kind, OpKind::Trash);
    assert_eq!(row.rollback_state, RollbackState::Rollbackable);
}

/// Undo eligibility per part: new copies stay undoable even when the same run
/// overwrote a file, because overwriting copies journal as a part of their own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_copies_stay_undoable_beside_an_overwrite() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "new.txt", b"new").await;
    rig.file(Left, "both.txt", b"newer").await;
    rig.file(Right, "both.txt", b"older").await;
    let steps = vec![
        rig.copy(Left, "new.txt", false).await,
        rig.copy(Left, "both.txt", true).await,
    ];

    let (events, started) = rig.run(steps).await;

    completed_once(&events);
    let conn = open_read_connection(rig.log.db()).expect("journal");
    let rows: Vec<_> = started
        .part_operation_ids
        .iter()
        .map(|id| read_operation(&conn, id).expect("read").expect("a journaled part"))
        .collect();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.kind == OpKind::Copy));
    assert_eq!(rows[0].rollback_state, RollbackState::Rollbackable, "the new copy");
    assert_eq!(rows[1].rollback_state, RollbackState::NotRollbackable, "the overwrite");
    assert_eq!(rows[0].source_volume_id.as_ref(), Some(&test_volume_id("left")));
    assert_eq!(rows[0].dest_volume_id.as_ref(), Some(&test_volume_id("right")));
}

/// The local disk on one side and an in-memory volume on the other: copies
/// both ways and a delete on each kind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_spans_two_volume_kinds() {
    let rig = Rig::local_mem().await;
    rig.file(Left, "from disk.txt", b"disk").await;
    rig.file(Left, "stale on disk.txt", b"stale").await;
    rig.file(Right, "folder/from memory.txt", b"memory").await;
    rig.file(Right, "stale in memory.txt", b"stale").await;
    let steps = vec![
        rig.copy(Left, "from disk.txt", false).await,
        rig.copy(Right, "folder/from memory.txt", false).await,
        rig.delete(Left, "stale on disk.txt", SyncDeleteHow::Permanent).await,
        rig.delete(Right, "stale in memory.txt", SyncDeleteHow::Permanent).await,
    ];

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "from disk.txt").await.as_deref(), Some(&b"disk"[..]));
    assert_eq!(
        rig.read(Left, "folder/from memory.txt").await.as_deref(),
        Some(&b"memory"[..])
    );
    assert_eq!(rig.read(Left, "stale on disk.txt").await, None);
    assert_eq!(rig.read(Right, "stale in memory.txt").await, None);
    assert_eq!(
        verdicts(&events)
            .iter()
            .filter(|(_, outcome, _)| *outcome == SourceItemOutcome::Done)
            .count(),
        4
    );
}

/// The refusals before anything is queued: a step reaching outside its root, a
/// side that takes no writes, and a root a route serves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_start_refuses_unsafe_runs_whole() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "a.txt", b"a").await;
    let escaping = SyncStep::Delete {
        side: Right,
        rel_path: "../outside".into(),
        how: SyncDeleteHow::Permanent,
        target: TargetExpectation::Directory,
        size_hint: None,
        replacement: None,
    };
    let refused = rig
        .engine
        .start_sync(
            Arc::new(CollectorEventSink::new()),
            rig.plan(vec![escaping]),
            Initiator::User,
        )
        .await;
    assert!(
        matches!(refused, Err(WriteOperationError::InvalidName { .. })),
        "{refused:?}"
    );
    let root_itself = SyncStep::Delete {
        side: Right,
        rel_path: String::new(),
        how: SyncDeleteHow::Permanent,
        target: TargetExpectation::Directory,
        size_hint: None,
        replacement: None,
    };
    let refused = rig
        .engine
        .start_sync(
            Arc::new(CollectorEventSink::new()),
            rig.plan(vec![root_itself]),
            Initiator::User,
        )
        .await;
    assert!(
        matches!(refused, Err(WriteOperationError::InvalidName { .. })),
        "{refused:?}"
    );

    let read_only = Rig::with(
        in_memory("Left"),
        in_memory("Right").with_write_access_under(
            "/R",
            cmdr_fs::volume::WriteAccess::Unwritable {
                reason: cmdr_fs::volume::UnwritableReason::ReadOnlyFilesystem,
            },
        ),
    )
    .await;
    read_only.file(Left, "a.txt", b"a").await;
    let step = read_only.copy(Left, "a.txt", false).await;
    let refused = read_only
        .engine
        .start_sync(
            Arc::new(CollectorEventSink::new()),
            read_only.plan(vec![step]),
            Initiator::User,
        )
        .await;
    assert!(
        matches!(refused, Err(WriteOperationError::DestinationNotWritable { .. })),
        "{refused:?}"
    );

    let routed = Rig::mem_mem().await;
    routed.file(Left, "a.txt", b"a").await;
    let step = routed.copy(Left, "a.txt", false).await;
    // Every path under `/` reads as inside a zip, as `/R` would inside `/x.zip`.
    routed.engine.volumes().route(
        cmdr_fs::app_path::AppPath::from_normalized("/").expect("the root"),
        cmdr_fs::volume::RoutedKind::Archive,
        Arc::new(in_memory("Zip")),
    );
    let refused = routed
        .engine
        .start_sync(
            Arc::new(CollectorEventSink::new()),
            routed.plan(vec![step]),
            Initiator::User,
        )
        .await;
    assert!(
        matches!(refused, Err(WriteOperationError::ReadOnlyDevice { .. })),
        "{refused:?}"
    );
    assert_eq!(routed.read(Right, "a.txt").await, None);
}

// A copy whose folder pairs across case lands in the folder the target has, and a
// landing that names any other place refuses the run whole.
#[tokio::test]
async fn a_copy_lands_under_the_targets_spelling_and_nowhere_else() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "Photos/a.txt", b"a").await;
    rig.file(Right, "photos/keep.txt", b"k").await;
    let mut step = rig.copy(Left, "Photos/a.txt", false).await;
    if let SyncStep::Copy { landing_rel_path, .. } = &mut step {
        *landing_rel_path = Some("photos/a.txt".into());
    }

    let (events, _) = rig.run(vec![step.clone()]).await;

    completed_once(&events);
    assert_eq!(rig.read(Right, "photos/a.txt").await.as_deref(), Some(&b"a"[..]));
    assert_eq!(rig.read(Right, "Photos/a.txt").await, None);

    if let SyncStep::Copy { landing_rel_path, .. } = &mut step {
        *landing_rel_path = Some("elsewhere/a.txt".into());
    }
    let refused = rig
        .engine
        .start_sync(
            Arc::new(CollectorEventSink::new()),
            rig.plan(vec![step]),
            Initiator::User,
        )
        .await;
    assert!(
        matches!(refused, Err(WriteOperationError::InvalidName { .. })),
        "{refused:?}"
    );
}

/// A file whose two sides spell its name differently is one row, so an overwrite replaces the file
/// the plan saw, under the name it has there. Under the source's name instead, a share macOS
/// mounted (which lists `café.txt` decomposed) never took a changed file with an accent and said it
/// "changed since the review", and a case-sensitive server ended with a second file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overwrite_replaces_the_file_the_target_spells_its_own_way() {
    // A server that keeps names byte for byte, then the disk, whatever its own rule is.
    for (rig, to) in [(Rig::mem_mem().await, Right), (Rig::local_mem().await, Left)] {
        for (from_name, to_name) in [("Notes.txt", "notes.txt"), ("caf\u{e9}.txt", "cafe\u{301}.txt")] {
            let from = to.other();
            rig.file(from, from_name, b"newer").await;
            rig.file(to, to_name, b"the old one").await;
            let mut step = rig.copy(from, from_name, true).await;
            if let SyncStep::Copy {
                landing_rel_path,
                target,
                ..
            } = &mut step
            {
                *landing_rel_path = Some(to_name.into());
                *target = rig.expect(to, to_name).await;
            }

            let (events, _) = rig.run(vec![step]).await;

            completed_once(&events);
            done(&events, &rig.path(from, from_name));
            assert_eq!(rig.read(to, to_name).await.as_deref(), Some(&b"newer"[..]), "{to_name}");
            let root = rig.path(to, "");
            let listed = rig.volume(to).list_directory(&root, None).await.expect("listed");
            let alike = |name: &str| cmdr_fs::name_fold::fold_name(name) == cmdr_fs::name_fold::fold_name(to_name);
            let names: Vec<String> = listed.iter().map(|e| e.name.wire().into_owned()).collect();
            assert_eq!(names.iter().filter(|name| alike(name)).count(), 1, "{names:?}");
        }
    }
}

/// A server that keeps names byte for byte holds both spellings. The overwrite takes the one the
/// plan names and leaves its look-alike, whichever of the two the source's own spelling is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overwrite_never_takes_the_planned_files_look_alike() {
    for (planned, twin) in [
        ("cafe\u{301}.txt", "caf\u{e9}.txt"),
        ("caf\u{e9}.txt", "cafe\u{301}.txt"),
        ("notes.txt", "Notes.txt"),
        ("Notes.txt", "notes.txt"),
    ] {
        for source in [planned, twin] {
            let rig = Rig::mem_mem().await;
            rig.file(Left, source, b"newer").await;
            rig.file(Right, planned, b"the old one").await;
            rig.file(Right, twin, b"another file").await;
            let mut step = rig.copy(Left, source, true).await;
            if let SyncStep::Copy {
                landing_rel_path,
                target,
                ..
            } = &mut step
            {
                *landing_rel_path = Some(planned.into());
                *target = rig.expect(Right, planned).await;
            }

            let (events, _) = rig.run(vec![step]).await;

            completed_once(&events);
            assert_eq!(rig.read(Right, planned).await.as_deref(), Some(&b"newer"[..]));
            assert_eq!(rig.read(Right, twin).await.as_deref(), Some(&b"another file"[..]));
        }
    }
}

/// `text` as `side`'s volume spells it.
fn spelled(rig: &Rig, side: SyncSide, text: &str) -> String {
    let namer = rig.volume(side).namer();
    let name = cmdr_fs::app_path::AppNameBuf::from_native_text(text, namer).expect("a plain name");
    name.wire().into_owned()
}

async fn server_and_share() -> Rig {
    use cmdr_fs::volume::BackendKind;
    let left = in_memory("Left")
        .with_backend_kind(BackendKind::Sftp)
        .with_own_alphabet_only();
    let right = in_memory("Right")
        .with_backend_kind(BackendKind::Smb)
        .with_own_alphabet_only();
    Rig::with(left, right).await
}

/// A name each side spells in its own alphabet (#1244) copies both ways, under a folder of
/// such a name the target doesn't have yet too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_each_side_spells_its_own_way_copies_both_ways() {
    let rig = server_and_share().await;
    for (from, text) in [(Left, "l\u{10FEFF}.txt"), (Right, "r\u{10E800}.txt")] {
        let folder = "d\u{10FE80}\u{10EFFF}";
        let source = |side| format!("{}/{}", spelled(&rig, side, folder), spelled(&rig, side, text));
        rig.file(from, &source(from), text.as_bytes()).await;
        let step = rig.copy(from, &source(from), false).await;

        let (events, _) = rig.run(vec![step]).await;

        completed_once(&events);
        done(&events, &rig.path(from, &source(from)));
        let to = from.other();
        assert_eq!(
            rig.read(to, &source(to)).await.as_deref(),
            Some(text.as_bytes()),
            "{text:?}"
        );
    }
}

/// The target spells the landing its own way, and an overwrite is held to the entry the plan
/// saw there: one that changed since is left alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overwrite_across_alphabets_replaces_the_one_entry_the_plan_saw() {
    let rig = server_and_share().await;
    for changed in [false, true] {
        let text = format!("x{changed}\u{10FEFF}.txt");
        let (left, right) = (spelled(&rig, Left, &text), spelled(&rig, Right, &text));
        rig.file(Left, &left, b"left").await;
        rig.file(Right, &right, b"right, older").await;
        let mut step = rig.copy(Left, &left, true).await;
        if let SyncStep::Copy {
            landing_rel_path,
            target,
            ..
        } = &mut step
        {
            *landing_rel_path = Some(right.clone());
            *target = rig.expect(Right, &right).await;
        }
        if changed {
            rig.file(Right, &right, b"changed since the review").await;
        }

        let (events, _) = rig.run(vec![step]).await;

        completed_once(&events);
        let expected: &[u8] = if changed { b"changed since the review" } else { b"left" };
        assert_eq!(
            rig.read(Right, &right).await.as_deref(),
            Some(expected),
            "changed: {changed}"
        );
    }
}

/// The finished run counts what it left out per reason, one it decided itself and one
/// it met after the other (#2289).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_run_counts_its_skips_per_reason() {
    let rig = Rig::mem_mem().await;
    rig.file(Left, "edited.txt", b"abc").await;
    rig.file(Left, "edited-too.txt", b"abc").await;
    rig.file(Left, "fine.txt", b"fine").await;
    rig.file(Right, "old/reviewed.txt", b"r").await;
    let steps = vec![
        rig.copy(Left, "edited.txt", false).await,
        rig.copy(Left, "edited-too.txt", false).await,
        rig.copy(Left, "fine.txt", false).await,
        rig.delete(Right, "old/reviewed.txt", SyncDeleteHow::Permanent).await,
        rig.delete(Right, "old", SyncDeleteHow::Permanent).await,
    ];
    rig.file(Left, "edited.txt", b"abc, and more").await;
    rig.file(Left, "edited-too.txt", b"abc, and more").await;
    rig.file(Right, "old/new.txt", b"appeared since").await;

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 3);
    assert_eq!(
        reasons(&events),
        [(SkipReason::DirNotEmpty, 1), (SkipReason::Drift, 2)],
        "in the order they came up"
    );
}

/// A run copies through the engine that sends no other program's data streams (Windows), so its
/// completion says how many items landed without theirs, both ways together, and nothing for the
/// rest a server can't keep: a run repeats (#2321).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_says_how_many_items_landed_without_another_programs_streams() {
    use cmdr_fs::metadata::{CarriedMetadata, MetadataCaps, MetadataClasses, UserFlags};
    use cmdr_fs::volume::InMemoryVolume;

    let disk = |name| {
        in_memory(name).with_metadata_caps(MetadataCaps {
            reports: MetadataClasses::OTHER_STREAMS | MetadataClasses::FLAGS,
            ..MetadataCaps::NONE
        })
    };
    let rig = Rig::with(disk("Left"), disk("Right")).await;
    let mut steps = Vec::new();
    for (side, name, other_streams) in [
        (Left, "tagged.txt", true),
        (Left, "plain.txt", false),
        (Right, "back.txt", true),
    ] {
        rig.file(side, name, b"bytes").await;
        let volume = rig.volume(side).as_any().downcast_ref::<InMemoryVolume>();
        volume.expect("an in-memory side").set_carried_metadata(
            &rig.path(side, name),
            CarriedMetadata {
                other_streams,
                flags: UserFlags::HIDDEN,
                ..CarriedMetadata::default()
            },
        );
        steps.push(rig.copy(side, name, false).await);
    }

    let (events, _) = rig.run(steps).await;

    completed_once(&events);
    let left = events.complete.lock_ignore_poison()[0].metadata_left_behind.clone();
    let expected = MetadataLeftBehind {
        classes: vec![LostMetadata {
            class: LostMetadataClass::AlternateStreams,
            item_count: 2,
        }],
    };
    assert_eq!(left, Some(expected));
}
