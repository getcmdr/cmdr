//! Sources that left while an operation waited in the queue.
//!
//! A transfer that auto-queued behind a long one on the same device can wait many
//! minutes, and the person keeps working meanwhile: they may move or delete the
//! very files it was going to touch (ERR-962JD: a queued move of 22 mp3s whose
//! files the person had moved by hand stopped with a bare "no longer exists").
//! So an operation that WAITED checks its top-level sources when its turn comes,
//! and when some are gone it asks the person instead of failing on the first one:
//!
//! - **Some gone**: it emits `write-sources-gone` (`AwaitingAnswer`) and parks on
//!   `state.sources_gone` (`sources_gone_slot.rs`), holding its lanes the way a conflict prompt does.
//!   [`Operations::continue_without_gone_sources`] carries it on with the rest, each gone
//!   source reported `Skipped` with `source_removed: true`; a cancel ends it
//!   through the ordinary cancel path, which abandons the slot.
//! - **All gone**: nothing to ask. It reports each source `Skipped`, emits
//!   `write-sources-gone` (`NothingLeft`) so the person learns why, and completes
//!   with nothing done. ❌ Not a `write-error`: nothing went wrong, the work just
//!   isn't there any more. Cancelled by then, it says that instead, with no notice.
//!
//! **One existence probe per top-level source, ❌ never a walk**, and through the
//! source `Volume` on a volume route, so SMB, MTP, and the rest answer it the same
//! way. Only a POSITIVE absence counts as gone: a source that can't be looked at
//! (permission, a dropped connection) is left for the engine, whose own typed
//! error says what really happened. "We couldn't look" is not "it's gone", and a
//! dead mount must never read as "all your files were moved".
//!
//! The check rides the pre-flight every starter already runs after admission
//! (`source_binding::retain_bound_sources*`), for an operation with no binding:
//! a bound one already drops a changed source on its own terms.

use cmdr_fs::app_path::{AppPath, AppPathBuf};

use crate::transfer::volume::failed_path_text;
use std::path::{Path, PathBuf};

use tokio::sync::oneshot;

use super::Operations;
use super::check_ended::CheckEnded;
use super::event_sinks::OperationEventSink;
use super::state::WriteOperationState;
use super::types::{
    CancelRollback, SkipCause, SourceItemOutcome, SourcesGoneAnswerOutcome, SourcesGoneNext, WriteCancelledEvent,
    WriteCompleteEvent, WriteOperationType, WriteSourceItemDoneEvent, WriteSourcesGoneEvent,
};
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::types::{OperationId, SkipReason};

/// How many gone sources the question names. The count beside it is the whole
/// truth; the names only help the person recognize what moved.
const GONE_SAMPLE_LEN: usize = 5;

impl Operations {
    /// Carries a queued operation on with the sources that are still there. The
    /// person's "Move the rest" (or "Copy the rest", …); cancelling is the
    /// ordinary `cancel_operation`.
    pub fn continue_without_gone_sources(&self, operation_id: &OperationId) -> SourcesGoneAnswerOutcome {
        let Some(state) = self.registry().get(operation_id) else {
            log::info!(target: "queued_sources", "continue for op={operation_id}: no such operation");
            return SourcesGoneAnswerOutcome::UnknownOperation;
        };
        if state.sources_gone.carry_on() {
            log::info!(target: "queued_sources", "op={operation_id}: carrying on without the sources that left");
            SourcesGoneAnswerOutcome::Continued
        } else {
            log::info!(target: "queued_sources", "continue for op={operation_id}: it isn't asking");
            SourcesGoneAnswerOutcome::NotAsking
        }
    }

    /// The question `operation_id` is parked on, if any. For a surface that
    /// arrives after the broadcast.
    pub fn pending_sources_gone(&self, operation_id: &OperationId) -> Option<WriteSourcesGoneEvent> {
        self.registry().get(operation_id)?.sources_gone.pending()
    }
}

