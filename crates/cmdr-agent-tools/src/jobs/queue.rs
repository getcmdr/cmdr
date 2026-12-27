//! The `queue` tool: control the operation queue (pause / resume / cancel / start now, and
//! the global pause-all / resume-all).
//!
//! Thin adapter over the typed `cmdr-operations` manager functions (smart
//! backend / thin frontend). It dispatches no FE action and invents no ack: it
//! calls the engine directly and returns OK. These are transient runtime actions on a
//! crash-safe pipeline, and none of them takes anything away: a rollback goes through
//! `operations_rollback`'s dialog, and `queue_move_locked` is its own `DevOnly` tool, since moving
//! Locked items clears the user's lock.
//!
//! Discovery of operation ids + their status lives in `cmdr://state` under
//! `operations:` (the app's two-source join in `crates/cmdr-tools/src/resources/operations.rs`).
//!
//! ❗ The answers' texts are pinned byte for byte by the app's golden cells
//! (`apps/desktop/src-tauri/src/tool_cells/tests/queue_golden_tests.rs`): an agent reads them, and they don't move.

use std::collections::HashSet;

use cmdr_fs::pluralize::pluralize;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::{
    LifecycleStatus, LockedSourcesAnswer, LockedSourcesAnswerOutcome, OperationSnapshot, Operations, PauseAllOutcome,
    PauseOutcome, SourcesGoneAnswerOutcome, StartNowOutcome,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::own::steerable;
use crate::ctx::{CallCtx, ToolAnswer};
use crate::host::Host;
use crate::json;
use crate::tool::{Failure, Tool, WireRefusal};

// What `queue` does. Tokens keep today's snake_case spelling. (A plain comment: a doc comment on an
// enum would become its field's description on the wire.)
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum QueueAction {
    Pause,
    Resume,
    Cancel,
    StartNow,
    ContinueWithoutGone,
    SkipLocked,
    PauseAll,
    ResumeAll,
}

/// `queue`'s request: one flat object (a serde-tagged enum would derive a top-level `oneOf`,
/// which Anthropic refuses), with the ids checked in `run`.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct QueueRequest {
    /// pause | resume | cancel | start_now | continue_without_gone | skip_locked | pause_all | resume_all.
    /// pause acts on a running operation; a queued one isn't touching a device yet, so pausing
    /// it is refused rather than silently ignored. cancel keeps what's already written.
    /// start_now starts a queued operation beside whatever runs or is paused on its drives; it's
    /// refused when the operation works, or may work, with the same files as one ahead of it.
    /// continue_without_gone answers an operation's pendingSourcesGone question by carrying on
    /// with the sources still there (cancel is the other answer). skip_locked answers a move's
    /// pendingLockedSources question by leaving the Locked items where they are and moving the
    /// rest (cancel is another answer).
    pub(crate) action: QueueAction,
    /// Operation to act on (required for pause / resume / cancel / start_now /
    /// continue_without_gone / skip_locked unless operationIds is given). See cmdr://state operations.
    pub(crate) operation_id: Option<String>,
    /// For cancel only: several operations to cancel at once.
    #[schemars(length(min = 1))]
    pub(crate) operation_ids: Option<Vec<String>>,
}

/// `queue_move_locked`'s request.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct QueueMoveLockedRequest {
    /// The move parked on a pendingLockedSources question. See cmdr://state operations.
    pub(crate) operation_id: String,
}

/// The question an operation parked on, which an answer found nobody asking.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AskedQuestion {
    /// Some sources left while it waited.
    SourcesGone,
    /// A move met Locked items.
    LockedSources,
}

/// What `queue` and `queue_move_locked` refuse.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "refusal", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum QueueRefusal {
    /// `pause`, and the engine said `NotApplicable`: the operation isn't running.
    NotRunning { operation_id: String },
    /// `resume`, and the engine said `NotApplicable`: the operation isn't paused.
    NotPaused { operation_id: String },
    /// `start_now`, and the operation isn't waiting in the queue.
    NotWaiting { operation_id: String },
    /// `start_now`, and an unfinished operation ahead works (or may work) with the same files,
    /// so only a person may start it early.
    OrderMatters { operation_id: String },
    /// `start_now`, and an operation that already runs or is paused rewrites the same archive.
    /// Nobody can start it early, a person neither.
    SameArchive { operation_id: String },
    /// `start_now`, and one of its drives is being ejected.
    DriveEjecting { operation_id: String },
    /// An answer to a question the operation isn't asking.
    NotAsking {
        operation_id: String,
        question: AskedQuestion,
    },
    /// The id isn't a queued, running, or paused operation (it may be journaled).
    NotControllable { operation_id: String },
    /// The operation settled before the answer arrived.
    SettledMeanwhile { operation_id: String },
}

