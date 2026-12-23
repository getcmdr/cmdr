//! The stream under [`super::ReadDir`], per OS: libc's `DIR` on macOS and Linux (whose
//! `std` reader panics on a refused close), `std`'s own on Windows (`FindClose`'s answer
//! is only `debug_assert`ed there) and in the browser build (which lists nothing).

use std::borrow::Cow;
use std::ffi::OsString;
use std::io;
use std::path::Path;

use super::Kind;
use crate::file_identity::{DeviceId, SizedNode};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_family = "wasm", path = "wasm.rs")]
mod imp;

#[cfg(unix)]
mod unix;

#[cfg(any(target_os = "windows", target_family = "wasm"))]
mod std_reader;

// Compiled into every OS's tests, so the record layout and its bounds are pinned everywhere.
#[cfg(any(target_os = "windows", test))]
mod bulk_records;

/// One entry of a [`SizedListing`].
#[allow(dead_code, reason = "only the Windows arm and the tests build one")]
pub(crate) struct SizedEntry {
    pub(crate) name: OsString,
    pub(crate) kind: Kind,
    /// Its size and node, as the folder's own records hold them.
    pub(crate) node: SizedNode,
}

/// What asking a folder for its entries, sizes, and ids in bulk answered. Never part of a
/// folder: any trouble is `Failed`, and the ordinary listing then reports it in its own words.
#[allow(dead_code, reason = "macOS, Linux, and the browser answer `NotOffered` alone")]
pub(crate) enum SizedListing {
    /// The whole folder.
    Listed(Vec<SizedEntry>),
    /// This folder didn't list this way (locked, gone, a record that makes no sense).
    Failed,
    /// This OS or this filesystem doesn't answer the question at all.
    NotOffered,
}

const _: fn(&Path) -> io::Result<Stream> = Stream::open;
const _: fn(&mut Stream) -> Option<io::Result<RawEntry>> = Stream::next_raw;
const _: fn(&mut Stream) -> io::Result<()> = Stream::close;
const _: fn(&Stream) -> Option<DeviceId> = Stream::device;
const _: fn(&RawEntry, &Path) -> io::Result<std::fs::Metadata> = RawEntry::metadata;
const _: fn(&Path) -> io::Result<()> = remove_dir_all;
const _: fn(&Path) -> SizedListing = list_with_sizes;
const _: fn(&Path) -> Cow<'_, Path> = as_listed;

/// One listed entry: its `name`, its `kind` where the listing said, and its `metadata`
/// (not following a link) on request.
pub(super) use imp::RawEntry;
/// One open folder stream: `open`, then `next_raw` until `None` (an `Err` ends it), then
/// `close`, which answers the OS's verdict once and releases the stream whatever it says.
/// `device` is the folder's, where the stream holds a descriptor to ask.
pub(super) use imp::Stream;
/// `std::fs::remove_dir_all`'s contract over the tolerant reader.
pub(super) use imp::remove_dir_all;

/// The whole folder at a path with each entry's size and node id, in calls per folder, ❌ never
/// one per entry. Only where a listing carries them and an entry's own read costs an open
/// (Windows); elsewhere `NotOffered`, since one `lstat` already answers it all.
pub(super) use imp::list_with_sizes;

/// The spelling of a path that opens the very item it names: the path itself, but on Windows the
/// verbatim one (`\\?\`) where Win32 would read a plain one as another item.
pub(super) use imp::as_listed;

/// The test seam: a close the OS refuses, since no test can pull a drive.
#[cfg(all(unix, test))]
pub(super) use imp::{CLOSEDIR, Closer, remove_dir_all_closing_with};