/// The positions in `sources` this operation (`state`) may still touch, after
/// checking what left while it queued, or how it ended when it's over (its terminal
/// event is already out). Local filesystem; blocks the calling thread while the
/// person decides, so call it only from the operation's blocking task.
///
/// Every position comes back untouched for an operation that never waited.
pub(crate) fn kept_after_queue_local(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    state: &WriteOperationState,
    sources: &[PathBuf],
) -> Result<Vec<usize>, CheckEnded> {
    let all = || (0..sources.len()).collect();
    if !state.waited_in_queue() {
        return Ok(all());
    }
    let gone: Vec<bool> = sources.iter().map(|source| local_source_is_gone(source)).collect();
    let texts: Vec<String> = sources
        .iter()
        .map(|source| crate::wire_paths::engine_text(source))
        .collect();
    match plan(events, operation_id, operation_type, &texts, &gone, state) {
        Plan::Proceed(kept) => Ok(kept),
        Plan::Ended(ended) => Err(ended),
        Plan::Ask(answer, kept) => {
            let carried_on = answer.blocking_recv().is_ok();
            settle_answer(events, operation_id, operation_type, state, &texts, &gone, carried_on).map(|()| kept)
        }
    }
}

/// [`kept_after_queue_local`] for a route that runs through a `Volume`: each
/// source is probed on `volume`, and the wait is async.
pub(crate) async fn kept_after_queue_on(
    volume: &dyn Volume,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    state: &WriteOperationState,
    sources: &[AppPathBuf],
) -> Result<Vec<usize>, CheckEnded> {
    let all = || (0..sources.len()).collect();
    if !state.waited_in_queue() {
        return Ok(all());
    }
    let texts: Vec<String> = sources.iter().map(|source| failed_path_text(source)).collect();
    let mut gone = Vec::with_capacity(sources.len());
    for source in sources {
        gone.push(volume_source_is_gone(volume, source).await);
    }
    match plan(events, operation_id, operation_type, &texts, &gone, state) {
        Plan::Proceed(kept) => Ok(kept),
        Plan::Ended(ended) => Err(ended),
        Plan::Ask(answer, kept) => {
            let carried_on = answer.await.is_ok();
            settle_answer(events, operation_id, operation_type, state, &texts, &gone, carried_on).map(|()| kept)
        }
    }
}

/// What the probe results mean for the operation.
enum Plan {
    /// Nothing left; carry on with these positions (all of them).
    Proceed(Vec<usize>),
    /// It's over, its terminal event out.
    Ended(CheckEnded),
    /// Some are gone: wait for the answer, then keep these positions.
    Ask(oneshot::Receiver<()>, Vec<usize>),
}

