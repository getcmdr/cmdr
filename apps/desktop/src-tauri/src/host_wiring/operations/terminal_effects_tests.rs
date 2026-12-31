//! The terminal side-effect matrix: per outcome, which app side effects fire and
//! in what order relative to the emit (`terminal_effects.rs`), which the sink
//! adapter (`sinks.rs`) runs, and the retained failure those effects land on an
//! engine of the test's own. The engine's half of that contract, on its bare
//! manager, is `manager/tests/failures.rs`.

use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::VolumeId;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::analytics::{CompletionCategory, completion_category};
use super::terminal_effects::{self, AppTerminalEffects, TerminalEffects};
use crate::clipboard::cut_paste::MoveEnding;
use crate::test_support::wait_until_async;
use cmdr_agent_tools::{SettledEnding, SettledOp};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::host::testing::{FakeVolumes, RecordingEngineEvents};
use cmdr_operations::testing::{CancelRollback, CancelRollbackOutcome, QueuedOperationFixture};
use cmdr_operations::{
    LifecycleStatus, OperationSnapshot, Operations, WriteCancelledEvent, WriteCompleteEvent, WriteErrorEvent,
    WriteOperationError, WriteOperationType, WriteSettledEvent,
};
use cmdr_ui_state::terminal_ops;
use serde_json::json;

/// One thing a terminal event did, as the recorder saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Fired {
    Analytics(Option<CompletionCategory>),
    Terminal(SettledEnding),
    Warned,
    Retained,
    RetainedPartlyDone,
    RetainedCanceled,
    /// The volume it lost is noted, so its panes don't tell too.
    VolumeGoneNoted,
    SpaceHint,
    DropReleased,
    /// The clipboard cut's settle, with how the move ended.
    CutSettled(MoveEnding),
    Emitted,
}

/// Records every effect in call order; the emit closure appends `Emitted`. Beside them, what the ring
/// was last told of the files done and skipped, and of what no count has.
#[derive(Default)]
struct Recorder(
    Mutex<Vec<Fired>>,
    Mutex<(Option<u64>, Option<u64>)>,
    Mutex<(bool, u64, u64)>,
);

impl Recorder {
    fn push(&self, fired: Fired) {
        self.0.lock_ignore_poison().push(fired);
    }

    fn fired(&self) -> Vec<Fired> {
        self.0.lock_ignore_poison().clone()
    }
}

impl TerminalEffects for Recorder {
    fn completion_analytics(&self, event: &WriteCompleteEvent) {
        self.push(Fired::Analytics(completion_category(event.operation_type)));
    }
    fn record_terminal(&self, _operation_id: &OperationId, outcome: SettledOp) {
        *self.1.lock_ignore_poison() = (outcome.files_done, outcome.files_skipped);
        *self.2.lock_ignore_poison() = (
            outcome.not_confirmed,
            outcome.stayed_in_source,
            outcome.archive_files_left_out,
        );
        self.push(Fired::Terminal(outcome.ending));
    }
    fn note_settled(&self, _operation_id: &OperationId, _skipped: Option<cmdr_operations::SkippedItems>) {}
    fn warn_failure(&self, _event: &WriteErrorEvent) {
        self.push(Fired::Warned);
    }
    fn retain_failure(&self, _event: &WriteErrorEvent) {
        self.push(Fired::Retained);
    }
    fn retain_canceled(&self, _event: &WriteCancelledEvent) {
        self.push(Fired::RetainedCanceled);
    }
    fn retain_partly_done(&self, _event: &WriteCompleteEvent) {
        self.push(Fired::RetainedPartlyDone);
    }
    fn note_volume_gone(&self, _event: &WriteErrorEvent) {
        self.push(Fired::VolumeGoneNoted);
    }
    fn expect_space_change(&self) {
        self.push(Fired::SpaceHint);
    }
    fn release_drop_folder(&self, _operation_id: &OperationId) {
        self.push(Fired::DropReleased);
    }
    fn settle_clipboard_cut(&self, _operation_id: &OperationId, ending: MoveEnding) {
        self.push(Fired::CutSettled(ending));
    }
}

