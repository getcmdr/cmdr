//! Comparing a disk image with its own checksums before the first byte is copied out of it
//! (`Volume::check_before_copying_out`): with progress, and stopping with the operation. An
//! engine without a phase of its own for it (Compress, a drag out) is still held to the
//! check by the image's reads, which hand nothing over before it.

use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::{SourceCheckProgress, Volume, VolumeError};
use cmdr_operation_log::types::OperationId;

use super::preflight::cancelled_failure;
use super::transfer_error::{PathRole, WriteFailure};
use crate::OperationEventSink;
use crate::state::WriteOperationState;
use crate::types::{WriteOperationPhase, WriteOperationType, WriteProgressEvent};

/// Checks `volume`, reporting [`WriteOperationPhase::CheckingSource`]. Everything but a disk
/// image, and an image checked before, answers at once and reports nothing.
///
/// # Errors
///
/// `Cancelled` once the operation stops, else the check's own.
pub(crate) async fn check_source(
    volume: &dyn Volume,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    state: &Arc<WriteOperationState>,
) -> Result<(), VolumeError> {
    let report = |progress: SourceCheckProgress| {
        state.emit_progress_via_sink(
            events,
            WriteProgressEvent::new(
                operation_id,
                operation_type,
                WriteOperationPhase::CheckingSource,
                None,
                0,
                0,
                progress.done_bytes,
                progress.total_bytes,
            ),
        );
    };
    tokio::select! {
        biased;
        () = state.stop_work.cancelled() => Err(VolumeError::Cancelled("the operation stopped".into())),
        checked = volume.check_before_copying_out(&report) => checked,
    }
}

/// [`check_source`] for a transfer of `source_paths`, whose errors name the first of them.
pub(super) async fn check_transfer_source(
    volume: &dyn Volume,
    source_paths: &[AppPathBuf],
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    state: &Arc<WriteOperationState>,
) -> Result<(), WriteFailure> {
    match check_source(volume, events, operation_id, operation_type, state).await {
        Ok(()) => Ok(()),
        Err(VolumeError::Cancelled(_)) => Err(cancelled_failure(events, operation_id, operation_type, state)),
        Err(error) => {
            let first = source_paths.first().map_or_else(|| volume.root(), |path| path);
            Err(WriteFailure::from_volume(first, PathRole::Source, error))
        }
    }
}
