//! Cloud-drive discovery: enumerating iCloud Drive and `~/Library/CloudStorage`
//! providers into switcher entries, and resolving an arbitrary path to the
//! cloud drive that contains it.

use super::{
    ICLOUD_VOLUME_ID, LocationCategory, LocationInfo, VolumeInfo, get_fs_type, get_icon_for_path,
    supports_trash_for_mount,
};
use cmdr_fs::cloud_provider::{CloudDrive, ICLOUD_DRIVE_SUBPATH};
use std::path::{Path, PathBuf};

/// Get cloud drives (Dropbox, iCloud, Google Drive, etc.).
pub fn get_cloud_drives() -> Vec<LocationInfo> {
    // Skip during FDA-pending onboarding: enumerating `~/Library/CloudStorage`
    // touches an FDA-gated path. The list re-emits via `volumes-changed`
    // once the gate clears (see `start_indexing_after_fda_decision`).
    if crate::fda_gate::is_fda_pending_runtime() {
        return Vec::new();
    }

    let mut drives = Vec::new();
    let home = dirs::home_dir().unwrap_or_default();

    // iCloud Drive
    let icloud_path = home.join(ICLOUD_DRIVE_SUBPATH);
    if icloud_path.exists() {
        drives.push(cloud_volume_info(
            ICLOUD_VOLUME_ID.to_string(),
            "iCloud Drive".to_string(),
            &icloud_path,
        ));
    }

    // Scan ~/Library/CloudStorage for other cloud providers
    let cloud_storage_path = home.join("Library/CloudStorage");
    if let Ok(entries) = cmdr_fs::dir_read::read_dir(&cloud_storage_path) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                let dir_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

                // One row per account: two OneDrive or Google accounts are two drives.
                if let Some(drive) = CloudDrive::from_cloud_storage_dir(dir_name) {
                    drives.push(cloud_volume_info(drive.volume_id().into_unswept(), drive.name(), &path));
                }
            }
        }
    }

    // Sort alphabetically
    drives.sort_by_key(|a| a.name.to_lowercase());
    drives
}

/// Build a `CloudDrive` [`LocationInfo`] for a cloud-drive root folder. Shared
/// by [`get_cloud_drives`] (the switcher list) and [`resolve_cloud_drive_for_path`]
/// (the per-path resolver) so the two can't drift on ID, category, or fields.
fn cloud_volume_info(id: String, name: String, root: &Path) -> LocationInfo {
    let path = root.to_string_lossy().to_string();
    let fs_type = get_fs_type(&path);
    // A cloud folder sits on the boot disk, whose type the rule knows without its source.
    let supports_trash = supports_trash_for_mount(None, fs_type.as_deref());
    LocationInfo {
        id,
        name,
        icon: get_icon_for_path(&path),
        path,
        category: LocationCategory::CloudDrive,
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
    }
}

/// Resolve a path to its containing cloud drive, if any. Returns the same
/// `VolumeInfo` shape [`get_cloud_drives`] would for that drive, so the volume
/// switcher's checkmark (matched by `id`) lands on it.
pub(crate) fn resolve_cloud_drive_for_path(path: &str) -> Option<VolumeInfo> {
    let home = dirs::home_dir()?;
    let (id, name, root) = match_cloud_drive_root(&home, path)?;
    Some(cloud_volume_info(id, name, &root))
}