impl WireRefusal for QueueRefusal {
    fn message(&self) -> String {
        match self {
            Self::NotRunning { operation_id } => format!(
                "Operation {operation_id} isn't running, so there's nothing to pause: it's queued or already over. See cmdr://state operations for its current status."
            ),
            Self::NotPaused { operation_id } => format!(
                "Operation {operation_id} isn't paused, so there's nothing to resume: it's queued or already over. See cmdr://state operations for its current status."
            ),
            Self::NotWaiting { operation_id } => format!(
                "Operation {operation_id} isn't waiting, so there's nothing to start: it's already running, paused, or over. See cmdr://state operations for its current status."
            ),
            Self::OrderMatters { operation_id } => format!(
                // allowed-pluralize-noun: an operation id, no count
                "Operation {operation_id} works, or may work, with the same files or folder as an operation ahead of it, so it keeps waiting for its turn. A person can start it anyway in Cmdr's operation queue."
            ),
            Self::SameArchive { operation_id } => format!(
                "Operation {operation_id} is still waiting: it changes the same archive as an operation that's already running or paused. It starts by itself once that one ends."
            ),
            Self::DriveEjecting { operation_id } => {
                format!("Operation {operation_id} is still waiting: one of its drives is being ejected.")
            }
            Self::NotAsking {
                operation_id,
                question: AskedQuestion::SourcesGone,
            } => format!(
                "Operation {operation_id} isn't asking about sources that left, so there's nothing to carry on: someone answered first, or it never asked. See pendingSourcesGone in cmdr://state operations."
            ),
            Self::NotAsking {
                operation_id,
                question: AskedQuestion::LockedSources,
            } => format!(
                "Operation {operation_id} isn't asking about Locked items, so there's nothing to answer: someone answered first, or it never asked. See pendingLockedSources in cmdr://state operations."
            ),
            Self::NotControllable { operation_id } => format!(
                "Unknown operationId '{operation_id}': it isn't a currently queued, running, or paused operation. See cmdr://state operations."
            ),
            Self::SettledMeanwhile { operation_id } => format!(
                "Unknown operationId '{operation_id}': it settled before the answer arrived. See cmdr://state operations."
            ),
        }
    }

    fn every_variant() -> Vec<Self> {
        let operation_id = || "op-1".to_string();
        vec![
            Self::NotRunning {
                operation_id: operation_id(),
            },
            Self::NotPaused {
                operation_id: operation_id(),
            },
            Self::NotWaiting {
                operation_id: operation_id(),
            },
            Self::OrderMatters {
                operation_id: operation_id(),
            },
            Self::SameArchive {
                operation_id: operation_id(),
            },
            Self::DriveEjecting {
                operation_id: operation_id(),
            },
            Self::NotAsking {
                operation_id: operation_id(),
                question: AskedQuestion::SourcesGone,
            },
            Self::NotAsking {
                operation_id: operation_id(),
                question: AskedQuestion::LockedSources,
            },
            Self::NotControllable {
                operation_id: operation_id(),
            },
            Self::SettledMeanwhile {
                operation_id: operation_id(),
            },
        ]
    }
}

/// What a `queue` action did, as the manager's typed outcome says. `shape` words it.
#[derive(Debug)]
pub(crate) enum QueueOutcome {
    Paused(OperationId),
    AlreadyPaused(OperationId),
    Resumed(OperationId),
    AlreadyRunning(OperationId),
    Cancelled(OperationId),
    StartedNow(OperationId),
    CancelledSeveral(usize),
    Continued(OperationId),
    LockedAnswered(OperationId, LockedSourcesAnswer),
    PausedAll(PauseAllOutcome),
    ResumedAll(PauseAllOutcome),
}

