//! A new folder `dir.` synchronized to a FAT or exFAT stick on Linux, whose driver holds it as
//! `dir` with no error (#2296). Its rows land one by one (one `.DS_Store` the comparison left out
//! is enough), so `dir.` is a destination folder here, not an item: the run asks about it before
//! anything is made or looked up, and what's in `dir` stays as it was.
#![cfg(unix)] // Only macOS and Linux hold a new folder to the rules (`refused_destination.rs`).

use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::{OperationId, SkipReason};

use super::SyncSide::{Left, Right};
use super::SyncStep;
use super::test_support::{Rig, WAIT, in_memory, settled, verdict_for};
use crate::event_sinks::CollectorEventSink;
use crate::fat_on_linux_test_support::FatOnLinux;
use crate::target_binding::TargetExpectation;
use crate::transfer::volume::failed_path_text;
use crate::types::{ConflictId, ConflictResolution, SourceItemOutcome, WriteOperationError};

const LEFT_OUT: Option<(SourceItemOutcome, Option<SkipReason>)> =
    Some((SourceItemOutcome::Skipped, Some(SkipReason::NameRefused)));
const DONE: Option<(SourceItemOutcome, Option<SkipReason>)> = Some((SourceItemOutcome::Done, None));

/// What the user already has in `dir` on the stick.
const THEIRS: &[u8] = b"the user's own bytes";

/// A rig whose right side is the stick, with the user's `dir` on it or without.
async fn rig_with_a_stick(with_dir: bool) -> Rig {
    let mut rig = Rig::mem_mem().await;
    let stick: Arc<dyn Volume> = Arc::new(FatOnLinux::over(in_memory("Right")));
    rig.engine.volumes().register("right", Arc::clone(&stick));
    rig.right = stick;
    rig.mkdir(Right, "").await;
    if with_dir {
        rig.file(Right, "dir/a.txt", THEIRS).await;
        rig.file(Right, "dir/sub/b.txt", THEIRS).await;
    }
    rig
}

/// A new file from the left. The comparison reads LISTINGS, and the stick lists no `dir.`, so the
/// plan saw nothing at the landing, whatever a lookup there answers.
async fn new_file(rig: &Rig, rel: &str) -> SyncStep {
    rig.file(Left, rel, b"incoming").await;
    SyncStep::Copy {
        from: Left,
        rel_path: rel.to_string(),
        landing_rel_path: None,
        overwrite: false,
        source: rig.fingerprint(Left, rel).await,
        target: TargetExpectation::Absent,
        size_hint: None,
        replacement: None,
    }
}

