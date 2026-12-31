//! `operation_status`: one operation's state by id, from the engine (still going), the host's
//! settled record (just finished), or the journal (finished a while ago), and optionally a wait
//! until it settles or needs an answer.
//!
//! **Waits subscribe, never poll.** It subscribes to [`SettledOps`]' signal BEFORE the first read,
//! then sleeps on that signal, the deadline, and the call's Stop; a wake re-reads once. With a
//! signal that never fires, a wait reads exactly twice: at the start and at the deadline
//! (`status/tests.rs` counts). `untilProgress` also ends a wait when this operation got on, at most once
//! per [`PROGRESS_INTERVAL`], so a client that asks again at once can't spin.
//!
//! **No wrong answers.** An id that's nowhere (not live, not in the settled record, not
//! journaled as finished) is `unknown`, ❌ never "still running". A total the scan hasn't counted
//! yet is `null`, ❌ never 0. `rollbackState` comes from the journal alone, and is `pending` until
//! the journal holds the operation's ending.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::byte_size::format_size;
use cmdr_fs::pluralize::{grouped, pluralize_grouped};
use cmdr_fs::rt;
use cmdr_operation_log::query::OperationDetail;
use cmdr_operation_log::store::OperationRow;
use cmdr_operation_log::types::{ExecutionStatus, LoggedNotTransferred, OperationId};
use cmdr_operations::{LifecycleStatus, OperationStatus, Operations, SkippedItem, WriteOperationType};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::log::journaled_operation;
use super::not_transferred::not_transferred_json;
use super::own::may_hear_of;
use crate::ctx::{CallCtx, ToolAnswer};
use crate::host::{Host, SettledEnding, SettledOp, SettledOps, SkipList};
use crate::json;
use crate::tool::{Failure, NoRefusal, Tool};

/// The longest wait one call may ask for: under the minute an MCP client's own call timeout
/// commonly allows, so the answer arrives before the client gives up on it.
const MAX_WAIT_SECONDS: u64 = 55;

/// The soonest a wait ends on progress: the cadence the engine publishes at.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

/// `operation_status`'s request. Its derived schema is the tool's input schema.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OperationStatusRequest {
    /// The operation's id, as a write tool, operations_list, or cmdr://state operations gives it.
    pub(crate) operation_id: String,
    /// Wait up to this long for the operation to settle, or to stop on a question it needs
    /// answered, then answer. Default 0: answer at once. A wait that runs out answers
    /// waited: timedOut with the state then.
    #[schemars(range(max = MAX_WAIT_SECONDS))]
    pub(crate) wait_seconds: Option<u64>,
    /// With waitSeconds: also end the wait each time the operation gets on, with waited: progress
    /// and its progress then. Ask again for the next step. Default false.
    pub(crate) until_progress: Option<bool>,
}

/// The `operation_status` tool.
pub(crate) struct OperationStatusTool;

/// What a call read: the operation as of the last read, and why a wait ended without it coming to
/// rest (`timedOut`, `cancelled`, `progress`).
pub(crate) struct StatusAnswer {
    view: StatusView,
    waited: Option<&'static str>,
}

impl Tool for OperationStatusTool {
    type Request = OperationStatusRequest;
    type Answer = StatusAnswer;
    type Refusal = NoRefusal;