impl QueueOutcome {
    /// The agent-facing "OK: …" sentence. An `OK` means the caller's intent holds; every other
    /// outcome is a refusal, because nothing changed.
    fn words(&self) -> String {
        match self {
            Self::Paused(id) => format!("OK: Paused operation {id}."),
            Self::AlreadyPaused(id) => format!("OK: Operation {id} was already paused."),
            Self::Resumed(id) => format!("OK: Resumed operation {id}."),
            Self::AlreadyRunning(id) => format!("OK: Operation {id} was already running."),
            Self::Cancelled(id) => format!("OK: Cancelled operation {id} (kept already-copied files)."),
            Self::StartedNow(id) => format!("OK: Started operation {id}, beside whatever else is on its drives."),
            Self::CancelledSeveral(count) => format!(
                "OK: Cancelled {} (kept already-copied files).",
                pluralize(*count as u64, "operation")
            ),
            Self::Continued(id) => {
                format!("OK: Operation {id} is carrying on with the sources that are still there.")
            }
            Self::LockedAnswered(id, LockedSourcesAnswer::MoveAnyway) => format!(
                "OK: Operation {id} is moving its Locked items too, unlocking each for the move and locking it again where it lands."
            ),
            Self::LockedAnswered(id, LockedSourcesAnswer::Skip) => {
                format!("OK: Operation {id} is leaving its Locked items where they are and moving the rest.")
            }
            Self::PausedAll(outcome) => pause_all_reply(*outcome),
            Self::ResumedAll(outcome) => resume_all_reply(*outcome),
        }
    }
}

/// The `queue` tool. With no engine installed, every answer is what an engine with
/// nothing running gives.
pub(crate) struct QueueTool;

impl Tool for QueueTool {
    type Request = QueueRequest;
    type Answer = QueueOutcome;
    type Refusal = QueueRefusal;

    async fn run(host: &Host, call: &CallCtx, request: QueueRequest) -> Result<QueueOutcome, Failure<QueueRefusal>> {
        let queue = host.engine().map(Operations::list_operations).unwrap_or_default();
        // Without a grant every operation is the caller's to steer, and nothing is looked up.
        let own = match call.scope {
            None => None,
            Some(_) => Some(steerable(host, call, &queue).await),
        };
        steer(host.engine(), &request, own.as_ref())
    }

    fn shape(answer: QueueOutcome, _budget: usize) -> Value {
        json!(answer.words())
    }
}

/// The `queue_move_locked` tool: unlock a move's Locked items for it. `DevOnly` in the host's
/// table, because it clears the user's Finder Locked flag or deny ACL:
/// `crates/cmdr-operations/DETAILS.md` § Moving Locked items.
pub(crate) struct QueueMoveLockedTool;

impl Tool for QueueMoveLockedTool {
    type Request = QueueMoveLockedRequest;
    type Answer = QueueOutcome;
    type Refusal = QueueRefusal;

    async fn run(
        host: &Host,
        _call: &CallCtx,
        request: QueueMoveLockedRequest,
    ) -> Result<QueueOutcome, Failure<QueueRefusal>> {
        let id = operation_id_from(Some(&request.operation_id), "an operation id")?;
        answer_locked(host.engine(), id, LockedSourcesAnswer::MoveAnyway)
    }

    fn shape(answer: QueueOutcome, _budget: usize) -> Value {
        json!(answer.words())
    }
}

/// The `queue` tool's handler.
pub async fn queue(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<QueueTool>(host, ctx, params).await
}

/// The `queue_move_locked` tool's handler.
pub async fn queue_move_locked(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<QueueMoveLockedTool>(host, ctx, params).await
}

