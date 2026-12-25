//! The browser build has no local folders to hold.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) fn open_folder(_path: &Path) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn by_its_drive(_asked: &Path, real: &Path) -> PathBuf {
    real.to_path_buf()
}

pub(crate) fn path_of(_folder: &File) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn open_in(_folder: &File, _real: &Path, _name: &OsStr) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
}
