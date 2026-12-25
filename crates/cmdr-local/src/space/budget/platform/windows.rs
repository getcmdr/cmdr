//! Windows: `GetDiskFreeSpaceExW`, already cheap.

use std::path::Path;

use cmdr_fs::volume::SpaceInfo;

use crate::space::get_space_info_for_path;

/// From `GetDiskFreeSpaceExW` (`crate::space`).
pub(crate) fn drive_space(dir: &Path) -> Option<SpaceInfo> {
    get_space_info_for_path(dir).ok()
}
