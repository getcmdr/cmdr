//! How each OS says a volume mounted, is about to unmount, or has unmounted, and what Cmdr does
//! about it. A platform seam (`docs/guides/platform-seams.md`).

use tauri::AppHandle;

/// What a mount, an unmount, and a rename mean to Cmdr: the handlers both the macOS and the
/// Windows watcher feed. Linux's watcher keeps its own (`volumes/platform/linux/watcher.rs`).
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod lifecycle;

#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows/mod.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&AppHandle) = start_volume_watcher;
    let _: fn() = stop_volume_watcher;
}

/// Starts watching for mounts and unmounts, registering and announcing each. Call once, from
/// the setup hook.
pub(crate) use imp::watcher::start_volume_watcher;

/// Stops what [`start_volume_watcher`] started, where something outlives the window. Idempotent.
pub(crate) use imp::watcher::stop_volume_watcher;

// What only macOS has: the DiskArbitration unmount approver.
#[cfg(target_os = "macos")]
pub(crate) use imp::unmount_approver;

// What only Windows has: the drive watcher's let-go and take-back around Cmdr's own eject
// (`eject/platform/drive_flight.rs`).
#[cfg(target_os = "windows")]
pub(crate) use imp::watcher::{let_go_for_eject, take_back_after_eject};

/// Lets go of a share Cmdr reaches at its UNC root with no drive letter (its own session
/// alone): the root leaves as an unmounted one does, so the volume's last root going drops the
/// session and sends every pane on it home. What ⏏ does to such a share, which has no OS mount
/// to take away (`eject/platform/windows.rs`).
#[cfg(target_os = "windows")]
pub(crate) fn let_go_of_share_root(root: &str) {
    lifecycle::handle_volume_unmounted(root);
}
