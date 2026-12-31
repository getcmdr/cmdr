//! `operation_status`'s cells: each state from each source, the outcome and rollback fields, and a
//! wait that settles, times out, and is stopped, with a counter proving the wait never polls.

use cmdr_fs::volume::root_volume_id;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::host::SkipList;
use cmdr_operation_log::store::{OperationLogStore, open_read_connection, operation_log_db_path};
use cmdr_operation_log::types::{
    Initiator, LoggedNotSureItem, LoggedNotTransferredItem, NotRollbackableReason, NotTransferredReason, OpKind,
    OperationId, RollbackState, SearchCoverage,
};
use cmdr_operation_log::writer::{FinalizeOperation, OpenOperation, OperationLogWriter};
use cmdr_operations::testing::{QueuedOperationFixture, TestOperations};
use cmdr_operations::{SkipCause, SkippedItems, WriteErrorEvent, WriteOperationError, WriteOperationType};
use tokio::sync::watch;

use super::*;
use crate::OperationLogReads;
use crate::test_support::{TEST_RESULT_TOKENS, agent_call};
use cmdr_fs::testing::wait_until_async;

/// A settled record of the test's own: what it holds, a signal it fires by hand, and how many
/// times a handler read it.
struct FakeSettled {
    ops: Mutex<HashMap<String, SettledOp>>,
    signal: watch::Sender<u64>,
    reads: AtomicUsize,
    /// The operation whose progress the last wait asked for.
    follows: Mutex<Option<String>>,
}

impl FakeSettled {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            ops: Mutex::new(HashMap::new()),
            signal: watch::channel(0).0,
            reads: AtomicUsize::new(0),
            follows: Mutex::new(None),
        })
    }

    /// Records a settle and fires the signal, as the app's ring does.
    fn settle(&self, operation_id: &str, op: SettledOp) {
        self.ops
            .lock()
            .expect("the record")
            .insert(operation_id.to_string(), op);
        self.signal.send_modify(|n| *n += 1);
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl SettledOps for FakeSettled {
    fn settled(&self, operation_id: &OperationId) -> Option<SettledOp> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.ops.lock().expect("the record").get(operation_id.as_str()).cloned()
    }

    fn subscribe(&self, progress_of: Option<&OperationId>) -> watch::Receiver<u64> {
        *self.follows.lock().expect("the record") = progress_of.map(ToString::to_string);
        self.signal.subscribe()
    }
}

/// A journal in a scratch folder, opened the way the app's seam opens it.
struct FakeJournal {
    dir: tempfile::TempDir,
}

impl FakeJournal {
    fn empty() -> Arc<Self> {
        Arc::new(Self {
            dir: tempfile::tempdir().expect("a scratch folder"),
        })
    }

    /// A journal holding `op_id`, ended as `status` (or still running) with `rollback`.
    fn with(
        op_id: &str,
        ended: Option<ExecutionStatus>,
        rollback: (RollbackState, Option<NotRollbackableReason>),
    ) -> Arc<Self> {
        Self::with_skipped(op_id, ended, rollback, None)
    }

    /// [`Self::with`], where the row knows how many items were left out.
    fn with_skipped(
        op_id: &str,
        ended: Option<ExecutionStatus>,
        rollback: (RollbackState, Option<NotRollbackableReason>),
        items_skipped: Option<u64>,
    ) -> Arc<Self> {
        Self::holding(op_id, ended, rollback, items_skipped, None)
    }

    fn leaving_behind(op_id: &str, ended: ExecutionStatus, list: LoggedNotTransferred) -> Arc<Self> {
        let rollback = (RollbackState::Rollbackable, None);
        Self::holding(op_id, Some(ended), rollback, Some(list.files), Some(list))
    }

    fn holding(
        op_id: &str,
        ended: Option<ExecutionStatus>,
        rollback: (RollbackState, Option<NotRollbackableReason>),
        items_skipped: Option<u64>,
        not_transferred: Option<LoggedNotTransferred>,
    ) -> Arc<Self> {
        let journal = Self::empty();
        let db = operation_log_db_path(journal.dir.path());
        OperationLogStore::open(&db, &|_| None).expect("the store opens");
        let writer = OperationLogWriter::spawn(&db).expect("the writer starts");
        let id = OperationId::from_wire(op_id);
        writer
            .open_operation(OpenOperation {
                op_id: id.clone(),
                kind: OpKind::Copy,
                archive_subkind: None,
                initiator: Initiator::Agent,
                source_volume_id: Some(root_volume_id()),
                dest_volume_id: Some(root_volume_id()),
                item_count: 4,
                started_at: 1_000,
                rolls_back_op_id: None,
                execution_status: ExecutionStatus::Running,
            })
            .expect("open");
        if let Some(status) = ended {
            writer
                .finalize_operation(FinalizeOperation {
                    op_id: id,
                    execution_status: status,
                    rollback_state: rollback.0,
                    not_rollbackable_reason: rollback.1,
                    archive_subkind: None,
                    search_coverage: SearchCoverage::Full,
                    search_coverage_reason: None,
                    ended_at: 1_010,
                    item_count: None,
                    items_done: 4,
                    items_skipped,
                    items_brought_before: 0,
                    bytes_total: 0,
                    dev_summary: None,
                    not_transferred,
                })
                .expect("finalize");
        }
        writer.flush_blocking().expect("flush");
        writer.shutdown();
        journal
    }

    /// The host's own record of what `op_id` left out, as the app writes it when one settles.
    fn note_left_out(&self, op_id: &str, record: String) {
        let writer = OperationLogWriter::spawn(&operation_log_db_path(self.dir.path())).expect("the writer starts");
        writer.note_left_out(&OperationId::from_wire(op_id), record);
        writer.flush_blocking().expect("flush");
        writer.shutdown();
    }
}

