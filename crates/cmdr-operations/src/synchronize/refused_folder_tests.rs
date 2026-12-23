//! A folder whose name the destination can't store, when its rows land one by one (one
//! `.DS_Store` the comparison left out is enough): one question about the folder, whose
//! answer covers everything under it, and a count that says what stayed behind.

use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::staging::MAX_SCRATCH_NAME_BYTES;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::{OperationId, SkipReason};

use super::SyncSide::{Left, Right};
use super::test_support::{Rig, WAIT, in_memory, settled, verdict_for};
use super::{SyncDeleteHow, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::transfer::volume::{FaultyVolume, failed_path_text};
use crate::types::{ConflictId, ConflictResolution, SourceItemOutcome, WriteOperationError};

const LEFT_OUT: Option<(SourceItemOutcome, Option<SkipReason>)> =
    Some((SourceItemOutcome::Skipped, Some(SkipReason::NameRefused)));
const DONE: Option<(SourceItemOutcome, Option<SkipReason>)> = Some((SourceItemOutcome::Done, None));

/// A name over what an encrypted share stores.
fn too_long(tag: &str) -> String {
    format!("{tag}{}", "a long title ".repeat(12).trim_end())
}

/// A rig whose right side can't store a long name. `on_lookup`: it refuses one before looking
/// too, as Samba and a local disk do.
async fn rig_with_a_short_name_limit(on_lookup: bool) -> Rig {
    let mut rig = Rig::mem_mem().await;
    let share = FaultyVolume::wrapping(Arc::new(in_memory("Right"))).refusing_names_longer_than(MAX_SCRATCH_NAME_BYTES);
    let share: Arc<dyn Volume> = if on_lookup {
        share.refusing_them_on_lookup().arc()
    } else {
        share.arc()
    };
    rig.engine.volumes().register("right", Arc::clone(&share));
    rig.right = share;
    rig.mkdir(Right, "").await;
    rig
}

/// A new file from the left, whose landing the plan saw nothing at.
async fn new_file(rig: &Rig, rel: &str) -> SyncStep {
    rig.file(Left, rel, b"bytes").await;
    SyncStep::Copy {
        from: Left,
        rel_path: rel.to_string(),
        landing_rel_path: None,
        overwrite: false,
        source: rig.fingerprint(Left, rel).await,
        target: super::TargetExpectation::Absent,
        size_hint: None,
        replacement: None,
    }
}

async fn question(events: &CollectorEventSink, count: usize) -> ConflictId {
    wait_until_async(WAIT, "the refused-name question", || {
        events.conflicts.lock_ignore_poison().len() >= count
    })
    .await;
    events.conflicts.lock_ignore_poison()[count - 1].conflict_id
}

/// The rows under one refused folder, at two depths, with a good file after them.
struct RefusedFolder {
    folder: String,
    rows: [String; 3],
    steps: Vec<SyncStep>,
}

async fn a_refused_folder_of_rows(rig: &Rig) -> RefusedFolder {
    let folder = format!("music/{}", too_long("live "));
    let rows = [
        format!("{folder}/a.flac"),
        format!("{folder}/b.flac"),
        format!("{folder}/disc 2/c.flac"),
    ];
    let mut steps = Vec::new();
    for rel in &rows {
        steps.push(new_file(rig, rel).await);
    }
    steps.push(new_file(rig, "music/fine.flac").await);
    RefusedFolder { folder, rows, steps }
}

/// One question, naming the folder itself, and a Skip leaves out what's under it at every depth;
/// the rest of the run carries on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skipped_folder_leaves_out_its_rows_and_the_run_goes_on() {
    for on_lookup in [false, true] {
        let rig = rig_with_a_short_name_limit(on_lookup).await;
        let refused = a_refused_folder_of_rows(&rig).await;

        let (events, started) = rig.start(refused.steps).await;
        let asked = question(&events, 1).await;
        rig.engine.resolve_write_conflict(
            &OperationId::from_wire(started.operation_id),
            asked,
            ConflictResolution::Skip,
            false,
        );
        settled(&events).await;

        let questions = events.conflicts.lock_ignore_poison().clone();
        assert_eq!(questions.len(), 1, "on_lookup={on_lookup}: {questions:?}");
        assert!(questions[0].source_is_directory);
        assert_eq!(
            questions[0].source_path,
            failed_path_text(&rig.path(Left, &refused.folder))
        );
        assert_eq!(
            questions[0].destination_path,
            failed_path_text(&rig.path(Right, &refused.folder))
        );
        for rel in &refused.rows {
            assert_eq!(verdict_for(&events, &rig.path(Left, rel)), LEFT_OUT, "{rel}");
        }
        assert_eq!(verdict_for(&events, &rig.path(Left, "music/fine.flac")), DONE);
        assert!(rig.read(Right, "music/fine.flac").await.is_some());
        let complete = events.complete.lock_ignore_poison();
        assert_eq!((complete[0].files_processed, complete[0].files_skipped), (4, 3));
    }
}

