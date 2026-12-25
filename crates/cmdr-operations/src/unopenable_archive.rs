//! The question a compress asks when Cmdr couldn't open its archive afterwards (#2306), and the
//! door an answer comes through.
//!
//! Cmdr's reader holds an archive to limits, which protect the computer's memory from crafted
//! ones, and another app may well open what's past them. So the person decides:
//! `archive_edit/fresh_openable.rs` finds out before a byte is packed, and asks here. The
//! compress parks on `state.unopenable_archive` (`unopenable_archive_slot.rs`), holding its lanes
//! like a conflict prompt.
//!
//! ❌ An agent is never asked and never answers for the person ([`may_ask`]): its compress stops
//! with `ArchiveTooBigToOpen`, and no tool delivers an answer.

use std::sync::Arc;

use tokio::sync::oneshot;

use super::Operations;
use super::event_sinks::OperationEventSink;
use super::state::WriteOperationState;
use super::types::{UnopenableArchiveAnswer, UnopenableArchiveAnswerOutcome, WriteUnopenableArchiveEvent};
use cmdr_operation_log::types::{Initiator, OperationId};

impl Operations {
    /// Resumes a compress parked on "Cmdr couldn't open this archive afterwards" with the
    /// person's answer. A no is the ordinary `cancel_operation`.
    pub fn answer_unopenable_archive(
        &self,
        operation_id: &OperationId,
        answer: UnopenableArchiveAnswer,
    ) -> UnopenableArchiveAnswerOutcome {
        let Some(state) = self.registry().get(operation_id) else {
            log::info!(target: "unopenable_archive", "answer for op={operation_id}: no such operation");
            return UnopenableArchiveAnswerOutcome::UnknownOperation;
        };
        if state.unopenable_archive.answer(answer) {
            log::info!(target: "unopenable_archive", "op={operation_id}: answered {answer:?}");
            UnopenableArchiveAnswerOutcome::Answered
        } else {
            log::info!(target: "unopenable_archive", "answer {answer:?} for op={operation_id}: it isn't asking that");
            UnopenableArchiveAnswerOutcome::NotAsking
        }
    }

    /// The question about its archive `operation_id` is parked on, if any. For a surface that
    /// arrives after the broadcast.
    pub fn pending_unopenable_archive(&self, operation_id: &OperationId) -> Option<WriteUnopenableArchiveEvent> {
        self.registry().get(operation_id)?.unopenable_archive.pending()
    }
}

/// Whether there's a person to ask: the operation is theirs, and it didn't bring its answers
/// along (`types::StartAnswers`).
pub(crate) fn may_ask(state: &WriteOperationState, initiator: Initiator) -> bool {
    state.answers.is_none() && initiator == Initiator::User
}

/// Asks, and waits for the answer. `None` when the operation was cancelled instead.
pub(crate) async fn ask(
    events: &Arc<dyn OperationEventSink>,
    state: &WriteOperationState,
    question: WriteUnopenableArchiveEvent,
) -> Option<UnopenableArchiveAnswer> {
    let answer = put(events, state, question).await.ok();
    settled(events, state, answer)
}

/// [`ask`] from a thread that may block: the producer's, partway through the packing.
pub(crate) fn ask_blocking(
    events: &Arc<dyn OperationEventSink>,
    state: &WriteOperationState,
    question: WriteUnopenableArchiveEvent,
) -> Option<UnopenableArchiveAnswer> {
    let answer = put(events, state, question).blocking_recv().ok();
    settled(events, state, answer)
}

fn put(
    events: &Arc<dyn OperationEventSink>,
    state: &WriteOperationState,
    question: WriteUnopenableArchiveEvent,
) -> oneshot::Receiver<UnopenableArchiveAnswer> {
    log::info!(
        target: "unopenable_archive",
        "op={}: Cmdr couldn't open the archive afterwards ({:?}, max {}); asking",
        question.operation_id,
        question.limit,
        question.max
    );
    let answer = state.unopenable_archive.arm(question.clone());
    // A cancel that landed before the arm abandoned an empty slot, so look again now that the
    // question is in place; one landing after it drops the sender itself. Nobody is asked then:
    // the dropped sender makes the wait read as the cancel.
    if state.intent().is_cancelled() {
        state.unopenable_archive.abandon();
        return answer;
    }
    // Parked on a person from here, announced while the slot is armed: a surface may answer
    // from inside the emit.
    state.announce_human_wait(&**events);
    events.emit_unopenable_archive(question);
    answer
}

fn settled(
    events: &Arc<dyn OperationEventSink>,
    state: &WriteOperationState,
    answer: Option<UnopenableArchiveAnswer>,
) -> Option<UnopenableArchiveAnswer> {
    state.announce_human_wait(&**events);
    answer
}
