//! macOS: a folder's descriptor, and `F_GETPATH` to say where it is.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub(crate) use super::unix::{by_its_drive, open_in};

pub(crate) fn open_folder(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(path)
}

pub(crate) fn path_of(folder: &File) -> io::Result<PathBuf> {
    // `F_GETPATH` writes at most `MAXPATHLEN` bytes, its NUL included.
    let mut buffer = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: `folder` is an open descriptor its `File` owns for the whole call, and `buffer` is the `MAXPATHLEN`
    // bytes the command writes into.
    if unsafe { libc::fcntl(folder.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let len = buffer.iter().position(|&byte| byte == 0).unwrap_or(buffer.len());
    buffer.truncate(len);
    Ok(OsString::from_vec(buffer).into())
}
