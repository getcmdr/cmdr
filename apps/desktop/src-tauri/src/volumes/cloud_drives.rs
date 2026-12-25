//! How a cloud drive (a sync client's plain folder: `~/Library/CloudStorage/<provider>`, iCloud
//! Drive, `~/Dropbox`) becomes a registered volume. No mount watcher ever hears of one, so every
//! discovery registers what it found. A provider's own MOUNT is a mount like any other:
//! `file_system::volume::mount_registration` registers it.
//!
//! ❗ **Registering only: nothing here ever retires a drive.** A discovery also comes back short, or
//! empty, when a read fails or the Full Disk Access question is still open, so a drive missing
//! from one may be under a running copy.

use std::path::Path;

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{MountClass, VolumeId};

use super::{LocationCategory, LocationInfo};
use crate::volume_registry::get_volume_manager;

/// Registers every cloud drive in `rows` (a finished discovery) that nothing serves yet. A drive
/// already registered stays as it is, whatever runs on it. Blocking.
pub(crate) fn register_found(rows: &[LocationInfo]) {
    let drives = rows
        .iter()
        .filter(|row| row.category == LocationCategory::CloudDrive && !row.is_cloud_mount);
    for drive in drives {
        register(&drive.id, &drive.name, super::os_mount_path(&drive.path));
    }
}

/// Registers the cloud drive `name` at `root`, unless the registry knows `id` at that root.
fn register(id: &VolumeId, name: &str, root: &Path) {
    let manager = get_volume_manager();
    // Asked first, since every discovery comes here: two folders one ID names (`OneDrive` and
    // `OneDrive-Personal`) are reported once, ❌ not on every refresh.
    if manager.find_by_root(root).is_some_and(|(known, _)| known == *id) {
        return;
    }
    let Some(volume) = super::local_volume_on_mount(name, root, mount_class_of(root)) else {
        return;
    };
    if manager.register_if_absent(id, volume) {
        log::debug!(target: "volumes", "Registered cloud drive: {id} -> {}", LogPrivate::dir_path(root));
    }
}

/// A cloud folder sits in the home folder, so it's on a local disk unless the home itself isn't.
/// From the mount table alone.
fn mount_class_of(root: &Path) -> MountClass {
    let fs_type = super::mount_type_and_source_for(root).map(|(fs_type, _source)| fs_type);
    match super::is_network_fs_type(fs_type.as_deref()) {
        true => MountClass::OtherNetwork,
        false => MountClass::LocalDisk,
    }
}

/// A discovery's row for the cloud drive `id` at `root`.
#[cfg(test)]
pub(crate) fn row_for_test(id: &str, root: &Path) -> LocationInfo {
    LocationInfo {
        id: cmdr_fs::testing::test_volume_id(id),
        name: "OneDrive".to_string(),
        path: root.to_string_lossy().into_owned(),
        category: LocationCategory::CloudDrive,
        icon: None,
        is_ejectable: false,
        mount_is_read_only: false,
        is_disk_image: false,
        shares_disk_with_others: false,
        is_cloud_mount: false,
        case_sensitive: super::LOCAL_DISK_CASE_SENSITIVE,
        fs_type: None,
        supports_trash: true,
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
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::test_support::TestDir;
    use cmdr_fs::testing::unique_test_id;

    /// #2072: OneDrive set up while Cmdr ran showed up in the switcher and opened to "not found".
    /// A first run has the same shape: launch found nothing while the Full Disk Access question
    /// was open, and the discovery after the answer is the first to see the drives.
    #[test]
    fn a_drive_that_appears_after_launch_is_registered_by_the_next_discovery() {
        let folder = TestDir::new("cloud-drive-appears");
        let id = unique_test_id("cloud-appears");
        register_found(&[]);
        assert!(get_volume_manager().get(&id).is_none(), "launch saw no such drive");

        register_found(&[row_for_test(&id, &folder)]);

        let volume = get_volume_manager().get(&id).expect("the discovery registered it");
        assert_eq!(volume.name(), "OneDrive");
        assert_eq!(
            crate::volumes::mount_text_of(volume.root()).as_deref(),
            folder.to_str(),
            "rooted at the drive's own folder"
        );
        get_volume_manager().unregister(&id);
    }

    /// ❗ A short or empty discovery is also what a failed read gives, so it proves nothing about
    /// a drive under a running copy; and a repeated one must not swap the volume out either.
    #[test]
    fn no_discovery_retires_or_replaces_a_registered_drive() {
        let folder = TestDir::new("cloud-drive-stays");
        let id = unique_test_id("cloud-stays");
        register_found(&[row_for_test(&id, &folder)]);
        let serving = get_volume_manager().get(&id).expect("registered");

        let (other, second_folder) = (TestDir::new("cloud-drive-other"), TestDir::new("cloud-drive-second"));
        let other_id = unique_test_id("cloud-other");
        for rows in [
            vec![],
            vec![row_for_test(&other_id, &other)],
            vec![row_for_test(&id, &folder)],
            // A second folder answering to one ID: the first keeps it.
            vec![row_for_test(&id, &second_folder)],
        ] {
            register_found(&rows);
            let now = get_volume_manager().get(&id).expect("still registered");
            assert!(Arc::ptr_eq(&now, &serving), "still the same volume");
        }
        get_volume_manager().unregister(&id);
        get_volume_manager().unregister(&other_id);
    }

    /// A provider's own mount carries the same category, and its ID and its class are the mount
    /// table's to say.
    #[test]
    fn a_providers_mount_and_any_other_row_are_left_to_their_own_registration() {
        let folder = TestDir::new("cloud-drive-not-ours");
        let (mount, disk) = (unique_test_id("cloud-mount"), unique_test_id("disk"));
        register_found(&[
            LocationInfo {
                is_cloud_mount: true,
                ..row_for_test(&mount, &folder)
            },
            LocationInfo {
                category: LocationCategory::AttachedVolume,
                ..row_for_test(&disk, &folder)
            },
        ]);
        assert!(get_volume_manager().get(&mount).is_none());
        assert!(get_volume_manager().get(&disk).is_none());
    }
}
