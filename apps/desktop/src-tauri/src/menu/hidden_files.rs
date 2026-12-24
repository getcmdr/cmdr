//! Flipping View > Show hidden files from outside the explorer.

use std::sync::atomic::Ordering;

use tauri::{AppHandle, Manager, Runtime};
use tauri_specta::Event as _;

use super::page_bar::notify_bar_changed;
use super::{MenuState, SettingsChanged, cloned_handle};

/// Flips the check and emits `settings-changed`, for the `toggle_hidden_files` command and the
/// agent tools' `toggle_hidden`. Answers the new state.
/// `commands::menu_state::toggle_hidden_files` says why the keyboard shortcut doesn't come here.
pub fn toggle_hidden_files<R: Runtime>(app: &AppHandle<R>) -> Result<bool, String> {
    let menu_state = app.state::<MenuState<R>>();
    // The stored check is the truth on every platform; the native item, where one is built,
    // follows it. A handle, ❌ not the guard: the MCP tool calls this off the main thread
    // (`cloned_handle`).
    let new_state = !menu_state.show_hidden_checked.load(Ordering::Relaxed);
    if let Some(check_item) = cloned_handle(&menu_state.show_hidden_files) {
        check_item.set_checked(new_state).map_err(|e| e.to_string())?;
    }
    menu_state.show_hidden_checked.store(new_state, Ordering::Relaxed);
    notify_bar_changed(app);

    // Emit event to frontend with the new state
    SettingsChanged {
        show_hidden_files: new_state,
    }
    .emit(app)
    .map_err(|e| e.to_string())?;

    Ok(new_state)
}
