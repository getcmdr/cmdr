//! What's left of a zip edit's or a compress's sources once it gets its turn: they check them as every
//! other operation does (`queued_sources.rs`), and go on with the rest.

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::ArchiveSubkind;

use crate::event_sinks::OperationEventSink;
use crate::journal::{execution_status_from_error, finalize_archive_op};
use crate::source_binding::retain_bound_sources_on;
use crate::state::WriteOperationState;
use crate::types::WriteOperationType;

/// The operation whose sources are looked at, and how its history row closes.
/// Its id, its type, and what the row needs: the archive subkind, and whether the archive is new.
pub(super) struct Edit<'a>(
    pub(super) &'a str,
    pub(super) WriteOperationType,
    pub(super) ArchiveSubkind,
    pub(super) bool,
);

/// The `sources` still there, or `None` when the operation is over: every one had left, or it was
/// canceled. Its terminal event is out then and its history row closed.
pub(super) async fn sources_left(
    Edit(id, operation_type, subkind, net_new): Edit<'_>,
    volume: &dyn Volume,
    events: &dyn OperationEventSink,
    state: &WriteOperationState,
    sources: Vec<AppPathBuf>,
) -> Option<Vec<AppPathBuf>> {
    let kept = retain_bound_sources_on(volume, events, id, operation_type, state, None, sources).await;
    kept.inspect_err(|ended| {
        let status = execution_status_from_error(ended.outcome().as_ref().err());
        finalize_archive_op(state.scope(), subkind, net_new, status, &state.endings);
    })
    .ok()
}
