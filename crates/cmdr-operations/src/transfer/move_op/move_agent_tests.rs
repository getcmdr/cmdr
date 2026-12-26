//! A move an agent started (`StartAnswers`): a folder that meets a folder is skipped instead of
//! merged, and with `requires_rollbackable` a clash met after the check never voids the undo.
//! A person's move keeps merging (`move_journal_tests.rs` pins that).

use std::path::PathBuf;

use std::sync::Arc;

use super::journal_tests::MoveLoop;
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::journal;
use crate::testing::TestOperations;
use crate::types::{
    ConflictInfo, DryRunResult, ScanProgressEvent, WriteCancelledEvent, WriteCompleteEvent, WriteConflictResolvedEvent,
    WriteErrorEvent, WriteProgressEvent, WriteSettledEvent, WriteSourceItemDoneEvent,
};
use crate::types::{ConflictResolution, DestinationEntry, SkipCause, StartAnswers, WriteOperationConfig};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::OperationLog;
use cmdr_operation_log::capture::{CapturingJournal, FinalizeInputs, OperationJournal, OwnRollback};
use cmdr_operation_log::rollback::RollbackRefusal;
use cmdr_operation_log::types::{
    Initiator, NotRollbackableReason, OpKind, OperationId, RollbackState, SearchCoverage, SearchCoverageReason,
};
use cmdr_operation_log::writer::{FinalizeOutcome, JournalItem, OpenOperation};

fn config(resolution: ConflictResolution) -> WriteOperationConfig {
    WriteOperationConfig {
        conflict_resolution: resolution,
        ..Default::default()
    }
}

/// Where the album's rows are named in the op's journal, whatever side they're on.
fn journaled_names(fixture: &MoveLoop) -> Vec<String> {
    let mut names: Vec<String> = fixture
        .items()
        .iter()
        .map(|item| item.source_path.rsplit('/').next().unwrap_or_default().to_string())
        .collect();
    names.sort();
    names
}

/// `src/solo.txt` moves; `src/album` meets the destination's `album`.
fn a_move_where_a_folder_meets_a_folder(fixture: &MoveLoop) -> Vec<PathBuf> {
    let solo = fixture.write("src/solo.txt", b"SOLO");
    let album = fixture.path("src/album");
    fixture.write("src/album/fresh.txt", b"SRC-fresh");
    fixture.write("dst/album/keep.txt", b"DEST-keep");
    vec![solo, album]
}

#[tokio::test]
async fn a_same_fs_agent_move_skips_a_folder_that_meets_a_folder_and_stays_rollbackable() {
    let fixture = MoveLoop::new("op-agent-folder").started_as_agent(true);
    let sources = a_move_where_a_folder_meets_a_folder(&fixture);

    fixture.move_same_fs(&sources, &fixture.path("dst"), &config(ConflictResolution::Skip));

    assert_eq!(fixture.read("dst/solo.txt"), "SOLO", "the rest of the move ran");
    assert_eq!(
        fixture.read("src/album/fresh.txt"),
        "SRC-fresh",
        "the folder stays where it was"
    );
    assert_eq!(fixture.read("dst/album/keep.txt"), "DEST-keep");
    assert!(
        !fixture.exists("dst/album/fresh.txt"),
        "nothing was merged into the destination's folder"
    );
    assert_eq!(fixture.op_row().rollback_state, RollbackState::Rollbackable);

    let report = fixture
        .attempt_rollback()
        .await
        .expect("a skipped folder leaves nothing to refuse");
    assert_eq!(report.reversed, 1);
    assert_eq!(fixture.read("src/solo.txt"), "SOLO", "the moved file came home");
    assert_eq!(
        fixture.read("dst/album/keep.txt"),
        "DEST-keep",
        "the destination's own file never moved"
    );
}

