//! The `queue` tool: control the operation queue (pause / resume / cancel, and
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
//! `operations:` (the app's two-source join in `tools/resources/operations.rs`).
//!
//! ❗ The answers' texts are pinned byte for byte by the app's golden cells
//! (`tools/tests/queue_golden_tests.rs`): an agent reads them, and they don't move.

use cmdr_fs::pluralize::pluralize;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::{
    LifecycleStatus, LockedSourcesAnswer, LockedSourcesAnswerOutcome, OperationSnapshot, Operations, PauseAllOutcome,
    PauseOutcome, SourcesGoneAnswerOutcome,
};
use serde_json::{Value, json};

use crate::ctx::{CallCtx, ToolAnswer, ToolFailure};
use crate::host::Host;
use crate::params::string_list_param;

/// The `queue` tool. With no engine installed, every answer is what an engine with
/// nothing running gives.
pub async fn queue(host: &Host, _ctx: &CallCtx, params: &Value) -> ToolAnswer {
    let engine = host.engine();
    let action = params
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolFailure::invalid_params("Missing 'action' parameter"))?;

    match action {
        "pause_all" => Ok(json!(pause_all_reply(
            engine.map(Operations::pause_all).unwrap_or_default()
        ))),
        "resume_all" => Ok(json!(resume_all_reply(
            engine.map(Operations::resume_all).unwrap_or_default()
        ))),
        "pause" => {
            let id = require_operation_id(params)?;
            require_operation_exists(engine, &id)?;
            pause_reply(
                &id,
                engine.map_or(PauseOutcome::NotApplicable, |ops| ops.pause_operation(&id)),
            )
        }
        "resume" => {
            let id = require_operation_id(params)?;
            require_operation_exists(engine, &id)?;
            resume_reply(
                &id,
                engine.map_or(PauseOutcome::NotApplicable, |ops| ops.resume_operation(&id)),
            )
        }
        "cancel" => cancel(engine, params),
        "continue_without_gone" => {
            let id = require_operation_id(params)?;
            require_operation_exists(engine, &id)?;
            continue_reply(
                &id,
                engine.map_or(SourcesGoneAnswerOutcome::UnknownOperation, |ops| {
                    ops.continue_without_gone_sources(&id)
                }),
            )
        }
        "skip_locked" => answer_locked(engine, params, LockedSourcesAnswer::Skip),
        other => Err(ToolFailure::invalid_params(format!(
            "action must be 'pause', 'resume', 'cancel', 'continue_without_gone', 'skip_locked', 'pause_all', or 'resume_all' (got '{other}')"
        ))),
    }
}

/// The `queue_move_locked` tool: unlock a move's Locked items for it. `DevOnly` in the host's
/// table, because it clears the user's Finder Locked flag or deny ACL:
/// `crates/cmdr-operations/DETAILS.md` § Moving Locked items.
pub async fn queue_move_locked(host: &Host, _ctx: &CallCtx, params: &Value) -> ToolAnswer {
    answer_locked(host.engine(), params, LockedSourcesAnswer::MoveAnyway)
}

fn answer_locked(engine: Option<&Operations>, params: &Value, answer: LockedSourcesAnswer) -> ToolAnswer {
    let id = require_operation_id(params)?;
    require_operation_exists(engine, &id)?;
    locked_reply(
        &id,
        answer,
        engine.map_or(LockedSourcesAnswerOutcome::UnknownOperation, |ops| {
            ops.answer_locked_sources(&id, answer)
        }),
    )
}

