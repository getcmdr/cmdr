//! The tool question dialog's answer (`cmdr_tools::ask`).

use cmdr_tools::ask::{self, ToolAskResponse};
use tauri::AppHandle;

/// The dialog's answer.
#[tauri::command]
#[specta::specta]
pub fn answer_tool_ask(app: AppHandle, request_id: String, response: ToolAskResponse) {
    ask::answer(&app, &request_id, response);
}
