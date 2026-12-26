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
use std::path::PathBuf;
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
use crate::host::testing::{FakeVolumes, scratch_disk_root};
use crate::rollback::Reversal;
use crate::testing::{TestOperationLog, TestOperations};
use crate::types::{KeptAsideReason, RecoveredOriginal};
use cmdr_fs::testing::TestDir;
use cmdr_operation_log::rollback::{RollbackReport, execute_rollback, rollback_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId};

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
    /// A landed file somebody saves over as the rollback starts.
    edits: Option<PathBuf>,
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
        if e.phase == WriteOperationPhase::RollingBack
            && let Some(landed) = self.edits.as_ref().filter(|landed| landed.exists())
        {
            fs::write(landed, "edited by the person since").unwrap();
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
        edits: None,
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
        edits: None,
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
        vec![RecoveredOriginal::new(
            &dst_root.join("thing"),
            &dst_root.join("thing (recovered)"),
            KeptAsideReason::FolderTookName,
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
        edits: None,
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
        vec![RecoveredOriginal::new(
            &dst_root.join("thing"),
            &dst_root.join("thing (recovered)"),
            KeptAsideReason::FolderTookName,
        )],
        "the cancel event names where the displaced original went"
    );
}

/// A copy of the folder `thing` over the person's file `thing`, rolled back from its first file
/// on.
struct RolledBack {
    engine: TestOperations,
    log: TestOperationLog,
    temp_dir: TestDir,
    cancelled: WriteCancelledEvent,
}

impl RolledBack {
    fn new(tag: &str, stops_the_rollback: bool, edited: bool) -> Self {
        let log = TestOperationLog::new(tag);
        let engine = TestOperations::journaling_into(&log);
        let temp_dir = TestDir::new(tag);
        let (src_root, dst_root) = (temp_dir.join("src"), temp_dir.join("dst"));
        fs::create_dir_all(src_root.join("thing")).unwrap();
        fs::create_dir_all(&dst_root).unwrap();
        fs::write(src_root.join("thing/a.txt"), "source-a").unwrap();
        fs::write(src_root.join("thing/b.txt"), "source-b").unwrap();
        fs::write(dst_root.join("thing"), "the user's only copy").unwrap();

        let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));
        let id = OperationId::from_wire("op");
        crate::journal::open_local_op(state.scope(), &id, OpKind::Copy, Initiator::User, 1, Some("root"));
        let events = AnswerThenRollBack {
            inner: CollectorEventSink::new(),
            state: Arc::clone(&state),
            asked: AtomicBool::new(false),
            then: OperationIntent::RollingBack,
            stops_the_rollback,
            edits: edited.then(|| dst_root.join("thing").join("a.txt")),
        };
        copy_files_with_progress_inner(
            &events,
            "op",
            &state,
            &[src_root.join("thing")],
            &dst_root,
            &WriteOperationConfig {
                conflict_resolution: ConflictResolution::Stop,
                ..Default::default()
            },
        )
        .expect_err("it was rolled back");
        crate::journal::finalize_op_recorded(state.scope(), OpKind::Copy, ExecutionStatus::Canceled, &state.endings);
        let cancelled = events.inner.cancelled.lock().unwrap().remove(0);
        Self {
            engine,
            log,
            temp_dir,
            cancelled,
        }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.temp_dir.join("dst").join(name)
    }

    /// The person's file is whole beside its name, and the ending says so.
    fn assert_named_beside(&self) {
        let beside = self.at("thing (recovered)");
        assert_eq!(fs::read_to_string(&beside).unwrap(), "the user's only copy");
        assert_eq!(
            self.cancelled.rollback.recovered,
            [RecoveredOriginal::new(
                &self.at("thing"),
                &beside,
                KeptAsideReason::FolderTookName
            )]
        );
    }

    async fn roll_back_from_history(&self) -> RollbackReport {
        let volumes = FakeVolumes::default();
        volumes.register("root", scratch_disk_root());
        let writer = self.log.writer();
        let plan = rollback_operation(&volumes, writer, &OperationId::from_wire("op"), |_plan| Ok(()))
            .expect("what the stop kept can be undone");
        let reversal = Reversal::on(&self.engine, "folder-over-file-again");
        execute_rollback(
            &volumes,
            writer,
            &plan.original,
            &plan.inverse_op_id,
            Initiator::User,
            reversal.runner(),
        )
        .await
    }
}

/// ❗ A Rollback that ran whole keeps a landed file the person changed since, so its folder keeps
/// the name. The file that folder displaced then has to come out of its hidden aside and be
/// named, ❌ never wait there unsaid.
#[test]
fn a_rollback_that_keeps_an_edited_file_names_where_the_displaced_one_went() {
    let rolled_back = RolledBack::new("folder_over_file_edited", false, true);
    assert_eq!(
        fs::read_to_string(rolled_back.at("thing").join("a.txt")).unwrap(),
        "edited by the person since"
    );
    rolled_back.assert_named_beside();
}

/// Rolling back the rest from history takes the half folder and ❌ never the person's file beside
/// it, which no row of the operation claims.
#[test]
fn a_second_rollback_removes_the_half_folder_and_leaves_the_recovered_file() {
    let rolled_back = RolledBack::new("folder_over_file_again", true, false);
    rolled_back.assert_named_beside();

    // The copy blocks its thread on the clash, so only the second rollback runs in a runtime.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let report = runtime.block_on(rolled_back.roll_back_from_history());

    assert_eq!(report.skipped, 0, "{report:?}");
    assert!(
        fs::symlink_metadata(rolled_back.at("thing")).is_err(),
        "the half folder is gone"
    );
    assert_eq!(
        fs::read_to_string(rolled_back.at("thing (recovered)")).unwrap(),
        "the user's only copy"
    );
}
