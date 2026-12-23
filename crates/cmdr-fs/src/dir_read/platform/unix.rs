//! macOS and Linux: `opendir` / `readdir` / `closedir` over libc, with `closedir`'s answer
//! returned instead of asserted.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;

use super::super::{Kind, ReadDir};
use super::SizedListing;
use crate::file_identity::DeviceId;

/// Closes a stream and answers the OS's verdict. Production's is [`closedir`]; a test
/// swaps in one that refuses, since no test can pull a drive.
pub(crate) type Closer = fn(NonNull<libc::DIR>) -> io::Result<()>;

pub(crate) const CLOSEDIR: Closer = closedir;

fn closedir(dir: NonNull<libc::DIR>) -> io::Result<()> {
    // SAFETY: `dir` came from a successful `opendir` / `fdopendir` and `Stream::close`
    // takes it out of the stream before calling, so it's closed exactly once.
    if unsafe { libc::closedir(dir.as_ptr()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) struct Stream {
    /// `None` once closed.
    dir: Option<NonNull<libc::DIR>>,
    closer: Closer,
}

// SAFETY: the stream owns its `DIR` outright, and every call that touches it takes
// `&mut self`, so moving it to another thread never shares it. `std`'s own `DirStream` is
// `Send` on the same grounds.
unsafe impl Send for Stream {}

impl Stream {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        Self::open_closing_with(path, closedir)
    }

    pub(crate) fn open_closing_with(path: &Path, closer: Closer) -> io::Result<Self> {
        let c_path =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: `c_path` is a valid NUL-terminated string that outlives the call.
        let dir = unsafe { libc::opendir(c_path.as_ptr()) };
        match NonNull::new(dir) {
            Some(dir) => Ok(Self { dir: Some(dir), closer }),
            None => Err(io::Error::last_os_error()),
        }
    }

    /// A stream over an already-open folder descriptor, which it takes ownership of.
    pub(crate) fn from_fd(fd: OwnedFd, closer: Closer) -> io::Result<Self> {
        let raw = fd.into_raw_fd();
        // SAFETY: `raw` is an open descriptor we own (just released from an `OwnedFd`);
        // on success the `DIR` owns it and `closedir` closes it.
        let dir = unsafe { libc::fdopendir(raw) };
        match NonNull::new(dir) {
            Some(dir) => Ok(Self { dir: Some(dir), closer }),
            None => {
                let err = io::Error::last_os_error();
                // SAFETY: `fdopendir` failed, so `raw` is still ours alone; re-owning it
                // closes it on drop.
                drop(unsafe { OwnedFd::from_raw_fd(raw) });
                Err(err)
            }
        }
    }

    pub(crate) fn raw_fd(&self) -> Option<RawFd> {
        // SAFETY: `dir` is an open stream (closing takes it out of the option).
        self.dir.map(|dir| unsafe { libc::dirfd(dir.as_ptr()) })
    }

    /// One `fstat` on the open stream: no path to resolve.
    pub(crate) fn device(&self) -> Option<DeviceId> {
        let fd = self.raw_fd()?;
        let mut stat = MaybeUninit::<libc::stat>::uninit();
        // SAFETY: `fd` is the open stream's own descriptor (closing takes the stream out), and
        // `stat` is a writable `stat` the kernel fills on success.
        if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: `fstat` returned 0, so it initialized `stat`.
        let stat = unsafe { stat.assume_init() };
        // As `MetadataExt::dev` widens it, so the two compare.
        #[allow(clippy::unnecessary_cast, reason = "macOS' `dev_t` is a signed 32-bit")]
        Some(DeviceId::from_raw(stat.st_dev as u64))
    }

    pub(crate) fn next_raw(&mut self) -> Option<io::Result<RawEntry>> {
        let dir = self.dir?;
        loop {
            set_errno(0);
            // SAFETY: `dir` is an open stream used from this one thread (`&mut self`).
            let ent = unsafe { libc::readdir(dir.as_ptr()) };
            if ent.is_null() {
                // NULL with `errno` still zero is the end; anything else is a read error.
                let err = io::Error::last_os_error();
                return match err.raw_os_error() {
                    Some(0) | None => None,
                    Some(_) => Some(Err(err)),
                };
            }
            // SAFETY: a non-NULL `readdir` answer points at a valid `dirent` that lives
            // until the next `readdir` / `closedir` on this stream; we copy out of it
            // before either.
            let ent = unsafe { &*ent };
            // SAFETY: `d_name` is NUL-terminated within the `dirent`.
            let name = unsafe { CStr::from_ptr(ent.d_name.as_ptr()) }.to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            return Some(Ok(RawEntry {
                name: OsStr::from_bytes(name).to_os_string(),
                kind: kind_of(ent.d_type),
            }));
        }
    }

    /// Closes the stream once; later calls answer `Ok`. The stream is released whatever the
    /// OS answers: POSIX leaves a failed `closedir`'s stream unusable, so there's nothing to
    /// retry.
    pub(crate) fn close(&mut self) -> io::Result<()> {
        match self.dir.take() {
            Some(dir) => match (self.closer)(dir) {
                // An interrupted close released the stream all the same (`std` agrees).
                Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
                other => other,
            },
            None => Ok(()),
        }
    }
}

pub(crate) use crate::app_path::exact_spelling as as_listed;

/// See the re-export in `mod.rs`.
pub(crate) fn list_with_sizes(_folder: &Path) -> SizedListing {
    SizedListing::NotOffered
}

fn kind_of(d_type: u8) -> Option<Kind> {
    match d_type {
        libc::DT_DIR => Some(Kind::Dir),
        libc::DT_REG => Some(Kind::File),
        libc::DT_LNK => Some(Kind::Symlink),
        libc::DT_UNKNOWN => None,
        _ => Some(Kind::Other),
    }
}

fn set_errno(value: i32) {
    // SAFETY: the slot is this thread's `errno`, always valid to write.
    unsafe { *super::imp::errno_slot() = value };
}

pub(crate) struct RawEntry {
    pub(crate) name: OsString,
    /// `None` where the filesystem didn't say (`DT_UNKNOWN`).
    pub(crate) kind: Option<Kind>,
}

impl RawEntry {
    pub(crate) fn metadata(&self, root: &Path) -> io::Result<std::fs::Metadata> {
        std::fs::symlink_metadata(root.join(&self.name))
    }
}

/// `std`'s algorithm, descriptor-relative: open each folder `O_NOFOLLOW`, unlink its
/// children by name against that descriptor, then remove the folder from its parent's.
pub(crate) fn remove_dir_all(path: &Path) -> io::Result<()> {
    remove_dir_all_closing_with(path, CLOSEDIR)
}

pub(crate) fn remove_dir_all_closing_with(path: &Path, closer: Closer) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return std::fs::remove_file(path);
    }
    let c_path = cstring(path.as_os_str().as_bytes())?;
    remove_tree(None, &c_path, path, closer)
}

