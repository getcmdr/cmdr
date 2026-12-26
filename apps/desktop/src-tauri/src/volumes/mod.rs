//! Volume and location discovery: the favorites, disks, cloud drives, and network shares the
//! volume switcher lists. Distinct from `file_system/volume/` (the `Volume` trait) and
//! `volume_lifecycle/` (the live mount watching that keeps the list current).
//!
//! This module owns the model every OS publishes (one `LocationInfo`, one `SmbMountInfo`), so the
//! frontend reads one shape everywhere. How each OS finds its mounts is `platform/`, a platform
//! seam (`docs/guides/platform-seams.md`).

pub(crate) mod cloud_drives;
pub(crate) mod cloud_watch;
mod favorite_probe;
mod model;
mod mount_class;
mod platform;
mod sources;

pub(crate) use sources::{DiscoverySources, RowSources};

pub(crate) use mount_class::{mount_class_at, smb_volume_id_for_path};

pub(crate) use cmdr_fs::app_path::mount_text::{mount_text_of, os_mount_path};
pub use model::{DEFAULT_VOLUME_ID, LocationCategory, LocationInfo, SmbMountInfo, VolumeInfo};
pub(crate) use model::{
    DEVICE_STORAGE_CASE_SENSITIVE, NetworkMount, SERVER_PLACE_CASE_SENSITIVE, SMB_SHARE_CASE_SENSITIVE, SmbShareLabel,
};

/// Free and total space for the filesystem holding app path `path`, read at the nearest folder at
/// or above it that exists, `None` when none can be read. A destination the copy will create
/// reads its parent's disk, and below a mount inside a volume that's the mount's (#1392). The
/// local backend's reading, the same one on every OS (`crates/cmdr-local/DETAILS.md` § "Local
/// volume space").
///
/// ❗ The folder found is a NATIVE path, so it's asked as one: handing it back as app text read
/// `C:\x` on Windows, which no app path spells, so every Windows answer was `None` (#1392).
pub fn get_volume_space_at_nearest_folder(path: &str) -> Option<cmdr_fs::volume::SpaceInfo> {
    let native = cmdr_fs::app_path::AppPathBuf::from_wire(path)
        .ok()?
        .to_native_plain()
        .ok()?;
    let folder = native.ancestors().find(|ancestor| ancestor.is_dir())?;
    cmdr_local::space::get_space_info_for_path(folder).ok()
}

// The seam's whole surface, OS-only extras included: `platform/mod.rs` lists and documents it.
pub(crate) use platform::*;

#[cfg(test)]
mod space_tests {
    use crate::test_support::AppTestDir;

    /// #1392 reopened: on Windows both reads answered nothing for any folder, so below a folder
    /// mount (a disk only these two read: no `Volume` answers for it) the pane showed no figure.
    #[test]
    fn a_local_folder_reads_its_disks_space_on_every_os() {
        let dir = AppTestDir::new("volumes-space-at-folder");
        let folder = dir.app_path().wire();
        assert!(
            super::get_volume_space_at_nearest_folder(&folder).is_some(),
            "the transfer dialog's and the pane's first figure for {folder}"
        );
        let missing = format!("{}/not-yet/created", folder.trim_end_matches('/'));
        assert!(
            super::get_volume_space_at_nearest_folder(&missing).is_some(),
            "a folder the copy creates reads its parent's disk"
        );
        assert!(
            super::live_volume_space(&folder).is_some(),
            "the poller's reading of a mount inside a volume, keyed `mount:<root>`"
        );
    }
}
