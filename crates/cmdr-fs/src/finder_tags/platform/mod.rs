//! How each OS reads a local file's Finder tags. A platform seam
//! (`docs/guides/platform-seams.md`).

use std::path::Path;

use super::TagRef;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path) -> Vec<TagRef> = read_tags;
}

/// The Finder tags on the native `path`, empty where there are none or they can't be read.
pub(super) use imp::read_tags;
