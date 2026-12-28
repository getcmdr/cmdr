//! macOS: BSD user flags (`st_flags`, `lchflags`), ACLs read and written without following a
//! link, birth dates (`setattrlist` by path, `FileTimesExt` by fd), and the removal blockers
//! those flags and ACLs make; and "Change attributes"'s read and write of the mode and the
//! flags, never through a link.

use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::path::Path;
use std::time::SystemTime;

use super::super::attribute_steps::AttributeSyscalls;
use super::super::local_attributes::{kind_of, refused_read, unsupported, write_through};
use super::super::{
    AttributeModel, AttributeState, AttributeWriteError, ClassOutcome, DosAttributes, LandedMetadata, MODE_BITS,
    MetadataCaps, MetadataClasses, OwnerIds, RemovalLock, StagedItem, StagedTimes, Unblock, UserFlags, Xattr,
};
use crate::file_identity::FileId;
use crate::log_private::LogPrivate;
use crate::volume::EntryKind;

pub use super::unix::Acl;
pub(crate) use super::unix::{
    list_xattrs, list_xattrs_at, local_xattr_names, mode_of, open_for_fork, open_parent_folder, probe_umask,
    read_xattr, read_xattr_at, remove_xattr_at, set_xattr_at, write_mode_at, write_mode_staged, write_xattrs,
    xattrs_at,
};

/// The xattr macOS stamps on every file a process writes. The kernel ignores a
/// write of it (verified on macOS 27.0, `xattr -w` then `-p` reads back the
/// writer's own value, 2026-10-11), so copying it costs a read and a write for
/// nothing: a copy never carries it.
const PROVENANCE_XATTR: &str = "com.apple.provenance";

/// Everything but provenance.
pub(crate) fn carries_xattr(name: &OsString) -> bool {
    name != PROVENANCE_XATTR
}

/// The resource fork, the one xattr macOS reads and writes in slices: `fgetxattr` and
/// `fsetxattr` take a position for it alone.
const RESOURCE_FORK: &std::ffi::CStr = c"com.apple.ResourceFork";

/// The most of a streamed fork in memory at once (the chunked copy's own chunk size).
const FORK_CHUNK: usize = 1 << 20;

/// Every carried xattr, read whole, the resource fork included, read in slices: the generic
/// read gets only its first 4 KiB (below).
pub(crate) fn local_xattrs(file: &File) -> Vec<Xattr> {
    super::unix::local_xattrs_with(file, |name| is_fork(name).then(|| read_fork(file, u64::MAX))).0
}

/// [`local_xattrs`], except a resource fork past the threshold, measured instead. Only a file
/// listing a fork pays the call measuring it.
pub(crate) fn local_xattrs_leaving_large_fork(file: &File) -> (Vec<Xattr>, Option<u64>) {
    super::unix::local_xattrs_with(file, |name| {
        is_fork(name).then(|| read_fork(file, super::super::FORK_STREAM_THRESHOLD))
    })
}

fn is_fork(name: &std::ffi::OsStr) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    name.as_bytes() == RESOURCE_FORK.to_bytes()
}

/// `file`'s resource fork, read whole when it's at most `whole_up_to` bytes, else measured.
///
/// ❗ Never through the `xattr` crate: it reads into a 4 KiB buffer first and grows it only on
/// `ERANGE`, but macOS answers a short buffer on the fork with the fork's first bytes, so the
/// crate hands back 4 KiB of any larger fork as if it were all of it (verified on macOS 26.5,
/// APFS, a 100,000-byte fork read back 4,096, 2026-12-15). The fork is measured first and read
/// in slices to its end.
fn read_fork(file: &File, whole_up_to: u64) -> super::unix::OwnRead {
    use super::unix::OwnRead;
    let Some(len) = fork_len(file) else {
        log::debug!(target: "metadata", "couldn't measure a resource fork: {}", std::io::Error::last_os_error());
        return OwnRead::Lost;
    };
    if len > whole_up_to {
        return OwnRead::Left(len);
    }
    let Ok(len) = usize::try_from(len) else {
        return OwnRead::Lost;
    };
    let mut value = vec![0u8; len];
    let mut filled = 0;
    while filled < len {
        match read_fork_at(file, &mut value[filled..], filled) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(e) => {
                log::debug!(target: "metadata", "couldn't read a resource fork at {filled}: {e}");
                return OwnRead::Lost;
            }
        }
    }
    // A fork that shrank since it was measured: what it holds now.
    value.truncate(filled);
    OwnRead::Value(value)
}

