//! Volume and location discovery: the favorites, disks, cloud drives, and network shares the
//! volume switcher lists, plus the live mount watching that keeps the list current. Distinct from
//! `file_system/volume/` (the `Volume` trait, `VolumeManager`).
//!
//! This module owns the model every OS publishes (one `LocationInfo`, one `SmbMountInfo`), so the
//! frontend reads one shape everywhere. How each OS finds its mounts is `platform/`, a platform
//! seam (`docs/guides/platform-seams.md`).

mod model;
mod mount_text;
mod platform;

pub use model::{DEFAULT_VOLUME_ID, LocationCategory, LocationInfo, SmbMountInfo, VolumeInfo};
pub(crate) use model::{
    DEVICE_STORAGE_CASE_SENSITIVE, NetworkMount, SERVER_PLACE_CASE_SENSITIVE, SMB_SHARE_CASE_SENSITIVE,
};
pub(crate) use mount_text::os_mount_path;

/// Free and total space for the filesystem holding app path `path`, read at the nearest folder at
/// or above it that exists, `None` when none can be read. A destination the copy will create
/// reads its parent's disk, and below a mount inside a volume that's the mount's (#1392). The
/// local backend's reading, the same one on every OS (`crates/cmdr-local/DETAILS.md` § "Local
/// volume space").
pub fn get_volume_space_at_nearest_folder(path: &str) -> Option<cmdr_fs::volume::SpaceInfo> {
    let native = cmdr_fs::app_path::AppPathBuf::from_wire(path)
        .ok()?
        .to_native_plain()
        .ok()?;
    let folder = native.ancestors().find(|ancestor| ancestor.is_dir())?;
    cmdr_local::space::get_volume_space(folder.to_str()?)
}

// The seam's whole surface, OS-only extras included: `platform/mod.rs` lists and documents it.
pub(crate) use platform::*;
