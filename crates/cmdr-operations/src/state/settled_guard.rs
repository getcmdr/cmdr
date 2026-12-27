//! The guard that tells the frontend an operation's background work is over.

use cmdr_fs::volume::VolumeId;
use cmdr_operation_log::types::OperationId;
use std::sync::Arc;

use super::super::host::OperationEventSink;
use super::super::types::{SkippedItems, WriteOperationType, WriteSettledEvent};
use super::WriteOperationState;

/// RAII guard that emits exactly one `write-settled` event when dropped.
///
/// Place at the top of every write-op spawned task. Whatever way the task
/// exits — happy path, error path, cancel, or panic via `JoinError` propagation
/// — the guard's `Drop` impl fires, so the FE always learns "this op's
/// background work is fully torn down; the volume is ready for the next op."
///
/// The guard takes the same injected `Arc<dyn OperationEventSink>` the rest of
/// the pipeline uses (built at the IPC edge as `TauriEventSink`, or a
/// `CollectorEventSink` in tests), so the full spawn-task lifecycle runs with no
/// Tauri runtime under test.
pub(crate) struct WriteSettledGuard {
    inner: Option<WriteSettledGuardInner>,
}

struct WriteSettledGuardInner {
    sink: Arc<dyn OperationEventSink>,
    operation_id: OperationId,
    operation_type: WriteOperationType,
    volume_id: Option<VolumeId>,
    /// The operation whose skip list the event carries, for a transfer that
    /// keeps one ([`WriteSettledGuard::reporting_skips`]).
    skips_of: Option<Arc<WriteOperationState>>,
}

impl WriteSettledGuard {
    /// Builds a guard that emits `write-settled` via `sink.emit_settled(...)`
    /// on drop.
    pub(crate) fn new(
        sink: Arc<dyn OperationEventSink>,
        operation_id: OperationId,
        operation_type: WriteOperationType,
        volume_id: Option<VolumeId>,
    ) -> Self {
        Self {
            inner: Some(WriteSettledGuardInner {
                sink,
                operation_id,
                operation_type,
                volume_id,
                skips_of: None,
            }),
        }
    }

    /// Carries the skip list of `state`'s operation on the event, read when it
    /// fires, so it holds every skip the operation made however it ended, and
    /// how many items a copy or move didn't do. A copy's, move's, and
    /// compress's starts chain this.
    pub(crate) fn reporting_skips(mut self, state: &Arc<WriteOperationState>) -> Self {
        if let Some(inner) = self.inner.as_mut() {
            inner.skips_of = Some(Arc::clone(state));
        }
        self
    }
}

impl Drop for WriteSettledGuard {
    fn drop(&mut self) {
        let Some(inner) = self.inner.take() else { return };
        inner.sink.emit_settled(WriteSettledEvent {
            operation_id: inner.operation_id.to_string(),
            operation_type: inner.operation_type,
            volume_id: inner.volume_id,
            skipped: inner.skips_of.map(|state| SkippedItems {
                not_done: state.endings.not_done(inner.operation_type),
                ..state.skips.snapshot()
            }),
        });
    }
}