const PROGRESSED: [WriteOperationType; 7] = [
    WriteOperationType::Copy,
    WriteOperationType::Move,
    WriteOperationType::Delete,
    WriteOperationType::Trash,
    WriteOperationType::ArchiveEdit,
    WriteOperationType::Compress,
    WriteOperationType::Attributes,
];

pub(super) fn complete_event(operation_id: &str, operation_type: WriteOperationType) -> WriteCompleteEvent {
    WriteCompleteEvent {
        operation_id: operation_id.to_string(),
        operation_type,
        files_processed: 3,
        files_skipped: 0,
        files_brought_before: 0,
        bytes_processed: 30,
        appeared_during_move: None,
        top_level_skipped: None,
        refused: None,
        may_be_deleted: None,
        metadata_left_behind: None,
        durability_unconfirmed: None,
        locked_kept: None,
        already_gone: None,
        attribute_skips: None,
        left_out: None,
        left_out_by_filter: 0,
        skip_reasons: Vec::new(),
        out_of_reach: None,
        asked_about_archive: None,
        kept_aside: Vec::new(),
        unlisted_in_archive: 0,
        source_unchecked: false,
        folders_removed: 0,
        nothing_left: false,
        not_transferred: None,
    }
}

/// A list of `files` failed files, with the first one's path and reason.
pub(super) fn left_behind<T: serde::de::DeserializeOwned>(files: usize) -> T {
    serde_json::from_value(json!({
        "files": files,
        "items": [{
            "path": "/Users/me/a.txt",
            "isFolder": false,
            "files": 1,
            "holdsUncounted": false,
            "reason": { "type": "source_not_found", "path": "/Users/me/a.txt" },
            "kind": "sourceGone",
            "originalStands": false,
        }],
    }))
    .expect("the list's wire form")
}

fn cancelled_event(operation_id: &str) -> WriteCancelledEvent {
    WriteCancelledEvent {
        operation_id: operation_id.to_string(),
        operation_type: WriteOperationType::Copy,
        not_transferred: None,
        files_processed: 1,
        rollback: CancelRollback::none(),
    }
}

fn error_event(operation_id: &str) -> WriteErrorEvent {
    WriteErrorEvent::new(
        &OperationId::from_wire(operation_id),
        WriteOperationType::Copy,
        WriteOperationError::IoError {
            path: "/Users/me/a.txt".to_string(),
            message: "disk went away".into(),
        },
    )
}

#[test]
fn complete_fires_its_category_then_the_ring_then_the_emit_for_every_progressed_op() {
    let expected_category = [
        CompletionCategory::FileTransfer,
        CompletionCategory::FileTransfer,
        CompletionCategory::Delete,
        CompletionCategory::Delete,
        CompletionCategory::ArchiveEdit,
        CompletionCategory::ArchiveEdit,
        CompletionCategory::Attributes,
    ];
    for (operation_type, category) in PROGRESSED.into_iter().zip(expected_category) {
        let fx = Recorder::default();
        terminal_effects::complete(&fx, complete_event("op-complete", operation_type), |_| {
            fx.push(Fired::Emitted);
        });
        assert_eq!(
            fx.fired(),
            vec![
                Fired::Analytics(Some(category)),
                Fired::Terminal(SettledEnding::Completed),
                Fired::DropReleased,
                Fired::CutSettled(MoveEnding::TookEverything),
                Fired::Emitted
            ],
            "write-complete for {operation_type:?}"
        );
    }
}

/// ❗ A job that left files behind ends as partly done, is kept before the frontend hears, and tells an
/// Explorer cut that not everything moved.
#[test]
fn a_complete_that_left_files_behind_is_kept_before_the_emit() {
    let fx = Recorder::default();
    let mut event = complete_event("op-partly", WriteOperationType::Move);
    event.not_transferred = left_behind(1);
    terminal_effects::complete(&fx, event, |_| fx.push(Fired::Emitted));
    assert_eq!(
        fx.fired(),
        vec![
            Fired::Analytics(Some(CompletionCategory::FileTransfer)),
            Fired::Terminal(SettledEnding::PartlyDone),
            Fired::DropReleased,
            Fired::CutSettled(MoveEnding::LeftSome),
            Fired::RetainedPartlyDone,
            Fired::Emitted
        ]
    );
}