/// The bit is explicit: answers that say `skips_folder_merges: false` (a windowless move that
/// isn't an agent's) merge as a person's move does, and the op says it can't be undone.
#[tokio::test]
async fn answers_that_dont_skip_folder_merges_merge_like_a_persons_move() {
    let mut fixture = MoveLoop::new("op-answered-merge");
    fixture.answers = Some(StartAnswers {
        skips_folder_merges: false,
        ..StartAnswers::skipping_clashes()
    });
    let sources = a_move_where_a_folder_meets_a_folder(&fixture);

    fixture.move_same_fs(&sources, &fixture.path("dst"), &config(ConflictResolution::Skip));

    assert_eq!(fixture.read("dst/album/fresh.txt"), "SRC-fresh", "the folder merged");
    assert_eq!(fixture.read("dst/album/keep.txt"), "DEST-keep");
    assert_eq!(fixture.op_row().rollback_state, RollbackState::NotRollbackable);
}

#[tokio::test]
async fn a_skipped_folder_is_named_in_the_skip_list_with_the_folder_that_stayed() {
    let fixture = MoveLoop::new("op-agent-skip-list").started_as_agent(true);
    let sources = a_move_where_a_folder_meets_a_folder(&fixture);
    let state = fixture.state();

    fixture.move_same_fs_on(
        &state,
        &sources,
        &fixture.path("dst"),
        &config(ConflictResolution::Skip),
    );

    let skipped = state.skips.snapshot();
    assert_eq!(skipped.total, 1);
    assert_eq!(
        skipped.items[0].path,
        crate::wire_paths::engine_text(&fixture.path("src/album"))
    );
    assert!(
        matches!(
            skipped.items[0].reason,
            SkipCause::Conflict {
                destination: DestinationEntry::Folder,
                ..
            }
        ),
        "the reason names a folder at the destination: {:?}",
        skipped.items[0].reason
    );
}

/// The two file shapes that stay folder-free: a person's Skip still voids a cross-FS move, as it
/// always did, because phase 2 journaled the source's rows against the clashing name.
#[tokio::test]
async fn a_cross_fs_skip_without_the_flag_still_voids_the_undo() {
    let fixture = MoveLoop::new("op-agent-no-flag").started_as_agent(false);
    fixture.write("src/notes.txt", b"SRC");
    fixture.write("src/other.txt", b"OTHER");
    fixture.write("dst/notes.txt", b"DEST");

    fixture.move_cross_fs(
        &[fixture.path("src/notes.txt"), fixture.path("src/other.txt")],
        &fixture.path("dst"),
        &config(ConflictResolution::Skip),
    );

    assert_eq!(fixture.read("dst/notes.txt"), "DEST");
    assert_eq!(fixture.op_row().rollback_state, RollbackState::NotRollbackable);
    assert_eq!(
        fixture.attempt_rollback().await.expect_err("refused at the gate"),
        RollbackRefusal::NotRollbackable(NotRollbackableReason::StagedConflictResolved)
    );
}

#[tokio::test]
async fn a_cross_fs_skip_with_the_flag_retracts_the_staged_rows_and_stays_rollbackable() {
    let fixture = MoveLoop::new("op-agent-retract").started_as_agent(true);
    fixture.write("src/notes.txt", b"SRC");
    fixture.write("src/other.txt", b"OTHER");
    fixture.write("dst/notes.txt", b"DEST");

    fixture.move_cross_fs(
        &[fixture.path("src/notes.txt"), fixture.path("src/other.txt")],
        &fixture.path("dst"),
        &config(ConflictResolution::Skip),
    );

    assert_eq!(fixture.read("dst/notes.txt"), "DEST", "the clash was skipped");
    assert_eq!(fixture.read("src/notes.txt"), "SRC", "its source stays");
    assert_eq!(fixture.read("dst/other.txt"), "OTHER", "the rest moved");
    assert_eq!(fixture.op_row().rollback_state, RollbackState::Rollbackable);
    assert_eq!(
        journaled_names(&fixture),
        vec!["other.txt"],
        "no row names the destination the skipped file never reached"
    );

    let report = fixture.attempt_rollback().await.expect("the op reverses");
    assert_eq!(report.reversed, 1);
    assert_eq!(fixture.read("src/other.txt"), "OTHER", "the moved file came home");
    assert_eq!(
        fixture.read("dst/notes.txt"),
        "DEST",
        "the stranger's file is never carried off"
    );
    assert_eq!(fixture.read("src/notes.txt"), "SRC");
}