    async fn run(
        host: &Host,
        ctx: &CallCtx,
        request: OperationStatusRequest,
    ) -> Result<StatusAnswer, Failure<NoRefusal>> {
        if request.operation_id.is_empty() {
            return Err(Failure::InvalidParam {
                field: "operationId",
                takes: Some("an operation id"),
            });
        }
        let op_id = &OperationId::from_wire(request.operation_id);
        let wait = wait_for(request.wait_seconds)?;
        let settled_ops = Arc::clone(host.settled_ops().ok_or(Failure::Unavailable("settledOperations"))?);
        // Ahead of every read and the wait: another agent's operation is one nobody ever had.
        if !may_hear_of(host, ctx, op_id).await {
            return Ok(StatusView::unknown(op_id).into_answer(None));
        }
        // Subscribed before the first read, so a settle between the read and the wait still wakes it.
        let follow = request.until_progress == Some(true);
        let mut changes = settled_ops.subscribe(follow.then_some(op_id));
        let begun = rt::time::now();
        let deadline = begun + wait;

        let mut status = read_status(host, settled_ops.as_ref(), op_id).await?;
        if wait.is_zero() {
            return Ok(status.into_answer(None));
        }
        let first = status.how_far();
        let mut signal_live = true;
        loop {
            if status.state.is_at_rest() || status.question.is_some() {
                return Ok(status.into_answer(None));
            }
            // It got on, so the wait ends: now, or once the interval is over. What happens until then still
            // counts, so a settle isn't told as progress.
            let got_on = follow && status.how_far() != first;
            if got_on && rt::time::now() >= begun + PROGRESS_INTERVAL {
                return Ok(status.into_answer(Some("progress")));
            }
            let until = if got_on {
                deadline.min(begun + PROGRESS_INTERVAL)
            } else {
                deadline
            };
            let woke = if signal_live {
                tokio::select! {
                    biased;
                    () = ctx.cancel.cancelled() => Wake::Cancelled,
                    changed = rt::time::timeout_at(until, changes.changed()) => match changed {
                        Ok(Ok(())) => Wake::Changed,
                        // The host dropped its signal, so nothing will wake this again: wait out the
                        // deadline or the Stop instead of spinning on a closed channel.
                        Ok(Err(_)) => Wake::SignalGone,
                        Err(_) => Wake::TimedOut,
                    },
                }
            } else {
                tokio::select! {
                    biased;
                    () = ctx.cancel.cancelled() => Wake::Cancelled,
                    () = rt::time::sleep_until(until) => Wake::TimedOut,
                }
            };
            match woke {
                Wake::Changed => status = read_status(host, settled_ops.as_ref(), op_id).await?,
                Wake::SignalGone => signal_live = false,
                Wake::Cancelled => {
                    let last = read_status(host, settled_ops.as_ref(), op_id).await?;
                    return Ok(last.into_answer(Some("cancelled")));
                }
                Wake::TimedOut if got_on => return Ok(status.into_answer(Some("progress"))),
                Wake::TimedOut => {
                    let last = read_status(host, settled_ops.as_ref(), op_id).await?;
                    return Ok(last.into_answer(Some("timedOut")));
                }
            }
        }
    }

    fn shape(answer: StatusAnswer, budget: usize) -> Value {
        answer.view.answer(answer.waited, budget)
    }
}

/// The `operation_status` tool's handler.
pub async fn operation_status(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<OperationStatusTool>(host, ctx, params).await
}

/// What ended one stretch of waiting.
enum Wake {
    /// Some operation settled or parked: re-read.
    Changed,
    /// The host's signal is gone; only the deadline or the Stop can end the wait now.
    SignalGone,
    /// The call's Stop.
    Cancelled,
    /// The deadline passed.
    TimedOut,
}

/// `waitSeconds`: absent means no wait; 0–[`MAX_WAIT_SECONDS`], else a typed refusal.
fn wait_for(wait_seconds: Option<u64>) -> Result<Duration, Failure<NoRefusal>> {
    match wait_seconds {
        None => Ok(Duration::ZERO),
        Some(seconds) if seconds <= MAX_WAIT_SECONDS => Ok(Duration::from_secs(seconds)),
        Some(_) => Err(Failure::InvalidParam {
            field: "waitSeconds",
            takes: None,
        }),
    }
}

/// Where an operation stands.
#[derive(Debug, Clone)]
enum State {
    /// Waiting for its lanes to free.
    Queued,
    /// Doing its work, or parked on a question.
    Running,
    /// Paused by someone.
    Paused,
    /// Over: how it ended.
    Settled(Box<Outcome>),
    /// Nowhere this host can see: never started here, or long forgotten.
    Unknown,
}

impl State {
    fn settled(outcome: Outcome) -> Self {
        Self::Settled(Box::new(outcome))
    }

    fn token(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Settled(_) => "settled",
            Self::Unknown => "unknown",
        }
    }

    /// Nothing will change without someone acting, so a wait has nothing to wait for: it settled,
    /// it's unknown, or it's paused. A question a running one is parked on counts too, checked
    /// beside this.
    fn is_at_rest(&self) -> bool {
        matches!(self, Self::Settled(_) | Self::Unknown | Self::Paused)
    }
}