/// An agent reads `filesDone` as what the operation did, so the skipped files aren't in it.
#[test]
fn a_complete_tells_agents_what_it_did_apart_from_what_it_skipped() {
    let fx = Recorder::default();
    let mut event = complete_event("op-some-skipped", WriteOperationType::Copy);
    (event.files_processed, event.files_skipped) = (6, 4);
    terminal_effects::complete(&fx, event, |_| {});
    assert_eq!(*fx.1.lock_ignore_poison(), (Some(2), Some(4)));
}

/// ❗ With all counts at their best, these are all that keeps a script from deleting what it copied.
#[test]
fn a_complete_tells_agents_what_no_count_has() {
    let fx = Recorder::default();
    let mut event = complete_event("op-says-more", WriteOperationType::Copy);
    event.unlisted_in_archive = 2;
    // Read as the frontend reads them: the engine doesn't publish the types.
    let ended = "this is how the engine spells it";
    event.durability_unconfirmed = serde_json::from_value(json!({ "volumeName": null })).expect(ended);
    event.appeared_during_move = serde_json::from_value(json!({
        "itemCount": 1, "changedCount": 1, "unprovenCount": 3, "undatedCount": 3, "notHeldCount": 0,
        "streamsKeptCount": 0, "archiveUnconfirmed": false, "folderName": "photos", "folderCount": 1,
    }))
    .expect(ended);
    terminal_effects::complete(&fx, event, |_| {});
    assert_eq!(*fx.2.lock_ignore_poison(), (true, 2, 2));
}

/// What the trash refused is in none of the completion's counts, and an agent has to hear of it.
#[test]
fn a_complete_tells_agents_what_the_trash_refused() {
    let fx = Recorder::default();
    let mut event = complete_event("op-some-refused", WriteOperationType::Trash);
    event.refused = serde_json::from_value(json!({
        "itemCount": 2, "reason": "other", "byReason": [], "finderMayTrash": [],
    }))
    .expect("a refusal's wire shape");
    terminal_effects::complete(&fx, event, |_| {});
    assert_eq!(*fx.1.lock_ignore_poison(), (Some(3), Some(2)));
}

/// So does one that stopped on a problem: the bar's count holds the skipped files too.
#[test]
fn an_error_tells_agents_what_it_did_and_never_the_bars_count() {
    let fx = Recorder::default();
    // Read from its wire shape, since only the engine makes one. The count itself never crosses the wire.
    let mut stop = serde_json::from_value::<WriteErrorEvent>(json!({
        "operationId": "op-stopped-some-skipped",
        "operationType": "copy",
        "error": error_event("unused").error,
        "progressAtStop": { "filesDone": 6, "filesTotal": 9, "bytesDone": 60, "bytesTotal": 90 },
    }))
    .expect("a stopped copy's wire shape");
    stop.progress_at_stop.as_mut().expect("how far it got").items_done = 2;
    terminal_effects::error(&fx, stop, |_| {});
    assert_eq!(*fx.1.lock_ignore_poison(), (Some(2), None));
}

#[test]
fn instant_ops_have_no_completion_category() {
    for operation_type in [
        WriteOperationType::Rename,
        WriteOperationType::CreateFolder,
        WriteOperationType::CreateFile,
    ] {
        assert_eq!(completion_category(operation_type), None, "{operation_type:?}");
    }
}

#[test]
fn cancel_fires_the_ring_and_the_drop_release_then_the_emit() {
    let fx = Recorder::default();
    terminal_effects::cancelled(&fx, cancelled_event("op-cancel"), |_| fx.push(Fired::Emitted));
    assert_eq!(
        fx.fired(),
        vec![
            Fired::Terminal(SettledEnding::Cancelled),
            Fired::DropReleased,
            Fired::RetainedCanceled,
            Fired::CutSettled(MoveEnding::LeftSome),
            Fired::Emitted
        ]
    );
}

