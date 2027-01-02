//! Linux: no Dock, a colored tray icon whose indicator shows the menu on any click (and reports
//! no click events, libayatana-appindicator's way), and the login entry passes `--background`.

use std::sync::LazyLock;

use libloading::os::unix::{Library, RTLD_LAZY, RTLD_LOCAL, RTLD_NOW};
use tauri::{AppHandle, RunEvent, Runtime, WebviewWindow, Wry};

use super::TrayStyle;
use crate::background::LOG_TARGET;

/// The tray libraries `libappindicator-sys` loads, in its order. ❌ Not its unversioned fallbacks: a
/// system with only those counts as having none, so that path never runs.
const TRAY_LIBRARIES: [&str; 2] = ["libayatana-appindicator3.so.1", "libappindicator3.so.1"];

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

/// Whether this system has a tray library Cmdr can use. No package of ours ships one (`../DETAILS.md`
/// § "No tray library on Linux"), and Tauri's tray code panics without it. Asked once per run.
pub(crate) fn tray_available() -> bool {
    static AVAILABLE: LazyLock<bool> = LazyLock::new(|| match load_first(&TRAY_LIBRARIES) {
        Some(library) => {
            // Loaded for good, so the one that passed is the one the tray code gets.
            std::mem::forget(library);
            true
        }
        None => {
            log::warn!(
                target: LOG_TARGET,
                "no usable tray library ({}), so no tray icon, and closing the window quits Cmdr",
                TRAY_LIBRARIES.join(" or ")
            );
            false
        }
    });
    *AVAILABLE
}

/// The first of `names` the system has, or `None` when there's none or that first one doesn't fit.
///
/// Binds every symbol now. The AppImage brings its own GLib and GTK, and a newer system's tray library
/// can want symbols they lack: bound lazily, as `libappindicator-sys` does, the first such call would end
/// the process. That crate stops at the first name that loads lazily, so this does too.
fn load_first(names: &[&str]) -> Option<Library> {
    for name in names {
        // SAFETY: loading runs the library's initializers. These are system GTK libraries, the same
        // ones the tray code is about to load.
        if let Ok(library) = unsafe { Library::open(Some(*name), RTLD_NOW | RTLD_LOCAL) } {
            return Some(library);
        }
        // SAFETY: as above.
        if unsafe { Library::open(Some(*name), RTLD_LAZY | RTLD_LOCAL) }.is_ok() {
            return None;
        }
    }
    None
}

pub(crate) fn tray_style() -> TrayStyle {
    TrayStyle {
        template_icon: false,
        menu_on_left_click: true,
        left_click_opens_window: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_without_a_tray_library_has_none() {
        assert!(load_first(&["libcmdr-no-such-library.so.1", "libcmdr-nor-this.so.1"]).is_none());
    }

    #[test]
    fn a_later_name_counts_when_an_earlier_one_is_missing() {
        assert!(load_first(&["libcmdr-no-such-library.so.1", "libgtk-3.so.0"]).is_some());
    }
}