/// `own`: the operations the caller may steer, `None` for all of them. Any other id is one the queue doesn't know.
fn steer(
    engine: Option<&Operations>,
    request: &QueueRequest,
    own: Option<&HashSet<OperationId>>,
) -> Result<QueueOutcome, Failure<QueueRefusal>> {
    let by_id = || {
        let id = operation_id_from(request.operation_id.as_deref(), "an operation id for that action")?;
        match own {
            Some(own) if !own.contains(&id) => Err(not_controllable(&id)),
            _ => Ok(id),
        }
    };
    match (request.action, own) {
        (QueueAction::PauseAll, Some(own)) => Ok(QueueOutcome::PausedAll(sweep_own(
            engine,
            own,
            LifecycleStatus::Running,
            Operations::pause_operation,
        ))),
        (QueueAction::ResumeAll, Some(own)) => Ok(QueueOutcome::ResumedAll(sweep_own(
            engine,
            own,
            LifecycleStatus::Paused,
            Operations::resume_operation,
        ))),
        (QueueAction::PauseAll, None) => Ok(QueueOutcome::PausedAll(
            engine.map(Operations::pause_all).unwrap_or_default(),
        )),
        (QueueAction::ResumeAll, None) => Ok(QueueOutcome::ResumedAll(
            engine.map(Operations::resume_all).unwrap_or_default(),
        )),
        (QueueAction::Pause, _) => {
            let id = by_id()?;
            require_controllable(engine, &id)?;
            let outcome = engine.map_or(PauseOutcome::NotApplicable, |ops| ops.pause_operation(&id));
            pause_answer(id, outcome)
        }
        (QueueAction::Resume, _) => {
            let id = by_id()?;
            require_controllable(engine, &id)?;
            let outcome = engine.map_or(PauseOutcome::NotApplicable, |ops| ops.resume_operation(&id));
            resume_answer(id, outcome)
        }
        (QueueAction::Cancel, _) => cancel(engine, request, own),
        (QueueAction::StartNow, _) => {
            let id = by_id()?;
            require_controllable(engine, &id)?;
            // ❌ Never confirmed from here: the question about order is a person's.
            let outcome = engine.map_or(StartNowOutcome::NotQueued, |ops| {
                ops.start_queued_operation_now(&id, false)
            });
            start_now_answer(id, outcome)
        }
        (QueueAction::ContinueWithoutGone, _) => {
            let id = by_id()?;
            require_controllable(engine, &id)?;
            let outcome = engine.map_or(SourcesGoneAnswerOutcome::UnknownOperation, |ops| {
                ops.continue_without_gone_sources(&id)
            });
            match outcome {
                SourcesGoneAnswerOutcome::Continued => Ok(QueueOutcome::Continued(id)),
                SourcesGoneAnswerOutcome::NotAsking => Err(Failure::Tool(QueueRefusal::NotAsking {
                    operation_id: id.to_string(),
                    question: AskedQuestion::SourcesGone,
                })),
                SourcesGoneAnswerOutcome::UnknownOperation => Err(Failure::Tool(QueueRefusal::SettledMeanwhile {
                    operation_id: id.to_string(),
                })),
            }
        }
        (QueueAction::SkipLocked, _) => answer_locked(engine, by_id()?, LockedSourcesAnswer::Skip),
    }
}

/// What a pause request earned, from what the manager did with it. `NotApplicable` is a refusal:
/// nothing changed, and an agent told "OK: Paused …" for a queued operation would act on a queue
/// that never stopped.
fn pause_answer(id: OperationId, outcome: PauseOutcome) -> Result<QueueOutcome, Failure<QueueRefusal>> {
    match outcome {
        PauseOutcome::Applied => Ok(QueueOutcome::Paused(id)),
        PauseOutcome::AlreadyInState => Ok(QueueOutcome::AlreadyPaused(id)),
        PauseOutcome::NotApplicable => Err(Failure::Tool(QueueRefusal::NotRunning {
            operation_id: id.to_string(),
        })),
    }
}

/// The mirror of [`pause_answer`] for resume.
fn resume_answer(id: OperationId, outcome: PauseOutcome) -> Result<QueueOutcome, Failure<QueueRefusal>> {
    match outcome {
        PauseOutcome::Applied => Ok(QueueOutcome::Resumed(id)),
        PauseOutcome::AlreadyInState => Ok(QueueOutcome::AlreadyRunning(id)),
        PauseOutcome::NotApplicable => Err(Failure::Tool(QueueRefusal::NotPaused {
            operation_id: id.to_string(),
        })),
    }
}

