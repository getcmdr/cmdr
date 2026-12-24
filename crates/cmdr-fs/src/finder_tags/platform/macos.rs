//! macOS: one `listxattr`, and a `getxattr` only for a file that names the tags attribute.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::finder_tags::{FINDER_TAGS_XATTR, TagRef, decode};

/// Room for the attribute names of nearly every file. One with more is asked for its tags
/// outright.
const NAMES_LEN: usize = 1024;

/// Decoded for display, so a value that isn't a plist array of strings reads as no tags.
///
/// Asks for the names first: a `getxattr` that finds nothing costs several times a `listxattr`,
/// and nearly every file carries no tags (`docs/notes/finder-tags-in-the-index-2026-12-24.md`).
pub(crate) fn read_tags(path: &Path) -> Vec<TagRef> {
    if !may_carry_tags(path) {
        return Vec::new();
    }
    match xattr::get(path, FINDER_TAGS_XATTR) {
        Ok(Some(bytes)) => decode(&bytes),
        // No xattr, or a read error: no tags. Purely additive — a file with
        // unreadable tags simply shows none.
        _ => Vec::new(),
    }
}

/// Whether `path` itself (a symlink isn't followed) names the tags attribute. `true` when its
/// names don't fit, so a file with many attributes keeps its tags; `false` when they can't be
/// read, where the value couldn't be either.
fn may_carry_tags(path: &Path) -> bool {
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut names = [0u8; NAMES_LEN];
    // SAFETY: `c_path` is a NUL-terminated string that outlives the call, and `names` is
    // writable for exactly the length passed; the kernel writes no more than that.
    let len = unsafe {
        libc::listxattr(
            c_path.as_ptr(),
            names.as_mut_ptr().cast(),
            names.len(),
            libc::XATTR_NOFOLLOW,
        )
    };
    match usize::try_from(len) {
        Ok(len) => names[..len.min(NAMES_LEN)]
            .split(|byte| *byte == 0)
            .any(|name| name == FINDER_TAGS_XATTR.as_bytes()),
        Err(_) => std::io::Error::last_os_error().raw_os_error() == Some(libc::ERANGE),
    }
}
