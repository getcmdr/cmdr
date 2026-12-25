//! Windows: a folder held without sharing its delete right, so nothing on the way to it can be swapped, and the
//! file's own handle asked where it is, since the name in the folder still can.

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_NAME_NORMALIZED, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFinalPathNameByHandleW,
    VOLUME_NAME_DOS,
};

pub(crate) fn open_folder(path: &Path) -> io::Result<File> {
    let folder = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        // What lets `CreateFileW` open a folder at all.
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(crate::disk::openable(path)?)?;
    match folder.metadata()?.is_dir() {
        true => Ok(folder),
        false => Err(io::ErrorKind::NotADirectory.into()),
    }
}

pub(crate) fn path_of(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 512];
    loop {
        let len = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        // SAFETY: `file` is an open handle its `File` owns for the whole call, and `buffer` holds `len` units; an
        // answer of `len` or more is the length it needs (with its NUL), with nothing written.
        let written = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                len,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        if written == 0 {
            return Err(io::Error::last_os_error());
        }
        if written < buffer.len() {
            return Ok(OsString::from_wide(&buffer[..written]).into());
        }
        buffer = vec![0u16; written + 1];
    }
}

pub(crate) fn open_in(_folder: &File, real: &Path, name: &OsStr) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(crate::disk::openable(&real.join(name))?)?;
    // A link was followed by the open, so the handle is somewhere else.
    match path_of(&file)?.parent() == Some(real) {
        true => Ok(file),
        false => Err(io::ErrorKind::NotFound.into()),
    }
}
