//! What a local move REPORTS while it runs: the phases it announces and the
//! counts under them.
//!
//! Split out of `move_op_tests.rs`, which owns what a move DOES to the files.
//! The subjects are separate enough that neither suite is read for the other's
//! reason, and the sibling `volume/` engine draws the same line
//! (`volume/move_progress_tests.rs`).
//!
//! Both engines report, and both are covered here: `move_with_staging` for a
//! move between filesystems (scan, copy, flush, then the source sweep) and
//! `move_with_rename` for one within a filesystem (which only flushes the
//! directories the renames touched).

use super::cross_fs::move_with_staging;
use super::test_support::{make_state, run_cross_fs_move, run_same_fs_move};
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, WriteOperationConfig, WriteOperationPhase};
use cmdr_operation_log::types::OperationId;
use std::fs;

/// Cross-FS local move of a single file must emit at least one `Copying`-
/// phase progress event with `files_done == N`. `move_with_staging` doesn't
/// use the transfer driver — it has its own copy loop calling
/// `copy_single_item` per file. The per-file milestone has to live inside
/// `copy_single_item` so both this loop and the driver-driven loop see it.
///
/// Uses `progress_interval_ms: 200` (production default) to keep the
/// throttle window active. Pre-fix the test reliably sees zero Copying
/// events with `files_done = 1` (the chunked progress callback absorbs the
/// throttle, the milestone is missing); post-fix `copy_single_item` fires
/// the milestone unconditionally so the assertion holds.
#[test]
fn cross_fs_local_move_single_file_reaches_files_done_n() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_dir = tmp.path().join("src");
    let dst_dir = tmp.path().join("dst");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&dst_dir).unwrap();

    let src_file = src_dir.join("file.bin");
    fs::write(&src_file, vec![0u8; 1_048_576]).unwrap();

    let events = Arc::new(CollectorEventSink::new());
    let state = make_state(&engine, 200);
    let config = WriteOperationConfig::default();

    let result = move_with_staging(
        &*events,
        &OperationId::from_wire("op-cross-fs-move-files-n"),
        &state,
        std::slice::from_ref(&src_file),
        &dst_dir,
        &config,
        0,
    );
    assert!(result.is_ok(), "expected Ok, got {:?}", result);

    // Move semantics: source gone, dest has the file.
    assert!(!src_file.exists(), "source should be removed after move");
    let dst_file = dst_dir.join("file.bin");
    assert!(dst_file.exists(), "destination should hold the moved file");

    let progress = events.progress.lock().unwrap();
    let copying: Vec<_> = progress
        .iter()
        .filter(|p| p.phase == WriteOperationPhase::Copying)
        .collect();
    let saw_files_done_n = copying.iter().any(|p| p.files_done == 1);
    assert!(
        saw_files_done_n,
        "cross-FS local move: expected at least one Copying event with files_done = 1, got {:?}",
        copying.iter().map(|e| (e.files_done, e.bytes_done)).collect::<Vec<_>>(),
    );
    // The milestone event accounts for the full file.
    let milestone = copying
        .iter()
        .find(|p| p.files_done == 1)
        .expect("at least one Copying event with files_done = 1");
    assert_eq!(milestone.bytes_done, 1_048_576);

    let complete = events.complete.lock().unwrap();
    assert_eq!(complete[0].files_processed, 1);
    assert_eq!(complete[0].bytes_processed, 1_048_576);
}

/// A cross-FS local move must emit a `Flushing`-phase progress event before
/// `write-complete`. The staging copy lands real bytes that must be durable
/// before we delete the sources — on a move, a non-durable "complete" is
/// data loss (gone from source, not yet on disk at dest). The Flushing event
/// is the user-visible "Writing the last piece…" state and the observable
/// proxy for the end-of-op `fdatasync` over the moved destinations.
#[test]
fn cross_fs_local_move_emits_flushing_phase_before_complete() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_dir = tmp.path().join("src");
    let dst_dir = tmp.path().join("dst");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&dst_dir).unwrap();

    let src_file = src_dir.join("file.bin");
    fs::write(&src_file, vec![0u8; 4096]).unwrap();

    let events = Arc::new(CollectorEventSink::new());
    let state = make_state(&engine, 200);
    let config = WriteOperationConfig::default();

    let result = move_with_staging(
        &*events,
        &OperationId::from_wire("op-cross-fs-move-flushing"),
        &state,
        std::slice::from_ref(&src_file),
        &dst_dir,
        &config,
        0,
    );
    assert!(result.is_ok(), "expected Ok, got {:?}", result);

    assert!(!src_file.exists(), "source should be removed after move");
    let dst_file = dst_dir.join("file.bin");
    assert!(dst_file.exists(), "destination should hold the moved file");

    let progress = events.progress.lock().unwrap();
    let saw_flushing = progress.iter().any(|p| p.phase == WriteOperationPhase::Flushing);
    assert!(
        saw_flushing,
        "cross-FS move: expected a Flushing-phase progress event, got phases {:?}",
        progress.iter().map(|p| p.phase).collect::<Vec<_>>(),
    );

    let complete = events.complete.lock().unwrap();
    assert_eq!(complete.len(), 1, "exactly one write-complete");
}

