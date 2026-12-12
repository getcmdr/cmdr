//! Linux: `statvfs`, already cheap.

use std::path::Path;

use cmdr_fs::volume::SpaceInfo;

/// From `statvfs` (`cmdr_local::space`).
pub(crate) fn drive_space(dir: &Path) -> Option<SpaceInfo> {
    cmdr_local::space::get_space_info_for_path(dir).ok()
}

/// Linux names no provider folders: a cloud-only file there waits without a name.
pub(crate) fn cloud_provider_name(_home: &Path, _path: &Path) -> Option<String> {
    None
}