#[tokio::test]
async fn a_cross_fs_agent_move_skips_a_folder_that_meets_a_folder_and_stays_rollbackable() {
    let fixture = MoveLoop::new("op-agent-cross-folder").started_as_agent(true);
    let sources = a_move_where_a_folder_meets_a_folder(&fixture);
    fixture.write("src/album/deep/more.txt", b"SRC-more");

    fixture.move_cross_fs(&sources, &fixture.path("dst"), &config(ConflictResolution::Skip));

    assert_eq!(fixture.read("dst/solo.txt"), "SOLO");
    assert_eq!(
        fixture.read("src/album/fresh.txt"),
        "SRC-fresh",
        "the skipped folder's source stays whole"
    );
    assert_eq!(fixture.read("src/album/deep/more.txt"), "SRC-more");
    assert_eq!(fixture.read("dst/album/keep.txt"), "DEST-keep");
    assert!(!fixture.exists("dst/album/fresh.txt"), "nothing merged");
    assert_eq!(fixture.op_row().rollback_state, RollbackState::Rollbackable);

    let report = fixture.attempt_rollback().await.expect("the op reverses");
    assert_eq!(report.reversed, 1, "only the file that moved");
    assert_eq!(fixture.read("src/solo.txt"), "SOLO");
    assert_eq!(fixture.read("dst/album/keep.txt"), "DEST-keep");
}

/// The destination's own EMPTY folder is the shape a bogus created-folder row would hurt: undo
/// removes an empty folder it created. No row may name `dst/album`, and it survives the undo.
#[tokio::test]
async fn an_undo_never_removes_the_destinations_own_empty_folder_a_skipped_folder_met() {
    let fixture = MoveLoop::new("op-agent-empty-dest").started_as_agent(true);
    fixture.write("src/solo.txt", b"SOLO");
    fixture.write("src/album/deep/more.txt", b"SRC-more");
    std::fs::create_dir_all(fixture.path("dst/album")).expect("the destination's own empty folder");

    fixture.move_cross_fs(
        &[fixture.path("src/solo.txt"), fixture.path("src/album")],
        &fixture.path("dst"),
        &config(ConflictResolution::Skip),
    );

    assert_eq!(
        fixture.read("src/album/deep/more.txt"),
        "SRC-more",
        "the skipped folder stays whole"
    );
    assert_eq!(fixture.op_row().rollback_state, RollbackState::Rollbackable);
    let album = crate::wire_paths::engine_text(&fixture.path("dst/album"));
    assert!(
        fixture
            .items()
            .iter()
            .all(|item| item.source_path != album && item.dest_path.as_deref() != Some(album.as_str())),
        "no row names the destination's folder: {:?}",
        fixture.items()
    );

    fixture.attempt_rollback().await.expect("the op reverses");
    assert!(
        fixture.exists("dst/album"),
        "the destination's own folder survives the undo"
    );
    assert_eq!(fixture.read("src/solo.txt"), "SOLO");
}

/// A kept-both name is a rename-aside at the landing, which phase 2's rows can't follow. An op that
/// must stay rollbackable skips the item there instead, and says so.
#[tokio::test]
async fn a_cross_fs_clash_under_keep_both_with_the_flag_is_skipped_not_renamed_aside() {
    let fixture = MoveLoop::new("op-agent-keep-both").started_as_agent(true);
    fixture.write("src/notes.txt", b"SRC");
    fixture.write("dst/notes.txt", b"DEST");

    fixture.move_cross_fs(
        &[fixture.path("src/notes.txt")],
        &fixture.path("dst"),
        &config(ConflictResolution::Rename),
    );

    assert_eq!(fixture.names_in("dst"), vec!["notes.txt"], "nothing landed beside it");
    assert_eq!(fixture.read("src/notes.txt"), "SRC");
    let reason = fixture.op_row().not_rollbackable_reason;
    assert_eq!(
        reason,
        Some(NotRollbackableReason::NothingToUndo),
        "it was the only item"
    );
}