/// The length of `file`'s resource fork; `None` when it can't be measured.
fn fork_len(file: &File) -> Option<u64> {
    use std::os::fd::AsRawFd as _;
    // SAFETY: a null buffer with size 0 asks only for the length, so nothing is written;
    // `RESOURCE_FORK` is NUL-terminated, and the fd is open for the borrow of `file`.
    let len = unsafe { libc::fgetxattr(file.as_raw_fd(), RESOURCE_FORK.as_ptr(), std::ptr::null_mut(), 0, 0, 0) };
    u64::try_from(len).ok()
}

/// [`fork_len`], with why it can't be measured.
pub(crate) fn measure_fork(file: &File) -> std::io::Result<u64> {
    fork_len(file).ok_or_else(std::io::Error::last_os_error)
}

/// Up to `buf.len()` bytes of `file`'s resource fork from `position` into `buf`: how many,
/// `0` past its end.
pub(crate) fn read_fork_at(file: &File, buf: &mut [u8], position: usize) -> std::io::Result<usize> {
    use std::os::fd::AsRawFd as _;
    let position = u32::try_from(position)
        .map_err(|_| std::io::Error::other("a resource fork past the 4 GiB macOS can address"))?;
    // SAFETY: `buf` is a live, writable buffer of `buf.len()` bytes; `RESOURCE_FORK` is
    // NUL-terminated; the fd is open for the borrow of `file`.
    let read = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            RESOURCE_FORK.as_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            position,
            0,
        )
    };
    usize::try_from(read).map_err(|_| std::io::Error::last_os_error())
}

/// Where a fork streams to: the staged file's fd, or a path (a folder, a link's own), never
/// followed.
enum ForkTarget {
    Fd(std::os::fd::RawFd),
    Path(std::ffi::CString),
}

impl ForkTarget {
    fn of(item: StagedItem<'_>) -> std::io::Result<Self> {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::ffi::OsStrExt as _;
        match item {
            StagedItem::File(file) => Ok(Self::Fd(file.as_raw_fd())),
            StagedItem::Path(path) | StagedItem::Link(path) => {
                Ok(Self::Path(std::ffi::CString::new(path.as_os_str().as_bytes())?))
            }
        }
    }

    fn write(&self, bytes: &[u8], position: u32) -> std::io::Result<()> {
        let written = match self {
            // SAFETY: `bytes` is a live buffer of `bytes.len()` bytes, only read; `RESOURCE_FORK`
            // is NUL-terminated; the fd belongs to the staged file the caller holds open.
            Self::Fd(fd) => unsafe {
                libc::fsetxattr(
                    *fd,
                    RESOURCE_FORK.as_ptr(),
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    position,
                    0,
                )
            },
            // SAFETY: as above, with `path` a NUL-terminated `CString` this target owns.
            Self::Path(path) => unsafe {
                libc::setxattr(
                    path.as_ptr(),
                    RESOURCE_FORK.as_ptr(),
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    position,
                    libc::XATTR_NOFOLLOW,
                )
            },
        };
        if written == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    /// Removes the fork, best effort: one already there would keep a longer tail past what a
    /// stream writes, and one cut short by a refusal is worse than none.
    fn remove(&self) {
        let removed = match self {
            // SAFETY: `RESOURCE_FORK` is NUL-terminated and the fd is the caller's open staged file.
            Self::Fd(fd) => unsafe { libc::fremovexattr(*fd, RESOURCE_FORK.as_ptr(), 0) },
            // SAFETY: both strings are NUL-terminated, the path owned by this target.
            Self::Path(path) => unsafe {
                libc::removexattr(path.as_ptr(), RESOURCE_FORK.as_ptr(), libc::XATTR_NOFOLLOW)
            },
        };
        if removed != 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::ENOATTR) {
                log::debug!(target: "metadata", "couldn't clear a resource fork: {e}");
            }
        }
    }
}