/// "Skip all" holds for a folder too, and it's one latch with the files'.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skip_all_covers_later_folders_and_files() {
    let rig = rig_with_a_short_name_limit(true).await;
    let (one, two, three) = (
        format!("{}/a.flac", too_long("one ")),
        format!("{}/a.flac", too_long("two ")),
        too_long("three "),
    );
    let steps = vec![
        new_file(&rig, &one).await,
        new_file(&rig, &two).await,
        new_file(&rig, &three).await,
    ];

    let (events, started) = rig.start(steps).await;
    let asked = question(&events, 1).await;
    rig.engine.resolve_write_conflict(
        &OperationId::from_wire(started.operation_id),
        asked,
        ConflictResolution::Skip,
        true,
    );
    settled(&events).await;

    assert_eq!(events.conflicts.lock_ignore_poison().len(), 1);
    for rel in [&one, &two, &three] {
        assert_eq!(verdict_for(&events, &rig.path(Left, rel)), LEFT_OUT, "{rel}");
    }
}

/// Stop ends the run with the refusal of the folder asked about.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_ends_the_run_naming_the_folder() {
    let rig = rig_with_a_short_name_limit(true).await;
    let refused = a_refused_folder_of_rows(&rig).await;

    let (events, started) = rig.start(refused.steps).await;
    let asked = question(&events, 1).await;
    rig.engine.resolve_write_conflict(
        &OperationId::from_wire(started.operation_id),
        asked,
        ConflictResolution::Stop,
        false,
    );
    settled(&events).await;

    let errors = events.errors.lock_ignore_poison();
    assert_eq!(errors.len(), 1);
    let folder = failed_path_text(&rig.path(Right, &refused.folder));
    assert!(
        matches!(&errors[0].error, WriteOperationError::InvalidName { path, .. } if *path == folder),
        "{:?}",
        errors[0].error
    );
    assert!(events.complete.lock_ignore_poison().is_empty());
    assert!(
        events.source_items_done.lock_ignore_poison().is_empty(),
        "nothing was settled"
    );
}

/// A cancel at the question is a cancel, ❌ never a skip or an error, and counts what was done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_at_the_question_counts_what_was_done() {
    let rig = rig_with_a_short_name_limit(true).await;
    let first = new_file(&rig, "first.flac").await;
    let refused = a_refused_folder_of_rows(&rig).await;
    let steps = std::iter::once(first).chain(refused.steps).collect();

    let (events, started) = rig.start(steps).await;
    question(&events, 1).await;
    rig.engine
        .cancel_write_operation(&OperationId::from_wire(started.operation_id), false);
    settled(&events).await;

    let cancelled = events.cancelled.lock_ignore_poison();
    assert_eq!(cancelled.len(), 1);
    assert_eq!(cancelled[0].files_processed, 1);
    assert!(events.errors.lock_ignore_poison().is_empty());
}

/// A new folder that copies whole lands in part: the file left out inside it is in the count,
/// ❌ never lost behind a folder that reads as done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_left_out_inside_a_copied_folder_is_counted() {
    let rig = rig_with_a_short_name_limit(true).await;
    rig.file(Left, "album/fine.flac", b"bytes").await;
    rig.file(Left, &format!("album/{}", too_long("")), b"bytes").await;
    let steps = vec![rig.copy(Left, "album", false).await];

    let (events, started) = rig.start(steps).await;
    let asked = question(&events, 1).await;
    rig.engine.resolve_write_conflict(
        &OperationId::from_wire(started.operation_id),
        asked,
        ConflictResolution::Skip,
        false,
    );
    settled(&events).await;

    assert_eq!(verdict_for(&events, &rig.path(Left, "album")), DONE);
    let complete = events.complete.lock_ignore_poison();
    assert_eq!((complete[0].files_processed, complete[0].files_skipped), (2, 1));
}

/// A delete whose lookup is refused for the name isn't "already gone": it stays, and says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_never_reads_a_refused_name_as_already_gone() {
    let mut rig = Rig::mem_mem().await;
    let long = too_long("");
    rig.file(Right, &long, b"bytes").await;
    let step = rig.delete(Right, &long, SyncDeleteHow::Permanent).await;
    let share = Arc::new(in_memory("Right"));
    share
        .create_directory_all(&rig.path(Right, ""))
        .await
        .expect("the root");
    share
        .create_file(&rig.path(Right, &long), b"bytes")
        .await
        .expect("a file");
    let refusing: Arc<dyn Volume> = FaultyVolume::wrapping(Arc::clone(&share))
        .refusing_names_longer_than(MAX_SCRATCH_NAME_BYTES)
        .refusing_them_on_lookup()
        .arc();
    rig.engine.volumes().register("right", Arc::clone(&refusing));
    rig.right = refusing;

    let (events, _) = rig.run(vec![step]).await;

    assert_eq!(
        verdict_for(&events, &rig.path(Right, &long)),
        Some((SourceItemOutcome::Skipped, Some(SkipReason::UnverifiablePrecondition)))
    );
    assert!(share.exists(&rig.path(Right, &long)).await, "still there");
}
