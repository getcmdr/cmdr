//! Windows: no Dock, the tray's own click convention (left opens the window, right the menu),
//! and the login entry passes `--background` itself.

use tauri::{AppHandle, RunEvent, Runtime, WebviewWindow, Wry};

use super::TrayStyle;

pub(crate) fn leave_dock<R: Runtime>(_app: &AppHandle<R>) {}

pub(crate) fn enter_dock(_app: &AppHandle<Wry>) {}

/// Nothing OS-only: WebView2's own preparation runs for every webview (`platform/windows/webview.rs`).
pub(crate) fn prepare_rebuilt_window(_app: &AppHandle<Wry>, _window: &WebviewWindow<Wry>) {}

pub(crate) fn launched_as_login_item() -> bool {
    false
}

pub(crate) fn on_run_event(_app: &AppHandle<Wry>, _event: &RunEvent) {}

pub(crate) fn tray_style() -> TrayStyle {
    TrayStyle {
        template_icon: false,
        menu_on_left_click: false,
        left_click_opens_window: true,
    }
}

pub(crate) fn forget_parked_reveals() {
    crate::reveal::delivery::forget_frontend();
}