/// Without the flag, a kept-both clash is today's: renamed aside, and the undo refused.
#[tokio::test]
async fn a_cross_fs_clash_under_keep_both_without_the_flag_is_renamed_aside_as_before() {
    let fixture = MoveLoop::new("op-agent-keep-both-plain").started_as_agent(false);
    fixture.write("src/notes.txt", b"SRC");
    fixture.write("dst/notes.txt", b"DEST");

    fixture.move_cross_fs(
        &[fixture.path("src/notes.txt")],
        &fixture.path("dst"),
        &config(ConflictResolution::Rename),
    );

    assert_eq!(fixture.names_in("dst").len(), 2, "kept both");
    assert_eq!(fixture.op_row().rollback_state, RollbackState::NotRollbackable);
}

/// A log that takes every row but answers a retraction with `.1`: `None` for a writer that fell
/// over between the staged row and its retraction, `Some(0)` for a key that matched nothing.
struct Unconfirmed(Arc<CapturingJournal>, Option<u64>);

impl OperationJournal for Unconfirmed {
    fn open(&self, open: OpenOperation) {
        self.0.open(open);
    }
    fn record_items(&self, op_id: &OperationId, items: Vec<JournalItem>) {
        self.0.record_items(op_id, items);
    }
    fn record_originals(&self, op_id: &OperationId, total: u64, originals: Vec<JournalItem>) {
        self.0.record_originals(op_id, total, originals);
    }
    fn note_search_coverage(
        &self,
        op_id: &OperationId,
        coverage: SearchCoverage,
        reason: Option<SearchCoverageReason>,
    ) {
        self.0.note_search_coverage(op_id, coverage, reason);
    }
    fn note_not_rollbackable(&self, op_id: &OperationId, reason: NotRollbackableReason) {
        self.0.note_not_rollbackable(op_id, reason);
    }
    fn record_own_rollback(&self, op_id: &OperationId, own: OwnRollback) {
        self.0.record_own_rollback(op_id, own);
    }
    fn retract_sources(&self, _: &OperationId, _: &str, sources: Vec<(String, String)>) -> Option<Vec<u64>> {
        self.1.map(|taken| vec![taken; sources.len()])
    }
    fn hold_rows(&self, op_id: &OperationId) {
        self.0.hold_rows(op_id);
    }
    fn release_rows(&self, op_id: &OperationId) {
        self.0.release_rows(op_id);
    }
    fn finalize(&self, op_id: &OperationId, inputs: FinalizeInputs) -> FinalizeOutcome {
        self.0.finalize(op_id, inputs)
    }
}

/// The rule behind the retraction: a journal that never claims rollbackable wrongly. When the log
/// can't confirm the staged rows are gone (it couldn't say, or took none of rows phase 2 staged),
/// the op is voided exactly as a person's Skip always was, so an undo never reads a row that names
/// the stranger's file. A retraction that took rows leaves the op eligible.
#[test]
fn a_retraction_the_log_cant_confirm_voids_the_op_as_before() {
    for (answer, voided) in [(None, true), (Some(0), true), (Some(1), false)] {
        let captured = Arc::new(CapturingJournal::new());
        let log = OperationLog::detached();
        log.set_journal(Some(Arc::new(Unconfirmed(Arc::clone(&captured), answer))));
        let engine = TestOperations::with(|builder| builder.operation_log(log));
        let state = Arc::new(
            engine
                .new_operation_state(std::time::Duration::from_millis(0))
                .answering(Some(StartAnswers {
                    requires_rollbackable: true,
                    ..StartAnswers::skipping_clashes()
                })),
        );
        let work = tempfile::tempdir().expect("work dir");
        let src = work.path().join("src");
        let dst = work.path().join("dst");
        std::fs::create_dir_all(&src).expect("mk src");
        std::fs::create_dir_all(&dst).expect("mk dst");
        std::fs::write(src.join("notes.txt"), b"SRC").expect("write source");
        std::fs::write(dst.join("notes.txt"), b"DEST").expect("write the clash");
        let op = OperationId::from_wire("op-unconfirmed");
        journal::open_local_op(state.scope(), &op, OpKind::Move, Initiator::Agent, 1, Some("root"));

        super::cross_fs::move_with_staging(
            &CollectorEventSink::new(),
            op.as_str(),
            &state,
            &[src.join("notes.txt")],
            &dst,
            &config(ConflictResolution::Skip),
            0,
        )
        .expect("the move runs");

        assert_eq!(
            std::fs::read(dst.join("notes.txt")).expect("read"),
            b"DEST",
            "the clash was skipped"
        );
        let notes = captured.not_rollbackable_notes.lock_ignore_poison().clone();
        let expected = if voided {
            vec![(op.to_string(), NotRollbackableReason::StagedConflictResolved)]
        } else {
            vec![]
        };
        assert_eq!(notes, expected, "the log answered {answer:?}");
    }
}