async fn question(events: &CollectorEventSink) -> ConflictId {
    wait_until_async(WAIT, "the question, or an ending without one", || {
        !events.conflicts.lock_ignore_poison().is_empty() || !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    let conflicts = events.conflicts.lock_ignore_poison();
    conflicts.first().expect("the run asks about the folder").conflict_id
}

/// Every name on the stick below its root, sorted.
async fn on_the_stick(rig: &Rig) -> Vec<String> {
    let (mut found, mut open) = (Vec::new(), vec![String::new()]);
    while let Some(folder) = open.pop() {
        for row in rig
            .right
            .list_directory(&rig.path(Right, &folder), None)
            .await
            .expect("listed")
        {
            let rel = [&folder, row.name.as_str()]
                .iter()
                .filter(|part| !part.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join("/");
            if row.is_directory {
                open.push(rel.clone());
            }
            found.push(rel);
        }
    }
    found.sort();
    found
}

/// Runs `rows` plus a good file, answers the one question with a Skip, and holds that only the
/// good file landed.
async fn skips_the_folder_and_touches_nothing_else(rows: &[&str], refused: &str, with_dir: bool) {
    let rig = rig_with_a_stick(with_dir).await;
    let before = on_the_stick(&rig).await;
    let mut steps = Vec::new();
    for rel in rows {
        steps.push(new_file(&rig, rel).await);
    }
    steps.push(new_file(&rig, "fine.txt").await);

    let (events, started) = rig.start(steps).await;
    let asked = question(&events).await;
    rig.engine.resolve_write_conflict(
        &OperationId::from_wire(started.operation_id),
        asked,
        ConflictResolution::Skip,
        false,
    );
    settled(&events).await;

    let questions = events.conflicts.lock_ignore_poison().clone();
    assert_eq!(questions.len(), 1, "one question for the folder: {questions:?}");
    assert!(questions[0].source_is_directory);
    assert_eq!(questions[0].source_path, failed_path_text(&rig.path(Left, refused)));
    assert_eq!(
        questions[0].destination_path,
        failed_path_text(&rig.path(Right, refused))
    );
    for rel in rows {
        assert_eq!(verdict_for(&events, &rig.path(Left, rel)), LEFT_OUT, "{rel}");
    }
    assert_eq!(verdict_for(&events, &rig.path(Left, "fine.txt")), DONE);
    let complete = events.complete.lock_ignore_poison()[0].clone();
    assert_eq!(
        (complete.files_processed, complete.files_skipped),
        (rows.len() + 1, rows.len())
    );

    let mut expected = before;
    expected.push("fine.txt".into());
    expected.sort();
    assert_eq!(on_the_stick(&rig).await, expected, "nothing but the good file landed");
    if with_dir {
        assert_eq!(rig.read(Right, "dir/a.txt").await.as_deref(), Some(THEIRS));
        assert_eq!(rig.read(Right, "dir/sub/b.txt").await.as_deref(), Some(THEIRS));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_ending_in_a_period_never_lands_in_the_one_without() {
    skips_the_folder_and_touches_nothing_else(&["dir./a.txt", "dir./new.txt"], "dir.", true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_ending_in_a_period_makes_none_without_it() {
    skips_the_folder_and_touches_nothing_else(&["dir./a.txt", "dir./new.txt"], "dir.", false).await;
}

/// The folder asked about is the one whose name is refused, not the one the rows land in, and
/// finding it makes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_below_one_ending_in_a_period_asks_about_that_one() {
    for with_dir in [true, false] {
        skips_the_folder_and_touches_nothing_else(&["dir./sub/b.txt", "dir./sub/c.txt"], "dir.", with_dir).await;
    }
}

/// A Skip covers every later batch under the folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_answer_covers_every_depth_of_the_folder() {
    skips_the_folder_and_touches_nothing_else(&["dir./a.txt", "dir./sub/b.txt", "dir./sub/deep./c.txt"], "dir.", true)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_ends_the_run_naming_the_folder() {
    let rig = rig_with_a_stick(true).await;
    let before = on_the_stick(&rig).await;
    let steps = vec![new_file(&rig, "dir./sub/c.txt").await];

    let (events, started) = rig.start(steps).await;
    let asked = question(&events).await;
    rig.engine.resolve_write_conflict(
        &OperationId::from_wire(started.operation_id),
        asked,
        ConflictResolution::Stop,
        false,
    );
    settled(&events).await;

    let error = events.errors.lock_ignore_poison()[0].error.clone();
    let folder = failed_path_text(&rig.path(Right, "dir."));
    assert!(
        matches!(&error, WriteOperationError::InvalidName { path, .. } if *path == folder),
        "{error:?}"
    );
    assert_eq!(on_the_stick(&rig).await, before);
}

/// The folder copied as ONE item asks too, where the lookup of `dir.` answered for `dir` and the
/// run left it out as "changed since".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_copied_whole_asks_with_a_look_alike_there() {
    let rig = rig_with_a_stick(true).await;
    let before = on_the_stick(&rig).await;
    rig.file(Left, "dir./a.txt", b"incoming").await;
    let steps = vec![SyncStep::Copy {
        from: Left,
        rel_path: "dir.".into(),
        landing_rel_path: None,
        overwrite: false,
        source: rig.fingerprint(Left, "dir.").await,
        target: TargetExpectation::Absent,
        size_hint: None,
        replacement: None,
    }];

    let (events, started) = rig.start(steps).await;
    let asked = question(&events).await;
    rig.engine.resolve_write_conflict(
        &OperationId::from_wire(started.operation_id),
        asked,
        ConflictResolution::Skip,
        false,
    );
    settled(&events).await;

    assert_eq!(verdict_for(&events, &rig.path(Left, "dir.")), LEFT_OUT);
    assert_eq!(on_the_stick(&rig).await, before);
}

/// A stick mounted INSIDE the synchronized folder, on a disk that keeps every name: each folder
/// answers by the disk it's on, whichever one the run reached first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stick_mounted_inside_the_folder_answers_for_its_own_names_only() {
    for stick_first in [false, true] {
        let mut rig = Rig::mem_mem().await;
        let disk: Arc<dyn Volume> = Arc::new(FatOnLinux::mounted_at(in_memory("Right"), rig.path(Right, "stick")));
        rig.engine.volumes().register("right", Arc::clone(&disk));
        rig.right = disk;
        rig.mkdir(Right, "").await;
        rig.file(Right, "stick/dir/a.txt", THEIRS).await;
        let mut rows = ["kept./x.txt", "stick/dir./new.txt"];
        if stick_first {
            rows.reverse();
        }
        let steps = vec![new_file(&rig, rows[0]).await, new_file(&rig, rows[1]).await];

        let (events, started) = rig.start(steps).await;
        let asked = question(&events).await;
        rig.engine.resolve_write_conflict(
            &OperationId::from_wire(started.operation_id),
            asked,
            ConflictResolution::Skip,
            false,
        );
        settled(&events).await;

        let questions = events.conflicts.lock_ignore_poison().clone();
        assert_eq!(questions.len(), 1, "stick_first={stick_first}: {questions:?}");
        assert_eq!(
            questions[0].destination_path,
            failed_path_text(&rig.path(Right, "stick/dir."))
        );
        assert_eq!(
            on_the_stick(&rig).await,
            ["kept.", "kept./x.txt", "stick", "stick/dir", "stick/dir/a.txt"],
            "stick_first={stick_first}"
        );
    }
}
