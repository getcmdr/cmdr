//! macOS: the POSIX answers, plus BSD flags, xattrs, and NSURL's purgeable-space figure.

use std::path::Path;

pub(crate) use super::unix::{
    HOLDS_NEW_FOLDERS_TO_THE_NAME_RULES, change_time, copy_link, create_dir_with_mode, folder_volume, free_bytes,
    is_ours, link_needs_privilege, link_refused_by_a_fat_driver, mode_of, remove_leaf, set_mode, with_mode,
    write_probe,
};

/// Asked as `access(2)`'s own question about the item, `_DELETE_OK`. It runs the rule `unlink`, `rmdir`,
/// and `rename` run, so it knows what no mode shows: access control entries on the item and its folder,
/// locks, a sticky folder, a read-only disk.
///
/// (Verified on macOS 27.2.1 (APFS) against the `unlink` and `rmdir` that followed, 2026-12-27: 17
/// arrangements of modes, entries, and flags, no mismatch. 0.5 s for 86,000 items, against 2.1 s for
/// `access(W_OK)`.)
pub(crate) fn removal_probe(path: &Path) -> super::RemovalProbe {
    /// `_DELETE_OK` in `sys/unistd.h`, which `libc` doesn't export.
    const DELETE_OK: libc::c_int = 1 << 12;
    refusal_of(access_without_following(path, DELETE_OK))
}

/// Whether anything may be taken out of the folder at `path`, by the folder's own say: [`removal_probe`]'s
/// question about the folder an item is in (`_RMFILE_OK`).
pub(crate) fn folder_removal_probe(path: &Path) -> super::RemovalProbe {
    /// `_RMFILE_OK` in `sys/unistd.h`, which `libc` doesn't export.
    const RMFILE_OK: libc::c_int = 1 << 14;
    refusal_of(access_without_following(path, RMFILE_OK))
}

/// `None` for yes, else the errno.
fn access_without_following(path: &Path, question: libc::c_int) -> Option<i32> {
    use std::os::unix::ffi::OsStrExt as _;

    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let errno = || std::io::Error::last_os_error().raw_os_error();
    // SAFETY: `c_path` is a valid NUL-terminated C string that outlives the call.
    if unsafe { libc::faccessat(libc::AT_FDCWD, c_path.as_ptr(), question, libc::AT_SYMLINK_NOFOLLOW) } == 0 {
        return None;
    }
    match errno() {
        // A macOS too old for the flag: only a link needs it, and goes unasked.
        Some(libc::EINVAL) if !cmdr_fs::disk::symlink_metadata(path).ok()?.is_symlink() => {
            // SAFETY: as above.
            (unsafe { libc::access(c_path.as_ptr(), question) } != 0)
                .then(errno)
                .flatten()
        }
        refused => refused,
    }
}

/// Only a refusal counts: a gone item, or a question the file system doesn't know, stops no delete.
fn refusal_of(errno: Option<i32>) -> super::RemovalProbe {
    match errno {
        Some(errno @ (libc::EACCES | libc::EPERM | libc::EROFS)) => super::RemovalProbe::Refused(errno),
        _ => super::RemovalProbe::Allowed,
    }
}

/// What `lstat` says of a path's BSD flags (`st_flags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BsdFlags {
    /// The flags `lstat` read.
    Read(u32),
    /// `lstat` failed (the entry may be gone).
    Unreadable,
    /// The path holds an interior NUL, so the OS can't be handed it.
    Unrepresentable,
}

/// `lstat(path).st_flags`.
pub(crate) fn bsd_flags(path: &Path) -> BsdFlags {
    use std::ffi::CString;
    use std::mem::MaybeUninit;
    use std::os::unix::ffi::OsStrExt;

    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return BsdFlags::Unrepresentable;
    };
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `c_path` is a valid NUL-terminated C string and `stat` a valid pointer to
    // writable memory the size of a `libc::stat`.
    let result = unsafe { libc::lstat(c_path.as_ptr(), stat.as_mut_ptr()) };
    if result != 0 {
        return BsdFlags::Unreadable;
    }
    // SAFETY: `lstat` returned 0, so it filled the whole struct.
    BsdFlags::Read(unsafe { stat.assume_init() }.st_flags)
}

/// The item's own lock flags: Finder's Locked (`chflags uchg`), and the system and
/// append-only kinds.
pub(crate) fn is_locked_item(path: &Path) -> bool {
    use std::os::macos::fs::MetadataExt;

    const LOCKS: u32 = libc::UF_IMMUTABLE | libc::UF_APPEND | libc::SF_IMMUTABLE | libc::SF_APPEND;
    cmdr_fs::disk::symlink_metadata(path).is_ok_and(|meta| meta.st_flags() & LOCKS != 0)
}

/// Whether `path` wears Finder's Locked (`uchg`) and no system lock beside it.
pub(crate) fn has_owner_lock(path: &Path) -> bool {
    let BsdFlags::Read(flags) = bsd_flags(path) else {
        return false;
    };
    flags & libc::UF_IMMUTABLE != 0 && flags & (libc::SF_IMMUTABLE | libc::SF_APPEND) == 0
}

/// macOS refuses a Locked item's unlink and rename itself (`EPERM`), and that refusal
/// keeps its own flow, so nothing is refused up front here.
pub(crate) fn locked_against_removal(_path: &Path) -> bool {
    false
}

pub(crate) const ASKS_ABOUT_LOCKS: bool = false;

pub(crate) const ASKS_BEFORE_REMOVING: bool = true;

/// NTFS reaches this OS through drivers that differ on the inode and the birth time.
pub(crate) const NTFS_KEEPS_NODE_IDENTITY: bool = false;

/// Not proven for this OS's NTFS drivers, so the name rules' own answer stands.
pub(crate) const NTFS_KEEPS_NAMES_WIN32_REWRITES: bool = false;

/// `NSURLVolumeAvailableCapacityForImportantUsageKey`: free space including
/// what macOS purges on demand, matching Finder and the status bar.
pub(crate) fn important_free_bytes(path: &Path) -> Option<u64> {
    cmdr_local::space::get_volume_space(&path.to_string_lossy())?.available_bytes()
}

/// The extended attribute `name` on `path` (`xattr::get`).
pub(crate) fn read_xattr(path: &Path, name: &str) -> std::io::Result<Option<Vec<u8>>> {
    xattr::get(path, name)
}