/// Locks the destination once phase 2 has staged its second source, so phase 3's rename of that
/// source fails after the first one's clash was skipped and retracted.
#[cfg(unix)]
struct LockTheDestinationAfterTheSecondStaging {
    destination: PathBuf,
    staged: std::sync::atomic::AtomicUsize,
}

#[cfg(unix)]
impl OperationEventSink for LockTheDestinationAfterTheSecondStaging {
    fn emit_source_item_done(&self, _event: WriteSourceItemDoneEvent) {
        use std::os::unix::fs::PermissionsExt;
        if self.staged.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            std::fs::set_permissions(&self.destination, std::fs::Permissions::from_mode(0o555)).expect("lock dst");
        }
    }
    fn emit_progress(&self, _event: WriteProgressEvent) {}
    fn emit_complete(&self, _event: WriteCompleteEvent) {}
    fn emit_cancelled(&self, _event: WriteCancelledEvent) {}
    fn emit_error(&self, _event: WriteErrorEvent) {}
    fn emit_settled(&self, _event: WriteSettledEvent) {}
    fn emit_conflict(&self, _event: crate::ArmedConflict) {}
    fn emit_conflict_resolved(&self, _event: WriteConflictResolvedEvent) {}
    fn emit_scan_progress(&self, _event: ScanProgressEvent) {}
    fn emit_scan_conflict(&self, _conflict: ConflictInfo) {}
    fn emit_dry_run_complete(&self, _result: DryRunResult) {}
}

/// Phase 3 can fail after an earlier source was retracted. The retraction stands: the journal
/// names no skipped source, and the destination's own file is never carried off by an undo.
#[cfg(unix)]
#[tokio::test]
async fn a_phase_3_failure_after_a_retraction_leaves_the_journal_naming_no_skipped_source() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = MoveLoop::new("op-agent-phase3-fails").started_as_agent(true);
    fixture.write("src/notes.txt", b"SRC");
    fixture.write("src/other.txt", b"OTHER");
    fixture.write("dst/notes.txt", b"DEST");
    let sink = LockTheDestinationAfterTheSecondStaging {
        destination: fixture.path("dst"),
        staged: std::sync::atomic::AtomicUsize::new(0),
    };

    let result = fixture.move_cross_fs_reporting_to(
        &sink,
        &[fixture.path("src/notes.txt"), fixture.path("src/other.txt")],
        &fixture.path("dst"),
        &config(ConflictResolution::Skip),
    );
    std::fs::set_permissions(fixture.path("dst"), std::fs::Permissions::from_mode(0o755)).expect("unlock dst");

    if result.is_ok() {
        // Running as a user the lock doesn't bind (root): nothing failed, nothing to say.
        return;
    }
    assert!(
        journaled_names(&fixture).iter().all(|name| name != "notes.txt"),
        "no row names the skipped source: {:?}",
        fixture.items()
    );
    let _ = fixture.attempt_rollback().await;
    assert_eq!(
        fixture.read("dst/notes.txt"),
        "DEST",
        "the destination's own file is never carried off"
    );
    assert_eq!(fixture.read("src/notes.txt"), "SRC");
}
