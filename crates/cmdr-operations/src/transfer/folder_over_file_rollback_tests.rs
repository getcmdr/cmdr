//! What a folder→file Overwrite owes the file it displaced, until the whole
//! operation commits.
//!
//! **Data-safety contract pinned here.** Replacing a file with a folder is not
//! over when the folder appears: `copy_single_item` creates the directory the
//! moment the first child needs a parent, and the subtree lands leaf by leaf
//! over the rest of the operation. So the user's file has to stay recoverable
//! for that whole stretch, and the directory that took its place has to be in
//! the ledger — otherwise a cancel-with-rollback (or a failure) leaves an empty
//! `X/` where an `X` file used to be, with nothing to put back and nothing to
//! remove.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::super::event_sinks::{CollectorEventSink, OperationEventSink};
use super::super::state::{ConflictResolutionResponse, OperationIntent, WriteOperationState};
use super::super::types::{
    ConflictInfo, ConflictResolution, DryRunResult, ScanProgressEvent, WriteCancelledEvent, WriteCompleteEvent,
    WriteConflictResolvedEvent, WriteErrorEvent, WriteOperationConfig, WriteOperationPhase, WriteProgressEvent,
    WriteSettledEvent, WriteSourceItemDoneEvent,
};
use super::copy::copy_files_with_progress_inner;
use crate::testing::TestOperations;
use cmdr_fs::testing::TestDir;

/// Answers the folder→file clash with Overwrite (the explicit consent a blanket
/// policy doesn't have), then asks for `then` as soon as the first leaf has
/// landed — the shape of a person clicking Cancel (and choosing "put it back",
/// for a rollback) one file into a folder that's replacing their file.
struct AnswerThenRollBack {
    inner: CollectorEventSink,
    state: Arc<WriteOperationState>,
    asked: AtomicBool,
    then: OperationIntent,
    /// Presses Cancel again as the rollback starts.
    stops_the_rollback: bool,
}

impl OperationEventSink for AnswerThenRollBack {
    fn emit_conflict(&self, e: crate::ArmedConflict) {
        let clash = e.conflict_id;
        self.inner.emit_conflict(e);
        let _ = self.state.conflict_slot.answer(
            clash,
            ConflictResolutionResponse {
                resolution: ConflictResolution::Overwrite,
                apply_to_all: false,
            },
        );
    }
    fn emit_progress(&self, e: WriteProgressEvent) {
        // One COPIED file in, and only once. The phase matters: the scan emits
        // its own progress with a rising `files_done`, and flipping there would
        // cancel the operation before it ever reached the clash.
        if e.phase == WriteOperationPhase::Copying && e.files_done >= 1 && !self.asked.swap(true, Ordering::SeqCst) {
            self.state.intent().set_for_test(self.then);
        }
        if e.phase == WriteOperationPhase::RollingBack && self.stops_the_rollback {
            self.state.intent().set_for_test(OperationIntent::Stopped);
        }
        self.inner.emit_progress(e);
    }
    fn emit_conflict_resolved(&self, e: WriteConflictResolvedEvent) {
        self.inner.emit_conflict_resolved(e);
    }
    fn emit_complete(&self, e: WriteCompleteEvent) {
        self.inner.emit_complete(e);
    }
    fn emit_cancelled(&self, e: WriteCancelledEvent) {
        self.inner.emit_cancelled(e);
    }
    fn emit_error(&self, e: WriteErrorEvent) {
        self.inner.emit_error(e);
    }
    fn emit_settled(&self, e: WriteSettledEvent) {
        self.inner.emit_settled(e);
    }
    fn emit_source_item_done(&self, _e: WriteSourceItemDoneEvent) {}
    fn emit_scan_progress(&self, _e: ScanProgressEvent) {}
    fn emit_scan_conflict(&self, _c: ConflictInfo) {}
    fn emit_dry_run_complete(&self, _r: DryRunResult) {}
}

