//! Following a folder that landed under another name than its own: the redirects a local copy
//! decides along the way, applied to every path below them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Rewrites `dest` by replacing the longest ancestor that appears as a key in
/// `dir_remap` with its mapped value. Used to follow a folder→file Rename
/// redirect: once the subtree root `<dest>/name` is redirected to
/// `<dest>/name (1)`, every child path `<dest>/name/child` becomes
/// `<dest>/name (1)/child`. Returns `dest` unchanged when no ancestor is
/// remapped (the common case, so the map is almost always empty).
///
/// A path that IS a key maps to the mapped value itself, which is how a
/// self-collision on a plain FILE redirects. `to.join("")` would append a
/// trailing separator and the copy would then fail to finalize against
/// `photo (1).jpg/`, so the empty suffix is its own arm.
pub(in crate::transfer) fn apply_dir_remap(dest: &Path, dir_remap: &HashMap<PathBuf, PathBuf>) -> PathBuf {
    if dir_remap.is_empty() {
        return dest.to_path_buf();
    }
    // The deepest mapped ancestor, so nested redirects compose correctly. Looked up, ❌ never
    // searched: duplicating a big selection in place maps every item of it (#2462).
    match dest.ancestors().find_map(|above| Some((above, dir_remap.get(above)?))) {
        Some((from, to)) => {
            // `strip_prefix` can't fail here: `from` is one of its ancestors.
            let suffix = dest.strip_prefix(from).unwrap_or(Path::new(""));
            if suffix.as_os_str().is_empty() {
                to.clone()
            } else {
                // allowed-std-join: the local copy engine's native paths
                to.join(suffix)
            }
        }
        None => dest.to_path_buf(),
    }
}
