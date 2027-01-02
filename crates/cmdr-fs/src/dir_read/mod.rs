//! The one directory reader: [`read_dir`], [`walk()`], and [`remove_dir_all`], shaped like
//! `std::fs`'s and `walkdir`'s, except that a folder stream that won't close is a logged,
//! typed non-event instead of a panic.
//!
//! Why it exists: `std`'s Unix `ReadDir` asserts on `closedir`'s answer when it drops, and
//! only `EINTR` passes (verified in Rust 1.100.0's `library/std/src/sys/fs/unix.rs`,
//! `impl Drop for DirStream`, 2026-12-03). When a drive leaves mid-listing, macOS answers
//! `closedir` with `ENXIO`, so the drop panics the thread that happened to be reading
//! (getcmdr/cmdr-reports#140). `walkdir` and `std::fs::remove_dir_all` hold the same
//! stream, so they panic the same way. Windows' `FindClose` only `debug_assert`s, so the
//! non-Unix build delegates to `std`.
//!
//! ❌ Don't call `std::fs::read_dir`, `std::fs::remove_dir_all`, or `walkdir::WalkDir::new`
//! anywhere in Cmdr: `clippy.toml`'s `disallowed-methods` refuses them. Rationale and the
//! close contract: `crates/cmdr-fs/DETAILS.md` § "Reading a folder whose drive can leave".

pub mod hidden_loops;
mod hidden_loops_below;
mod platform;
mod walk;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
#[path = "walk_tests.rs"]
mod walk_tests;

#[cfg(test)]
#[path = "walk_sizes_tests.rs"]
mod walk_sizes_tests;

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::file_identity::{DeviceId, NodeStat};
use crate::log_private::LogPrivate;
use crate::os_error::OsErrorClass;

pub use walk::{FilterEntry, Walk, WalkEntry, WalkError, walk, walk_sizes};

/// What a listed entry is, as the listing (or, where it couldn't say, an `lstat`) answers.
/// A link is reported as the link, never its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileType(Kind);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Dir,
    File,
    Symlink,
    /// A fifo, socket, or device.
    Other,
}

impl FileType {
    /// Whether it's a folder.
    pub fn is_dir(&self) -> bool {
        self.0 == Kind::Dir
    }

    /// Whether it's a regular file.
    pub fn is_file(&self) -> bool {
        self.0 == Kind::File
    }

    /// Whether it's a symbolic link (on Windows, also a junction, as `std` reports it).
    pub fn is_symlink(&self) -> bool {
        self.0 == Kind::Symlink
    }
}

impl From<std::fs::FileType> for FileType {
    fn from(ft: std::fs::FileType) -> Self {
        // Link first: `std` answers `is_dir` for a Windows directory link too.
        Self(if ft.is_symlink() {
            Kind::Symlink
        } else if ft.is_dir() {
            Kind::Dir
        } else if ft.is_file() {
            Kind::File
        } else {
            Kind::Other
        })
    }
}

/// An open folder listing: yields its entries (never `.` or `..`) in the order the OS
/// lists them. A read error ends it.
///
/// Dropping it closes the stream; a close the OS refuses is logged and ignored. Call
/// [`ReadDir::close`] to see that answer typed.
pub struct ReadDir {
    root: Arc<PathBuf>,
    stream: platform::Stream,
    done: bool,
}

/// Opens `path` for listing, like `std::fs::read_dir`.
pub fn read_dir<P: AsRef<Path>>(path: P) -> io::Result<ReadDir> {
    let path = path.as_ref();
    #[cfg(any(test, feature = "testing"))]
    crate::testing::unreadable_folder::refuse_listing(path)?;
    let stream = platform::Stream::open(path)?;
    Ok(ReadDir::new(path, stream))
}

/// The spelling of `path` that opens the very item a listing named ([`crate::disk::openable`]), for
/// a call that takes a path and can't refuse one: a path that has no such spelling (a relative one,
/// which nothing lists) stays as given. What the caller keeps, compares, and hands on stays the
/// plain path.
pub fn as_listed(path: &Path) -> Cow<'_, Path> {
    crate::disk::openable(path).unwrap_or(Cow::Borrowed(path))
}

/// `NodeStat::lstat` of the very item a listing named at `path`, as every by-path read here is.
pub fn lstat_listed(path: &Path) -> io::Result<NodeStat> {
    NodeStat::lstat(path)
}

