//! How each OS draws "Open with" and what its "Other…" is. A platform seam
//! (`docs/guides/platform-seams.md`); the menu module exists on macOS and Windows only.

use std::path::{Path, PathBuf};

use crate::file_system::open_with::OpenWithLaunchError;
pub(crate) use crate::file_system::send_to::remember::PickedFrom;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// A click in "Cmdr rule for .ext files" (macOS only, where the submenu is offered): saves the
/// rule and opens the files. Answers whether `id` was one.
#[cfg(target_os = "macos")]
#[path = "macos_always.rs"]
mod always;
#[cfg(target_os = "macos")]
pub(crate) use always::handle_always_pick;
#[cfg(target_os = "windows")]
pub(crate) fn handle_always_pick(_app: &tauri::AppHandle<tauri::Wry>, _id: &str) -> bool {
    false
}

/// "Send to" (macOS only, #772): a click on a remembered app opens the files with it (answering
/// whether `id` was one), and a pick that launched and should be remembered
/// (`send_to::remember::should_remember`) goes first in the list, off the main thread and in pick
/// order. Windows remembers nothing: File Explorer has no Open with for a folder.
#[cfg(target_os = "macos")]
#[path = "macos_send_to.rs"]
mod send_to;
#[cfg(target_os = "macos")]
pub(crate) use send_to::{handle_send_to_pick, remember_pick, remember_pick_for};
#[cfg(target_os = "windows")]
pub(crate) fn handle_send_to_pick(_app: &tauri::AppHandle<tauri::Wry>, _id: &str) -> bool {
    false
}
#[cfg(target_os = "windows")]
pub(crate) fn remember_pick(_app: &tauri::AppHandle<tauri::Wry>, _target: &OpenWithTarget, _picked: PickedFrom) {}

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(PathBuf) -> OpenWithTarget = OpenWithTarget::app;
    let _: fn(&OpenWithTarget) -> Option<&Path> = OpenWithTarget::app_path;
    let _: fn(&OpenWithTarget) -> Option<String> = OpenWithTarget::app_name;
    let _: fn(&OpenWithTarget, &[PathBuf]) -> Result<(), OpenWithLaunchError> = OpenWithTarget::launch;
    let _: fn(&tauri::AppHandle<tauri::Wry>) -> Option<OpenWithTarget> = other_target;
    let _: fn(&tauri::AppHandle<tauri::Wry>, &str) -> bool = handle_send_to_pick;
    let _: fn(&tauri::AppHandle<tauri::Wry>, &OpenWithTarget, PickedFrom) = remember_pick;
}

/// What an "Open with" pick launches. `app` makes the app target for a path (on Windows, a Shell
/// handler's id); `app_path` is that path, `None` for the OS's dialog (Windows' "Choose another
/// app", which picks its own app); `app_name` names it for a toast; `launch` hands the files over.
pub(crate) use imp::OpenWithTarget;

/// What "Other…" launches: macOS's `NSOpenPanel` pick of an app (`None` when cancelled), or
/// Windows' dialog over the main window. Runs on the main thread, where the pick lands.
pub(crate) use imp::other_target;

/// macOS's native submenu: built whole, built pending ("Finding apps…"), and filled late, each
/// answering the `id → app path` map a pick resolves through; and the default's label in its
/// dimmed and undimmed parts, for `context_menu_icons.rs`; and "Other…" for the pane's own menu
/// (`menu/pane_open_with/`).
#[cfg(target_os = "macos")]
pub(crate) use imp::{
    LabelPart, OPEN_WITH_SEND_TO_ID_PREFIX, OpenWithPicks, build_open_with_submenu, build_pending_open_with_submenu,
    default_label, fill_open_with_submenu, other_target_for,
};

/// Windows' submenu as page rows, with the `id → handler` map a pick resolves through.
#[cfg(target_os = "windows")]
pub(crate) use imp::page_open_with_submenu;
