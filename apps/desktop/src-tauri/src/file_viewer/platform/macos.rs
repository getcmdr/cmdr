//! macOS: the live readout's figure, NSURL's (purgeable space counted) at `statfs` cost on most
//! calls.

use std::path::Path;

use cmdr_fs::volume::SpaceInfo;

/// Through `cmdr_local::live_space`, which re-asks NSURL only when the `statfs` reading drifts.
pub(crate) fn drive_space(dir: &Path) -> Option<SpaceInfo> {
    cmdr_local::live_space::live_volume_space(&dir.to_string_lossy())
}

/// From the folder the path sits in (`cmdr_fs::cloud_provider::locate`), no I/O.
pub(crate) fn cloud_provider_name(home: &Path, path: &Path) -> Option<String> {
    cmdr_fs::cloud_provider::locate(home, path).map(|found| found.provider.display_name().to_string())
}