#[test]
fn a_rollback_mid_folder_over_file_overwrite_puts_the_file_back() {
    let engine = TestOperations::new();
    let temp_dir = TestDir::new(&format!("folder_over_file_rollback_{}", uuid::Uuid::new_v4()));
    let src_root = temp_dir.join("src");
    let dst_root = temp_dir.join("dst");
    fs::create_dir_all(src_root.join("thing")).unwrap();
    fs::create_dir_all(&dst_root).unwrap();
    // Two children, so the rollback is asked for with the subtree half-landed.
    fs::write(src_root.join("thing/a.txt"), "source-a").unwrap();
    fs::write(src_root.join("thing/b.txt"), "source-b").unwrap();
    fs::write(dst_root.join("thing"), "the user's only copy").unwrap();

    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
    let events = AnswerThenRollBack {
        inner: CollectorEventSink::new(),
        state: Arc::clone(&state),
        asked: AtomicBool::new(false),
        then: OperationIntent::RollingBack,
        stops_the_rollback: false,
    };
    let config = WriteOperationConfig {
        conflict_resolution: ConflictResolution::Stop,
        ..Default::default()
    };

    let result = copy_files_with_progress_inner(
        &events,
        "op-folder-over-file-rollback",
        &state,
        &[src_root.join("thing")],
        &dst_root,
        &config,
    );
    assert!(
        matches!(result, Err(crate::types::WriteOperationError::Cancelled { .. })),
        "the rollback request should surface as Cancelled, got {result:?}"
    );

    // The whole point: the file is back, byte for byte.
    let dest = dst_root.join("thing");
    let meta = fs::symlink_metadata(&dest).expect("the displaced file must be back at its own name");
    assert!(
        meta.is_file(),
        "a rolled-back folder→file Overwrite must leave a FILE at the name, not the empty folder that replaced it"
    );
    assert_eq!(
        fs::read_to_string(&dest).unwrap(),
        "the user's only copy",
        "the displaced file must come back with its own bytes"
    );

    // And nothing of the reversed copy is left lying around.
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(&dst_root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["thing".to_string()],
        "no aside or half-landed subtree may survive"
    );
}

/// The commit side of the same contract: when the copy runs to the end, the
/// displaced file is gone and the folder that replaced it holds its whole
/// subtree. Without this the fix above would just be "never overwrite".
#[test]
fn a_completed_folder_over_file_overwrite_replaces_the_file_and_drops_the_aside() {
    let engine = TestOperations::new();
    let temp_dir = TestDir::new(&format!("folder_over_file_commit_{}", uuid::Uuid::new_v4()));
    let src_root = temp_dir.join("src");
    let dst_root = temp_dir.join("dst");
    fs::create_dir_all(src_root.join("thing/nested")).unwrap();
    fs::create_dir_all(&dst_root).unwrap();
    fs::write(src_root.join("thing/a.txt"), "source-a").unwrap();
    fs::write(src_root.join("thing/nested/deep.txt"), "source-deep").unwrap();
    fs::write(dst_root.join("thing"), "the file being replaced").unwrap();

    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
    let events = super::conflict_responder_test_support::ConflictResponderSink::new(
        &state,
        ConflictResolution::Overwrite,
        false,
    );
    let config = WriteOperationConfig {
        conflict_resolution: ConflictResolution::Stop,
        ..Default::default()
    };

    copy_files_with_progress_inner(
        &events,
        "op-folder-over-file-commit",
        &state,
        &[src_root.join("thing")],
        &dst_root,
        &config,
    )
    .expect("the copy should succeed");

    let dest = dst_root.join("thing");
    assert!(
        fs::symlink_metadata(&dest).unwrap().is_dir(),
        "the folder replaced the file"
    );
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "source-a");
    assert_eq!(fs::read_to_string(dest.join("nested/deep.txt")).unwrap(), "source-deep");

    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(&dst_root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["thing".to_string()],
        "the aside must be gone once the operation commits"
    );
}

