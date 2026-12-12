//! Tauri commands for the questions a running write operation asks, and the comparison of a "File already exists"
//! clash's two files: the answer to a conflict, to gone or Locked sources, and the on-request compare (#778).

use crate::operations_host::{TauriEventSink, operations};
use cmdr_operation_log::types::OperationId;
use cmdr_operations::{
    CompareRefusal, CompareStarted, ConflictCompareStatus, ConflictId, ConflictResolution, ConflictResolutionOutcome,
    LockedSourcesAnswer, LockedSourcesAnswerOutcome, OperationEventSink, SourcesGoneAnswerOutcome,
};
use std::sync::Arc;

/// In Stop mode, the operation pauses on conflict and waits for this call to
/// proceed. The `write-conflict` event reaches every webview, so several
/// surfaces can be showing the same prompt; the returned outcome tells this
/// caller whether ITS answer is the one the operation acted on, so a surface
/// that lost the race takes its prompt down instead of hanging on it.
///
/// `conflict_id` names the clash being answered (it arrives on the event). An
/// answer for a clash the operation has already moved past is refused as
/// `stale_answer` rather than applied to whatever it is parked on now.
///
/// `skip_identical_from_now` (absent means `false`) also skips, unasked, every
/// later clash whose two files hold the same bytes; `resolution` still decides
/// this one.
#[tauri::command]
#[specta::specta]
pub fn resolve_write_conflict(
    operation_id: String,
    conflict_id: ConflictId,
    resolution: ConflictResolution,
    apply_to_all: bool,
    skip_identical_from_now: Option<bool>,
) -> ConflictResolutionOutcome {
    operations().map_or(ConflictResolutionOutcome::UnknownOperation, |engine| {
        engine.resolve_write_conflict(
            &OperationId::from(operation_id),
            conflict_id,
            resolution,
            apply_to_all,
            skip_identical_from_now.unwrap_or(false),
        )
    })
}

/// Carries a queued operation on without the sources that left while it waited
/// (the person's "Move the rest"). It asked through `write-sources-gone`;
/// cancelling instead is the ordinary `cancel_operation`. The outcome says
/// whether this answer is the one that reached it.
#[tauri::command]
#[specta::specta]
pub fn continue_without_gone_sources(operation_id: String) -> SourcesGoneAnswerOutcome {
    operations().map_or(SourcesGoneAnswerOutcome::UnknownOperation, |engine| {
        engine.continue_without_gone_sources(&OperationId::from(operation_id))
    })
}

/// Answers a move that asked, through `write-locked-sources`, whether to unlock
/// its Locked items: Move anyway or Skip them. Cancelling instead is the ordinary
/// `cancel_operation`. The outcome says whether this answer is the one that
/// reached it.
#[tauri::command]
#[specta::specta]
pub fn answer_locked_sources(operation_id: String, answer: LockedSourcesAnswer) -> LockedSourcesAnswerOutcome {
    operations().map_or(LockedSourcesAnswerOutcome::UnknownOperation, |engine| {
        engine.answer_locked_sources(&OperationId::from(operation_id), answer)
    })
}

/// Compares the two files of the clash `operation_id` is parked on, byte for
/// byte, while the person decides. Returns at once; the work runs on the
/// engine's runtime and reports `write-conflict-compare-progress` (throttled)
/// and exactly one `write-conflict-compared`. A refusal is typed: the clash
/// isn't the one parked on, has nothing comparable, or is already compared.
#[tauri::command]
#[specta::specta]
pub fn compare_write_conflict(
    app: tauri::AppHandle,
    operation_id: String,
    conflict_id: ConflictId,
) -> Result<CompareStarted, CompareRefusal> {
    compare_with(
        Arc::new(TauriEventSink::new(app)),
        &OperationId::from(operation_id),
        conflict_id,
    )
}

/// [`compare_write_conflict`] over a given sink. An engine that isn't installed
/// knows no operation, so it refuses the way an unknown id does.
fn compare_with(
    events: Arc<dyn OperationEventSink>,
    operation_id: &OperationId,
    conflict_id: ConflictId,
) -> Result<CompareStarted, CompareRefusal> {
    let engine = operations().map_err(|_| CompareRefusal::UnknownOperation)?;
    engine.compare_conflict(events, operation_id, conflict_id)
}

/// Stops a running comparison of `conflict_id`'s files. `true` when one was
/// running; its `write-conflict-compared` then says `cancelled`.
#[tauri::command]
#[specta::specta]
pub fn cancel_write_conflict_compare(operation_id: String, conflict_id: ConflictId) -> bool {
    operations().is_ok_and(|engine| engine.cancel_conflict_compare(&OperationId::from(operation_id), conflict_id))
}

/// Where comparing the pending clash's files stands, for a surface that
/// arrives after the events. `None` when nothing is pending or it was never
/// compared.
#[tauri::command]
#[specta::specta]
pub fn pending_write_conflict_compare(operation_id: String) -> Option<ConflictCompareStatus> {
    operations()
        .ok()?
        .pending_conflict_compare(&OperationId::from(operation_id))
}

#[cfg(test)]
#[path = "conflict_ops_test.rs"]
mod conflict_ops_test;
