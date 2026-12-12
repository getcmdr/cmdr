//! How each OS answers what the viewer host asks of it. A platform seam
//! (`docs/guides/platform-seams.md`).

use std::path::Path;

use cmdr_fs::volume::SpaceInfo;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

const _: fn(&Path) -> Option<SpaceInfo> = drive_space;
const _: fn(&Path, &Path) -> Option<String> = cloud_provider_name;

/// The space of the drive holding `dir` (a folder that exists), cheap enough to ask on every
/// kept copy (`copy_cache.rs`'s budget), `None` when the drive can't be asked.
pub(super) use imp::drive_space;

/// The name a person knows the cloud provider holding native `path` by ("OneDrive", "iCloud
/// Drive"), read off the path alone with `home` as where the cloud folders live; `None` where
/// Cmdr doesn't know the folder, and on an OS whose provider folders it doesn't name.
pub(super) use imp::cloud_provider_name;
