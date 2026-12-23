//! Background mode's per-OS answers (`docs/guides/platform-seams.md`): the Dock, the rebuilt
//! window's OS-only steps, how a login launch looks, the run events only one OS sends, and how
//! the tray icon behaves.

use tauri::{AppHandle, RunEvent, WebviewWindow, Wry};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// How the tray icon looks and answers a click, per the OS's own convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TrayStyle {
    /// A one-color template image the system tints (the macOS menu bar), or the app's colored
    /// icon (Windows' notification area, Linux's tray).
    pub(crate) template_icon: bool,
    /// A left click opens the menu (macOS, Linux); `false` leaves it to the right click.
    pub(crate) menu_on_left_click: bool,
    /// A left click opens Cmdr's window (Windows' tray convention).
    pub(crate) left_click_opens_window: bool,
}

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&AppHandle<Wry>) = leave_dock;
    let _: fn(&AppHandle<Wry>) = enter_dock;
    let _: fn(&AppHandle<Wry>, &WebviewWindow<Wry>) = prepare_rebuilt_window;
    let _: fn() -> bool = launched_as_login_item;
    let _: fn(&AppHandle<Wry>, &RunEvent) = on_run_event;
    let _: fn() -> TrayStyle = tray_style;
    let _: fn() = forget_parked_reveals;
}

/// Back in the Dock before a rebuilt window appears, so it opens as a regular app's window.
pub(crate) use imp::enter_dock;
/// Re-park reveals ("Show in Cmdr" from another app) until a rebuilt window drains them, where
/// the OS delivers reveals at all.
pub(crate) use imp::forget_parked_reveals;
/// Whether the OS started this launch as a login item. Off macOS the login entry passes
/// `--background` instead, so this answers `false`.
pub(crate) use imp::launched_as_login_item;
/// Cmdr leaves the Dock while it has no window (macOS; David's call on #1991). Elsewhere the
/// taskbar shows windows, so there's nothing to leave.
pub(crate) use imp::leave_dock;
/// A run event only this OS sends that background mode answers (macOS: a Dock click with no
/// window brings it back).
pub(crate) use imp::on_run_event;
/// The OS-only steps `setup` runs for the first main window, for a rebuilt one.
pub(crate) use imp::prepare_rebuilt_window;
/// The tray icon's look and clicks.
pub(crate) use imp::tray_style;