/// A rollback that undid everything put the cut back where it was; one that left something behind
/// didn't.
#[test]
fn only_a_full_rollback_settles_the_cut_as_put_back() {
    for (outcome, ending) in [
        (CancelRollbackOutcome::RolledBack, MoveEnding::PutBack),
        (CancelRollbackOutcome::PartiallyRolledBack, MoveEnding::LeftSome),
    ] {
        let fx = Recorder::default();
        let mut event = cancelled_event("op-rolled-back");
        event.rollback.outcome = outcome;
        terminal_effects::cancelled(&fx, event, |_| fx.push(Fired::Emitted));
        assert!(fx.fired().contains(&Fired::CutSettled(ending)), "{outcome:?}");
        let retained = fx.fired().contains(&Fired::RetainedCanceled);
        assert!(!retained, "❗ {outcome:?}: the next paste asks");
    }
}

/// A move that skipped something on a conflict left part of the cut in its source: the source
/// app isn't told the paste took it all.
#[test]
fn a_complete_that_skipped_something_settles_the_cut_as_not_all_moved() {
    let fx = Recorder::default();
    let mut event = complete_event("op-skipped", WriteOperationType::Move);
    event.files_skipped = 1;
    terminal_effects::complete(&fx, event, |_| fx.push(Fired::Emitted));
    assert!(fx.fired().contains(&Fired::CutSettled(MoveEnding::LeftSome)));
}

#[test]
fn error_fires_the_ring_the_warning_and_the_retained_failure_before_the_emit_and_keeps_the_drop() {
    let fx = Recorder::default();
    terminal_effects::error(&fx, error_event("op-error"), |_| fx.push(Fired::Emitted));
    assert_eq!(
        fx.fired(),
        vec![
            Fired::Terminal(SettledEnding::Failed),
            Fired::CutSettled(MoveEnding::LeftSome),
            Fired::Warned,
            Fired::VolumeGoneNoted,
            Fired::Retained,
            Fired::Emitted
        ]
    );
}

/// A copy that stopped because its drive was pulled has told the person by the time the mount watcher
/// sees the drive leave, so the panes needn't. Any other failure leaves that to them.
#[test]
fn an_operation_that_lost_its_drive_is_what_tells_and_any_other_failure_isnt() {
    use cmdr_drives::departures::{self, DepartureCause};

    let fx = AppTerminalEffects {
        operations: Some(crate::operations_host::app_engine()),
    };
    // As the wire spells it: the engine keeps the side's type to itself.
    let lost = |volume_id: &VolumeId| -> WriteOperationError {
        serde_json::from_value(json!({
            "type": "device_disconnected",
            "path": "/Volumes/TEST-STICK/a.txt",
            "side": {
                "role": "source",
                "volumeId": volume_id,
                "volumeName": "TEST-STICK",
                "counterpartName": "Test disk",
            },
        }))
        .expect("a write error's own wire shape")
    };
    let pulled = "terminal-effects-pulled-drive";
    let event = WriteErrorEvent::new(
        &OperationId::from_wire("op-lost"),
        WriteOperationType::Copy,
        lost(&test_volume_id(pulled)),
    );
    terminal_effects::error(&fx, event, |_| {});
    assert_eq!(
        departures::cause_of_leaving("/Volumes/TEST-STICK", Some(&test_volume_id(pulled)), false),
        DepartureCause::ToldByOperation
    );

    terminal_effects::error(&fx, error_event("op-other"), |_| {});
    assert_eq!(
        departures::cause_of_leaving("/Volumes/TEST-STICK", Some(&test_volume_id(pulled)), false),
        DepartureCause::WentAway
    );
}