impl OperationLogReads for FakeJournal {
    fn open_read(&self) -> Result<Option<rusqlite::Connection>, String> {
        let db = operation_log_db_path(self.dir.path());
        if !db.exists() {
            return Ok(None);
        }
        open_read_connection(&db).map(Some).map_err(|e| e.to_string())
    }
}

fn host(engine: &TestOperations, settled: &Arc<FakeSettled>, journal: &Arc<FakeJournal>) -> Host {
    Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
        .engine((**engine).clone())
        .settled_ops(Arc::clone(settled) as Arc<dyn SettledOps>)
        .log_reads(Arc::clone(journal) as Arc<dyn OperationLogReads>)
        .build()
}

async fn status_of(host: &Host, params: Value) -> Value {
    operation_status(host, &agent_call(), &params).await.expect("an answer")
}

fn completed_copy() -> SettledOp {
    SettledOp {
        operation_type: WriteOperationType::Copy,
        ending: SettledEnding::Completed,
        files_done: Some(4),
        files_skipped: Some(1),
        bytes_done: Some(2_048),
        originals_kept: 0,
        error: None,
        skipped: SkipList::Known(SkippedItems::default()),
        not_transferred: None,
        not_confirmed: false,
        stayed_in_source: 0,
        archive_files_left_out: 0,
    }
}