/// What a `start_now` earned: `OK` only when the operation runs.
fn start_now_answer(id: OperationId, outcome: StartNowOutcome) -> Result<QueueOutcome, Failure<QueueRefusal>> {
    let operation_id = id.to_string();
    Err(Failure::Tool(match outcome {
        StartNowOutcome::Started => return Ok(QueueOutcome::StartedNow(id)),
        StartNowOutcome::NotQueued => QueueRefusal::NotWaiting { operation_id },
        StartNowOutcome::SharesFiles | StartNowOutcome::MayShareFiles => QueueRefusal::OrderMatters { operation_id },
        StartNowOutcome::SameArchive => QueueRefusal::SameArchive { operation_id },
        StartNowOutcome::DriveEjecting => QueueRefusal::DriveEjecting { operation_id },
    }))
}

fn answer_locked(
    engine: Option<&Operations>,
    id: OperationId,
    answer: LockedSourcesAnswer,
) -> Result<QueueOutcome, Failure<QueueRefusal>> {
    require_controllable(engine, &id)?;
    let outcome = engine.map_or(LockedSourcesAnswerOutcome::UnknownOperation, |ops| {
        ops.answer_locked_sources(&id, answer)
    });
    match outcome {
        LockedSourcesAnswerOutcome::Answered => Ok(QueueOutcome::LockedAnswered(id, answer)),
        LockedSourcesAnswerOutcome::NotAsking => Err(Failure::Tool(QueueRefusal::NotAsking {
            operation_id: id.to_string(),
            question: AskedQuestion::LockedSources,
        })),
        LockedSourcesAnswerOutcome::UnknownOperation => Err(Failure::Tool(QueueRefusal::SettledMeanwhile {
            operation_id: id.to_string(),
        })),
    }
}

/// Cancel one or several operations, keeping what they wrote. Rolling back asks a person first:
/// `operations_rollback`.
fn cancel(
    engine: Option<&Operations>,
    request: &QueueRequest,
    own: Option<&HashSet<OperationId>>,
) -> Result<QueueOutcome, Failure<QueueRefusal>> {
    let steers = |id: &OperationId| own.is_none_or(|own| own.contains(id));
    if let Some(names) = &request.operation_ids {
        let ids: Vec<OperationId> = names.iter().map(|id| OperationId::from_wire(id.as_str())).collect();
        if ids.is_empty() {
            return Err(Failure::InvalidParam {
                field: "operationIds",
                takes: None,
            });
        }
        if let Some(ops) = engine {
            // The answer counts the ids it was sent, as it does for ones nobody has.
            let steered: Vec<OperationId> = ids.iter().filter(|id| steers(id)).cloned().collect();
            ops.cancel_operations(&steered);
        }
        return Ok(QueueOutcome::CancelledSeveral(ids.len()));
    }

    let id = operation_id_from(request.operation_id.as_deref(), "an operation id for that action")?;
    if !steers(&id) {
        return Err(not_controllable(&id));
    }
    require_controllable(engine, &id)?;
    if let Some(ops) = engine {
        ops.cancel_operation(&id);
    }
    Ok(QueueOutcome::Cancelled(id))
}

/// The `operationId` an action needs: present and not empty (an empty string decodes fine as a
/// `String`, and `minLength` isn't a keyword every provider takes).
fn operation_id_from(given: Option<&str>, takes: &'static str) -> Result<OperationId, Failure<QueueRefusal>> {
    given
        .filter(|id| !id.is_empty())
        .map(OperationId::from_wire)
        .ok_or(Failure::InvalidParam {
            field: "operationId",
            takes: Some(takes),
        })
}

/// The words that differ between the two sweeps. Everything else about the
/// answer (which counts get said, and in what order) is shared, so the two can't
/// drift into telling different stories about the same manager.
struct SweepWords {
    /// What the sweep did to the ones it flipped: "Paused" / "Resumed".
    did: &'static str,
    /// The request, as a noun: "pause" / "resume".
    request: &'static str,
    /// Why there was nothing to sweep at all.
    nothing_there: &'static str,
    /// The state an already-there operation was in: "paused" / "running".
    already: &'static str,
}

const PAUSE_WORDS: SweepWords = SweepWords {
    did: "Paused",
    request: "pause",
    nothing_there: "no operation is running",
    already: "paused",
};

const RESUME_WORDS: SweepWords = SweepWords {
    did: "Resumed",
    request: "resume",
    nothing_there: "no operation is paused",
    already: "running",
};

