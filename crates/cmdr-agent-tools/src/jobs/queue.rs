//! The `queue` tool: control the operation queue (pause / resume / cancel / start now, and
//! the global pause-all / resume-all).
//!
//! Thin adapter over the typed `cmdr-operations` manager functions (smart
//! backend / thin frontend). It dispatches no FE action and invents no ack: it
//! calls the engine directly and answers which operations it was about and which it changed. These are transient runtime actions on a
//! crash-safe pipeline, and none of them takes anything away: a rollback goes through
//! `operations_rollback`'s dialog, and `queue_move_locked` is its own `DevOnly` tool, since moving
//! Locked items clears the user's lock.
//!
//! Discovery of operation ids + their status lives in `cmdr://state` under
//! `operations:` (the app's two-source join in `crates/cmdr-tools/src/resources/operations.rs`).
//!
//! ❗ The answers and refusals are pinned by the app's golden cells
//! (`apps/desktop/src-tauri/src/tool_cells/tests/queue_golden_tests.rs`): scripts and agents read them, and they don't move.

use std::collections::HashSet;

use cmdr_operation_log::types::OperationId;
use cmdr_operations::{
    LifecycleStatus, LockedSourcesAnswer, LockedSourcesAnswerOutcome, OperationSnapshot, Operations, PauseOutcome,
    SourcesGoneAnswerOutcome, StartNowOutcome,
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
#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy)]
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
    /// `start_now`, and an operation that already runs or is paused rewrites the same file.
    /// Nobody can start it early, a person neither.
    RewritesSameFile { operation_id: String },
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
            Self::RewritesSameFile { operation_id } => format!(
                "Operation {operation_id} is still waiting: it changes the same file as an operation that's already running or paused. It starts by itself once that one ends."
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
            Self::RewritesSameFile {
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

/// What a `queue` action did. An answer means the caller's intent holds for what `changed` names and
/// for whatever was that way already; an action that couldn't happen is a refusal.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QueueAnswer {
    /// The action, spelled as the request spells it.
    action: QueueAction,
    /// The operations it was about: the ids the call named, or the ones a sweep found to act on.
    operation_ids: Vec<String>,
    /// The ones among them this call changed. The rest were that way already, or are over, or (for
    /// several ids at once) are ones the queue doesn't hold.
    changed: Vec<String>,
}

impl QueueAnswer {
    /// The answer about one operation.
    fn about(action: QueueAction, id: &OperationId, changed: bool) -> Self {
        Self {
            action,
            operation_ids: vec![id.to_string()],
            changed: changed.then(|| id.to_string()).into_iter().collect(),
        }
    }
}

/// The `queue` tool. With no engine installed, every answer is what an engine with
/// nothing running gives.
pub(crate) struct QueueTool;

impl Tool for QueueTool {
    type Request = QueueRequest;
    type Answer = QueueAnswer;
    type Refusal = QueueRefusal;

    async fn run(host: &Host, call: &CallCtx, request: QueueRequest) -> Result<QueueAnswer, Failure<QueueRefusal>> {
        let queue = host.engine().map(Operations::list_operations).unwrap_or_default();
        // Without a grant every operation is the caller's to steer, and nothing is looked up.
        let own = match call.scope {
            None => None,
            Some(_) => Some(steerable(host, call, &queue).await),
        };
        steer(host.engine(), &request, own.as_ref())
    }

    fn shape(answer: QueueAnswer, _budget: usize) -> Value {
        json::wire(&answer)
    }
}

/// The `queue_move_locked` tool: unlock a move's Locked items for it. `DevOnly` in the host's
/// table, because it clears the user's Finder Locked flag or deny ACL:
/// `crates/cmdr-operations/DETAILS.md` § Moving Locked items.
pub(crate) struct QueueMoveLockedTool;

impl Tool for QueueMoveLockedTool {
    type Request = QueueMoveLockedRequest;
    /// The move it answered.
    type Answer = OperationId;
    type Refusal = QueueRefusal;

    async fn run(
        host: &Host,
        _call: &CallCtx,
        request: QueueMoveLockedRequest,
    ) -> Result<OperationId, Failure<QueueRefusal>> {
        let id = operation_id_from(Some(&request.operation_id), "an operation id")?;
        answer_locked(host.engine(), &id, LockedSourcesAnswer::MoveAnyway)?;
        Ok(id)
    }

    fn shape(id: OperationId, _budget: usize) -> Value {
        json!(format!(
            "OK: Operation {id} is moving its Locked items too, unlocking each for the move and locking it again where it lands."
        ))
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
) -> Result<QueueAnswer, Failure<QueueRefusal>> {
    let action = request.action;
    let by_id = || {
        let id = operation_id_from(request.operation_id.as_deref(), "an operation id for that action")?;
        if own.is_some_and(|own| !own.contains(&id)) {
            return Err(not_controllable(&id));
        }
        require_controllable(engine, &id)?;
        Ok(id)
    };
    match action {
        QueueAction::PauseAll => Ok(sweep(
            engine,
            own,
            action,
            LifecycleStatus::Running,
            Operations::pause_operation,
        )),
        QueueAction::ResumeAll => Ok(sweep(
            engine,
            own,
            action,
            LifecycleStatus::Paused,
            Operations::resume_operation,
        )),
        QueueAction::Pause => {
            let id = by_id()?;
            let outcome = engine.map_or(PauseOutcome::NotApplicable, |ops| ops.pause_operation(&id));
            Ok(QueueAnswer::about(action, &id, pause_answer(&id, outcome)?))
        }
        QueueAction::Resume => {
            let id = by_id()?;
            let outcome = engine.map_or(PauseOutcome::NotApplicable, |ops| ops.resume_operation(&id));
            Ok(QueueAnswer::about(action, &id, resume_answer(&id, outcome)?))
        }
        QueueAction::Cancel => match &request.operation_ids {
            Some(names) => cancel_several(engine, names, own),
            None => {
                let id = by_id()?;
                if let Some(ops) = engine {
                    ops.cancel_operation(&id);
                }
                Ok(QueueAnswer::about(action, &id, true))
            }
        },
        QueueAction::StartNow => {
            let id = by_id()?;
            // ❌ Never confirmed from here: the question about order is a person's.
            let outcome = engine.map_or(StartNowOutcome::NotQueued, |ops| {
                ops.start_queued_operation_now(&id, false)
            });
            start_now_answer(&id, outcome)?;
            Ok(QueueAnswer::about(action, &id, true))
        }
        QueueAction::ContinueWithoutGone => {
            let id = by_id()?;
            let outcome = engine.map_or(SourcesGoneAnswerOutcome::UnknownOperation, |ops| {
                ops.continue_without_gone_sources(&id)
            });
            match outcome {
                SourcesGoneAnswerOutcome::Continued => Ok(QueueAnswer::about(action, &id, true)),
                SourcesGoneAnswerOutcome::NotAsking => Err(Failure::Tool(QueueRefusal::NotAsking {
                    operation_id: id.to_string(),
                    question: AskedQuestion::SourcesGone,
                })),
                SourcesGoneAnswerOutcome::UnknownOperation => Err(Failure::Tool(QueueRefusal::SettledMeanwhile {
                    operation_id: id.to_string(),
                })),
            }
        }
        QueueAction::SkipLocked => {
            let id = by_id()?;
            answer_locked(engine, &id, LockedSourcesAnswer::Skip)?;
            Ok(QueueAnswer::about(action, &id, true))
        }
    }
}

/// Whether a pause request changed anything, from what the manager did with it. `NotApplicable` is a
/// refusal: an agent told that a queued operation paused would act on a queue that never stopped.
fn pause_answer(id: &OperationId, outcome: PauseOutcome) -> Result<bool, Failure<QueueRefusal>> {
    match outcome {
        PauseOutcome::Applied => Ok(true),
        PauseOutcome::AlreadyInState => Ok(false),
        PauseOutcome::NotApplicable => Err(Failure::Tool(QueueRefusal::NotRunning {
            operation_id: id.to_string(),
        })),
    }
}

/// The mirror of [`pause_answer`] for resume.
fn resume_answer(id: &OperationId, outcome: PauseOutcome) -> Result<bool, Failure<QueueRefusal>> {
    match outcome {
        PauseOutcome::Applied => Ok(true),
        PauseOutcome::AlreadyInState => Ok(false),
        PauseOutcome::NotApplicable => Err(Failure::Tool(QueueRefusal::NotPaused {
            operation_id: id.to_string(),
        })),
    }
}

/// What a `start_now` earned: an answer only when the operation runs.
fn start_now_answer(id: &OperationId, outcome: StartNowOutcome) -> Result<(), Failure<QueueRefusal>> {
    let operation_id = id.to_string();
    Err(Failure::Tool(match outcome {
        StartNowOutcome::Started => return Ok(()),
        StartNowOutcome::NotQueued => QueueRefusal::NotWaiting { operation_id },
        StartNowOutcome::SharesFiles | StartNowOutcome::MayShareFiles => QueueRefusal::OrderMatters { operation_id },
        StartNowOutcome::RewritesSameFile => QueueRefusal::RewritesSameFile { operation_id },
        StartNowOutcome::DriveEjecting => QueueRefusal::DriveEjecting { operation_id },
    }))
}

fn answer_locked(
    engine: Option<&Operations>,
    id: &OperationId,
    answer: LockedSourcesAnswer,
) -> Result<(), Failure<QueueRefusal>> {
    require_controllable(engine, id)?;
    let outcome = engine.map_or(LockedSourcesAnswerOutcome::UnknownOperation, |ops| {
        ops.answer_locked_sources(id, answer)
    });
    match outcome {
        LockedSourcesAnswerOutcome::Answered => Ok(()),
        LockedSourcesAnswerOutcome::NotAsking => Err(Failure::Tool(QueueRefusal::NotAsking {
            operation_id: id.to_string(),
            question: AskedQuestion::LockedSources,
        })),
        LockedSourcesAnswerOutcome::UnknownOperation => Err(Failure::Tool(QueueRefusal::SettledMeanwhile {
            operation_id: id.to_string(),
        })),
    }
}

/// Cancel several operations, keeping what they wrote. An id the queue doesn't hold, or that isn't the
/// caller's, is in `operationIds` and not in `changed`, so the two look alike. Rolling back asks a
/// person first: `operations_rollback`.
fn cancel_several(
    engine: Option<&Operations>,
    names: &[String],
    own: Option<&HashSet<OperationId>>,
) -> Result<QueueAnswer, Failure<QueueRefusal>> {
    if names.is_empty() {
        return Err(Failure::InvalidParam {
            field: "operationIds",
            takes: None,
        });
    }
    let mut answer = QueueAnswer {
        action: QueueAction::Cancel,
        operation_ids: Vec::new(),
        changed: Vec::new(),
    };
    let live = engine.map(Operations::list_operations).unwrap_or_default();
    for name in names {
        if answer.operation_ids.contains(name) {
            continue;
        }
        answer.operation_ids.push(name.clone());
        let id = OperationId::from_wire(name.as_str());
        let steers = own.is_none_or(|own| own.contains(&id));
        if let Some(ops) = engine
            && steers
            && is_controllable(&live, &id)
        {
            ops.cancel_operation(&id);
            answer.changed.push(name.clone());
        }
    }
    Ok(answer)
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

/// `flip` over every operation that stands at `status` and that the caller may steer (`own`, `None` for
/// all of them): `pause_all` and `resume_all`. One that ended before its turn came is found and not changed.
fn sweep(
    engine: Option<&Operations>,
    own: Option<&HashSet<OperationId>>,
    action: QueueAction,
    status: LifecycleStatus,
    flip: impl Fn(&Operations, &OperationId) -> PauseOutcome,
) -> QueueAnswer {
    let mut answer = QueueAnswer {
        action,
        operation_ids: Vec::new(),
        changed: Vec::new(),
    };
    let Some(ops) = engine else {
        return answer;
    };
    for op in ops.list_operations() {
        let id = OperationId::from_wire(op.operation_id.as_str());
        if op.status != status || own.is_some_and(|own| !own.contains(&id)) {
            continue;
        }
        if flip(ops, &id) == PauseOutcome::Applied {
            answer.changed.push(id.to_string());
        }
        answer.operation_ids.push(id.to_string());
    }
    answer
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
        .any(|op| op.operation_id == operation_id.as_str() && op.status.is_live())
}

#[cfg(test)]
mod tests;
