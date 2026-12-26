//! How each OS says a volume mounted, is about to unmount, or has unmounted, and what Cmdr does
//! about it. A platform seam (`docs/guides/platform-seams.md`).

use tauri::AppHandle;

/// What a mount, an unmount, and a rename mean to Cmdr: the handlers both the macOS and the
/// Windows watcher feed. Linux's watcher keeps its own (`linux/watcher.rs`).
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod lifecycle;

#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux/mod.rs")]
#[cfg_attr(target_os = "windows", path = "windows/mod.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&AppHandle) = start_volume_watcher;
    let _: fn() = stop_volume_watcher;
    let _: fn(fn()) = once_late_shares_are_known;
    let _: fn(&str) = let_go_if_unmounted;
}

/// Starts watching for mounts and unmounts, registering and announcing each. Call once, from
/// the setup hook.
pub(crate) use imp::watcher::start_volume_watcher;

/// Stops what [`start_volume_watcher`] started, where something outlives the window. Idempotent.
pub(crate) use imp::watcher::stop_volume_watcher;

/// Runs what startup does with every mounted share once more, when the shares the mount table
/// doesn't list are known (Linux: GVFS's, whose first read startup can't wait for). Never runs it
/// where the table lists them all.
pub(crate) use imp::once_late_shares_are_known;

/// Lets go of the share at `mount_path` if it unmounted while a direct connection to it was being
/// made, where the unmount's own event can't be relied on to come after the connection (Linux:
/// GVFS). Returns at once. ❗ `network` sits below and can't name it, so each start of its
/// automatic connections hands it in (`cmdr_network::smb_upgrade::resolve_and_register_smb_volume`).
pub(crate) use imp::let_go_if_unmounted;

/// A mount watcher saw `volume_path` arrive and registered it: whatever was said about that volume
/// leaving is void. ❗ Not when the volume was here already at another root: Windows hands a share
/// its UNC root right before the mapped letter an eject took leaves, and that eject still counts.
fn note_arrival(volume_path: &str) {
    use crate::volume_broadcast::departures;

    let manager = crate::volume_registry::get_volume_manager();
    departures::arrived(volume_path);
    if let Some((id, _)) = manager.find_by_root(crate::volumes::os_mount_path(volume_path))
        && manager.known_roots(&id).len() == 1
    {
        departures::arrived(id.as_str());
    }
}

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
