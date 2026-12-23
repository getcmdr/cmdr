//! Cloud-drive discovery: the sync clients that park a plain directory in the
//! user's home. Each is a well-known path rather than a mount, so detection is
//! an `is_dir()` probe, and the filesystem type comes from whichever real mount
//! contains it.

use super::fs_type::supports_trash_for_mount;
use super::{LocationCategory, LocationInfo, MountEntry, linux_mounts};
use cmdr_fs::volume::cloud_provider_volume_id;
use std::path::Path;

/// Get cloud drives by checking common locations.
pub(super) fn get_cloud_drives(mounts: &[MountEntry]) -> Vec<LocationInfo> {
    cloud_drives_in(&dirs::home_dir().unwrap_or_default(), mounts)
}

/// [`get_cloud_drives`] for the home folder `home`.
fn cloud_drives_in(home: &Path, mounts: &[MountEntry]) -> Vec<LocationInfo> {
    let mut drives = Vec::new();

    let candidates = [
        (home.join("Dropbox"), "Dropbox", "dropbox"),
        (home.join("Google Drive"), "Google Drive", "google-drive"),
        (home.join(".local/share/Nextcloud"), "Nextcloud", "nextcloud"),
        (home.join("OneDrive"), "OneDrive", "onedrive"),
    ];

    for (path, name, provider) in candidates {
        if path.is_dir() {
            let path_str = path.to_string_lossy().to_string();
            let mount = linux_mounts::mount_entry_for_path_from_entries(Path::new(&path_str), mounts);
            let fs_type = mount.map(|mount| mount.fstype.clone());
            let supports_trash =
                mount.is_some_and(|mount| supports_trash_for_mount(Some(&mount.device), Some(&mount.fstype)));
            drives.push(LocationInfo {
                id: cloud_provider_volume_id(provider),
                name: name.to_string(),
                path: path_str,
                category: LocationCategory::CloudDrive,
                icon: None,
                is_ejectable: false,
                fs_type,
                supports_trash,
                mount_is_read_only: false,
                is_disk_image: false,
                shares_disk_with_others: false,
                is_cloud_mount: false,
                case_sensitive: crate::volumes::LOCAL_DISK_CASE_SENSITIVE,
                connection_state: None,
                pinned: None,
                landing_path: None,
                device_readiness: None,
                usb_speed: None,
                capabilities: None,
                favorite_target: None,
                root_label: None,
                mount_account: None,
                alias_roots: Vec::new(),
            });
        }
    }

    drives.sort_by_key(|d| d.name.to_lowercase());
    drives
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    /// Saved tabs and favorites name these ids, so their text can't move.
    #[test]
    fn every_client_keeps_the_id_saved_state_names() {
        let home = TestDir::new("linux-cloud-drives");
        for folder in ["Dropbox", "Google Drive", ".local/share/Nextcloud", "OneDrive"] {
            std::fs::create_dir_all(home.join(folder)).expect("a client's folder");
        }
        let rows = cloud_drives_in(&home, &[]);
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "cloud-dropbox",
                "cloud-google-drive",
                "cloud-nextcloud",
                "cloud-onedrive"
            ]
        );
    }
}