/// Whether the disk shows a folder at `path`, a link there not followed. ❗ On a mounted share a
/// link to a folder shows as one ([`hidden_loops`]).
pub fn shows_a_folder(path: &Path) -> bool {
    #[cfg(any(test, feature = "testing"))]
    if let Some(kind) = hidden_loops::played::listed_kind(path) {
        return kind.is_dir();
    }
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// Removes `path` and everything under it, like `std::fs::remove_dir_all`: a link at `path`
/// is removed itself, a link inside is never followed, and a child that vanished meanwhile is
/// fine. On macOS and Linux it walks by descriptor, so a folder swapped for a link mid-delete
/// can't redirect it (CVE-2022-21658, which `std` closed the same way).
///
/// # Errors
///
/// `OsErrorClass::LinkLoop`, with nothing removed, for a tree holding a link back up its own
/// path that its mount calls a folder ([`hidden_loops`]): followed, it would take what's
/// beside `path`. Only a mount whose listings may hide links is walked first.
///
/// [`crate::link_refusal::is_acts_on_target`] for a tree on a mount that gives links away, once
/// everything but those links and the folders holding them is gone: what they lead to stays.
pub fn remove_dir_all<P: AsRef<Path>>(path: P) -> io::Result<()> {
    let path = path.as_ref();
    if hidden_loops_below::holds_a_hidden_link_back_up(path)? {
        return Err(hidden_loops::too_deep_error());
    }
    if hidden_loops::may_give_links_away(path) {
        return remove_all_but_given_links(path);
    }
    #[cfg(any(test, feature = "testing"))]
    if hidden_loops::played::hides_links(path) {
        return hidden_loops::played::remove_as_mounted(path);
    }
    platform::remove_dir_all(path)
}

/// Removes the folder at `path` if nothing is in it: `DirectoryNotEmpty` otherwise, with the OS's own
/// code. The one way Cmdr removes a folder it doesn't mean to empty.
///
/// ❗ macOS's `rmdir` takes a folder for empty that holds nothing but `._` files, and removes those too,
/// on APFS as well (verified with `/bin/rmdir` on APFS and on FAT32 and exFAT images, macOS 27.2,
/// 2027-01-02). On FAT32 that sweep can also hang in the kernel for good (`DETAILS.md` §
/// "`testing::disk_images`"). So on a Mac this looks first; what appears between the look and the call is
/// the kernel's to refuse, a `._` file excepted. Elsewhere `rmdir` refuses any file by itself.
///
/// # Errors
///
/// As [`crate::disk::metadata`], and `NotADirectory` for a link, wherever it leads. On a Mac a folder
/// nobody may list is refused too: what's in it can't be told.
pub fn remove_empty_dir(path: &Path) -> io::Result<()> {
    // Before the look, which goes through a link to a folder.
    hidden_loops::refuse_acting_through(path)?;
    if platform::RMDIR_TAKES_DOTTED_FILES
        && let Err(refused) = is_empty(path)
    {
        // The look followed a link, so its answer may be about another folder.
        return match std::fs::symlink_metadata(path) {
            Ok(meta) if !meta.is_dir() => Err(io::ErrorKind::NotADirectory.into()),
            _ => Err(refused),
        };
    }
    std::fs::remove_dir(crate::disk::openable(path)?)?;
    #[cfg(any(test, feature = "testing"))]
    crate::testing::sidecar_drive::take_its_sidecar(path);
    Ok(())
}

/// `Ok` for a folder that lists nothing.
fn is_empty(path: &Path) -> io::Result<()> {
    match read_dir(path)?.next() {
        None => Ok(()),
        Some(Ok(_)) => Err(match OsErrorClass::NotEmpty.host_code() {
            Some(code) => io::Error::from_raw_os_error(code),
            None => io::ErrorKind::DirectoryNotEmpty.into(),
        }),
        Some(Err(error)) => Err(error),
    }
}

/// [`remove_dir_all`] by path, each item asked about right before it goes.
fn remove_all_but_given_links(path: &Path) -> io::Result<()> {
    // Before the listing, which goes through a link to a folder.
    hidden_loops::refuse_acting_through(path)?;
    if !shows_a_folder(path) {
        return crate::disk::remove_file(path);
    }
    let mut stays = None;
    for child in read_dir(path)? {
        match remove_all_but_given_links(&child?.path()) {
            Err(error) if crate::link_refusal::is_acts_on_target(&error) => stays = Some(error),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    match stays {
        Some(error) => Err(error),
        None => remove_empty_dir(path),
    }
}

/// [`read_dir`] with a chosen close, so a test can make the OS refuse it.
#[cfg(all(unix, test))]
fn read_dir_closing_with(path: &Path, closer: platform::Closer) -> io::Result<ReadDir> {
    Ok(ReadDir::new(path, platform::Stream::open_closing_with(path, closer)?))
}

impl ReadDir {
    fn new(path: &Path, stream: platform::Stream) -> Self {
        Self {
            root: Arc::new(path.to_path_buf()),
            stream,
            done: false,
        }
    }

    /// Closes the stream and answers how that went. A refusal changes nothing for the
    /// caller (the stream is released either way); it's here for a caller that wants to
    /// say so.
    pub fn close(mut self) -> Result<(), CloseError> {
        // `Drop` finds the stream already closed and does nothing more.
        self.stream.close().map_err(CloseError::from_io)
    }
}

impl Iterator for ReadDir {
    type Item = io::Result<DirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.stream.next_raw() {
            None => {
                self.done = true;
                None
            }
            Some(Err(e)) => {
                self.done = true;
                Some(Err(e))
            }
            Some(Ok(raw)) => {
                #[cfg(any(test, feature = "testing"))]
                let raw = {
                    let mut raw = raw;
                    if let Some(listed) = crate::testing::played_twin::listed_as(&self.root, &raw.name) {
                        raw.name = listed;
                    }
                    raw
                };
                Some(Ok(DirEntry {
                    root: Arc::clone(&self.root),
                    raw,
                }))
            }
        }
    }
}

impl Drop for ReadDir {
    fn drop(&mut self) {
        if let Err(e) = self.stream.close() {
            log_close_refused(&self.root, &CloseError::from_io(e));
        }
    }
}

impl ReadDir {
    /// The device the listed folder is on, off its open descriptor. `None` where the OS lists
    /// a folder without one.
    fn device(&self) -> Option<DeviceId> {
        self.stream.device()
    }
}

impl fmt::Debug for ReadDir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadDir")
            .field("root", &LogPrivate::dir_path(self.root.as_os_str()))
            .finish_non_exhaustive()
    }
}