fn plan(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    sources: &[String],
    gone: &[bool],
    state: &WriteOperationState,
) -> Plan {
    let kept: Vec<usize> = (0..sources.len()).filter(|position| !gone[*position]).collect();
    let gone_count = sources.len() - kept.len();
    if gone_count == 0 {
        return Plan::Proceed(kept);
    }
    let question = |next| WriteSourcesGoneEvent {
        operation_id: operation_id.to_string(),
        operation_type,
        total_count: sources.len(),
        gone_count,
        gone_sample: sources
            .iter()
            .zip(gone)
            .filter(|(_, gone)| **gone)
            .take(GONE_SAMPLE_LEN)
            .map(|(source, _)| source.clone())
            .collect(),
        next,
    };

    // Nobody to ask: an operation started with its answers carries on without
    // them, each named in its skip list (`types::StartAnswers`).
    if state.answers.is_some() {
        for (source, _) in sources.iter().zip(gone).filter(|(_, gone)| **gone) {
            state.skips.record(source.clone(), SkipCause::SourceGone);
        }
    }
    if kept.is_empty() {
        // Cancelled while its sources were looked at: ❌ never "done" because they all left.
        if state.intent().is_cancelled() {
            announce_cancelled(events, operation_id, operation_type);
            return Plan::Ended(CheckEnded::Cancelled);
        }
        log::info!(
            target: "queued_sources",
            "op={operation_id}: all {gone_count} source(s) left while it was queued; nothing to do"
        );
        announce_gone(events, operation_id, state, sources, gone);
        events.emit_sources_gone(question(SourcesGoneNext::NothingLeft));
        events.emit_complete(WriteCompleteEvent {
            nothing_left: true,
            ..state.endings.completion(operation_id, operation_type)
        });
        return Plan::Ended(CheckEnded::NothingLeft);
    }

    if state.answers.is_some() {
        log::info!(
            target: "queued_sources",
            "op={operation_id}: {gone_count} of {} source(s) left while it was queued; carrying on without them",
            sources.len()
        );
        announce_gone(events, operation_id, state, sources, gone);
        return Plan::Proceed(kept);
    }
    log::info!(
        target: "queued_sources",
        "op={operation_id}: {gone_count} of {} source(s) left while it was queued; asking",
        sources.len()
    );
    let asked = question(SourcesGoneNext::AwaitingAnswer);
    let answer = state.sources_gone.arm(asked.clone());
    // A cancel that landed before the arm abandoned an empty slot, so look
    // again now that the question is in place; one landing after it drops the
    // sender itself. Nobody is asked then: the dropped sender makes the wait read as the
    // cancel.
    if state.intent().is_cancelled() {
        state.sources_gone.abandon();
        return Plan::Ask(answer, kept);
    }
    events.emit_sources_gone(asked);
    Plan::Ask(answer, kept)
}

/// Reports the answer's consequences: `Ok` when the operation carries on.
fn settle_answer(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    state: &WriteOperationState,
    sources: &[String],
    gone: &[bool],
    carried_on: bool,
) -> Result<(), CheckEnded> {
    if carried_on {
        announce_gone(events, operation_id, state, sources, gone);
        return Ok(());
    }
    announce_cancelled(events, operation_id, operation_type);
    Err(CheckEnded::Cancelled)
}

/// The terminal event of an operation cancelled while its sources were checked, before it did
/// anything. The binding's check ends the same way (`source_binding.rs`).
pub(super) fn announce_cancelled(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
) {
    log::info!(target: "queued_sources", "op={operation_id} was cancelled while its sources were checked");
    events.emit_cancelled(WriteCancelledEvent {
        operation_id: operation_id.to_string(),
        operation_type,
        not_transferred: None,
        files_processed: 0,
        rollback: CancelRollback::none(),
    });
}

/// One `Skipped` per gone source, with `source_removed: true`: the operation
/// decided nothing about them, and they really are gone from where it looked. Its completion
/// counts them as left out for [`SkipReason::SourceGone`].
/// `sources` are the sources' texts, as an event carries a path.
fn announce_gone(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &WriteOperationState,
    sources: &[String],
    gone: &[bool],
) {
    for (source, _) in sources.iter().zip(gone).filter(|(_, gone)| **gone) {
        state.endings.source_never_started(SkipReason::SourceGone, None);
        events.emit_source_item_done(WriteSourceItemDoneEvent {
            operation_id: operation_id.to_string(),
            source_path: source.clone(),
            source_removed: true,
            outcome: SourceItemOutcome::Skipped,
            skip_reason: Some(SkipReason::SourceGone),
        });
    }
}

/// Whether a local source is positively absent, as opposed to merely unreadable.
/// A permission error leaves `source_removed: false`, because "we couldn't look"
/// is not evidence the file is gone and the flag drives snapshot purging.
pub(super) fn local_source_is_gone(source: &Path) -> bool {
    matches!(
        cmdr_fs::disk::symlink_metadata(source),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

/// [`local_source_is_gone`] asked of a volume. ❌ Not `Volume::exists`, which
/// answers `false` for an unreachable source too.
pub(crate) async fn volume_source_is_gone(volume: &dyn Volume, source: &AppPath) -> bool {
    matches!(volume.get_metadata(source).await, Err(VolumeError::NotFound(_)))
}

#[cfg(test)]
#[path = "queued_sources_tests.rs"]
mod tests;
