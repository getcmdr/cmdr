//! What the metadata-walk operations (Change attributes, Tag rename) share: how a walk
//! reads a folder and ends, the ChangingAttributes progress frame, and how the end becomes a terminal event.
//!
//! Each operation keeps its own walker (what it finds and how it writes differ); this holds
//! only the parts that must stay identical between them.

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{Volume, VolumeError, VolumeId};
use cmdr_operation_log::types::{ExecutionStatus, OperationId};

use crate::event_sinks::OperationEventSink;
use crate::state::WriteOperationState;
use crate::transfer::volume::label_of;
use crate::types::{
    CancelRollback, WriteCancelledEvent, WriteCompleteEvent, WriteErrorEvent, WriteOperationError, WriteOperationPhase,
    WriteOperationType, WriteProgressEvent,
};

/// Why the walk ended early.
#[derive(Debug)]
pub(crate) enum Stop {
    /// The person cancelled.
    Cancelled,
    /// The operation fails with this error (the volume left, a hostile listing row).
    Failed(WriteOperationError),
}

/// The rows of the folder at `path`: a pane's watcher-backed listing when one is open, else the
/// volume's.
pub(crate) async fn read_folder(
    state: &WriteOperationState,
    volume: &Arc<dyn Volume>,
    volume_id: &VolumeId,
    path: &AppPath,
) -> Result<Vec<FileEntry>, VolumeError> {
    if let Some(cached) = state.scope().host().listings().authoritative_listing(volume_id, path) {
        return Ok(cached);
    }
    volume
        .list_directory_with_cancel(path, None, Some(&state.backend_cancel))
        .await
}

/// Sends one ChangingAttributes frame (items done of items found, no bytes) to the event sink
/// and the status cache. The caller owns the throttle and its `last_emit` clock.
pub(crate) fn emit_changing_attributes_progress(
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    op_type: WriteOperationType,
    current: Option<&AppPath>,
    done: usize,
    total: usize,
) {
    let current_file = current.and_then(label_of);
    state.emit_progress_via_sink(
        events,
        WriteProgressEvent::new(
            operation_id,
            op_type,
            WriteOperationPhase::ChangingAttributes,
            current_file.clone(),
            done,
            total,
            0,
            0,
        ),
    );
    state.scope().status().update(
        operation_id,
        WriteOperationPhase::ChangingAttributes,
        current_file,
        done,
        total,
        0,
        0,
    );
}

/// Turns a finished walk into its terminal event and status: `complete` builds the success
/// event, a cancel keeps what changed (History undoes it, `RollbackSupport::AttributeChange`),
/// and a failure reports its error.
pub(crate) fn settle_walk(
    outcome: Result<(), Stop>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    op_type: WriteOperationType,
    files_processed: usize,
    complete: impl FnOnce() -> WriteCompleteEvent,
) -> ExecutionStatus {
    match outcome {
        Ok(()) => {
            events.emit_complete(complete());
            ExecutionStatus::Done
        }
        Err(Stop::Cancelled) => {
            events.emit_cancelled(WriteCancelledEvent {
                operation_id: operation_id.to_string(),
                operation_type: op_type,
                not_transferred: None,
                files_processed,
                // What changed stays changed; History undoes it (`RollbackSupport::AttributeChange`).
                rollback: CancelRollback::none(),
            });
            ExecutionStatus::Canceled
        }
        Err(Stop::Failed(error)) => {
            events.emit_error(WriteErrorEvent::new(operation_id, op_type, error));
            ExecutionStatus::Failed
        }
    }
}
