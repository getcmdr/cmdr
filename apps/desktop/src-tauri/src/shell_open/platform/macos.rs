//! macOS: nothing here, so every call answers with nothing. Finder's reveals, the `cmdr` command,
//! settings links, and "Open in Cmdr" arrive through `RunEvent::Opened` and the service
//! (`crate::reveal`), LaunchServices keeps one Cmdr per bundle, and the Dock menu is `crate::dock`.

use tauri::{AppHandle, Runtime, Wry};

pub(crate) fn hand_off<R: Runtime>(_app: &AppHandle<R>) -> bool {
    false
}

pub(crate) fn start(_app: &AppHandle<Wry>) {}

pub(crate) fn drain_pending_task(_app: &AppHandle<Wry>) {}

pub(crate) fn refresh_jump_list() {}

pub(crate) fn clear_jump_list() {}

pub(crate) fn stop_answering() {}
