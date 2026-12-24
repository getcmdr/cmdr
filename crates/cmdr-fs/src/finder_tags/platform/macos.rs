//! macOS: one `listxattr`, and a `getxattr` only for a file that names the tags attribute.

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::finder_tags::{FINDER_TAGS_XATTR, TagRef, decode};

pub(crate) const HAS_FINDER_TAGS: bool = true;

/// Room for the attribute names of nearly every file. One with more is asked for its tags
/// outright.
const NAMES_LEN: usize = 1024;

/// Decoded for display, so a value that isn't a plist array of strings reads as no tags. A path
/// that can't be asked is an error, which is not the same as carrying none.
///
/// Asks for the names first: a `getxattr` that finds nothing costs several times a `listxattr`,
/// and nearly every file carries no tags (`docs/notes/finder-tags-in-the-index-2026-12-24.md`).
pub(crate) fn try_read_tags(path: &Path) -> io::Result<Vec<TagRef>> {
    if !may_carry_tags(path)? {
        return Ok(Vec::new());
    }
    Ok(xattr::get(path, FINDER_TAGS_XATTR)?.map_or_else(Vec::new, |bytes| decode(&bytes)))
}

/// Whether `path` itself (a symlink isn't followed) names the tags attribute. `true` when its
/// names don't fit, so a file with many attributes keeps its tags.
fn may_carry_tags(path: &Path) -> io::Result<bool> {
    let c_path = CString::new(path.as_os_str().as_bytes())?;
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
        Ok(len) => Ok(names[..len.min(NAMES_LEN)]
            .split(|byte| *byte == 0)
            .any(|name| name == FINDER_TAGS_XATTR.as_bytes())),
        Err(_) => match io::Error::last_os_error() {
            e if e.raw_os_error() == Some(libc::ERANGE) => Ok(true),
            // A filesystem with no attributes at all.
            e if e.raw_os_error() == Some(libc::ENOTSUP) => Ok(false),
            e => Err(e),
        },
    }
}