/// How a settled operation ended, from whichever source still remembers it.
#[derive(Debug, Clone)]
struct Outcome {
    ending: SettledEnding,
    files_done: Option<u64>,
    files_skipped: Option<u64>,
    bytes_done: Option<u64>,
    error: Option<Value>,
    skipped: SkipList,
    /// [`SettledOp::not_transferred`].
    not_transferred: Option<LoggedNotTransferred>,
    /// [`SettledOp::originals_kept`].
    originals_kept: u64,
    /// [`SettledOp::left_behind`].
    left_behind: Option<String>,
    /// [`SettledOp::not_confirmed`].
    not_confirmed: bool,
    /// [`SettledOp::stayed_in_source`].
    stayed_in_source: u64,
    /// [`SettledOp::archive_files_left_out`].
    archive_files_left_out: u64,
}

impl Outcome {
    fn from_settled(op: SettledOp) -> Self {
        let left_behind = op.left_behind();
        Self {
            left_behind,
            not_confirmed: op.not_confirmed,
            stayed_in_source: op.stayed_in_source,
            archive_files_left_out: op.archive_files_left_out,
            originals_kept: op.originals_kept,
            ending: op.ending,
            files_done: op.files_done,
            files_skipped: op.files_skipped,
            bytes_done: op.bytes_done,
            skipped: op.skipped,
            not_transferred: op.not_transferred,
            error: op.error.and_then(|error| serde_json::to_value(error).ok()),
        }
    }

    /// From the journal, which keeps how many items it did, and what it left out if this version ended it
    /// ([`SettledOp::for_the_log`]), but not what it wrote. A row that doesn't know how many it left out says
    /// nothing of it: its count may hold those too.
    fn from_journal(journal: &OperationDetail) -> Option<Self> {
        let row = &journal.operation;
        let ending = match row.execution_status {
            ExecutionStatus::Done => SettledEnding::Completed,
            ExecutionStatus::PartlyDone => SettledEnding::PartlyDone,
            ExecutionStatus::Canceled => SettledEnding::Cancelled,
            ExecutionStatus::Failed => SettledEnding::Failed,
            ExecutionStatus::Queued | ExecutionStatus::Running => return None,
        };
        let kind = journal_kind(row);
        let settled = SettledOp {
            operation_type: kind,
            ending,
            files_done: Some(row.items_done.saturating_sub(row.originals_kept)),
            files_skipped: row.items_skipped,
            bytes_done: None,
            originals_kept: row.originals_kept,
            error: None,
            skipped: SkipList::Unrecorded,
            not_transferred: journal.not_transferred.clone(),
            not_confirmed: false,
            stayed_in_source: 0,
            archive_files_left_out: 0,
        };
        // Of these, the columns above may lack what stayed: a pipe, what a move left behind, what the trash
        // refused. Every other kind counts all of it there, one item at a time or in `items_skipped`.
        let may_lack = matches!(
            kind,
            WriteOperationType::Copy
                | WriteOperationType::Move
                | WriteOperationType::Trash
                | WriteOperationType::ArchiveEdit
        );
        let record = journal.left_out.as_deref();
        Some(Self::from_settled(match may_lack || record.is_some() {
            true => settled.told_by_the_log(record),
            false => settled,
        }))
    }

    /// One whose list of what it left out nobody has any more: it still says that something stayed.
    fn without_a_list(
        operation_type: WriteOperationType,
        ending: SettledEnding,
        files_done: Option<u64>,
        files_skipped: Option<u64>,
    ) -> Self {
        Self::from_settled(SettledOp {
            operation_type,
            ending,
            files_done,
            files_skipped,
            bytes_done: None,
            originals_kept: 0,
            error: None,
            skipped: SkipList::Unrecorded,
            not_transferred: None,
            not_confirmed: false,
            stayed_in_source: 0,
            archive_files_left_out: 0,
        })
    }
}

/// The question a running operation is parked on, waiting for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    /// A name clash: `resolve_conflict` answers it.
    Conflict,
    /// Some sources left while it waited: `queue continue_without_gone` or `cancel`.
    SourcesGone,
    /// A move met Locked items: `queue skip_locked`, `queue_move_locked`, or `cancel`.
    LockedSources,
    /// A person's compress would make an archive Cmdr couldn't open. Only they can say yes, in
    /// Cmdr's window; `queue cancel` ends it.
    UnopenableArchive,
}

impl Question {
    fn token(self) -> &'static str {
        match self {
            Self::Conflict => "conflict",
            Self::SourcesGone => "sourcesGone",
            Self::LockedSources => "lockedSources",
            Self::UnopenableArchive => "unopenableArchive",
        }
    }
}