/// ❗ The ring forgets a job after a few more, and a restart empties it, so what a job left out has to be in the
/// history by then: `cmdr job <id>` reads it there.
#[test]
fn what_a_job_left_out_is_in_the_history_once_it_settled() {
    use cmdr_operation_log::query::get_operation;
    use cmdr_operation_log::store::{open_read_connection, operation_log_db_path};
    use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind};
    use cmdr_operation_log::writer::OpenOperation;

    let dir = crate::test_support::TestDir::new("left-out-history");
    let db = operation_log_db_path(&dir);
    let log = crate::operation_log_host::operation_log();
    log.open(&db, &|_| None).expect("this process's first open");
    let writer = log.writer().expect("it's open");
    let id = OperationId::from_wire("op-left-out");
    writer
        .open_operation(OpenOperation {
            op_id: id.clone(),
            kind: OpKind::Copy,
            archive_subkind: None,
            initiator: Initiator::AiClient,
            source_volume_id: None,
            dest_volume_id: None,
            item_count: 3,
            started_at: 1_700_000_000,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        })
        .expect("it opens");
    let left_out = || {
        writer.flush_blocking().expect("flush");
        let history = open_read_connection(&db).expect("the history opens");
        let operation = get_operation(&history, &id, 1, 0).expect("it reads").expect("the row");
        operation.left_out
    };

    let fx = AppTerminalEffects { operations: None };
    let ended = WriteCompleteEvent {
        unlisted_in_archive: 2,
        ..complete_event("op-left-out", WriteOperationType::Copy)
    };
    terminal_effects::complete(&fx, ended, |_| {});
    assert_eq!(left_out(), None, "its list isn't in yet, so nobody knows");

    let settled = WriteSettledEvent {
        operation_id: "op-left-out".to_string(),
        operation_type: WriteOperationType::Copy,
        volume_id: None,
        skipped: Some(cmdr_operations::SkippedItems {
            archive_links_left_out: 1,
            ..cmdr_operations::SkippedItems::default()
        }),
    };
    terminal_effects::settled(&fx, settled, |_| {});
    let record: serde_json::Value = serde_json::from_str(&left_out().expect("it's written down")).expect("JSON");
    assert_eq!(record["archiveFilesLeftOut"], 2, "{record}");
    assert_eq!(record["list"]["archiveLinksLeftOut"], 1, "{record}");
}

#[test]
fn settle_fires_the_space_hint_then_the_emit() {
    let fx = Recorder::default();
    let event = WriteSettledEvent {
        operation_id: "op-settle".to_string(),
        operation_type: WriteOperationType::Delete,
        volume_id: None,
        skipped: None,
    };
    terminal_effects::settled(&fx, event, |_| fx.push(Fired::Emitted));
    assert_eq!(fx.fired(), vec![Fired::SpaceHint, Fired::Emitted]);
}

/// The production effects land the MCP ring entry before the frontend hears,
/// which is what lets `await operation_complete` answer the instant the event
/// arrives. Unique ids: the ring is process-global.
#[test]
fn the_production_ring_already_holds_the_outcome_when_the_emit_runs() {
    let fx = AppTerminalEffects {
        operations: Some(crate::operations_host::app_engine()),
    };
    let complete_id = format!("terminal-ring-complete-{}", uuid::Uuid::new_v4());
    let mut seen = None;
    terminal_effects::complete(&fx, complete_event(&complete_id, WriteOperationType::Copy), |event| {
        seen = terminal_ops::lookup(&OperationId::from_wire(event.operation_id.as_str())).map(|op| op.outcome.ending)
    });
    assert_eq!(seen, Some(SettledEnding::Completed));

    let cancel_id = format!("terminal-ring-cancel-{}", uuid::Uuid::new_v4());
    let mut seen = None;
    terminal_effects::cancelled(&fx, cancelled_event(&cancel_id), |event| {
        seen = terminal_ops::lookup(&OperationId::from_wire(event.operation_id.as_str())).map(|op| op.outcome.ending);
    });
    assert_eq!(seen, Some(SettledEnding::Cancelled));
}

/// The rows of `engine`'s snapshot carrying `operation_id`.
fn rows_for(engine: &Operations, operation_id: &str) -> Vec<OperationSnapshot> {
    engine
        .list_operations()
        .into_iter()
        .filter(|row| row.operation_id == operation_id)
        .collect()
}