/// A plain Stop (keep what landed) one file into a folder that's replacing the
/// user's file. The half-built folder keeps the name, so the file it displaced
/// has nowhere to go back to, and throwing it away with the aside would cost the
/// user their only copy for a folder they stopped halfway. It stays beside the
/// folder under a ` (recovered)` name, the same as a failure.
#[test]
fn a_stopped_folder_over_file_overwrite_keeps_the_users_file_beside_the_folder() {
    let engine = TestOperations::new();
    let temp_dir = TestDir::new(&format!("folder_over_file_stop_{}", uuid::Uuid::new_v4()));
    let src_root = temp_dir.join("src");
    let dst_root = temp_dir.join("dst");
    fs::create_dir_all(src_root.join("thing")).unwrap();
    fs::create_dir_all(&dst_root).unwrap();
    fs::write(src_root.join("thing/a.txt"), "source-a").unwrap();
    fs::write(src_root.join("thing/b.txt"), "source-b").unwrap();
    fs::write(dst_root.join("thing"), "the user's only copy").unwrap();

    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
    let events = AnswerThenRollBack {
        inner: CollectorEventSink::new(),
        state: Arc::clone(&state),
        asked: AtomicBool::new(false),
        then: OperationIntent::Stopped,
        stops_the_rollback: false,
    };
    let config = WriteOperationConfig {
        conflict_resolution: ConflictResolution::Stop,
        ..Default::default()
    };

    let result = copy_files_with_progress_inner(
        &events,
        "op-folder-over-file-stop",
        &state,
        &[src_root.join("thing")],
        &dst_root,
        &config,
    );
    assert!(result.is_err(), "a stopped copy doesn't complete: {result:?}");

    assert!(
        fs::symlink_metadata(dst_root.join("thing")).unwrap().is_dir(),
        "the half-built folder keeps what landed"
    );
    assert_eq!(
        fs::read_to_string(dst_root.join("thing (recovered)")).ok().as_deref(),
        Some("the user's only copy"),
        "the displaced file must survive beside it; dst holds {:?}",
        cmdr_fs::dir_read::read_dir(&dst_root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect::<Vec<_>>()
    );
    let cancelled = events.inner.cancelled.lock().unwrap();
    assert_eq!(cancelled.len(), 1, "the stopped copy emits one terminal event");
    assert_eq!(
        cancelled[0].rollback.recovered,
        vec![super::super::types::RecoveredOriginal::new(
            &dst_root.join("thing"),
            &dst_root.join("thing (recovered)"),
            super::super::types::KeptAsideReason::FolderTookName,
        )],
        "the cancel event names where the displaced original went"
    );
}

/// ❗ A Rollback the person stopped before it was through leaves the same half folder at the
/// name as a plain Stop, so the file it displaced is kept the same way, ❌ never dropped as if
/// the copy had finished.
#[test]
fn a_stopped_rollback_keeps_the_users_file_beside_the_folder() {
    let engine = TestOperations::new();
    let temp_dir = TestDir::new(&format!("folder_over_file_stopped_rollback_{}", uuid::Uuid::new_v4()));
    let src_root = temp_dir.join("src");
    let dst_root = temp_dir.join("dst");
    fs::create_dir_all(src_root.join("thing")).unwrap();
    fs::create_dir_all(&dst_root).unwrap();
    fs::write(src_root.join("thing/a.txt"), "source-a").unwrap();
    fs::write(src_root.join("thing/b.txt"), "source-b").unwrap();
    fs::write(dst_root.join("thing"), "the user's only copy").unwrap();

    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
    let events = AnswerThenRollBack {
        inner: CollectorEventSink::new(),
        state: Arc::clone(&state),
        asked: AtomicBool::new(false),
        then: OperationIntent::RollingBack,
        stops_the_rollback: true,
    };
    let config = WriteOperationConfig {
        conflict_resolution: ConflictResolution::Stop,
        ..Default::default()
    };

    let result = copy_files_with_progress_inner(
        &events,
        "op-folder-over-file-stopped-rollback",
        &state,
        &[src_root.join("thing")],
        &dst_root,
        &config,
    );
    assert!(result.is_err(), "a stopped copy doesn't complete: {result:?}");

    assert!(
        fs::symlink_metadata(dst_root.join("thing")).unwrap().is_dir(),
        "the half-built folder keeps what landed"
    );
    assert_eq!(
        fs::read_to_string(dst_root.join("thing (recovered)")).ok().as_deref(),
        Some("the user's only copy"),
        "the displaced file must survive beside it; dst holds {:?}",
        cmdr_fs::dir_read::read_dir(&dst_root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect::<Vec<_>>()
    );
    let cancelled = events.inner.cancelled.lock().unwrap();
    assert_eq!(cancelled.len(), 1, "the stopped copy emits one terminal event");
    assert_eq!(
        cancelled[0].rollback.recovered,
        vec![super::super::types::RecoveredOriginal::new(
            &dst_root.join("thing"),
            &dst_root.join("thing (recovered)"),
            super::super::types::KeptAsideReason::FolderTookName,
        )],
        "the cancel event names where the displaced original went"
    );
}
