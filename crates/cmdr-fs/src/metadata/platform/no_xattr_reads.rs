//! The xattr answers of the browser build, which has no files to read any from. A copy hears "none",
//! since there's nothing it could carry; anyone else hears an error, ❌ never an empty list, which
//! would claim the file wears nothing.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::Path;

use super::super::items::Xattr;

/// Nothing a copy could carry.
pub(crate) fn local_xattrs(_file: &File) -> Vec<Xattr> {
    Vec::new()
}

/// Nothing a copy could carry.
pub(crate) fn local_xattr_names(_file: &File) -> Vec<Xattr> {
    Vec::new()
}

/// Nothing a copy could carry.
pub(crate) fn xattrs_at(_path: &Path) -> Vec<Xattr> {
    Vec::new()
}

/// Nothing here can say which xattrs a file has.
pub(crate) fn list_xattrs(_file: &File) -> io::Result<Vec<OsString>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Never reached: nothing here lists a name to read.
pub(crate) fn read_xattr(_file: &File, _name: &OsStr) -> io::Result<Option<Vec<u8>>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// [`list_xattrs`], by path.
pub(crate) fn list_xattrs_at(_path: &Path) -> io::Result<Vec<OsString>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// [`read_xattr`], by path.
pub(crate) fn read_xattr_at(_path: &Path, _name: &OsStr) -> io::Result<Option<Vec<u8>>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Nothing here takes an xattr.
pub(crate) fn set_xattr_at(_path: &Path, _name: &OsStr, _value: &[u8]) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Nothing here has an xattr to take off.
pub(crate) fn remove_xattr_at(_path: &Path, _name: &OsStr) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Never reached: nothing here lists a fork.
pub(crate) fn open_for_fork(_path: &Path) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}
