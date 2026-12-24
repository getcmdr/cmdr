//! macOS: the live readout's figure, NSURL's (purgeable space counted) at `statfs` cost on most
//! calls.

use std::path::Path;

use cmdr_fs::volume::SpaceInfo;

use crate::live_space::live_volume_space;

/// Through `crate::live_space`, which re-asks NSURL only when the `statfs` reading drifts. ❗ No
/// `statvfs` fallback (`live_space_info_for_path` has one): a drive that won't say keeps nothing.
pub(crate) fn drive_space(dir: &Path) -> Option<SpaceInfo> {
    live_volume_space(&dir.to_string_lossy())
}
