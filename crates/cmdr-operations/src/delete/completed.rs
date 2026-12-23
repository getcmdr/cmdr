//! How a delete that went all the way through reports itself, for both walkers.

use crate::event_sinks::OperationEventSink;
use crate::state::WriteOperationState;
use crate::types::{WriteCompleteEvent, WriteOperationType};

/// Tells the person a permanent delete is done. A delete leaves nothing out and copies
/// nothing, so every tally that belongs to a transfer is empty.
pub(super) fn emit_deleted(
    events: &dyn OperationEventSink,
    operation_id: &str,
    state: &WriteOperationState,
    files_done: usize,
    bytes_done: u64,
) {
    events.emit_complete(WriteCompleteEvent {
        out_of_reach: state.out_of_reach([]),
        ..WriteCompleteEvent::counted(operation_id, WriteOperationType::Delete, files_done, 0, bytes_done)
    });
}
