//! What macOS and Linux share: `openat` against the held descriptor.

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// `name` in `folder`, for reading, following no link: one there reads as nothing there.
pub(crate) fn open_in(folder: &File, _real: &Path, name: &OsStr) -> io::Result<File> {
    let name = CString::new(name.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    loop {
        // SAFETY: `name` is NUL-terminated and outlives the call, and `folder` is an open descriptor its `File`
        // owns for the whole call.
        let fd = unsafe {
            libc::openat(
                folder.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd != -1 {
            // SAFETY: `openat` just returned this descriptor and nothing else holds it.
            return Ok(unsafe { File::from_raw_fd(fd) });
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EINTR) => {}
            Some(libc::ELOOP) => return Err(io::ErrorKind::NotFound.into()),
            _ => return Err(error),
        }
    }
}
