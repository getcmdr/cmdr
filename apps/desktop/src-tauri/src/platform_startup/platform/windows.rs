//! Windows: the drive watcher (drives and mapped shares arriving and leaving, "Safely remove":
//! `volume_lifecycle/platform/windows/watcher/`), and the system-look observers (the accent color,
//! Transparency effects, contrast themes, and Underline access keys, live through one settings
//! window: `system_look/platform/windows/`).

use tauri::AppHandle;

/// Starts every Windows installer.
pub(crate) fn install(app: &AppHandle) {
    // ❗ Without this call nothing hears a drive come or go (#1481): a drive showed only on the next
    // volume-list refresh and was never registered, and its panes never fell back.
    crate::volume_lifecycle::start_volume_watcher(app);

    crate::system_look::observe_changes(app.clone());
}

/// Nothing to relabel: the `cmdr` command's menu item is macOS's.
pub(crate) fn refresh_command_label(_app: &AppHandle) {}
