//! How each OS answers what the viewer host asks of it. A platform seam
//! (`docs/guides/platform-seams.md`).

use std::path::Path;

use cmdr_fs::volume::SpaceInfo;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path) -> Option<SpaceInfo> = drive_space;
}

/// The space of the drive holding `dir` (a folder that exists), cheap enough to ask on every
/// kept copy (`copy_cache.rs`'s budget), `None` when the drive can't be asked.
pub(super) use imp::drive_space;
