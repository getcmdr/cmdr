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
        operation_id: operation_id.to_string(),
        operation_type: WriteOperationType::Delete,
        files_processed: files_done,
        files_skipped: 0,
        bytes_processed: bytes_done,
        appeared_during_move: None,
        top_level_skipped: None,
        refused: None,
        may_be_deleted: None,
        metadata_left_behind: None,
        durability_unconfirmed: None,
        locked_kept: None,
        already_gone: None,
        attribute_skips: None,
        left_out: None,
        skip_reasons: Vec::new(),
        out_of_reach: state.out_of_reach([]),
        asked_about_archive: None,
        kept_aside: Vec::new(),
    });
}
