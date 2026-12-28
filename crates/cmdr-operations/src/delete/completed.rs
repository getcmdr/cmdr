//! How a delete or trash says it's over. Every count is `Endings`' own, so the message, the
//! stopped one, and the history can't disagree.

use crate::event_sinks::OperationEventSink;
use crate::state::WriteOperationState;
use crate::types::{
    CancelRollback, MayBeDeletedItems, WriteCancelledEvent, WriteCompleteEvent, WriteOperationError, WriteOperationType,
};
use cmdr_operation_log::types::OperationId;

/// The completion of a delete or trash, for a caller that adds what only it knows. What no path
/// reaches counts as left out from here on.
pub(super) fn completion(
    state: &WriteOperationState,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
) -> WriteCompleteEvent {
    state.settle_unreached();
    WriteCompleteEvent {
        out_of_reach: state.out_of_reach([]),
        ..state.endings.completion(operation_id, operation_type)
    }
}

/// Tells the person a permanent delete is done, for both walkers.
pub(super) fn emit_deleted(events: &dyn OperationEventSink, state: &WriteOperationState, operation_id: &OperationId) {
    events.emit_complete(completion(state, operation_id, WriteOperationType::Delete));
}

/// Tells the person a delete or trash was stopped, with what's gone already, and answers the
/// error the engine ends with. Neither can be rolled back.
pub(super) fn emit_stopped(
    events: &dyn OperationEventSink,
    state: &WriteOperationState,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    may_be_deleted: Option<MayBeDeletedItems>,
) -> WriteOperationError {
    events.emit_cancelled(WriteCancelledEvent {
        operation_id: operation_id.to_string(),
        operation_type,
        not_transferred: None,
        files_processed: state.endings.removed(),
        rollback: CancelRollback::none()
            .with_may_be_deleted(may_be_deleted)
            .with_deletes_unanswered(u32::try_from(state.endings.deletes_unanswered()).unwrap_or(u32::MAX)),
    });
    WriteOperationError::Cancelled {
        message: "Operation cancelled by user".into(),
    }
}
