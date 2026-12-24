//! The frontend's "I'm listening now": what arrived before the main window could act on it goes out.

use tauri::AppHandle;

/// Deliver any reveal that arrived before this window could act on it.
///
/// Called once per main-window lifetime, after the `mcp-*` listeners are up. It also
/// arms the direct path: from here on a reveal is delivered as it arrives instead of
/// being parked. On Windows it also runs a parked jump-list task (`crate::shell_open`).
///
/// Returns immediately; the pane move runs on the async runtime, because the frontend
/// that has to answer it is the same frontend that would be waiting on this call.
#[tauri::command]
#[specta::specta]
pub async fn drain_pending_reveals(app: AppHandle) {
    crate::shell_open::drain_pending_task(&app);
    crate::reveal::delivery::drain(&app);
}
