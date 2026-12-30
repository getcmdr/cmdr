//! Which opened folders count as visits, and under what path they're kept.
//!
//! Visits outlive the connection, the run, and the drive's stay, so they're only kept under an id
//! that names the same drive next time. ❗ A drive without one isn't counted: two sticks that take
//! turns at one mount path, or two phones on one USB port, would share a history.
//!
//! Everything here answers from what's in memory. ❌ Nothing may ask, wake, or list a drive.
//!
//! What's left out, and why:
//!
//! - **An archive, a `.git` view, a snapshot**: views into a file or a repo of a drive, which going
//!   by the path doesn't reach by itself, and which come and go with that file.
//! - **Search results**: a set held for one run, never a registered drive.
//! - **A list of servers or shares**: names to connect to, no folders.
//! - **A disk image**: opened to install something, then gone. Only the frontend's volume list
//!   knows one, so it leaves those out (`persistence-subscriber.svelte.ts`).

use cmdr_agent_tools::place::to_store_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::mtp_ids::{device_id_for, device_id_of_volume};
use cmdr_fs::volume::{VolumeId, VolumeScheme, adb_serial_of_path};

/// The path a visit to `path` is kept under, or `None` when it doesn't count. `root` is the
/// registered drive's, and `usb_port` the USB location of the phone it's on over MTP.
pub(crate) fn kept_path(id: &VolumeId, root: &AppPath, path: &str, usb_port: Option<u64>) -> Option<String> {
    if !names_the_same_drive_next_time(id, root, usb_port) {
        return None;
    }
    let app_path = AppPathBuf::from_wire(path).ok()?;
    if crate::volume_registry::app_path_routes_over_its_parent(&app_path) {
        return None;
    }
    to_store_path(path, &kept_root(id, root))
}

/// The folder a drive's kept paths count from: its root, which is also where its index's paths
/// count from. An SFTP or WebDAV server's is the top of the whole server, since its id doesn't say
/// which folder it's opened at, and an edit moves that.
pub(crate) fn kept_root(id: &VolumeId, root: &AppPath) -> String {
    match VolumeScheme::of(id.as_str()) {
        VolumeScheme::Sftp | VolumeScheme::Webdav => root.root().wire().into_owned(),
        VolumeScheme::Root
        | VolumeScheme::Local
        | VolumeScheme::Path
        | VolumeScheme::Smb
        | VolumeScheme::S3
        | VolumeScheme::Nfs
        | VolumeScheme::Mtp
        | VolumeScheme::Adb
        | VolumeScheme::Cloud
        | VolumeScheme::Favorite
        | VolumeScheme::Unknown => root.wire().into_owned(),
    }
}

/// Whether `id` comes from what a drive IS, so a reconnect, a restart, or another port finds it
/// again.
fn names_the_same_drive_next_time(id: &VolumeId, root: &AppPath, usb_port: Option<u64>) -> bool {
    match VolumeScheme::of(id.as_str()) {
        // The boot disk, a disk by its UUID, a cloud drive by its provider and account.
        VolumeScheme::Root | VolumeScheme::Local | VolumeScheme::Cloud => true,
        // The address and the account, or the share.
        VolumeScheme::Smb | VolumeScheme::Sftp | VolumeScheme::Webdav | VolumeScheme::S3 | VolumeScheme::Nfs => true,
        // A phone that told no serial goes by its USB port, where the next phone gets its id.
        VolumeScheme::Mtp => usb_port.is_some_and(|port| {
            device_id_of_volume(id.as_str()).is_some_and(|device| device != device_id_for(None, port))
        }),
        VolumeScheme::Adb => adb_serial_of_path(&root.wire()).is_some_and(is_a_phones_own_serial),
        // Only where it's mounted: the next disk there gets the same id.
        VolumeScheme::Path => false,
        // Rows, lists, search results, and the insides of archives and repos.
        VolumeScheme::Favorite | VolumeScheme::Unknown => false,
    }
}

/// Whether adb's `serial` is one the phone was made with. Over Wi-Fi adb goes by an address
/// (`192.168.1.20:5555`) or a service name, for an emulator by a port, and without a serial by a
/// placeholder in question marks.
fn is_a_phones_own_serial(serial: &str) -> bool {
    !serial.starts_with("emulator-")
        && serial
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

#[cfg(test)]
#[path = "which_folders_tests.rs"]
mod tests;
