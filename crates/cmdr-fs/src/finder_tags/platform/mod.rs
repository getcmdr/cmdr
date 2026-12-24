//! How each OS reads a local file's Finder tags. A platform seam
//! (`docs/guides/platform-seams.md`).

use std::io;
use std::path::Path;

use super::TagRef;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path) -> io::Result<Vec<TagRef>> = try_read_tags;
    let _: bool = HAS_FINDER_TAGS;
}

/// Whether files carry Finder tags here at all.
pub(super) use imp::HAS_FINDER_TAGS;
/// The Finder tags on the native `path`, empty where there are none.
pub(super) use imp::try_read_tags;
