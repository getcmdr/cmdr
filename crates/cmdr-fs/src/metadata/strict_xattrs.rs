//! A local item's xattrs, for a decision about its only copy: every refusal comes back as one,
//! ❌ never as "it has none", which is what the lenient readers a copy uses answer.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::Path;

use super::platform;
use super::stream_names::RESOURCE_FORK_XATTR as RESOURCE_FORK;

/// One xattr's value, read whole or not at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XattrValue {
    /// All of it.
    Whole(Vec<u8>),
    /// It went since it was listed.
    Gone,
    /// It's longer than the caller takes: this many bytes.
    Longer(u64),
}

/// The names of the xattrs a copy would carry off the item at `path`, the item itself for a
/// link. One `listxattr`. A disk that has no xattrs answers none.
///
/// # Errors
///
/// When the disk refused to say.
pub fn xattr_names_at(path: &Path) -> io::Result<Vec<OsString>> {
    none_where_unsupported(platform::list_xattrs_at(path))
}

/// [`xattr_names_at`] off the open `file`.
///
/// # Errors
///
/// When the disk refused to say.
pub fn xattr_names_of(file: &File) -> io::Result<Vec<OsString>> {
    none_where_unsupported(platform::list_xattrs(file))
}

/// The xattr `name` of the item at `path`, when it's at most `at_most` bytes.
///
/// # Errors
///
/// When it couldn't be read, or not all of it.
pub fn read_xattr_at(path: &Path, name: &OsStr, at_most: u64) -> io::Result<XattrValue> {
    if name == RESOURCE_FORK {
        return read_fork(&platform::open_for_fork(path)?, at_most);
    }
    platform::read_xattr_at(path, name).map(|value| bounded(value, at_most))
}

/// [`read_xattr_at`] off the open `file`.
///
/// # Errors
///
/// When it couldn't be read, or not all of it.
pub fn read_xattr_of(file: &File, name: &OsStr, at_most: u64) -> io::Result<XattrValue> {
    if name == RESOURCE_FORK {
        return read_fork(file, at_most);
    }
    platform::read_xattr(file, name).map(|value| bounded(value, at_most))
}

/// The whole xattr `name` of the item at `path` itself, a link too; `None` when it has none.
///
/// # Errors
///
/// When it couldn't be read. `Unsupported` on a disk that has no xattrs.
pub fn xattr_at(path: &Path, name: &OsStr) -> io::Result<Option<Vec<u8>>> {
    platform::read_xattr_at(path, name)
}

/// Makes `value` the xattr `name` of the item at `path` itself, a link too. Its Modified date stays,
/// and nothing is made where nothing is.
///
/// # Errors
///
/// When it isn't on the item: what was there is there still. `Unsupported` on a disk that has no
/// xattrs, and for a name this OS has no place for.
pub fn set_xattr_at(path: &Path, name: &OsStr, value: &[u8]) -> io::Result<()> {
    platform::set_xattr_at(path, name, value)
}

/// Takes the xattr `name` off the item at `path` itself, a link too. Its Modified date stays, and one
/// that isn't there is done already.
///
/// # Errors
///
/// As [`set_xattr_at`].
pub fn remove_xattr_at(path: &Path, name: &OsStr) -> io::Result<()> {
    platform::remove_xattr_at(path, name)
}

fn none_where_unsupported(names: io::Result<Vec<OsString>>) -> io::Result<Vec<OsString>> {
    match names {
        Err(error) if error.kind() == io::ErrorKind::Unsupported || platform::is_unsupported(&error) => Ok(Vec::new()),
        names => names,
    }
}

fn bounded(value: Option<Vec<u8>>, at_most: u64) -> XattrValue {
    match value {
        None => XattrValue::Gone,
        Some(value) if value.len() as u64 > at_most => XattrValue::Longer(value.len() as u64),
        Some(value) => XattrValue::Whole(value),
    }
}

/// ❗ Measured, then read in slices: the generic read answers any longer fork with its first
/// 4 KiB (`platform/macos.rs::read_fork`), as if that were all of it.
fn read_fork(file: &File, at_most: u64) -> io::Result<XattrValue> {
    let len = platform::measure_fork(file)?;
    if len > at_most {
        return Ok(XattrValue::Longer(len));
    }
    let cut_short = || io::Error::from(io::ErrorKind::UnexpectedEof);
    let mut value = vec![0; usize::try_from(len).map_err(|_| cut_short())?];
    let mut filled = 0;
    while filled < value.len() {
        match platform::read_fork_at(file, &mut value[filled..], filled)? {
            0 => return Err(cut_short()),
            read => filled += read,
        }
    }
    Ok(XattrValue::Whole(value))
}

#[cfg(all(test, target_os = "macos"))] // resource forks exist only there
#[path = "strict_xattrs_test.rs"]
mod tests;