/// One read of an operation, from every source at once.
struct StatusView {
    operation_id: OperationId,
    state: State,
    kind: Option<WriteOperationType>,
    progress: Option<OperationStatus>,
    question: Option<Question>,
    journal: Option<OperationDetail>,
}

async fn read_status(
    host: &Host,
    settled_ops: &dyn SettledOps,
    op_id: &OperationId,
) -> Result<StatusView, Failure<NoRefusal>> {
    let settled = settled_ops.settled(op_id);
    let engine = host.engine();
    let live = engine.and_then(|ops| {
        ops.list_operations()
            .into_iter()
            .find(|op| op.operation_id == op_id.as_str())
    });
    // A host without a journal still answers from the engine and the settled record.
    let journal = match host.log_reads() {
        Some(_) => journaled_operation(host, op_id).await?,
        None => None,
    };

    let mut kind = settled.as_ref().map(|op| op.operation_type);
    let state = if let Some(op) = settled {
        // Its ending is in the ring but `write-settled` hasn't followed: the skip list isn't in
        // yet, so it isn't at rest. ❌ Never fall through to the journal, which may already say
        // `Done` and would answer "completed" with nothing said about what stayed behind.
        if op.skipped == SkipList::Pending {
            State::Running
        } else {
            State::settled(Outcome::from_settled(op))
        }
    } else if let Some(op) = &live {
        kind = Some(op.operation_type);
        match op.status {
            LifecycleStatus::Queued => State::Queued,
            LifecycleStatus::Running => State::Running,
            LifecycleStatus::Paused => State::Paused,
            // A retained failure: the manager keeps it out of band until someone dismisses it.
            LifecycleStatus::Failed => State::settled(Outcome {
                error: op.error.as_ref().and_then(|error| serde_json::to_value(error).ok()),
                // One that stopped with nothing on its list still has its numbers there.
                not_transferred: (op.not_transferred.as_ref())
                    .filter(|list| list.files > 0 || !list.not_sure.is_empty())
                    .map(|list| list.for_the_log()),
                ..ending_only(op.operation_type, SettledEnding::Failed)
            }),
            LifecycleStatus::PartlyDone => State::settled(Outcome {
                not_transferred: op.not_transferred.as_ref().map(|list| list.for_the_log()),
                ..ending_only(op.operation_type, SettledEnding::PartlyDone)
            }),
            LifecycleStatus::Done => State::settled(ending_only(op.operation_type, SettledEnding::Completed)),
            LifecycleStatus::Cancelled => State::settled(ending_only(op.operation_type, SettledEnding::Cancelled)),
        }
    } else if let Some(outcome) = journal.as_ref().and_then(Outcome::from_journal) {
        State::settled(outcome)
    } else {
        State::Unknown
    };

    let going = matches!(state, State::Running | State::Paused);
    let progress = engine.filter(|_| going).and_then(|ops| ops.get_operation_status(op_id));
    let question = engine.filter(|_| going).and_then(|ops| pending_question(ops, op_id));
    Ok(StatusView {
        operation_id: op_id.clone(),
        state,
        kind,
        progress,
        question,
        journal,
    })
}

fn ending_only(operation_type: WriteOperationType, ending: SettledEnding) -> Outcome {
    Outcome::without_a_list(operation_type, ending, None, None)
}

/// The question a running operation waits on, if any.
fn pending_question(ops: &Operations, id: &OperationId) -> Option<Question> {
    if ops.pending_write_conflict(id).is_some() {
        Some(Question::Conflict)
    } else if ops.pending_sources_gone(id).is_some() {
        Some(Question::SourcesGone)
    } else if ops.pending_locked_sources(id).is_some() {
        Some(Question::LockedSources)
    } else if ops.pending_unopenable_archive(id).is_some() {
        Some(Question::UnopenableArchive)
    } else {
        None
    }
}

impl StatusView {
    /// An operation nothing remembers.
    fn unknown(op_id: &OperationId) -> Self {
        Self {
            operation_id: op_id.clone(),
            state: State::Unknown,
            kind: None,
            progress: None,
            question: None,
            journal: None,
        }
    }

    /// How far it is: what differs once it got on. Its state counts, so leaving the queue does too.
    fn how_far(&self) -> (&'static str, Option<(usize, usize, u64, u64)>) {
        let counts = |status: &OperationStatus| {
            (
                status.files_done,
                status.files_total,
                status.bytes_done,
                status.bytes_total,
            )
        };
        (self.state.token(), self.progress.as_ref().map(counts))
    }

