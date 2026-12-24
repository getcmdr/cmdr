//! What a removal by path asks of the host: only Windows tells a link to a folder from a file.

use std::io;
use std::path::Path;

#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_family = "wasm", path = "wasm.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path) -> io::Result<()> = remove_file;
}

/// Removes the file or the link at `path`, which is spelled as the OS opens it
/// (`crate::app_path::openable`). A link to a folder goes as the link, broken or not. ❌ Never a
/// folder, an empty one included.
pub(super) use imp::remove_file;