fn cstring(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

fn cvt(r: libc::c_int) -> io::Result<()> {
    if r == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn ignore_not_found(r: io::Result<()>) -> io::Result<()> {
    match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn at(parent: Option<RawFd>) -> RawFd {
    parent.unwrap_or(libc::AT_FDCWD)
}

/// Removes the folder `name` (relative to `parent`, or the working directory at the top)
/// and its contents. `shown` is its path, for the listing's close log.
fn remove_tree(parent: Option<RawFd>, name: &CStr, shown: &Path, closer: Closer) -> io::Result<()> {
    // SAFETY: `name` is NUL-terminated and outlives the call; `at(parent)` is either
    // `AT_FDCWD` or the open descriptor of the listing our caller still holds.
    let fd = unsafe {
        libc::openat(
            at(parent),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd == -1 {
        let err = io::Error::last_os_error();
        return match (err.raw_os_error(), parent) {
            // Not a folder (or turned into a link meanwhile): unlink it, don't descend.
            (Some(libc::ENOTDIR | libc::ELOOP), Some(parent)) => {
                // SAFETY: as for `openat` above.
                cvt(unsafe { libc::unlinkat(parent, name.as_ptr(), 0) })
            }
            _ => Err(err),
        };
    }
    // SAFETY: `openat` just returned this descriptor and nothing else holds it.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let listing = ReadDir::new(shown, Stream::from_fd(owned, closer)?);
    let dir_fd = listing
        .stream
        .raw_fd()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    for child in listing {
        let child = child?;
        let child_name = cstring(child.file_name_ref().as_bytes())?;
        let is_dir = match child.raw.kind {
            Some(kind) => kind == Kind::Dir,
            // The filesystem didn't say: ask, not following a link.
            None => match child.file_type() {
                Ok(ft) => ft.is_dir(),
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            },
        };
        let removed = if is_dir {
            remove_tree(Some(dir_fd), &child_name, &child.path(), closer)
        } else {
            // SAFETY: `child_name` is NUL-terminated; `dir_fd` belongs to `listing`, which
            // the loop owns until it ends.
            cvt(unsafe { libc::unlinkat(dir_fd, child_name.as_ptr(), 0) })
        };
        ignore_not_found(removed)?;
    }
    // The listing (and its descriptor) closed when the loop ended; a refused close was logged.
    // SAFETY: `name` is NUL-terminated; `at(parent)` as for `openat` above.
    let removed = cvt(unsafe { libc::unlinkat(at(parent), name.as_ptr(), libc::AT_REMOVEDIR) });
    if parent.is_some() {
        ignore_not_found(removed)
    } else {
        removed
    }
}