/// Phase 4 — deleting the originals, once the destinations are durable — must
/// report itself, because it is real, unbounded work: one `remove_file` or
/// `remove_dir_all` per top-level source, over however large a tree.
///
/// While it ran silently the last progress the frontend had was the copy phase's
/// `files_done == files_total`, so the dialog sat at "100%" (and, if the user
/// pressed Pause, at "Paused" over a full bar) with the whole source sweep still
/// ahead. Its own `Deleting` phase gives the readout a denominator that means
/// something and gives the dialog a phase to name.
#[test]
fn cross_fs_local_move_reports_the_source_deletion_instead_of_sitting_at_full() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_dir = tmp.path().join("src");
    let dst_dir = tmp.path().join("dst");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&dst_dir).unwrap();

    // Three top-level sources, so the cleanup bar has somewhere to travel.
    let sources: Vec<_> = ["a.bin", "b.bin", "c.bin"]
        .iter()
        .map(|name| {
            let path = src_dir.join(name);
            fs::write(&path, vec![0u8; 4096]).unwrap();
            path
        })
        .collect();

    let events = Arc::new(CollectorEventSink::new());
    let state = make_state(&engine, 200);
    let config = WriteOperationConfig::default();

    let result = move_with_staging(
        &*events,
        &OperationId::from_wire("op-cross-fs-move-cleanup"),
        &state,
        &sources,
        &dst_dir,
        &config,
        0,
    );
    assert!(result.is_ok(), "expected Ok, got {:?}", result);

    let progress = events.progress.lock().unwrap();
    let deleting: Vec<_> = progress
        .iter()
        .filter(|p| p.phase == WriteOperationPhase::Deleting)
        .collect();
    assert!(
        !deleting.is_empty(),
        "cross-FS move: expected Deleting-phase progress for the source sweep, got phases {:?}",
        progress.iter().map(|p| p.phase).collect::<Vec<_>>(),
    );

    // The denominator is the top-level sources it iterates, and the sweep opens
    // at zero rather than inheriting the copy's full bar.
    assert!(
        deleting.iter().all(|p| p.files_total == sources.len()),
        "every cleanup tick counts against the sources it will remove, got {:?}",
        deleting
            .iter()
            .map(|p| (p.files_done, p.files_total))
            .collect::<Vec<_>>(),
    );
    assert_eq!(
        deleting.first().map(|p| p.files_done),
        Some(0),
        "the sweep opens at zero"
    );
    assert_eq!(
        deleting.last().map(|p| p.files_done),
        Some(sources.len()),
        "and closes having accounted for every source",
    );

    // No bytes move in this phase, so the readout drops its size bar rather than
    // showing one frozen at whatever the copy left.
    assert!(
        deleting.iter().all(|p| p.bytes_total == 0 && p.bytes_done == 0),
        "the cleanup sweep transfers no bytes",
    );

    // Ordering: the flush that makes the destinations durable comes first.
    let flushing_at = progress
        .iter()
        .position(|p| p.phase == WriteOperationPhase::Flushing)
        .expect("a Flushing-phase event");
    let deleting_at = progress
        .iter()
        .position(|p| p.phase == WriteOperationPhase::Deleting)
        .expect("a Deleting-phase event");
    assert!(
        flushing_at < deleting_at,
        "the originals go only after the destinations are durable",
    );
}

/// A same-FS move announces its closing flush too, so the FE's state machine
/// shows "Writing the last piece…" for both move kinds. What it flushes is the
/// directories the renames touched, not the moved files (`touched_directories`),
/// and this event is the observable proxy for that pass.
#[test]
fn same_fs_local_move_emits_flushing_phase_before_complete() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_dir = tmp.path().join("src");
    let dst_dir = tmp.path().join("dst");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&dst_dir).unwrap();

    let src_file = src_dir.join("file.bin");
    fs::write(&src_file, vec![0u8; 4096]).unwrap();

    let events = run_same_fs_move(
        &engine,
        std::slice::from_ref(&src_file),
        &dst_dir,
        ConflictResolution::Stop,
        "op-same-fs-move-flushing",
    )
    .expect("the move should land");

    assert!(!src_file.exists(), "the rename took the source with it");
    assert!(dst_dir.join("file.bin").exists(), "and the destination holds it");

    let progress = events.progress.lock().unwrap();
    assert!(
        progress.iter().any(|p| p.phase == WriteOperationPhase::Flushing),
        "same-FS move: expected a Flushing-phase progress event, got phases {:?}",
        progress.iter().map(|p| p.phase).collect::<Vec<_>>(),
    );
    assert_eq!(events.complete.lock().unwrap().len(), 1, "exactly one write-complete");
}

