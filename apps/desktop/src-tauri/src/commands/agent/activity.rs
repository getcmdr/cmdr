//! The activity window's one read: a merged page over `main.db`, the operation log, and the security
//! log (`crate::agent::activity::page`). This opens the three and hands them over; a store that
//! won't open comes back named in `unavailable`, never as a failed page.

use std::path::Path;

use tauri::AppHandle;

use crate::agent::activity::page::{ActivitySources, read_page};
use crate::agent::activity::wire::{ActivityCursor, ActivityFilter, ActivityPage};
use crate::agent::store;

/// One page of the activity view, newest first, strictly after `before` (`None` = from the newest).
#[tauri::command]
#[specta::specta]
pub async fn get_activity_page(
    app: AppHandle,
    before: Option<ActivityCursor>,
    limit: u32,
    filter: ActivityFilter,
) -> Result<ActivityPage, String> {
    let main_path = super::db_path(&app);
    let data_dir = crate::config::resolved_app_data_dir(&app).ok();
    tauri::async_runtime::spawn_blocking(move || {
        let main = main_path.and_then(|path| store::open_read_connection(&path).ok());
        let operations = data_dir.as_deref().map(open_operation_log);
        let operations_ref = match &operations {
            None => None,
            Some(Err(())) => None,
            Some(Ok(conn)) => Some(conn.as_ref()),
        };
        let security = data_dir.as_deref().and_then(read_security_lines);
        let sources = ActivitySources {
            main: main.as_ref(),
            operations: operations_ref,
            security_lines: security.as_deref(),
        };
        read_page(&sources, before.as_ref(), &filter, limit)
    })
    .await
    .map_err(|e| e.to_string())
}

/// The operation log: `Ok(None)` while it doesn't exist yet (nothing journaled), `Err` when it's
/// there and won't open.
fn open_operation_log(data_dir: &Path) -> Result<Option<rusqlite::Connection>, ()> {
    let path = cmdr_operation_log::store::operation_log_db_path(data_dir);
    if !path.exists() {
        return Ok(None);
    }
    cmdr_operation_log::store::open_read_connection(&path)
        .map(Some)
        .map_err(|e| {
            log::warn!(target: "agent::activity", "couldn't open the operation log: {e}");
        })
}

/// The security log's lines, oldest first: the rotated file, then the live one. A missing file is
/// no lines; one that's there and won't read makes the store unavailable (`None`).
fn read_security_lines(data_dir: &Path) -> Option<Vec<String>> {
    let live = crate::security_log::file_path(data_dir);
    let rotated = live.with_file_name(format!(
        "{}.1",
        live.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let mut lines = Vec::new();
    for path in [rotated, live] {
        match std::fs::read_to_string(&path) {
            Ok(text) => lines.extend(text.lines().map(str::to_string)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                log::warn!(target: "agent::activity", "couldn't read the security log: {e}");
                return None;
            }
        }
    }
    Some(lines)
}
