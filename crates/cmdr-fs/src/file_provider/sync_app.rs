//! Whose sync app's folder a path is in, by name: for a wait that says who it's waiting for.

use std::path::Path;

use super::domain_id_for_dir;
use crate::cloud_provider;

/// What the marker on each of iCloud Drive's roots starts with (`~/Documents` is one, with its
/// "Desktop & Documents Folders" on).
const ICLOUD_DOMAIN_ID_PREFIX: &str = "com.apple.CloudDocs.";

/// The name of the sync app whose folder holds `path`, as the volume switcher spells it, or `None`
/// for a path in no such folder. Blocking: it resolves links and reads a marker per folder above,
/// unless the path itself says enough.
///
/// What [`crate::volume::Volume::sync_app_at`] answers on this computer's disks.
#[must_use]
pub fn sync_app_holding(path: &Path) -> Option<String> {
    sync_app_holding_with(&dirs::home_dir()?, path, &|dir| {
        domain_id_for_dir(&dir.to_string_lossy())
    })
}

/// [`sync_app_holding`] under any home and marker, so a test can shape both.
fn sync_app_holding_with(home: &Path, path: &Path, domain_id: &dyn Fn(&Path) -> Option<String>) -> Option<String> {
    let by_place = |home: &Path, path: &Path| cloud_provider::locate(home, path).map(|found| found.drive.name());
    if let Some(name) = by_place(home, path) {
        return Some(name);
    }
    // `~/Dropbox` is a link into `~/Library/CloudStorage`.
    let real = std::fs::canonicalize(path).ok()?;
    let real_home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    by_place(&real_home, &real).or_else(|| {
        let (root, id) = real.ancestors().find_map(|dir| Some((dir, domain_id(dir)?)))?;
        if id.starts_with(ICLOUD_DOMAIN_ID_PREFIX) {
            return Some(cloud_provider::CloudDrive::icloud().name());
        }
        Some(root.file_name()?.to_string_lossy().into_owned())
    })
}

// File Provider folders are macOS's, and the cell makes a POSIX symlink.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// By the folder's place, through a link, and by the marker for a folder that lives elsewhere.
    #[test]
    fn a_path_names_the_sync_app_whose_folder_holds_it() {
        let home = tempfile::tempdir().expect("temp dir");
        let home = std::fs::canonicalize(home.path()).expect("a real folder");
        let onedrive = home.join("Library/CloudStorage/OneDrive-Personal/Photos");
        for dir in [
            &onedrive,
            &home.join("Documents/Work"),
            &home.join("Synced/Deep"),
            &home.join("Plain"),
        ] {
            std::fs::create_dir_all(dir).expect("a folder");
        }
        std::os::unix::fs::symlink(&onedrive, home.join("Pictures")).expect("a link");
        let marker = |dir: &Path| match dir.strip_prefix(&home).ok()?.to_str()? {
            "Documents" => Some("com.apple.CloudDocs.iCloudDriveFileProvider/1".to_string()),
            "Synced" => Some("com.example.provider/1".to_string()),
            _ => None,
        };
        let app = |rel: &str| sync_app_holding_with(&home, &home.join(rel), &marker);

        // A folder that isn't there yet is placed all the same.
        assert_eq!(
            app("Library/CloudStorage/OneDrive-Personal/New").as_deref(),
            Some("OneDrive")
        );
        assert_eq!(app("Pictures").as_deref(), Some("OneDrive"));
        assert_eq!(app("Documents/Work").as_deref(), Some("iCloud Drive"));
        assert_eq!(app("Synced/Deep").as_deref(), Some("Synced"));
        assert_eq!(app("Plain"), None);
    }
}
