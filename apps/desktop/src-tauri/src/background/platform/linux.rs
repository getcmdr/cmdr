//! Linux: no Dock, a colored tray icon whose indicator shows the menu on any click (and reports
//! no click events, libayatana-appindicator's way), and the login entry passes `--background`.

use tauri::{AppHandle, RunEvent, Runtime, WebviewWindow, Wry};

use super::TrayStyle;

pub(crate) fn leave_dock<R: Runtime>(_app: &AppHandle<R>) {}

pub(crate) fn enter_dock(_app: &AppHandle<Wry>) {}

/// The native title bar, as `platform_startup/platform/linux.rs` sets for the first window: the config's
/// `Overlay` style hides GTK's window controls.
pub(crate) fn prepare_rebuilt_window(_app: &AppHandle<Wry>, window: &WebviewWindow<Wry>) {
    let _ = window.set_title_bar_style(tauri::TitleBarStyle::Visible);
}

pub(crate) fn launched_as_login_item() -> bool {
    false
}

pub(crate) fn on_run_event(_app: &AppHandle<Wry>, _event: &RunEvent) {}

pub(crate) fn tray_style() -> TrayStyle {
    TrayStyle {
        template_icon: false,
        menu_on_left_click: true,
        left_click_opens_window: false,
    }
}

/// Linux takes no reveals from other apps, so nothing parks.
pub(crate) fn forget_parked_reveals() {}