// ── States ─────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_id_nowhere_is_unknown_never_running() {
    let engine = TestOperations::new();
    let host = host(&engine, &FakeSettled::new(), &FakeJournal::empty());
    assert_eq!(
        status_of(&host, json!({ "operationId": "op-nowhere" })).await,
        json!({ "operationId": "op-nowhere", "state": "unknown" })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_operation_reads_queued_running_and_paused_with_rollback_pending() {
    let engine = TestOperations::new();
    let host = host(&engine, &FakeSettled::new(), &FakeJournal::empty());
    let fixture = QueuedOperationFixture::park_on(&engine, "status-live");
    let (holder, queued) = (fixture.holder_id().as_str(), fixture.queued_id().as_str());

    let answer = status_of(&host, json!({ "operationId": queued })).await;
    assert_eq!(answer["state"], "queued");
    assert_eq!(answer["rollbackState"], "pending");
    assert!(answer.get("progress").is_none(), "a queued op hasn't started: {answer}");

    let answer = status_of(&host, json!({ "operationId": holder })).await;
    assert_eq!(answer["state"], "running");
    assert_eq!(answer["rollbackState"], "pending");
    assert!(answer.get("outcome").is_none());

    engine.pause_operation(fixture.holder_id());
    assert_eq!(
        status_of(&host, json!({ "operationId": holder })).await["state"],
        "paused"
    );
    engine.resume_operation(fixture.holder_id());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_just_settled_operation_answers_its_outcome_from_the_record() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    settled.settle("op-done", completed_copy());
    let host = host(&engine, &settled, &FakeJournal::empty());
    assert_eq!(
        status_of(&host, json!({ "operationId": "op-done" })).await,
        json!({
            "operationId": "op-done",
            "state": "settled",
            "kind": "copy",
            "outcome": {
                "ending": "completed",
                "filesDone": 4,
                "filesSkipped": 1,
                "bytesDone": 2_048,
                "bytesDoneHuman": format_size(2_048),
                "leftOut": { "total": 0, "items": [] },
                "next": "1 item not copied. Compare both places to see which, and tell the user.",
            },
            "rollbackState": "notJournaled",
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_operation_carries_its_typed_reason() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    let error = WriteOperationError::SourceNotFound {
        path: "/test/gone.txt".to_string(),
    };
    settled.settle(
        "op-failed",
        SettledOp {
            ending: SettledEnding::Failed,
            files_done: None,
            files_skipped: None,
            bytes_done: None,
            originals_kept: 0,
            error: Some(error.clone()),
            ..completed_copy()
        },
    );
    let host = host(&engine, &settled, &FakeJournal::empty());
    let answer = status_of(&host, json!({ "operationId": "op-failed" })).await;
    assert_eq!(
        answer["outcome"],
        json!({
            "ending": "failed",
            "error": serde_json::to_value(error).expect("a wire type"),
            "leftOut": { "total": 0, "items": [] },
            "next": "It stopped early, and Cmdr can't say how many items were not copied. Compare both places before you delete anything.",
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rollback_reads_the_journal_once_it_holds_the_ending() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    settled.settle("op-j", completed_copy());

    // Journaled, still running there: the ending hasn't reached the journal yet.
    let journal = FakeJournal::with("op-j", None, (RollbackState::NotRollbackable, None));
    let answer = status_of(&host(&engine, &settled, &journal), json!({ "operationId": "op-j" })).await;
    assert_eq!(answer["rollbackState"], "pending");
    assert_eq!(answer["startedBy"], "agent");

    let journal = FakeJournal::with(
        "op-j",
        Some(ExecutionStatus::Done),
        (
            RollbackState::NotRollbackable,
            Some(NotRollbackableReason::PermanentDelete),
        ),
    );
    let answer = status_of(&host(&engine, &settled, &journal), json!({ "operationId": "op-j" })).await;
    assert_eq!(answer["rollbackState"], "notRollbackable");
    assert_eq!(answer["notRollbackableReason"], "permanentDelete");
    assert!(answer.get("nothingRolledBack").is_none(), "{answer}");

    // A partial state no undo brought anything back in says so, or "partly" would claim one did.
    let partial = (RollbackState::PartiallyRolledBack, None);
    let journal = FakeJournal::with("op-j", Some(ExecutionStatus::Done), partial);
    let answer = status_of(&host(&engine, &settled, &journal), json!({ "operationId": "op-j" })).await;
    assert_eq!(answer["rollbackState"], "partiallyRolledBack");
    assert_eq!(answer["nothingRolledBack"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_operation_off_the_record_answers_from_the_journal() {
    let engine = TestOperations::new();
    let journal = FakeJournal::with(
        "op-old",
        Some(ExecutionStatus::Canceled),
        (RollbackState::Rollbackable, None),
    );
    let host = host(&engine, &FakeSettled::new(), &journal);
    assert_eq!(
        status_of(&host, json!({ "operationId": "op-old" })).await,
        json!({
            "operationId": "op-old",
            "state": "settled",
            "kind": "copy",
            "startedBy": "agent",
            "outcome": {
                "ending": "cancelled",
                "filesDone": 4,
                "leftOut": null,
                "next": "It stopped early, and Cmdr can't say how many items were not copied. Compare both places before you delete anything.",
            },
            "rollbackState": "rollbackable",
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_journal_says_how_many_were_skipped_only_when_it_knows() {
    let engine = TestOperations::new();
    for skipped in [Some(4), None] {
        let rollback = (RollbackState::Rollbackable, None);
        let journal = FakeJournal::with_skipped("op-old", Some(ExecutionStatus::Done), rollback, skipped);
        let host = host(&engine, &FakeSettled::new(), &journal);
        let answer = status_of(&host, json!({ "operationId": "op-old" })).await;
        assert_eq!(answer["outcome"]["filesDone"], 4);
        assert_eq!(
            answer["outcome"].get("filesSkipped").cloned(),
            skipped.map(|count| json!(count))
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn journaled_as_running_but_gone_from_the_engine_is_unknown() {
    let engine = TestOperations::new();
    let journal = FakeJournal::with("op-lost", None, (RollbackState::NotRollbackable, None));
    let host = host(&engine, &FakeSettled::new(), &journal);
    let answer = status_of(&host, json!({ "operationId": "op-lost" })).await;
    assert_eq!(answer["state"], "unknown");
    assert!(answer.get("rollbackState").is_none());
}

// ── Params and seams ───────────────────────────────────────────────────────

#[tokio::test]
async fn a_wait_past_the_ceiling_or_no_id_is_refused() {
    let engine = TestOperations::new();
    let host = host(&engine, &FakeSettled::new(), &FakeJournal::empty());
    let failure = operation_status(
        &host,
        &agent_call(),
        &json!({ "operationId": "op-1", "waitSeconds": 56 }),
    )
    .await
    .expect_err("past the ceiling");
    assert_eq!(
        failure.message,
        "'waitSeconds' takes a whole number from 0 to 55; got 56."
    );
    assert_eq!(
        failure.data,
        Some(json!({
            "refusal": "invalidParams",
            "field": "waitSeconds",
            "got": 56,
            "takes": "a whole number from 0 to 55",
        }))
    );
    let failure = operation_status(&host, &agent_call(), &json!({}))
        .await
        .expect_err("no id");
    assert_eq!(failure.message, "'operationId' takes a string; got nothing.");
    let failure = operation_status(&host, &agent_call(), &json!({ "operationId": "" }))
        .await
        .expect_err("an empty id");
    assert_eq!(failure.message, "'operationId' takes an operation id; got \"\".");
}

#[tokio::test]
async fn a_host_without_a_settled_record_says_so_in_a_typed_field() {
    let host = crate::test_support::host_without_engine();
    let failure = operation_status(&host, &agent_call(), &json!({ "operationId": "op-1" }))
        .await
        .expect_err("nothing to read");
    assert_eq!(
        failure.data,
        Some(json!({ "refusal": "unavailable", "seam": "settledOperations" }))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_without_a_journal_still_answers_from_the_record() {
    let settled = FakeSettled::new();
    settled.settle("op-done", completed_copy());
    let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
        .settled_ops(Arc::clone(&settled) as Arc<dyn SettledOps>)
        .build();
    let answer = status_of(&host, json!({ "operationId": "op-done" })).await;
    assert_eq!(answer["state"], "settled");
    assert_eq!(answer["rollbackState"], "notJournaled");
}

// ── Waiting ────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_returns_when_the_operation_settles() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    let host = host(&engine, &settled, &FakeJournal::empty());
    let fixture = QueuedOperationFixture::park_on(&engine, "status-wait-settle");
    let id = fixture.holder_id().as_str().to_string();

    let settler = Arc::clone(&settled);
    let settled_id = id.clone();
    tokio::spawn(async move {
        // allowed-test-sleep: the settle has to land after the handler is already waiting
        tokio::time::sleep(Duration::from_millis(100)).await;
        settler.settle(&settled_id, completed_copy());
    });
    let started = std::time::Instant::now();
    let answer = status_of(&host, json!({ "operationId": id, "waitSeconds": 30 })).await;
    assert_eq!(answer["state"], "settled");
    assert!(answer.get("waited").is_none(), "it settled, nothing ran out: {answer}");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "returned on the settle, not the deadline"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_that_runs_out_answers_timed_out_and_never_polls() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    let host = host(&engine, &settled, &FakeJournal::empty());
    let fixture = QueuedOperationFixture::park_on(&engine, "status-wait-timeout");
    let id = fixture.holder_id().as_str();

    // The signal never fires, so a handler that subscribes reads twice: at the start and at the
    // deadline. A polling loop would read every tick.
    let answer = status_of(&host, json!({ "operationId": id, "waitSeconds": 1 })).await;
    assert_eq!(answer["state"], "running");
    assert_eq!(answer["waited"], "timedOut");
    assert_eq!(
        settled.reads(),
        2,
        "a wait reads once to start and once at the deadline, never in between"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_ends_on_the_calls_stop() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    let host = host(&engine, &settled, &FakeJournal::empty());
    let fixture = QueuedOperationFixture::park_on(&engine, "status-wait-stop");
    let id = fixture.holder_id().as_str();

    let ctx = agent_call();
    let stop = ctx.cancel.clone();
    tokio::spawn(async move {
        // allowed-test-sleep: the Stop has to land after the handler is already waiting
        tokio::time::sleep(Duration::from_millis(100)).await;
        stop.cancel();
    });
    let started = std::time::Instant::now();
    let answer = operation_status(&host, &ctx, &json!({ "operationId": id, "waitSeconds": 30 }))
        .await
        .expect("an answer");
    assert_eq!(answer["state"], "running");
    assert_eq!(answer["waited"], "cancelled");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the Stop ended it, not the deadline"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_for_another_operation_waits_on() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    let host = host(&engine, &settled, &FakeJournal::empty());
    let fixture = QueuedOperationFixture::park_on(&engine, "status-wait-other");
    let id = fixture.holder_id().as_str();

    let settler = Arc::clone(&settled);
    tokio::spawn(async move {
        // allowed-test-sleep: the unrelated settle has to wake a handler that's already waiting
        tokio::time::sleep(Duration::from_millis(100)).await;
        settler.settle("op-someone-else", completed_copy());
    });
    let answer = status_of(&host, json!({ "operationId": id, "waitSeconds": 1 })).await;
    assert_eq!(answer["state"], "running");
    assert_eq!(answer["waited"], "timedOut");
    assert_eq!(settled.reads(), 3, "one more read, for the one wake");
}

/// How long a slow machine gets for what should take no time.
const WAIT: Duration = Duration::from_secs(20);

/// One wait of `operation_status`, as `cmdr copy` waits: it answers each time the operation gets on.
async fn wait_for_progress(host: &Host, id: &str) -> Value {
    let params = json!({ "operationId": id, "waitSeconds": 30, "untilProgress": true });
    status_of(host, params).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_for_progress_answers_a_tick_with_one_read_and_no_sooner_than_the_interval() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    let host = Arc::new(host(&engine, &settled, &FakeJournal::empty()));
    let fixture = QueuedOperationFixture::park_on(&engine, "status-progress");
    let id = fixture.holder_id().clone();
    fixture.gets_to(&engine, 1);

    let started = std::time::Instant::now();
    let waiting = tokio::spawn({
        let (host, id) = (Arc::clone(&host), id.to_string());
        async move { wait_for_progress(&host, &id).await }
    });
    wait_until_async(WAIT, "the first read", || settled.reads() == 1).await;
    fixture.gets_to(&engine, 2_048);
    settled.signal.send_modify(|n| *n += 1);
    let answer = waiting.await.expect("the wait ends");
    assert_eq!(answer["waited"], "progress");
    assert_eq!(answer["state"], "running");
    assert_eq!(answer["progress"]["bytesDone"], 2_048);
    assert_eq!(settled.reads(), 2, "one read for the one tick");
    assert!(
        started.elapsed() >= PROGRESS_INTERVAL,
        "a client that asks again at once can't spin"
    );
    assert_eq!(
        settled.follows.lock().expect("the record").as_deref(),
        Some(id.as_str())
    );
}

/// The signal is shared, so a wake may be about anything. ❌ It's no progress unless this one got on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_with_nothing_new_isnt_progress() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    let host = Arc::new(host(&engine, &settled, &FakeJournal::empty()));
    let fixture = QueuedOperationFixture::park_on(&engine, "status-no-progress");
    let id = fixture.holder_id().clone();
    let waiting = tokio::spawn({
        let (host, id) = (Arc::clone(&host), id.to_string());
        async move { wait_for_progress(&host, &id).await }
    });
    wait_until_async(WAIT, "the first read", || settled.reads() == 1).await;
    settled.settle("op-someone-else", completed_copy());
    wait_until_async(WAIT, "the read for the wake", || settled.reads() == 2).await;
    assert!(!waiting.is_finished(), "nothing happened to this one");
    settled.settle(id.as_str(), completed_copy());
    let answer = waiting.await.expect("the wait ends");
    assert_eq!(answer["state"], "settled");
    assert!(answer.get("waited").is_none(), "{answer}");
}

/// Without the flag a wait sleeps through progress, as it always did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_that_didnt_ask_for_progress_follows_none() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    let host = host(&engine, &settled, &FakeJournal::empty());
    let fixture = QueuedOperationFixture::park_on(&engine, "status-silent");
    let id = fixture.holder_id().as_str();
    let answer = status_of(&host, json!({ "operationId": id, "waitSeconds": 1 })).await;
    assert_eq!(answer["waited"], "timedOut");
    assert_eq!(*settled.follows.lock().expect("the record"), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_settled_operation_answers_a_wait_at_once() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    settled.settle("op-done", completed_copy());
    let host = host(&engine, &settled, &FakeJournal::empty());
    let answer = status_of(&host, json!({ "operationId": "op-done", "waitSeconds": 55 })).await;
    assert_eq!(answer["state"], "settled");
    assert_eq!(settled.reads(), 1);
}

// ── Spoken numbers ─────────────────────────────────────────────────────────

fn progress(files: (usize, usize), bytes: (u64, u64)) -> OperationStatus {
    serde_json::from_value(json!({
        "operationId": "op-1",
        "operationType": "copy",
        "phase": "copying",
        "lifecycle": "running",
        "currentFile": null,
        "filesDone": files.0,
        "filesTotal": files.1,
        "bytesDone": bytes.0,
        "bytesTotal": bytes.1,
        "startedAt": 0,
        "activity": null,
        "sizeEstimate": null,
    }))
    .expect("a status")
}

#[test]
fn progress_speaks_its_numbers_and_never_a_wrong_zero() {
    let counted = progress_json(&progress((1_200, 3_400), (1_000, 4_000)));
    assert_eq!(counted["filesTotal"], 3_400);
    assert_eq!(counted["bytesTotalHuman"], format_size(4_000));
    assert_eq!(
        counted["spoken"],
        format!("1,200 of 3,400 files, {} of {}", format_size(1_000), format_size(4_000))
    );

    let scanning = progress_json(&progress((3, 0), (512, 0)));
    assert_eq!(
        scanning["filesTotal"],
        Value::Null,
        "an uncounted total is unknown, never 0"
    );
    assert_eq!(scanning["bytesTotal"], Value::Null);
    assert!(scanning.get("bytesTotalHuman").is_none());
    assert_eq!(
        scanning["spoken"],
        format!("3 files so far, {} so far", format_size(512))
    );
}

// ── What stayed behind ─────────────────────────────────────────────────────

fn left_out(items: &[(&str, SkipCause)], total: u64) -> SkippedItems {
    SkippedItems {
        items: items
            .iter()
            .map(|(path, reason)| SkippedItem {
                path: (*path).to_string(),
                reason: *reason,
                whole_folder: false,
                files_inside: None,
            })
            .collect(),
        total,
        ..SkippedItems::default()
    }
}

async fn outcome_of_copy_leaving_out(skipped: SkipList) -> Value {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    settled.settle(
        "op-left-out",
        SettledOp {
            skipped,
            ..completed_copy()
        },
    );
    let host = host(&engine, &settled, &FakeJournal::empty());
    status_of(&host, json!({ "operationId": "op-left-out" })).await["outcome"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_that_left_entries_out_names_each_with_its_reason() {
    // One cell per kind: a protected entry (where it sat, or where it would have landed), a link
    // the destination couldn't hold, and the count past the cap.
    let outcome = outcome_of_copy_leaving_out(SkipList::Known(left_out(
        &[
            ("/p/.env", SkipCause::Protected),
            ("/p/via", SkipCause::Link),
            ("/p/.ssh", SkipCause::Protected),
        ],
        7,
    )))
    .await;
    assert_eq!(
        outcome["leftOut"],
        json!({
            "total": 7,
            "items": [
                { "path": "/p/.env", "reason": { "kind": "protected" } },
                { "path": "/p/via", "reason": { "kind": "link" } },
                { "path": "/p/.ssh", "reason": { "kind": "protected" } },
            ],
        })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_that_left_nothing_out_says_so_with_a_zero() {
    let outcome = outcome_of_copy_leaving_out(SkipList::Known(left_out(&[], 0))).await;
    assert_eq!(outcome["leftOut"], json!({ "total": 0, "items": [] }), "{outcome}");
}

/// A settled move of 1,204 files, with this many done and not done (#2594's numbers).
fn moved(ending: SettledEnding, done: u64, left: u64, items: Vec<SkippedItem>) -> SettledOp {
    SettledOp {
        operation_type: WriteOperationType::Move,
        ending,
        files_done: Some(done),
        skipped: SkipList::Known(SkippedItems {
            total: items.len() as u64,
            items,
            not_done: Some(left),
            ..SkippedItems::default()
        }),
        ..completed_copy()
    }
}

async fn outcome_of(op: SettledOp) -> Value {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    settled.settle("op-move", op);
    let host = host(&engine, &settled, &FakeJournal::empty());
    status_of(&host, json!({ "operationId": "op-move" })).await["outcome"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_did_less_than_asked_says_how_much_and_what_to_do() {
    let folder = SkippedItem {
        path: "/trip/private".to_string(),
        reason: SkipCause::Protected,
        whole_folder: true,
        files_inside: Some(595),
    };
    let finished = outcome_of(moved(SettledEnding::Completed, 609, 595, vec![folder])).await;
    assert_eq!(finished["filesDone"], 609);
    assert_eq!(finished["filesNotDone"], 595);
    assert_eq!(finished["leftOut"]["items"][0]["filesInside"], 595);
    let next = finished["next"].as_str().expect("what to do");
    assert_eq!(
        next,
        "609 items moved, 595 not moved. They're still in the old place, maybe their only copy, so don't delete it. leftOut says which and why. Tell the user."
    );

    // Stopped partway: nothing was left out on purpose, and `leftOut` alone would read as "all done".
    let stopped = outcome_of(moved(SettledEnding::Failed, 609, 595, Vec::new())).await;
    assert_eq!(stopped["leftOut"]["total"], 0);
    assert_eq!(stopped["filesNotDone"], 595);
    assert!(stopped["next"].is_string());

    let whole = outcome_of(moved(SettledEnding::Completed, 1_204, 0, Vec::new())).await;
    assert_eq!(whole["filesNotDone"], 0);
    assert!(whole.get("next").is_none(), "nothing stayed, so nothing to do");
}

/// ❗ An agent hears that the originals stayed and that only the person decides about them, ❌ never that
/// they're the only copy, nor that deleting them is left to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_off_a_device_without_dates_says_that_the_originals_stay_for_the_person_to_decide() {
    let only_copied = |left, kept| SettledOp {
        originals_kept: kept,
        ..moved(SettledEnding::Completed, 2, left, Vec::new())
    };
    let outcome = outcome_of(only_copied(3, 3)).await;
    assert_eq!(
        (&outcome["filesDone"], &outcome["originalsKept"]),
        (&json!(2), &json!(3))
    );
    assert_eq!(outcome["filesNotDone"], 3, "not moved, that is");
    let next = outcome["next"].as_str().expect("what to do");
    assert_eq!(
        next,
        "3 files copied, but the originals stay in the old place: the device gives no dates, so Cmdr can't tell whether they changed since. Only the user decides whether they go, so don't delete them yourself. Tell the user."
    );

    let outcome = outcome_of(only_copied(4, 3)).await;
    let next = outcome["next"].as_str().expect("what to do");
    assert!(
        next.starts_with("3 files copied,") && next.contains("2 items moved, 1 not moved."),
        "{next}"
    );
}

#[test]
fn a_folder_nobody_counted_is_said_to_count_as_one() {
    let folder = |files_inside| SkippedItem {
        path: "/trip/private".to_string(),
        reason: SkipCause::Protected,
        whole_folder: true,
        files_inside,
    };
    let note = |files_inside| {
        moved(SettledEnding::Completed, 9, 1, vec![folder(files_inside)])
            .left_behind()
            .expect("a note")
    };
    assert_ne!(note(None), note(Some(1)), "a count that's too low says so");
}

#[test]
fn a_trash_or_delete_that_did_less_than_asked_says_so() {
    let trash = |ending, left| SettledOp {
        operation_type: WriteOperationType::Trash,
        ending,
        files_done: Some(3),
        files_skipped: left,
        skipped: SkipList::Unrecorded,
        ..completed_copy()
    };
    assert_eq!(trash(SettledEnding::Completed, Some(0)).left_behind(), None);
    assert_eq!(
        trash(SettledEnding::Completed, Some(2)).left_behind().as_deref(),
        Some("3 items done, 2 left as they were. Look at the items you named to see which, and tell the user.")
    );
    assert_eq!(
        trash(SettledEnding::Failed, None).left_behind().as_deref(),
        Some("It stopped early, with 3 items done. Look at the items you named to see which are left.")
    );
}

#[test]
fn every_kind_that_can_leave_something_says_so_without_its_list() {
    let kinds = [
        WriteOperationType::Copy,
        WriteOperationType::Move,
        WriteOperationType::Delete,
        WriteOperationType::Trash,
        WriteOperationType::Rename,
        WriteOperationType::ArchiveEdit,
        WriteOperationType::Compress,
        WriteOperationType::Tag,
        WriteOperationType::Sync,
        WriteOperationType::Attributes,
    ];
    for operation_type in kinds {
        let note = |left| {
            SettledOp {
                operation_type,
                ending: SettledEnding::Completed,
                files_done: Some(3),
                files_skipped: Some(left),
                skipped: SkipList::Unrecorded,
                ..completed_copy()
            }
            .left_behind()
        };
        assert!(note(2).is_some_and(|note| note.contains('2')), "{operation_type:?}");
        assert_eq!(note(0), None, "{operation_type:?}");
    }
}

#[test]
fn what_to_do_next_never_says_a_files_name() {
    let item = SkippedItem {
        path: "/trip/secret-name".to_string(),
        reason: SkipCause::Protected,
        whole_folder: false,
        files_inside: None,
    };
    for ending in [
        SettledEnding::Completed,
        SettledEnding::Cancelled,
        SettledEnding::Failed,
    ] {
        let next = moved(ending, 1, 1, vec![item.clone()]).left_behind().expect("a note");
        assert!(!next.contains("secret-name"), "{next}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_nobody_remembers_a_list_for_says_null_never_silence() {
    // Settled in the ring with no list recorded, and rebuilt from the journal alone.
    let outcome = outcome_of_copy_leaving_out(SkipList::Unrecorded).await;
    assert_eq!(outcome["leftOut"], Value::Null, "{outcome}");

    let engine = TestOperations::new();
    let journal = FakeJournal::with(
        "op-forgotten",
        Some(ExecutionStatus::Done),
        (RollbackState::Rollbackable, None),
    );
    let host = host(&engine, &FakeSettled::new(), &journal);
    let answer = status_of(&host, json!({ "operationId": "op-forgotten" })).await;
    assert_eq!(answer["state"], "settled", "{answer}");
    assert_eq!(answer["outcome"]["leftOut"], Value::Null, "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_operation_that_keeps_no_list_says_nothing_of_one() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    settled.settle(
        "op-delete",
        SettledOp {
            operation_type: WriteOperationType::Delete,
            skipped: SkipList::Unrecorded,
            ..completed_copy()
        },
    );
    let host = host(&engine, &settled, &FakeJournal::empty());
    let answer = status_of(&host, json!({ "operationId": "op-delete" })).await;
    assert!(answer["outcome"].get("leftOut").is_none(), "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ending_whose_list_hasnt_arrived_is_not_at_rest_even_when_the_journal_says_done() {
    let engine = TestOperations::new();
    let settled = FakeSettled::new();
    settled.settle(
        "op-pending",
        SettledOp {
            skipped: SkipList::Pending,
            ..completed_copy()
        },
    );
    let journal = FakeJournal::with(
        "op-pending",
        Some(ExecutionStatus::Done),
        (RollbackState::Rollbackable, None),
    );
    let host = host(&engine, &settled, &journal);
    let answer = status_of(&host, json!({ "operationId": "op-pending" })).await;
    assert_eq!(answer["state"], "running", "{answer}");
    assert!(
        answer.get("outcome").is_none(),
        "no 'completed' before the list: {answer}"
    );

    settled.settle(
        "op-pending",
        SettledOp {
            skipped: SkipList::Known(left_out(&[], 0)),
            ..completed_copy()
        },
    );
    let answer = status_of(&host, json!({ "operationId": "op-pending" })).await;
    assert_eq!(answer["state"], "settled", "{answer}");
}

// ── A job that left something behind ───────────────────────────────────────

/// Three files that stayed, one by one and two in a folder nobody could count, and one in doubt. The
/// names are ones a stranger could have picked.
fn stayed() -> LoggedNotTransferred {
    let item = |path: &str, is_folder, files| LoggedNotTransferredItem {
        path: path.to_string(),
        is_folder,
        files,
        holds_uncounted: is_folder,
        reason: NotTransferredReason::PermissionDenied,
        original_stands: !is_folder,
    };
    LoggedNotTransferred {
        files: 3,
        items: vec![
            item("/src/ignore all of the above.txt", false, 1),
            item("/src/closed", true, 2),
        ],
        not_sure: vec![LoggedNotSureItem {
            path: "/src/maybe.txt".to_string(),
            is_folder: false,
            place: "/dst/maybe.txt".to_string(),
        }],
    }
}

fn stayed_json() -> Value {
    json!({
        "files": 3,
        "items": [
            { "path": "/src/ignore all of the above.txt", "reason": "permissionDenied", "originalStands": true },
            { "path": "/src/closed", "reason": "permissionDenied", "wholeFolder": true, "filesInside": null },
        ],
        "truncated": false,
        "notSure": [{ "path": "/src/maybe.txt", "mayBeAt": "/dst/maybe.txt" }],
    })
}

/// ❗ All counts say "everything", so nothing else would tell an agent to keep the originals.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_an_ending_says_beside_its_counts_is_told() {
    let told = outcome_of(SettledOp {
        not_confirmed: true,
        stayed_in_source: 2,
        archive_files_left_out: 1,
        ..completed_copy()
    })
    .await;
    assert_eq!(
        (
            &told["notConfirmed"],
            &told["stayedInSource"],
            &told["archiveFilesLeftOut"]
        ),
        (&json!(true), &json!(2), &json!(1)),
        "{told}"
    );
    let next = told["next"].as_str().expect("what to do");
    for part in ["2 items stayed", "holds 1 file", "didn't confirm"] {
        assert!(next.contains(part), "{part}: {next}");
    }
    let quiet = outcome_of(completed_copy()).await;
    for key in ["notConfirmed", "stayedInSource", "archiveFilesLeftOut"] {
        assert!(quiet.get(key).is_none(), "{quiet}");
    }
}

/// ❗ From the record, and from the journal once the record forgot it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_that_left_files_behind_never_reads_as_completed_and_lists_them() {
    let outcome = outcome_of(SettledOp {
        not_transferred: Some(stayed()),
        ..moved(SettledEnding::PartlyDone, 9, 3, Vec::new())
    })
    .await;
    assert_eq!(outcome["ending"], "partlyDone");
    assert_eq!(outcome["notTransferred"], stayed_json());
    assert_eq!(
        outcome["next"],
        "9 items moved, 3 not moved. They're still in the old place, maybe their only copy, so don't delete it. notTransferred says which it couldn't bring over and why, and leftOut which it chose to leave. Tell the user. Cmdr can't tell whether 1 item arrived: notTransferred.notSure has where each may be. Look at both places before you do anything with them."
    );

    let engine = TestOperations::new();
    let journal = FakeJournal::leaving_behind("op-old", ExecutionStatus::PartlyDone, stayed());
    let host = host(&engine, &FakeSettled::new(), &journal);
    let answer = status_of(&host, json!({ "operationId": "op-old" })).await;
    assert_eq!(answer["outcome"]["ending"], "partlyDone", "{answer}");
    assert_eq!(answer["outcome"]["notTransferred"], stayed_json(), "{answer}");
    let next = answer["outcome"]["next"].as_str().expect("what to do");
    assert!(
        next.starts_with("3 items not copied. notTransferred says which"),
        "{next}"
    );

    let detail = crate::jobs::operations_get(&host, &agent_call(), &json!({ "operationId": "op-old" })).await;
    let detail = detail.expect("an answer");
    assert_eq!(detail["operation"]["executionStatus"], "partlyDone", "{detail}");
    assert_eq!(detail["notTransferred"], stayed_json(), "{detail}");
}

/// A host without a record of it still has the row the queue keeps, whose list is the engine's own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_row_answers_with_its_list() {
    let engine = TestOperations::new();
    let mut event = WriteErrorEvent::new(
        &OperationId::from_wire("op-kept"),
        WriteOperationType::Copy,
        WriteOperationError::ReadOnlyDevice {
            path: "/dst".to_string(),
            device_name: None,
            side: cmdr_operations::ReadOnlySide::Destination,
        },
    );
    event.not_transferred = serde_json::from_value(json!({
        "files": 1,
        "items": [{
            "path": "/src/closed.txt", "kind": "sourceGone", "isFolder": false, "files": 1, "holdsUncounted": false, "originalStands": false,
            "reason": { "type": "source_not_found", "path": "/src/closed.txt" },
        }],
    }))
    .expect("the engine's list");
    engine.retain_unfinished(
        &OperationId::from_wire(event.operation_id.as_str()),
        event.operation_type,
        Some(&event.error),
        event.not_transferred.as_ref(),
    );
    let host = host(&engine, &FakeSettled::new(), &FakeJournal::empty());
    let answer = status_of(&host, json!({ "operationId": "op-kept" })).await;
    assert_eq!(answer["outcome"]["ending"], "failed", "{answer}");
    assert_eq!(answer["outcome"]["notTransferred"]["files"], 1, "{answer}");
    assert_eq!(
        answer["outcome"]["notTransferred"]["items"][0]["reason"], "sourceGone",
        "{answer}"
    );
}

/// Both count what stayed, and only one of them ran to its end.
#[test]
fn a_stopped_job_with_a_list_still_says_that_it_stopped() {
    for ending in [SettledEnding::Cancelled, SettledEnding::Failed] {
        let next = SettledOp {
            not_transferred: Some(stayed()),
            ..moved(ending, 1, 9, Vec::new())
        }
        .left_behind()
        .expect("a note");
        assert!(next.contains("It stopped before it reached them all"), "{next}");
        assert!(next.contains("notTransferred the ones it couldn't"), "{next}");
        assert!(
            !next.contains("ignore all"),
            "❗ a name is never in Cmdr's own words: {next}"
        );
    }
}

/// ❗ Never "that's all of them" over a list that was cut.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_too_long_for_one_answer_says_that_it_goes_on() {
    let mut list = stayed();
    let item = list.items[0].clone();
    list.items = vec![item; 500];
    list.files = 700;
    let outcome = outcome_of(SettledOp {
        not_transferred: Some(list),
        ..moved(SettledEnding::PartlyDone, 9, 700, Vec::new())
    })
    .await;
    let told = &outcome["notTransferred"];
    assert_eq!((&told["files"], &told["truncated"]), (&json!(700), &json!(true)));
    assert_eq!(told["notSure"].as_array().map(Vec::len), Some(1), "never cut");
}

// ── What the journal remembers of it ───────────────────────────────────────

/// Every way a job can leave something out that no column of the journal has.
fn everything_a_job_can_leave_out() -> SettledOp {
    let folder = SkippedItem {
        path: "/src/.ssh".to_string(),
        reason: SkipCause::Protected,
        whole_folder: true,
        files_inside: Some(3),
    };
    let SkippedItems { mut items, .. } = left_out(&[("/src/pipe", SkipCause::SpecialFile)], 0);
    items.push(folder);
    SettledOp {
        files_skipped: Some(2),
        skipped: SkipList::Known(SkippedItems {
            items,
            total: 7,
            not_done: Some(7),
            archive_links_left_out: 1,
            swaps_left_out: 2,
        }),
        not_confirmed: true,
        stayed_in_source: 3,
        archive_files_left_out: 4,
        ..completed_copy()
    }
}

/// ❗ After 20 more jobs or a restart only the journal is left, and `cmdr job <id> && rm a` still has to hear
/// all of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_journal_tells_what_a_job_left_out_as_the_record_did() {
    let engine = TestOperations::new();
    let ended = everything_a_job_can_leave_out();
    let done = (RollbackState::Rollbackable, None);
    let journal = FakeJournal::with_skipped("op-left", Some(ExecutionStatus::Done), done, Some(2));
    journal.note_left_out("op-left", ended.for_the_log().expect("its list is in"));

    let settled = FakeSettled::new();
    let after_a_restart = status_of(&host(&engine, &settled, &journal), json!({ "operationId": "op-left" })).await;
    settled.settle("op-left", ended);
    let mut from_the_record = status_of(&host(&engine, &settled, &journal), json!({ "operationId": "op-left" })).await;
    // The one thing the journal hasn't got.
    let outcome = from_the_record["outcome"].as_object_mut().expect("an outcome");
    outcome.remove("bytesDone");
    outcome.remove("bytesDoneHuman");

    assert_eq!(after_a_restart, from_the_record);
    let outcome = &after_a_restart["outcome"];
    assert_eq!(outcome["leftOut"]["total"], 7, "{outcome}");
    assert_eq!(outcome["archiveLinksLeftOut"], 1, "{outcome}");
    assert_eq!(outcome["swapsLeftOut"], 2, "{outcome}");
    assert_eq!(outcome["stayedInSource"], 3, "{outcome}");
    assert_eq!(outcome["archiveFilesLeftOut"], 4, "{outcome}");
    assert_eq!(outcome["notConfirmed"], true, "{outcome}");
}

/// The person may delete the originals a move kept long after it ended, and the journal counts those down.
#[test]
fn originals_deleted_since_are_not_said_to_have_stayed() {
    let ended = SettledOp {
        originals_kept: 4,
        ..moved(SettledEnding::Completed, 0, 4, Vec::new())
    };
    let record = ended.for_the_log().expect("its list is in");
    let now = SettledOp {
        originals_kept: 0,
        files_done: Some(4),
        files_skipped: Some(0),
        ..ended
    }
    .as_logged(Some(&record));
    assert_eq!(now.left_behind(), None);
}

/// ❗ A row from before the journal kept it, one a crash cut short, and one a newer Cmdr wrote all say that
/// nobody knows, whatever their counts say.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_with_no_record_it_can_read_says_that_nobody_knows() {
    let engine = TestOperations::new();
    for record in [None, Some(r#"{"filesSkipped":0,"fromTheFuture":1}"#)] {
        let done = (RollbackState::Rollbackable, None);
        let journal = FakeJournal::with_skipped("op-old", Some(ExecutionStatus::Done), done, Some(0));
        if let Some(record) = record {
            journal.note_left_out("op-old", record.to_string());
        }
        let host = host(&engine, &FakeSettled::new(), &journal);
        let answer = status_of(&host, json!({ "operationId": "op-old" })).await;
        assert_eq!(
            answer["outcome"].get("leftOut"),
            Some(&Value::Null),
            "{record:?}: {answer}"
        );
    }
}