    fn row(&self) -> Option<&OperationRow> {
        self.journal.as_ref().map(|journal| &journal.operation)
    }

    /// This read as the call's answer, with why a wait ended without the operation at rest.
    fn into_answer(self, waited: Option<&'static str>) -> StatusAnswer {
        StatusAnswer { view: self, waited }
    }

    /// The answer an agent reads; `waited` says why a wait ended without the operation coming to
    /// rest (`timedOut`, `cancelled`, `progress`).
    fn answer(&self, waited: Option<&str>, budget: usize) -> Value {
        let mut out = Map::new();
        out.insert("operationId".into(), json!(self.operation_id.as_str()));
        out.insert("state".into(), json!(self.state.token()));
        if let Some(kind) = self.kind.or_else(|| self.row().map(journal_kind)) {
            out.insert("kind".into(), json!(kind));
        }
        if let Some(row) = self.row() {
            out.insert("startedBy".into(), json!(row.initiator));
        }
        if let Some(progress) = &self.progress {
            out.insert("progress".into(), progress_json(progress));
        }
        if let Some(question) = self.question {
            out.insert("pendingQuestion".into(), json!(question.token()));
        }
        if let State::Settled(outcome) = &self.state {
            let kind = self.kind.or_else(|| self.row().map(journal_kind));
            out.insert("outcome".into(), outcome_json(outcome, kind, budget));
        }
        if !matches!(self.state, State::Unknown) {
            self.insert_rollback(&mut out);
        }
        if let Some(waited) = waited {
            out.insert("waited".into(), json!(waited));
        }
        Value::Object(out)
    }

    /// `rollbackState` from the journal: `pending` until it holds the ending, `notJournaled` for an
    /// operation the journal never recorded.
    fn insert_rollback(&self, out: &mut Map<String, Value>) {
        let journal_ended = self
            .row()
            .filter(|row| !matches!(row.execution_status, ExecutionStatus::Queued | ExecutionStatus::Running));
        match (&self.state, journal_ended) {
            (State::Settled(_), Some(row)) => {
                out.insert("rollbackState".into(), json!(row.rollback_state));
                if row.nothing_rolled_back {
                    out.insert("nothingRolledBack".into(), json!(true));
                }
                if let Some(reason) = row.not_rollbackable_reason {
                    out.insert("notRollbackableReason".into(), json!(reason));
                }
            }
            (State::Settled(_), None) if self.journal.is_none() => {
                out.insert("rollbackState".into(), json!("notJournaled"));
            }
            _ => {
                out.insert("rollbackState".into(), json!("pending"));
            }
        }
    }
}

/// A journaled op's kind in the engine's words, when nothing live names it, so `kind` speaks one
/// vocabulary whichever source answered. (A compress journals as an archive edit.)
fn journal_kind(row: &OperationRow) -> WriteOperationType {
    use cmdr_operation_log::types::OpKind;
    match row.kind {
        OpKind::Copy => WriteOperationType::Copy,
        OpKind::Move => WriteOperationType::Move,
        OpKind::Delete => WriteOperationType::Delete,
        OpKind::Trash => WriteOperationType::Trash,
        OpKind::Rename => WriteOperationType::Rename,
        OpKind::CreateFolder => WriteOperationType::CreateFolder,
        OpKind::CreateFile => WriteOperationType::CreateFile,
        OpKind::ArchiveEdit => WriteOperationType::ArchiveEdit,
        OpKind::Tag => WriteOperationType::Tag,
        OpKind::Attributes => WriteOperationType::Attributes,
        OpKind::Edit => WriteOperationType::Edit,
    }
}