/// The agent-facing answer to a pause request, from what the manager actually
/// did with it.
///
/// An `OK` means the caller's intent holds. `Applied` earns one because the
/// operation has parked (mid-scan as much as mid-write, since the walk honors
/// the same gate); `AlreadyInState` earns one because the operation is sitting
/// exactly where the caller wants it. `NotApplicable` is a refusal, because
/// nothing changed and nothing is remembered: a `Queued` operation is the
/// everyday case (pause is documented to leave one alone), and an agent told
/// "OK: Paused …" for one goes on to act on a queue that never stopped.
fn pause_reply(operation_id: &OperationId, outcome: PauseOutcome) -> ToolAnswer {
    match outcome {
        PauseOutcome::Applied => Ok(json!(format!("OK: Paused operation {operation_id}."))),
        PauseOutcome::AlreadyInState => Ok(json!(format!("OK: Operation {operation_id} was already paused."))),
        PauseOutcome::NotApplicable => Err(ToolFailure::invalid_params(format!(
            "Operation {operation_id} isn't running, so there's nothing to pause: it's queued or already over. See cmdr://state operations for its current status."
        ))),
    }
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

/// The mirror of [`pause_reply`] for resume. An operation parked mid-scan
/// resumes exactly like one parked mid-write; anything that isn't parked has
/// nothing to resume.
fn resume_reply(operation_id: &OperationId, outcome: PauseOutcome) -> ToolAnswer {
    match outcome {
        PauseOutcome::Applied => Ok(json!(format!("OK: Resumed operation {operation_id}."))),
        PauseOutcome::AlreadyInState => Ok(json!(format!("OK: Operation {operation_id} was already running."))),
        PauseOutcome::NotApplicable => Err(ToolFailure::invalid_params(format!(
            "Operation {operation_id} isn't paused, so there's nothing to resume: it's queued or already over. See cmdr://state operations for its current status."
        ))),
    }
}

/// The agent-facing answer to "carry on without the sources that left". Only the
/// answer that reached the operation earns an `OK`.
fn continue_reply(operation_id: &OperationId, outcome: SourcesGoneAnswerOutcome) -> ToolAnswer {
    match outcome {
        SourcesGoneAnswerOutcome::Continued => Ok(json!(format!(
            "OK: Operation {operation_id} is carrying on with the sources that are still there."
        ))),
        SourcesGoneAnswerOutcome::NotAsking => Err(ToolFailure::invalid_params(format!(
            "Operation {operation_id} isn't asking about sources that left, so there's nothing to carry on: someone answered first, or it never asked. See pendingSourcesGone in cmdr://state operations."
        ))),
        SourcesGoneAnswerOutcome::UnknownOperation => Err(ToolFailure::invalid_params(format!(
            "Unknown operationId '{operation_id}': it settled before the answer arrived. See cmdr://state operations."
        ))),
    }
}

/// The agent-facing answer to "these items are Locked: move them anyway, or skip
/// them?". Only the answer that reached the operation earns an `OK`.
fn locked_reply(
    operation_id: &OperationId,
    answer: LockedSourcesAnswer,
    outcome: LockedSourcesAnswerOutcome,
) -> ToolAnswer {
    match outcome {
        LockedSourcesAnswerOutcome::Answered => Ok(json!(match answer {
            LockedSourcesAnswer::MoveAnyway => format!(
                "OK: Operation {operation_id} is moving its Locked items too, unlocking each for the move and locking it again where it lands."
            ),
            LockedSourcesAnswer::Skip =>
                format!("OK: Operation {operation_id} is leaving its Locked items where they are and moving the rest."),
        })),
        LockedSourcesAnswerOutcome::NotAsking => Err(ToolFailure::invalid_params(format!(
            "Operation {operation_id} isn't asking about Locked items, so there's nothing to answer: someone answered first, or it never asked. See pendingLockedSources in cmdr://state operations."
        ))),
        LockedSourcesAnswerOutcome::UnknownOperation => Err(ToolFailure::invalid_params(format!(
            "Unknown operationId '{operation_id}': it settled before the answer arrived. See cmdr://state operations."
        ))),
    }
}

/// Cancel one or several operations, keeping what they wrote. Rolling back asks a person first:
/// `operations_rollback`.
fn cancel(engine: Option<&Operations>, params: &Value) -> ToolAnswer {
    if let Some(names) = string_list_param(params, "operationIds")? {
        let ids: Vec<OperationId> = names.iter().map(|id| OperationId::from_wire(id.as_str())).collect();
        if ids.is_empty() {
            return Err(ToolFailure::invalid_params(
                "'operationIds' must be a non-empty array of operation id strings",
            ));
        }
        if let Some(ops) = engine {
            ops.cancel_operations(&ids);
        }
        let summary = pluralize(ids.len() as u64, "operation");
        return Ok(json!(format!("OK: Cancelled {summary} (kept already-copied files).")));
    }

    let id = require_operation_id(params)?;
    require_operation_exists(engine, &id)?;
    if let Some(ops) = engine {
        ops.cancel_operation(&id);
    }
    Ok(json!(format!(
        "OK: Cancelled operation {id} (kept already-copied files)."
    )))
}

fn require_operation_id(params: &Value) -> Result<OperationId, ToolFailure> {
    params
        .get("operationId")
        .and_then(|v| v.as_str())
        .map(OperationId::from_wire)
        .ok_or_else(|| ToolFailure::invalid_params("This action requires an 'operationId' parameter"))
}

/// Reject an id the queue can't act on, so an agent gets an honest refusal
/// instead of a silent no-op (the engine treats an unknown id as a no-op).
/// Benign race: an op that settles between this check and the call would have
/// been a no-op anyway.
fn require_operation_exists(engine: Option<&Operations>, operation_id: &OperationId) -> Result<(), ToolFailure> {
    let operations = engine.map(Operations::list_operations).unwrap_or_default();
    if is_controllable(&operations, operation_id.as_str()) {
        Ok(())
    } else {
        Err(ToolFailure::invalid_params(format!(
            "Unknown operationId '{operation_id}': it isn't a currently queued, running, or paused operation. See cmdr://state operations."
        )))
    }
}

/// Whether pause / resume / cancel can still do anything to this id.
///
/// Membership in `list_operations()` isn't the test: the snapshot also carries
/// RETAINED FAILURES, which the queue window keeps so it can say why an
/// operation stopped (`cmdr-operations` DETAILS § "Retained failures"). Those
/// ids are long over, so acting on one is precisely the silent no-op this guard
/// exists to turn into a refusal. Typed status match, never a message test.
fn is_controllable(operations: &[OperationSnapshot], operation_id: &str) -> bool {
    operations
        .iter()
        .any(|op| op.operation_id == operation_id && op.status != LifecycleStatus::Failed)
}

#[cfg(test)]
mod tests;