/// A failure reached the way production reaches it, through the sink's
/// `write-error` effects fired from inside the live op: retained, hidden behind
/// the live record without a broadcast, and surfacing once the record settles.
///
/// On an engine of the test's own: the broadcast assertion is an equality on
/// every `operations-changed` that engine sent, so each one is this test's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failure_through_the_production_sink_effects_is_retained_and_surfaces_after_its_record() {
    let events = Arc::new(RecordingEngineEvents::default());
    let engine = Operations::builder(Arc::new(FakeVolumes::default()), events.clone()).build();
    let parked = QueuedOperationFixture::park_on(&engine, "fail-through-sink");
    let op = parked.holder_id().to_string();
    let broadcasts = || events.operations_changed.lock_ignore_poison().len();

    let broadcasts_before = broadcasts();
    let mut rows_at_emit = Vec::new();
    terminal_effects::error(
        &AppTerminalEffects {
            operations: Some(&engine),
        },
        WriteErrorEvent::new(
            &OperationId::from_wire(&op),
            WriteOperationType::Copy,
            WriteOperationError::IoError {
                path: "/Users/me/a.raw".to_string(),
                message: "disk went away".into(),
            },
        ),
        |_| rows_at_emit = rows_for(&engine, &op),
    );
    assert_eq!(rows_at_emit.len(), 1, "one row while the record is live");
    assert_eq!(rows_at_emit[0].status, LifecycleStatus::Running);
    assert!(
        rows_at_emit[0].error.is_none(),
        "the failure stays hidden behind the live record"
    );
    assert_eq!(
        broadcasts(),
        broadcasts_before,
        "nothing broadcasts while the record is live"
    );

    // Releasing the holder settles it, which removes its record.
    drop(parked);
    wait_until_async(
        Duration::from_secs(5),
        "the failed op to settle and surface its retained row",
        || {
            rows_for(&engine, &op)
                .iter()
                .any(|row| row.status == LifecycleStatus::Failed)
        },
    )
    .await;
    // A live record would still hide the failure behind a `Running` row, so one
    // `Failed` row is the record gone and the retained failure in its place.
    let retained = rows_for(&engine, &op);
    assert_eq!(retained.len(), 1, "the record is gone");
    assert!(matches!(retained[0].error, Some(WriteOperationError::IoError { .. })));
}

/// The kept row has the event's own list, for a job that went through and one that stopped, and stays until
/// a person dismisses it. A job that left nothing behind isn't kept.
#[test]
fn a_job_that_left_files_behind_keeps_its_list_on_its_row() {
    let engine = Operations::builder(
        Arc::new(FakeVolumes::default()),
        Arc::new(RecordingEngineEvents::default()),
    )
    .build();
    let fx = AppTerminalEffects {
        operations: Some(&engine),
    };
    terminal_effects::complete(&fx, complete_event("op-whole", WriteOperationType::Copy), |_| {});
    let mut partly = complete_event("op-partly", WriteOperationType::Copy);
    partly.not_transferred = left_behind(700);
    terminal_effects::complete(&fx, partly, |_| {});
    let mut stopped = error_event("op-stopped");
    stopped.not_transferred = left_behind(2);
    terminal_effects::error(&fx, stopped, |_| {});

    assert!(rows_for(&engine, "op-whole").is_empty());
    for (id, status, files) in [
        ("op-partly", LifecycleStatus::PartlyDone, 700),
        ("op-stopped", LifecycleStatus::Failed, 2),
    ] {
        let rows = rows_for(&engine, id);
        assert_eq!(rows.len(), 1, "{id}");
        assert_eq!(rows[0].status, status);
        assert_eq!(rows[0].error.is_some(), status == LifecycleStatus::Failed, "{id}");
        let list = rows[0].not_transferred.as_ref().expect("the list");
        assert_eq!((list.files, list.items.len()), (files, 1), "{id}");
    }
    engine.dismiss_failed_operation(&OperationId::from_wire("op-partly"));
    assert!(rows_for(&engine, "op-partly").is_empty());
}
