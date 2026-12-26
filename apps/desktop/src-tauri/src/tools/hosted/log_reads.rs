//! The app's answer to `OperationLogReads`: the journal in the app's data folder, opened
//! read-only for one read. `operations_rollback` (still app-side) reads through the same door.

use crate::tools::from_app::from_app;
use cmdr_agent_tools::OperationLogReads;
use cmdr_operation_log::store::{open_read_connection, operation_log_db_path};

/// The journal under this app's data folder.
pub(crate) struct AppLogReads;

impl OperationLogReads for AppLogReads {
    fn open_read(&self) -> Result<Option<rusqlite::Connection>, String> {
        open_journal()
    }
}

/// A fresh read-only connection to `operation-log.db`, or `None` when the journal never opened
/// (a tool answers "no history"). Blocking: call it off the async workers.
pub(crate) fn open_journal() -> Result<Option<rusqlite::Connection>, String> {
    let data_dir = (from_app().data_dir)()?;
    let db_path = operation_log_db_path(&data_dir);
    if !db_path.exists() {
        return Ok(None);
    }
    open_read_connection(&db_path).map(Some).map_err(|e| e.to_string())
}
