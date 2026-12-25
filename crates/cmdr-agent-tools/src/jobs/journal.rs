//! Reading the operation journal, for every job tool.

use std::sync::Arc;

use cmdr_operation_log::store::OperationLogStoreError;

use crate::host::Host;
use crate::tool::Failure;

/// Run `read` on a fresh read-only journal connection, on the host runtime's blocking pool. No
/// journal yet yields `empty`, so a tool degrades to "no history" rather than refusing.
pub(super) async fn read_journal<R, T, F>(host: &Host, empty: T, read: F) -> Result<T, Failure<R>>
where
    R: Send + 'static,
    T: Send + 'static,
    F: FnOnce(&rusqlite::Connection) -> Result<T, OperationLogStoreError> + Send + 'static,
{
    let journal = Arc::clone(host.log_reads().ok_or(Failure::Unavailable("operationLog"))?);
    host.runtime()
        .spawn_blocking(move || {
            let Some(conn) = journal.open_read().map_err(Failure::internal)? else {
                return Ok(empty);
            };
            read(&conn).map_err(|e| Failure::internal(e.to_string()))
        })
        .await
        .map_err(|e| Failure::internal(e.to_string()))?
}
