//! The IPC commands: the first-close sheet's two answers, the rebuilt window saying it's ready,
//! and the start-at-login switch (an OS-backed settings row, so it reads through every time).

use tauri::{AppHandle, Wry};

use super::login_item::{self, LoginItemState};

/// The main window put the first-close sheet up, so the close waits for its answer.
#[tauri::command]
#[specta::specta]
pub fn background_close_sheet_shown() {
    super::close_sheet_shown();
}

/// The person answered the first-close sheet: `quit` for "Quit Cmdr", else "Got it".
#[tauri::command]
#[specta::specta]
pub fn background_close_sheet_answered(app: AppHandle<Wry>, quit: bool) {
    super::close_sheet_answered(&app, quit);
}

/// The main window's frontend is up and listening (`window-services.ts`, after its listeners).
/// After a rebuild, tools may act again and what the menu bar item asked for meanwhile runs. A
/// no-op on a window that was never sent away.
#[tauri::command]
#[specta::specta]
pub fn background_main_ready(app: AppHandle<Wry>) {
    super::main_ready(&app);
}

/// Whether Cmdr starts at login, read from the OS every time (someone can change it in System
/// Settings without Cmdr hearing).
#[tauri::command]
#[specta::specta]
pub fn get_open_at_login() -> LoginItemState {
    login_item::state()
}

/// Turns start at login on or off, and answers the state the OS reports afterward. Refused
/// while background mode is off: a login launch starts with no window, which only background
/// mode can keep.
#[tauri::command]
#[specta::specta]
pub fn set_open_at_login(enabled: bool) -> Result<LoginItemState, String> {
    if enabled && !super::is_enabled() {
        return Err("Start at login needs background mode on.".to_string());
    }
    login_item::set_enabled(enabled)?;
    Ok(login_item::state())
}
