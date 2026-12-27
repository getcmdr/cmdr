//! Which file an edit is about: `OperationRow::edited_file` and `OperationRow::edited_in`.

use rusqlite::{Connection, OptionalExtension as _};

use super::OperationLogStoreError;
use super::dirs::resolve_dir;
use crate::types::OperationId;

/// The one file of an edit: its name as a pane draws it, and the folder it's in (a server's with the
/// server's address, a zip's with the zip's path). `None` when its row is gone.
pub(super) fn of(conn: &Connection, op_id: &OperationId) -> Result<Option<(String, String)>, OperationLogStoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT source_name, source_dir_id FROM operation_items WHERE op_id = ?1 ORDER BY seq LIMIT 1",
    )?;
    let found: Option<(String, i64)> = stmt
        .query_row(rusqlite::params![op_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((name, dir_id)) = found else {
        return Ok(None);
    };
    let (_, folder) = resolve_dir(conn, dir_id)?;
    Ok(Some((cmdr_fs::app_path::shown_name(&name).into_owned(), folder)))
}