/// `len` bytes of `source`'s resource fork onto `item`, at most [`FORK_CHUNK`] in memory at
/// once. A refused or unreadable chunk removes what landed: a fork cut short is worse than
/// none, and the loss is the `Refused` this answers.
pub(crate) fn stream_fork(source: &File, len: u64, item: StagedItem<'_>) -> ClassOutcome {
    let Ok(len) = u32::try_from(len) else {
        // `fgetxattr`'s position is 32 bits, so a fork past 4 GiB can't be read in slices.
        log::warn!(target: "metadata", "a {len}-byte resource fork is past the 4 GiB macOS can stream; left behind");
        return ClassOutcome::Refused;
    };
    let target = match ForkTarget::of(item) {
        Ok(target) => target,
        Err(e) => {
            log::debug!(target: "metadata", "couldn't name the resource fork's destination: {e}");
            return ClassOutcome::Refused;
        }
    };
    target.remove();
    let mut chunk = vec![0u8; FORK_CHUNK.min(len as usize)];
    let mut position: u32 = 0;
    while position < len {
        let want = chunk.len().min((len - position) as usize);
        let read = match read_fork_at(source, &mut chunk[..want], position as usize) {
            Ok(0) => break, // the fork shrank under the copy: what it holds now has landed
            Ok(read) => read,
            Err(e) => {
                log::debug!(target: "metadata", "couldn't read a resource fork at {position}: {e}");
                target.remove();
                return ClassOutcome::Refused;
            }
        };
        if let Err(e) = target.write(&chunk[..read], position) {
            log::debug!(target: "metadata", "couldn't write a resource fork at {position}: {e}");
            target.remove();
            return super::refusal(&e);
        }
        note_fork_chunk(read);
        // `read <= want <= len - position`, so this can't pass `len`.
        position += u32::try_from(read).expect("a read is at most one chunk, under 4 GiB");
    }
    ClassOutcome::Kept
}