/// `files_processed` counts what was skipped too, in both move engines: the toast subtracts the
/// one from the other, and once read "moved -1, skipped 1".
#[test]
fn a_move_that_skips_everything_counts_it_as_processed() {
    for cross_fs in [false, true] {
        let engine = TestOperations::new();
        let tmp = tempfile::tempdir().expect("tempdir");
        let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("a.txt"), b"new").unwrap();
        fs::write(dst.join("a.txt"), b"old").unwrap();
        let sources = [src.join("a.txt")];
        let skip = ConflictResolution::Skip;

        let events = if cross_fs {
            run_cross_fs_move(&engine, &sources, &dst, skip, "all-skipped-cross")
        } else {
            run_same_fs_move(&engine, &sources, &dst, skip, "all-skipped-same")
        }
        .expect("the move ends well");

        let complete = events.complete.lock().unwrap();
        assert_eq!(
            (complete[0].files_processed, complete[0].files_skipped),
            (1, 1),
            "cross_fs={cross_fs}"
        );
    }
}

/// What one move of `sources` into `dst` says at its end: processed, skipped, and the picked
/// items that landed nothing (files, folders).
fn totals_of(
    cross_fs: bool,
    sources: &[PathBuf],
    dst: &Path,
    resolution: ConflictResolution,
) -> (usize, usize, (usize, usize)) {
    let engine = TestOperations::new();
    let run = if cross_fs { run_cross_fs_move } else { run_same_fs_move };
    let events = run(&engine, sources, dst, resolution, "totals").expect("the move ends well");
    let complete = events.complete.lock().unwrap();
    let top = complete[0]
        .top_level_skipped
        .expect("a local move says which picked items stayed");
    (
        complete[0].files_processed,
        complete[0].files_skipped,
        (top.files, top.folders),
    )
}

/// `src` and `dst` side by side in a temp folder, for [`totals_of`].
fn two_folders() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    (tmp, src, dst)
}

/// A picked file that stayed is told apart from one that went, whichever engine ran: the toast
/// words "moved 1 file, skipped 1" from it, and read "moved 2 files, skipped 1".
#[test]
fn a_picked_file_that_stayed_counts_as_skipped_in_both_engines() {
    for cross_fs in [false, true] {
        let (_tmp, src, dst) = two_folders();
        fs::write(src.join("a.txt"), b"new").unwrap();
        fs::write(src.join("b.txt"), b"new").unwrap();
        fs::write(dst.join("a.txt"), b"old").unwrap();
        let sources = [src.join("a.txt"), src.join("b.txt")];
        let totals = totals_of(cross_fs, &sources, &dst, ConflictResolution::Skip);
        assert_eq!(totals, (2, 1, (1, 0)), "cross_fs={cross_fs}");
    }
}

/// A skipped folder keeps all it holds, so nothing in it counts as moved.
#[test]
fn a_folder_that_stayed_counts_nothing_in_it_as_moved() {
    for (cross_fs, held) in [(false, 3), (true, 3), (false, 0), (true, 0)] {
        let (_tmp, src, dst) = two_folders();
        fs::create_dir(src.join("d")).unwrap();
        for file in 0..held {
            fs::write(src.join("d").join(format!("{file}.txt")), b"new").unwrap();
        }
        fs::write(dst.join("d"), b"a file of that name").unwrap();
        let (processed, skipped, top) = totals_of(cross_fs, &[src.join("d")], &dst, ConflictResolution::Skip);
        assert_eq!(processed, skipped, "cross_fs={cross_fs}, holding {held}: nothing moved");
        assert_eq!(
            (skipped > 0, top),
            (true, (0, 1)),
            "cross_fs={cross_fs}, holding {held}"
        );
    }
}

/// A merge counts what stayed inside it, a whole folder there too.
#[test]
fn a_merge_counts_what_stayed_inside_it() {
    for cross_fs in [false, true] {
        let (_tmp, src, dst) = two_folders();
        fs::create_dir_all(src.join("d/sub")).unwrap();
        for file in ["d/new.txt", "d/taken.txt", "d/sub/1.txt", "d/sub/2.txt"] {
            fs::write(src.join(file), b"new").unwrap();
        }
        fs::create_dir(dst.join("d")).unwrap();
        fs::write(dst.join("d/taken.txt"), b"old").unwrap();
        fs::write(dst.join("d/sub"), b"a file of that name").unwrap();
        let totals = totals_of(cross_fs, &[src.join("d")], &dst, ConflictResolution::Skip);
        // One drive counts the folder as one item, two count the files in it.
        let expected = if cross_fs { (4, 3, (0, 0)) } else { (3, 2, (0, 0)) };
        assert_eq!(totals, expected, "cross_fs={cross_fs}");
    }
}

/// A merge that leaves every child where it was moved nothing.
#[test]
fn a_merge_that_moves_nothing_counts_the_folder_as_skipped() {
    for cross_fs in [false, true] {
        let (_tmp, src, dst) = two_folders();
        for side in [&src, &dst] {
            fs::create_dir(side.join("d")).unwrap();
            fs::write(side.join("d/a.txt"), b"one").unwrap();
            fs::write(side.join("d/b.txt"), b"two").unwrap();
        }
        let totals = totals_of(cross_fs, &[src.join("d")], &dst, ConflictResolution::Skip);
        assert_eq!(totals, (2, 2, (0, 1)), "cross_fs={cross_fs}");
    }
}