/// The agent-facing answer to `pause_all`, from what the sweep actually did.
///
/// A sweep has no single verdict to report, so it reports the counts. "Nothing
/// was running", "three parked", and "two were already paused" are three
/// different situations, and an agent told a flat "Paused every running
/// operation" for all three goes on to act on a queue that may never have
/// stopped.
fn pause_all_reply(outcome: PauseAllOutcome) -> String {
    sweep_reply(outcome, &PAUSE_WORDS)
}

/// The mirror of [`pause_all_reply`] for `resume_all`.
fn resume_all_reply(outcome: PauseAllOutcome) -> String {
    sweep_reply(outcome, &RESUME_WORDS)
}

fn sweep_reply(outcome: PauseAllOutcome, words: &SweepWords) -> String {
    if outcome.total() == 0 {
        return format!(
            "OK: Nothing to {}: {}. See cmdr://state operations.",
            words.request, words.nothing_there
        );
    }

    let mut sentences: Vec<String> = Vec::new();
    if outcome.applied > 0 {
        sentences.push(format!(
            "{} {}.",
            words.did,
            pluralize(outcome.applied as u64, "operation")
        ));
    }
    if outcome.already_in_state > 0 {
        sentences.push(format!(
            "{} {} already {}.",
            pluralize(outcome.already_in_state as u64, "operation"),
            was_were(outcome.already_in_state),
            words.already
        ));
    }
    if outcome.not_applicable > 0 {
        sentences.push(format!(
            "{} finished before the {} reached {}.",
            pluralize(outcome.not_applicable as u64, "operation"),
            words.request,
            it_them(outcome.not_applicable)
        ));
    }

    // Nothing flipped: whatever the counts say, the queue is exactly where it
    // was, and the answer has to open by saying so.
    let opener = if outcome.took_effect_anywhere() {
        String::new()
    } else {
        format!("Nothing to {}: ", words.request)
    };
    format!("OK: {opener}{}", sentences.join(" "))
}

fn was_were(count: usize) -> &'static str {
    if count == 1 { "was" } else { "were" }
}

fn it_them(count: usize) -> &'static str {
    if count == 1 { "it" } else { "them" }
}

/// Reject an id the queue can't act on, so an agent gets an honest refusal
/// instead of a silent no-op (the engine treats an unknown id as a no-op).
/// Benign race: an op that settles between this check and the call would have
/// been a no-op anyway.
fn require_controllable(engine: Option<&Operations>, operation_id: &OperationId) -> Result<(), Failure<QueueRefusal>> {
    let operations = engine.map(Operations::list_operations).unwrap_or_default();
    if is_controllable(&operations, operation_id) {
        Ok(())
    } else {
        Err(not_controllable(operation_id))
    }
}

fn not_controllable(operation_id: &OperationId) -> Failure<QueueRefusal> {
    Failure::Tool(QueueRefusal::NotControllable {
        operation_id: operation_id.to_string(),
    })
}

/// `flip` over the caller's own operations that stand at `status`: what `pause_all` and `resume_all` sweep for an
/// agent under a grant.
fn sweep_own(
    engine: Option<&Operations>,
    own: &HashSet<OperationId>,
    status: LifecycleStatus,
    flip: impl Fn(&Operations, &OperationId) -> PauseOutcome,
) -> PauseAllOutcome {
    let Some(ops) = engine else {
        return PauseAllOutcome::default();
    };
    ops.list_operations()
        .iter()
        .filter(|op| op.status == status && own.contains(op.operation_id.as_str()))
        .map(|op| flip(ops, &OperationId::from_wire(op.operation_id.as_str())))
        .collect()
}

/// Whether pause / resume / cancel can still do anything to this id.
///
/// Membership in `list_operations()` isn't the test: the snapshot also carries
/// RETAINED FAILURES, which the queue window keeps so it can say why an
/// operation stopped (`cmdr-operations` DETAILS § "Retained failures"). Those
/// ids are long over, so acting on one is precisely the silent no-op this guard
/// exists to turn into a refusal. Typed status match, never a message test.
fn is_controllable(operations: &[OperationSnapshot], operation_id: &OperationId) -> bool {
    operations
        .iter()
        .any(|op| op.operation_id == operation_id.as_str() && op.status != LifecycleStatus::Failed)
}

#[cfg(test)]
mod tests;
