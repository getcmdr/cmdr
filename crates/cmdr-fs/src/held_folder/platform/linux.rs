//! Linux: a descriptor that only names a place, and `/proc/self/fd` to say where.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub(crate) use super::unix::{by_its_drive, open_in};

/// `O_PATH`, so a folder nobody may list (search permission alone) still opens, as a path through it does.
pub(crate) fn open_folder(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_DIRECTORY)
        .open(path)
}

pub(crate) fn path_of(folder: &File) -> io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd()))
}
