//! Which standard home folders the walk takes early, and where each OS keeps them. A platform
//! seam (`docs/guides/platform-seams.md`): one arm per OS, picked below.

use std::path::{Path, PathBuf};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path) -> Vec<PathBuf> = standard_home_folders;
}

/// The home folders worth walking before the rest of home, in order. Each one is taken only
/// when it exists AND has something in it: an untouched `~/Movies` would otherwise sit ahead of
/// a folder the user actually keeps things in.
pub(super) use imp::standard_home_folders;

/// The English names in walk order, where macOS and Windows keep the folders.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const ENGLISH: [&str; 6] = ["Downloads", "Documents", "Desktop", "Pictures", "Movies", "Music"];
