//! macOS and Linux: nothing here, so every call answers with nothing.
//!
//! - macOS: Finder's reveals, the `cmdr` command, and "Open in Cmdr" arrive through
//!   `RunEvent::Opened` and the service (`crate::reveal`), and the Dock menu is `crate::dock`.
//! - Linux: nothing yet. A second launch meets the instance lock's alert, and no desktop entry
//!   action or file-manager verb points at Cmdr.

use tauri::{AppHandle, Runtime, Wry};

pub(crate) fn hand_off<R: Runtime>(_app: &AppHandle<R>) -> bool {
    false
}

pub(crate) fn start(_app: &AppHandle<Wry>) {}

#[cfg_attr(
    target_os = "linux",
    expect(dead_code, reason = "the reveal drain that calls it is a macOS and Windows command")
)]
pub(crate) fn drain_pending_task(_app: &AppHandle<Wry>) {}

pub(crate) fn refresh_jump_list() {}

pub(crate) fn clear_jump_list() {}

pub(crate) fn stop_answering() {}