/// The one line a refused close writes. Warn, not error: nothing is lost, and the next
/// read of that folder reports the drive's absence through its own error.
fn log_close_refused(root: &Path, err: &CloseError) {
    log::warn!(
        target: "cmdr_fs::dir_read",
        "closing the listing of {} was refused ({err}); the stream is released, and a drive that left reports itself on the next read",
        LogPrivate::dir_path(root.as_os_str()),
    );
}

/// One listed entry, like `std::fs::DirEntry`.
pub struct DirEntry {
    root: Arc<PathBuf>,
    raw: platform::RawEntry,
}

impl DirEntry {
    /// The entry's full path: the listed folder joined with its name.
    pub fn path(&self) -> PathBuf {
        self.root.join(&self.raw.name)
    }

    /// The entry's name.
    pub fn file_name(&self) -> OsString {
        self.raw.name.clone()
    }

    /// The entry's name, borrowed.
    pub fn file_name_ref(&self) -> &OsStr {
        &self.raw.name
    }

    /// What it is. Free where the listing said; an `lstat` where it didn't.
    pub fn file_type(&self) -> io::Result<FileType> {
        #[cfg(any(test, feature = "testing"))]
        if let Some(kind) = hidden_loops::played::listed_kind(&self.path()) {
            return Ok(kind);
        }
        match self.raw.kind {
            Some(kind) => Ok(FileType(kind)),
            None => Ok(crate::disk::symlink_metadata(self.path())?.file_type().into()),
        }
    }

    /// The entry's metadata, not following a link (as `std`'s `DirEntry::metadata`).
    pub fn metadata(&self) -> io::Result<std::fs::Metadata> {
        self.raw.metadata(&self.root)
    }
}

impl fmt::Debug for DirEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DirEntry")
            .field(&LogPrivate::path(self.path().as_os_str()))
            .finish()
    }
}

/// The OS refused to close a folder stream, typically `ENXIO` after its drive left. The
/// stream is released regardless; this only says what the OS answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloseError {
    errno: Option<i32>,
}

impl CloseError {
    fn from_io(err: io::Error) -> Self {
        Self {
            errno: err.raw_os_error(),
        }
    }

    /// The OS's own code, when it gave one.
    pub fn errno(&self) -> Option<i32> {
        self.errno
    }

    /// What the code means, typed.
    pub fn class(&self) -> Option<OsErrorClass> {
        self.errno.map(OsErrorClass::of_code)
    }
}

impl fmt::Display for CloseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.errno {
            Some(code) => write!(f, "{}", io::Error::from_raw_os_error(code)),
            None => f.write_str("no OS code"),
        }
    }
}

impl std::error::Error for CloseError {}