#[cfg(test)]
thread_local! {
    static LARGEST_FORK_CHUNK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn note_fork_chunk(_bytes: usize) {
    #[cfg(test)]
    LARGEST_FORK_CHUNK.with(|largest| largest.set(largest.get().max(_bytes)));
}

/// Test seam: the most bytes of a fork one chunk of [`stream_fork`] held on this thread.
#[cfg(test)]
pub(crate) fn largest_fork_chunk_on_this_thread() -> usize {
    LARGEST_FORK_CHUNK.with(std::cell::Cell::get)
}

impl UserFlags {
    const BSD_BITS: [(UserFlags, u32); 4] = [
        (UserFlags::HIDDEN, libc::UF_HIDDEN),
        (UserFlags::LOCKED, libc::UF_IMMUTABLE),
        (UserFlags::APPEND_ONLY, libc::UF_APPEND),
        (UserFlags::NO_DUMP, libc::UF_NODUMP),
    ];

    /// The set's bits out of a raw `st_flags` word; every other bit is ignored.
    pub(in crate::metadata) fn from_bsd(raw: u32) -> Self {
        Self::from_st_flags(raw)
    }

    /// The raw `st_flags` bits of this set.
    pub(in crate::metadata) fn to_bsd(self) -> u32 {
        Self::BSD_BITS
            .iter()
            .filter(|(flag, _)| self.contains(*flag))
            .fold(0, |raw, (_, bit)| raw | bit)
    }
}

/// `path`'s own flags word (never a symlink's target's).
fn read_raw(path: &Path) -> std::io::Result<u32> {
    use std::os::macos::fs::MetadataExt as _;
    std::fs::symlink_metadata(path).map(|meta| meta.st_flags())
}

// `lchflags(2)` is in libSystem, but the `libc` this workspace locks doesn't
// declare it yet.
unsafe extern "C" {
    fn lchflags(path: *const libc::c_char, flags: libc::c_uint) -> libc::c_int;
}

/// Sets `path`'s own flags word to exactly `raw` (`lchflags`, never following a link).
fn write_raw(path: &Path, raw: u32) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    // SAFETY: `c_path` is a NUL-terminated path that outlives the call, `lchflags`
    // reads nothing else, and the declaration above matches its libSystem signature.
    if unsafe { lchflags(c_path.as_ptr(), raw) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

pub(crate) fn flags_of(meta: &Metadata) -> UserFlags {
    use std::os::macos::fs::MetadataExt as _;
    UserFlags::from_bsd(meta.st_flags())
}

pub(crate) fn add_flags(path: &Path, flags: UserFlags) -> ClassOutcome {
    match read_raw(path).and_then(|raw| write_raw(path, raw | flags.to_bsd())) {
        Ok(()) => ClassOutcome::Kept,
        Err(e) => {
            log::debug!(target: "metadata", "couldn't set the flags on {}: {e}", LogPrivate::path(path));
            ClassOutcome::Refused
        }
    }
}

/// Sets `path`'s own four user flags ([`UserFlags`]) to exactly `flags`, never through a link,
/// keeping every other `st_flags` bit as it reads. ❗ Never the bare `to_bsd()` word: the rest
/// holds `UF_COMPRESSED` (a decmpfs file without it reads as empty), `UF_TRACKED`,
/// `UF_DATAVAULT`, and the `SF_*` bits, which only a read-modify-write keeps.
fn set_user_flags(path: &Path, flags: UserFlags) -> std::io::Result<()> {
    let managed = (UserFlags::HIDDEN | UserFlags::LOCKED | UserFlags::APPEND_ONLY | UserFlags::NO_DUMP).to_bsd();
    let raw = read_raw(path)?;
    write_raw(path, (raw & !managed) | flags.to_bsd())
}

/// Whether a raw `st_flags` word holds a system flag only root clears (`schg`, `sappnd`).
fn wears_system_lock(raw: u32) -> bool {
    raw & (libc::SF_IMMUTABLE | libc::SF_APPEND) != 0
}

/// `chmod` of `path` itself, never through a link: `fchmodat` with `AT_SYMLINK_NOFOLLOW`.
fn set_mode_nofollow(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let mode = libc::mode_t::try_from(mode).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    // SAFETY: `c_path` is a NUL-terminated path that outlives the call, which only reads it.
    if unsafe { libc::fchmodat(libc::AT_FDCWD, c_path.as_ptr(), mode, libc::AT_SYMLINK_NOFOLLOW) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

pub(crate) fn read_acl(path: &Path) -> Option<Acl> {
    match exacl::getfacl(path, exacl::AclOption::SYMLINK_ACL) {
        Ok(entries) if !entries.is_empty() => Some(Acl(entries)),
        Ok(_) => None,
        Err(e) => {
            log::debug!(target: "metadata", "couldn't read the ACL of {}: {e}", LogPrivate::path(path));
            None
        }
    }
}

pub(crate) fn write_acl(path: &Path, acl: &Acl) -> ClassOutcome {
    match exacl::setfacl(&[path], &acl.0, exacl::AclOption::SYMLINK_ACL) {
        Ok(()) => ClassOutcome::Kept,
        Err(e) => {
            log::debug!(target: "metadata", "couldn't set the ACL on {}: {e}", LogPrivate::path(path));
            ClassOutcome::Refused
        }
    }
}

pub(crate) fn clear_blockers(path: &Path) -> Unblock {
    super::super::note_helper_call();
    let Ok(raw) = read_raw(path) else {
        return Unblock::NothingToClear;
    };
    if raw & (libc::SF_IMMUTABLE | libc::SF_APPEND) != 0 {
        return Unblock::Refused;
    }
    let mut cleared = LandedMetadata::default();
    let blocking = UserFlags::from_bsd(raw).intersection(UserFlags::RENAME_BLOCKERS);
    if !blocking.is_empty() {
        if let Err(e) = write_raw(path, raw & !blocking.to_bsd()) {
            log::debug!(target: "metadata", "couldn't unlock {}: {e}", LogPrivate::path(path));
            return Unblock::Refused;
        }
        cleared.flags = blocking;
    }
    match exacl::getfacl(path, exacl::AclOption::SYMLINK_ACL) {
        Ok(entries) if !entries.is_empty() => {
            if let Err(e) = exacl::setfacl(&[path], &[], exacl::AclOption::SYMLINK_ACL) {
                log::debug!(target: "metadata", "couldn't strip the ACL of {}: {e}", LogPrivate::path(path));
                return Unblock::Refused;
            }
            cleared.acl = Some(Acl(entries));
        }
        Ok(_) => {}
        Err(e) => log::debug!(target: "metadata", "couldn't read the ACL of {}: {e}", LogPrivate::path(path)),
    }
    if cleared.is_empty() {
        Unblock::NothingToClear
    } else {
        Unblock::Cleared(cleared)
    }
}

pub(crate) fn removal_lock(path: &Path) -> RemovalLock {
    let Ok(raw) = read_raw(path) else {
        return RemovalLock::Free;
    };
    lock_of(raw, || acl_denies_removal(path))
}

/// [`removal_lock`] off an `lstat` the caller already holds: the flags come with it, so only
/// an item whose flags don't decide pays the ACL read.
pub(crate) fn removal_lock_of(path: &Path, lstat: &Metadata) -> RemovalLock {
    use std::os::macos::fs::MetadataExt as _;
    lock_of(lstat.st_flags(), || acl_denies_removal(path))
}

/// [`removal_lock_of`] for an item a [`folder_acls`] read covered: one that wears no ACL
/// pays no ACL read at all.
pub(crate) fn removal_lock_given_acl(path: &Path, lstat: &Metadata, wears_acl: bool) -> RemovalLock {
    use std::os::macos::fs::MetadataExt as _;
    lock_of(lstat.st_flags(), || wears_acl && acl_denies_removal(path))
}

/// Each entry's name and an ACL's presence, nothing else.
const ACL_PRESENCE: crate::attr_buf::Request = crate::attr_buf::Request::new(&[
    crate::attr_buf::Attr::Error,
    crate::attr_buf::Attr::Name,
    crate::attr_buf::Attr::ExtendedSecurity,
]);

/// Which entries of `folder` wear an ACL, in one `getattrlistbulk` pass (a few calls for
/// 200,000 entries, where `exacl::getfacl` is three syscalls an item). `None` when the folder
/// can't be read that way, holds more than `max_entries`, a record is in doubt, or `stop`
/// says so between batches. An entry whose record errored is left out, so its caller asks
/// it alone.
pub(crate) fn folder_acls(
    folder: &Path,
    max_entries: usize,
    stop: &dyn Fn() -> bool,
) -> Option<std::collections::HashMap<OsString, bool>> {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let dir = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY)
        .open(folder)
        .ok()?;
    // 64 KiB, in `u64`s so the allocation is 8-aligned (`cmdr-local`'s bulk lister measured it).
    let mut buf = vec![0u64; 64 * 1024 / 8];
    let mut wears = std::collections::HashMap::new();
    loop {
        if stop() {
            return None;
        }
        let mut attrlist = ACL_PRESENCE.attrlist();
        // SAFETY: `dir` is an open directory fd for the call's duration (the `File` owns it);
        // `attrlist` is a valid `struct attrlist` we own; `buf` is writable for exactly the
        // byte length passed, and the kernel writes no more.
        let count = unsafe {
            libc::getattrlistbulk(
                dir.as_raw_fd(),
                (&raw mut attrlist).cast(),
                buf.as_mut_ptr().cast(),
                size_of_val(buf.as_slice()),
                u64::from(libc::FSOPT_PACK_INVAL_ATTRS),
            )
        };
        let count = usize::try_from(count).ok()?;
        if count == 0 {
            return Some(wears);
        }
        for record in crate::attr_buf::records(crate::attr_buf::words_as_bytes(&buf), count, &ACL_PRESENCE) {
            let record = record.ok()?;
            let name = record.name?;
            if record.error == 0 {
                let wears_acl = record.extended_security_len.is_some_and(|len| len > 0);
                wears.insert(std::ffi::OsStr::from_bytes(name).to_owned(), wears_acl);
            }
        }
        if wears.len() > max_entries {
            return None;
        }
    }
}

fn acl_denies_removal(path: &Path) -> bool {
    exacl::getfacl(path, exacl::AclOption::SYMLINK_ACL)
        .map(|entries| entries.iter().any(denies_removal))
        .unwrap_or(false)
}

/// A removal lock's verdict from a raw `st_flags` word, asking `acl_denies`
/// only when the flags alone don't decide it (it's a syscall).
pub(crate) fn lock_of(raw: u32, acl_denies: impl FnOnce() -> bool) -> RemovalLock {
    if raw & (libc::SF_IMMUTABLE | libc::SF_APPEND) != 0 {
        RemovalLock::SystemLocked
    } else if !UserFlags::from_bsd(raw)
        .intersection(UserFlags::RENAME_BLOCKERS)
        .is_empty()
        || acl_denies()
    {
        RemovalLock::Locked
    } else {
        RemovalLock::Free
    }
}

/// Whether one ACL entry refuses removing the item it's on, or anything out of
/// it. Any principal counts: telling whether `everyone` or a group reaches this
/// process would cost more than the rare extra question.
fn denies_removal(entry: &exacl::AclEntry) -> bool {
    !entry.allow
        && !entry.flags.contains(exacl::Flag::ONLY_INHERIT)
        && entry.perms.intersects(exacl::Perm::DELETE | exacl::Perm::DELETE_CHILD)
}

/// macOS keeps every class, on files and folders.
pub const LOCAL_DISK_CAPS: MetadataCaps = MetadataCaps {
    stores: MetadataClasses::ALL,
    reports: MetadataClasses::ALL,
    folder_stores: MetadataClasses::ALL,
    folder_dates: true,
    staged_flags: UserFlags::NONE,
};

/// macOS keeps a birth date a copy can set.
pub(crate) const CREATED_SETTABLE: bool = true;

pub(crate) fn set_dates(item: StagedItem<'_>, created: Option<SystemTime>, times: StagedTimes) -> std::io::Result<()> {
    match item {
        StagedItem::File(file) => file.set_times(file_times(created, times)),
        StagedItem::Path(path) => set_at_path(path, created, times, Follow::Yes),
        StagedItem::Link(path) => set_at_path(path, created, times, Follow::No),
    }
}

/// One `FileTimes`, which std issues as one `fsetattrlist`, birth included.
fn file_times(created: Option<SystemTime>, times: StagedTimes) -> std::fs::FileTimes {
    use std::os::darwin::fs::FileTimesExt as _;
    let mut file_times = times.file_times();
    if let Some(created) = created {
        file_times = file_times.set_created(created);
    }
    file_times
}

/// `ENOTSUP` means the destination can't hold the class at all.
pub(crate) fn is_unsupported(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(libc::ENOTSUP)
}

/// Whether `setattrlist` follows a symlink.
#[derive(Clone, Copy)]
enum Follow {
    Yes,
    No,
}

/// `setattrlist` by path: the only way to set a folder's or a symlink's birth
/// date, since std's path-taking setter is unstable and an fd can't be had for a
/// link.
fn set_at_path(path: &Path, created: Option<SystemTime>, times: StagedTimes, follow: Follow) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;

    // The buffer holds the requested times in attribute-bit order: CRTIME
    // (0x200), MODTIME (0x400), ACCTIME (0x1000).
    let mut commonattr = 0;
    let mut buffer = [libc::timespec { tv_sec: 0, tv_nsec: 0 }; 3];
    let mut count = 0;
    for (bit, time) in [
        (libc::ATTR_CMN_CRTIME, created),
        (libc::ATTR_CMN_MODTIME, times.modified),
        (libc::ATTR_CMN_ACCTIME, times.accessed),
    ] {
        if let Some(time) = time {
            commonattr |= bit;
            buffer[count] = timespec(time)?;
            count += 1;
        }
    }
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let options = match follow {
        Follow::Yes => 0,
        Follow::No => libc::FSOPT_NOFOLLOW,
    };
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    // SAFETY: `c_path` is a NUL-terminated path that outlives the call;
    // `attrs` names exactly the `count` timespecs at the front of `buffer`,
    // in bit order, and the size passed covers exactly those.
    let rc = unsafe {
        libc::setattrlist(
            c_path.as_ptr(),
            (&raw mut attrs).cast(),
            buffer.as_mut_ptr().cast(),
            count * size_of::<libc::timespec>(),
            options,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn timespec(time: SystemTime) -> std::io::Result<libc::timespec> {
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
    let (secs, nanos) = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => (
            i64::try_from(after.as_secs()).map_err(|_| invalid())?,
            after.subsec_nanos(),
        ),
        Err(before) => {
            let before = before.duration();
            let secs = i64::try_from(before.as_secs()).map_err(|_| invalid())?;
            match before.subsec_nanos() {
                0 => (-secs, 0),
                nanos => (-secs - 1, 1_000_000_000 - nanos),
            }
        }
    };
    Ok(libc::timespec {
        tv_sec: secs,
        tv_nsec: i64::from(nanos),
    })
}

/// What `path` itself wears for "Change attributes": the mode, the four user flags, the
/// system lock, and whether it has an ACL (an `lstat`, plus an ACL read on anything but a
/// link).
pub(crate) fn read_attributes(path: &Path) -> std::io::Result<AttributeState> {
    Ok(attributes_of(path, &std::fs::symlink_metadata(path)?))
}

fn attributes_of(path: &Path, meta: &Metadata) -> AttributeState {
    use std::os::macos::fs::MetadataExt as _;
    use std::os::unix::fs::PermissionsExt as _;
    let kind = kind_of(meta);
    let raw = meta.st_flags();
    AttributeState {
        mode: Some(meta.permissions().mode() & MODE_BITS),
        flags: UserFlags::from_bsd(raw),
        dos: DosAttributes::NONE,
        kind,
        has_acl: kind != EntryKind::Symlink && read_acl(path).is_some(),
        system_locked: wears_system_lock(raw),
        identity: FileId::of(meta),
        owner: Some(OwnerIds {
            user: std::os::unix::fs::MetadataExt::uid(meta),
            group: std::os::unix::fs::MetadataExt::gid(meta),
        }),
    }
}

/// The mode with `fchmodat(…, AT_SYMLINK_NOFOLLOW)` and the flags with `lchflags`, by path:
/// macOS has no `O_PATH`, so the guards read an `lstat` just before.
pub(crate) fn write_attributes(path: &Path, target: &AttributeState) -> Result<AttributeState, AttributeWriteError> {
    let current = read_attributes(path).map_err(|e| refused_read(&e, path))?;
    let writable = AttributeModel {
        mode: true,
        flags: UserFlags::ALL,
        dos: DosAttributes::NONE,
    };
    write_through(path, &current, target, &writable, &mut PathSyscalls { path })
}

struct PathSyscalls<'a> {
    path: &'a Path,
}

impl AttributeSyscalls for PathSyscalls<'_> {
    fn set_flags(&mut self, flags: UserFlags) -> std::io::Result<()> {
        set_user_flags(self.path, flags)
    }

    fn set_mode(&mut self, mode: u32) -> std::io::Result<()> {
        set_mode_nofollow(self.path, mode)
    }

    fn set_dos(&mut self, _dos: DosAttributes) -> std::io::Result<()> {
        Err(unsupported())
    }

    fn reread(&mut self) -> std::io::Result<AttributeState> {
        read_attributes(self.path)
    }
}