/// Progress with its spoken twins. A total the scan hasn't counted yet is `null`, ❌ never 0.
fn progress_json(status: &OperationStatus) -> Value {
    let files_total = (status.files_total > 0).then_some(status.files_total as u64);
    let bytes_total = (status.bytes_total > 0).then_some(status.bytes_total);
    let files_done = status.files_done as u64;
    let files = match files_total {
        Some(total) => format!("{} of {}", grouped(files_done), pluralize_grouped(total, "file")),
        None => format!("{} so far", pluralize_grouped(files_done, "file")),
    };
    let bytes = match bytes_total {
        Some(total) => format!("{} of {}", format_size(status.bytes_done), format_size(total)),
        None => format!("{} so far", format_size(status.bytes_done)),
    };
    let mut out = Map::new();
    out.insert("filesDone".into(), json!(files_done));
    out.insert("filesTotal".into(), json!(files_total));
    out.insert("bytesDone".into(), json!(status.bytes_done));
    out.insert("bytesDoneHuman".into(), json!(format_size(status.bytes_done)));
    out.insert("bytesTotal".into(), json!(bytes_total));
    if let Some(total) = bytes_total {
        out.insert("bytesTotalHuman".into(), json!(format_size(total)));
    }
    out.insert("spoken".into(), json!(format!("{files}, {bytes}")));
    if let Some(activity) = &status.activity {
        out.insert("waitingOn".into(), json!(activity.waiting_on));
    }
    Value::Object(out)
}

/// A settled operation's outcome. A count its source doesn't keep is left out, ❌ never a 0. What stayed
/// behind is the exception: a copy or move always says (`leftOut`, an object, `total: 0` included),
/// and `null` when nobody knows any more (the ring forgot it and the journal has no record of it), so
/// silence never reads as "everything was copied". A trash and an archive edit say that `null` too.
fn outcome_json(outcome: &Outcome, kind: Option<WriteOperationType>, budget: usize) -> Value {
    let mut out = Map::new();
    out.insert("ending".into(), json!(outcome.ending.token()));
    if let Some(files) = outcome.files_done {
        out.insert("filesDone".into(), json!(files));
    }
    if let Some(skipped) = outcome.files_skipped {
        out.insert("filesSkipped".into(), json!(skipped));
    }
    if outcome.originals_kept > 0 {
        out.insert("originalsKept".into(), json!(outcome.originals_kept));
    }
    if let Some(bytes) = outcome.bytes_done {
        out.insert("bytesDone".into(), json!(bytes));
        out.insert("bytesDoneHuman".into(), json!(format_size(bytes)));
    }
    if let Some(error) = &outcome.error {
        out.insert("error".into(), error.clone());
    }
    // What stayed behind and why, so an agent never tells a person that a folder was copied when
    // its credentials weren't. `total` counts past the cap `items` is cut to.
    let keeps_a_list = matches!(kind, Some(WriteOperationType::Copy | WriteOperationType::Move));
    match &outcome.skipped {
        SkipList::Known(skipped) => {
            if let Some(not_done) = skipped.not_done {
                out.insert("filesNotDone".into(), json!(not_done));
            }
            out.insert(
                "leftOut".into(),
                json!({
                    "total": skipped.total,
                    "items": skipped.items.iter().map(left_out_json).collect::<Vec<_>>(),
                }),
            );
        }
        SkipList::Forgotten => {
            out.insert("leftOut".into(), Value::Null);
        }
        SkipList::Pending | SkipList::Unrecorded if keeps_a_list => {
            out.insert("leftOut".into(), Value::Null);
        }
        SkipList::Pending | SkipList::Unrecorded => {}
    }
    if let Some(list) = &outcome.not_transferred {
        out.insert("notTransferred".into(), not_transferred_json(list, budget));
    }
    if outcome.not_confirmed {
        out.insert("notConfirmed".into(), json!(true));
    }
    let (links, swaps) = match &outcome.skipped {
        SkipList::Known(skipped) => (skipped.archive_links_left_out, skipped.swaps_left_out),
        SkipList::Pending | SkipList::Unrecorded | SkipList::Forgotten => (0, 0),
    };
    for (key, count) in [
        ("stayedInSource", outcome.stayed_in_source),
        ("archiveFilesLeftOut", outcome.archive_files_left_out),
        ("archiveLinksLeftOut", links),
        ("swapsLeftOut", swaps),
    ] {
        if count > 0 {
            out.insert(key.into(), json!(count));
        }
    }
    if let Some(left_behind) = &outcome.left_behind {
        out.insert("next".into(), json!(left_behind));
    }
    Value::Object(out)
}

/// One item left out. A folder says it stayed whole, and how many files it holds (`null` when
/// nobody counted), since `total` counts it as one.
fn left_out_json(item: &SkippedItem) -> Value {
    match item.whole_folder {
        false => json!({ "path": item.path, "reason": item.reason }),
        true => json!({ "path": item.path, "reason": item.reason, "filesInside": item.files_inside }),
    }
}

#[cfg(test)]
mod tests;
