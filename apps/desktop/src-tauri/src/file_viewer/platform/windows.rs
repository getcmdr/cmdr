//! Windows: `GetDiskFreeSpaceExW`, already cheap.

use std::path::Path;

use cmdr_fs::volume::SpaceInfo;

/// From `GetDiskFreeSpaceExW` (`cmdr_local::space`).
pub(crate) fn drive_space(dir: &Path) -> Option<SpaceInfo> {
    cmdr_local::space::get_space_info_for_path(dir).ok()
}

/// Windows' sync roots aren't named by folder here yet: an online-only placeholder waits
/// without a provider name.
pub(crate) fn cloud_provider_name(_home: &Path, _path: &Path) -> Option<String> {
    None
}
