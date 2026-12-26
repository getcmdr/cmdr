//! The commands the frontend mirrors its state through: what each pane shows, which soft dialogs are
//! open, and what the archive password prompt is asking. The stores are `crates/cmdr-ui-state`'s; the
//! app manages one of each (`lib.rs`): `crates/cmdr-ui-state/CLAUDE.md`.

use cmdr_ui_state::archive_password::ArchivePasswordPrompt;
use cmdr_ui_state::pane_state::{PaneState, TabInfo};
use cmdr_ui_state::{ArchivePasswordPromptStore, PaneStateStore, SoftDialogTracker};
use tauri::{AppHandle, Manager};

/// Tauri command to update left pane state from frontend.
/// Preserves `tabs` (those are synced separately via `update_pane_tabs`).
#[tauri::command]
#[specta::specta]
pub fn update_left_pane_state(app: AppHandle, state: PaneState) {
    if let Some(store) = app.try_state::<PaneStateStore>() {
        store.push_left(state);
    }
}

/// Tauri command to update right pane state from frontend.
/// Preserves `tabs` (those are synced separately via `update_pane_tabs`).
#[tauri::command]
#[specta::specta]
pub fn update_right_pane_state(app: AppHandle, state: PaneState) {
    if let Some(store) = app.try_state::<PaneStateStore>() {
        store.push_right(state);
    }
}

/// Tauri command to update focused pane from frontend.
#[tauri::command]
#[specta::specta]
pub fn update_focused_pane(app: AppHandle, pane: String) {
    if let Some(store) = app.try_state::<PaneStateStore>() {
        store.set_focused_pane(pane);
    }
}

/// Tauri command to update tab list for a pane from frontend (for MCP state reporting).
///
/// Delegates to `PaneStateStore::set_tabs`, which bumps the generation counter so the
/// MCP `tab` action tool's ack signal (`GenerationAdvanced`) fires when the FE confirms
/// a tab change. Without that bump the tab tool would time out on every call: tab
/// pushes bypass `set_left`/`set_right`.
#[tauri::command]
#[specta::specta]
pub fn update_pane_tabs(app: AppHandle, pane: String, tabs: Vec<TabInfo>) {
    if let Some(store) = app.try_state::<PaneStateStore>() {
        store.set_tabs(pane.as_str(), tabs);
    }
}

/// Tauri command: frontend notifies that a soft dialog opened.
#[tauri::command]
#[specta::specta]
pub fn notify_dialog_opened(app: AppHandle, dialog_type: String) {
    if let Some(tracker) = app.try_state::<SoftDialogTracker>() {
        SoftDialogTracker::open(&tracker, dialog_type);
    }
}

/// Tauri command: frontend notifies that a soft dialog closed.
#[tauri::command]
#[specta::specta]
pub fn notify_dialog_closed(app: AppHandle, dialog_type: String) {
    if let Some(tracker) = app.try_state::<SoftDialogTracker>() {
        SoftDialogTracker::close(&tracker, &dialog_type);
    }
}

/// Tauri command: the frontend raised (or re-raised) the prompt.
#[tauri::command]
#[specta::specta]
pub fn notify_archive_password_prompt(app: AppHandle, prompt: ArchivePasswordPrompt) {
    if let Some(store) = app.try_state::<ArchivePasswordPromptStore>() {
        store.set(prompt);
    }
}

/// Tauri command: the prompt is gone (answered, cancelled, or swept).
#[tauri::command]
#[specta::specta]
pub fn notify_archive_password_dismissed(app: AppHandle) {
    if let Some(store) = app.try_state::<ArchivePasswordPromptStore>() {
        store.clear();
    }
}