/// If `path` is the root of, or anywhere inside, a known cloud-drive folder,
/// return `(volume_id, display_name, cloud_root)`.
///
/// Cloud drives (iCloud Drive, Dropbox, Google Drive, …) are plain folders on
/// the data volume, so `statfs` resolves any path inside them to `/`. Without
/// this match, the volume switcher would highlight "Macintosh HD" instead of
/// the cloud drive whenever the user is anywhere inside one.
///
/// Pure (no I/O, matches by path prefix only) so it's unit-testable and cheap
/// to call on every navigation. The I/O wrapper is [`resolve_cloud_drive_for_path`].
fn match_cloud_drive_root(home: &Path, path: &str) -> Option<(String, String, PathBuf)> {
    let found = cmdr_fs::cloud_provider::locate(home, crate::volumes::os_mount_path(path))?;
    Some((found.drive.volume_id().into_unswept(), found.drive.name(), found.root))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `volumes` and `cloud_provider` each name iCloud's volume ID. They have to
    /// agree, or the switcher's checkmark lands nowhere.
    #[test]
    fn icloud_volume_id_agrees_with_the_provider_enum() {
        assert_eq!(CloudDrive::icloud().volume_id().as_str(), ICLOUD_VOLUME_ID);
    }

    /// The list and the per-path resolver must name one drive alike, or the checkmark
    /// lands on no row; two accounts of one provider are two rows.
    #[test]
    fn a_path_resolves_to_its_own_accounts_row() {
        let home = Path::new("/Users/test");
        let row_of = |folder: &str| {
            let drive = CloudDrive::from_cloud_storage_dir(folder).expect("a cloud folder");
            (drive.volume_id().into_unswept(), drive.name())
        };
        for folder in [
            "OneDrive-Personal",
            "OneDrive-Test Org AB",
            "GoogleDrive-test_user_1@example.com",
        ] {
            let path = format!("/Users/test/Library/CloudStorage/{folder}/Documents/x.txt");
            let (id, name, _root) = match_cloud_drive_root(home, &path).expect("a cloud path");
            assert_eq!((id, name), row_of(folder), "{folder}");
        }
        assert_ne!(row_of("OneDrive-Personal").0, row_of("OneDrive-Test Org AB").0);
    }

    #[test]
    fn test_match_cloud_drive_root() {
        let home = Path::new("/Users/test");
        let id = |p: &str| match_cloud_drive_root(home, p).map(|(id, ..)| id);

        // iCloud Drive: root and any descendant resolve to the iCloud volume.
        let icloud = "/Users/test/Library/Mobile Documents/com~apple~CloudDocs";
        assert_eq!(id(icloud).as_deref(), Some("cloud-icloud"));
        assert_eq!(
            id(&format!("{icloud}/Projects/notes.md")).as_deref(),
            Some("cloud-icloud")
        );

        // Dropbox: the bug repro. A deep subfolder must still highlight Dropbox.
        let dropbox = "/Users/test/Library/CloudStorage/Dropbox";
        assert_eq!(id(dropbox).as_deref(), Some("cloud-dropbox"));
        assert_eq!(
            id(&format!("{dropbox}/Work/2026/Q2/report.pdf")).as_deref(),
            Some("cloud-dropbox")
        );

        // Google Drive: the CloudStorage dir carries the account, which is its own drive.
        let google = id("/Users/test/Library/CloudStorage/GoogleDrive-test_user_1@example.com/My Drive/x")
            .expect("a Google Drive match");
        assert!(google.starts_with("cloud-googledrive-test-user-1"), "{google}");

        // Non-cloud paths resolve to no cloud drive (statfs handles them).
        assert_eq!(id("/"), None);
        assert_eq!(id("/Users/test/Documents"), None);
        assert_eq!(id("/Volumes/External/photos"), None);
        // The CloudStorage container itself isn't a cloud drive.
        assert_eq!(id("/Users/test/Library/CloudStorage"), None);
        // A sibling that merely shares a name prefix must not match (component-wise).
        assert_eq!(
            id("/Users/test/Library/Mobile Documents/com~apple~CloudDocsBackup"),
            None
        );

        // The full tuple carries name and the cloud root (not the navigated subpath).
        let (id, name, root) = match_cloud_drive_root(home, &format!("{dropbox}/Work")).expect("Dropbox match");
        assert_eq!(id, "cloud-dropbox");
        assert_eq!(name, "Dropbox");
        assert_eq!(root, PathBuf::from(dropbox));
    }
}
