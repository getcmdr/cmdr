//! Windows' xattrs: NTFS streams, under the names Macs and Samba give them. Which stream is one, and
//! what it's called: `../stream_names.rs`. How one is read and written without moving a date, going
//! through a link, or downloading a file: `../../extra_streams/platform/stream_io.rs`. Decisions:
//! `DETAILS.md` § "Extended attributes on Windows".
//!
//! ❗ Every call here goes by the list the filesystem gives of the item's streams, so one that isn't
//! an attribute is never opened: not to read, not to write over, not to remove.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::Path;

use super::super::items::{MARK_OF_THE_WEB_XATTR, StagedItem, Xattr};
use super::super::stream_names::{
    FINDER_INFO_XATTR, RESOURCE_FORK_XATTR, afp_info_with, finder_info_in, stream_of_xattr, xattr_of_stream,
};
use super::super::{ClassOutcome, FORK_STREAM_THRESHOLD};
use super::imp::native_spelling;
use crate::extra_streams::{
    copy_stream, named_streams, open_item_itself, read_stream, read_stream_at, remove_stream,
    volume_of_open_keeps_extra_streams, write_stream,
};

/// One attribute an item has.
struct Kept {
    xattr: String,
    /// The stream it's in, as the filesystem spells it.
    stream: Vec<u16>,
    size: u64,
}

/// The attributes `item` has. An empty fork or Finder Info is how one that was cleared looks, and Macs
/// show neither.
fn kept_on(item: &File) -> io::Result<Vec<Kept>> {
    Ok(named_streams(item)?
        .into_iter()
        .filter_map(|stream| {
            let xattr = xattr_of_stream(&String::from_utf16(&stream.name).ok()?)?;
            let cleared = stream.size == 0 && (xattr == FINDER_INFO_XATTR || xattr == RESOURCE_FORK_XATTR);
            (!cleared).then_some(Kept {
                xattr,
                stream: stream.name,
                size: stream.size,
            })
        })
        .collect())
}

fn find(item: &File, name: &OsStr) -> io::Result<Option<Kept>> {
    Ok(kept_on(item)?.into_iter().find(|kept| name == kept.xattr.as_str()))
}

fn value_of(item: &File, kept: &Kept) -> io::Result<Option<Vec<u8>>> {
    let Some(bytes) = read_stream(item, &kept.stream)? else {
        return Ok(None);
    };
    if kept.xattr == FINDER_INFO_XATTR {
        // Bytes that aren't Finder Info are an error: ❌ never handed out as if they were.
        return finder_info_in(&bytes)
            .map(Some)
            .ok_or_else(|| io::ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

/// The item at `path` itself, a link as the link, whatever its spelling (`D:/x`, past `MAX_PATH`).
fn item_at(path: &Path) -> io::Result<File> {
    open_item_itself(native_spelling(path).as_deref().unwrap_or(path))
}

/// What a stream holds (`../stream_names.rs`).
pub(crate) fn carries_xattr(name: &OsString) -> bool {
    name.to_str().is_some_and(|name| stream_of_xattr(name).is_some())
}

pub(crate) fn list_xattrs(file: &File) -> io::Result<Vec<OsString>> {
    Ok(kept_on(file)?.into_iter().map(|kept| kept.xattr.into()).collect())
}

pub(crate) fn list_xattrs_at(path: &Path) -> io::Result<Vec<OsString>> {
    list_xattrs(&item_at(path)?)
}

pub(crate) fn read_xattr(file: &File, name: &OsStr) -> io::Result<Option<Vec<u8>>> {
    match find(file, name)? {
        Some(kept) => value_of(file, &kept),
        None => Ok(None),
    }
}

pub(crate) fn read_xattr_at(path: &Path, name: &OsStr) -> io::Result<Option<Vec<u8>>> {
    read_xattr(&item_at(path)?, name)
}

pub(crate) fn local_xattrs(file: &File) -> Vec<Xattr> {
    read_leaving(file, u64::MAX).0
}

/// [`local_xattrs`], except a resource fork past the threshold, whose length answers in its place.
pub(crate) fn local_xattrs_leaving_large_fork(file: &File) -> (Vec<Xattr>, Option<u64>) {
    read_leaving(file, FORK_STREAM_THRESHOLD)
}

pub(crate) fn xattrs_at(path: &Path) -> Vec<Xattr> {
    item_at(path).map_or_else(
        |e| {
            log::debug!(target: "metadata", "couldn't open an item for its xattrs: {e}");
            Vec::new()
        },
        |item| local_xattrs(&item),
    )
}

pub(crate) fn local_xattr_names(file: &File) -> Vec<Xattr> {
    listed_for_a_copy(file)
        .into_iter()
        .map(|kept| Xattr {
            name: kept.xattr.into(),
            value: Vec::new(),
        })
        .collect()
}

fn read_leaving(file: &File, whole_up_to: u64) -> (Vec<Xattr>, Option<u64>) {
    let mut left = None;
    let xattrs = listed_for_a_copy(file)
        .into_iter()
        .filter_map(|kept| {
            if kept.xattr == RESOURCE_FORK_XATTR && kept.size > whole_up_to {
                left = Some(kept.size);
                return None;
            }
            match value_of(file, &kept) {
                Ok(value) => value.map(|value| Xattr {
                    name: kept.xattr.into(),
                    value,
                }),
                Err(e) => {
                    // allowed-log-private: an xattr key (`com.apple.…`), the triage clue, not a file's name
                    log::debug!(target: "metadata", "couldn't read xattr {:?}: {e}", kept.xattr);
                    None
                }
            }
        })
        .collect();
    (xattrs, left)
}

/// What a copy carries: none off a drive without streams, or one that couldn't say.
fn listed_for_a_copy(file: &File) -> Vec<Kept> {
    kept_on(file).unwrap_or_else(|e| {
        if e.kind() != io::ErrorKind::Unsupported {
            log::debug!(target: "metadata", "couldn't list a source's xattrs: {e}");
        }
        Vec::new()
    })
}

pub(crate) fn set_xattr_at(path: &Path, name: &OsStr, value: &[u8]) -> io::Result<()> {
    set_xattr(&item_at(path)?, name, value)
}

/// `Unsupported` for a drive without streams and for a name with no place in one.
fn set_xattr(item: &File, name: &OsStr, value: &[u8]) -> io::Result<()> {
    let stream = name.to_str().and_then(stream_of_xattr);
    let (Some(stream), Some(true)) = (stream, volume_of_open_keeps_extra_streams(item)) else {
        return Err(io::ErrorKind::Unsupported.into());
    };
    let stream: Vec<u16> = stream.encode_utf16().collect();
    let there = named_streams(item)?
        .into_iter()
        .find(|there| is_one_name(&there.name, &stream));
    if name != FINDER_INFO_XATTR
        && name != RESOURCE_FORK_XATTR
        && there.as_ref().is_some_and(|there| there.name != stream)
    {
        // Another attribute or another program's stream, whose name differs in case alone. NTFS
        // holds one of the two.
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    if name != FINDER_INFO_XATTR {
        return write_stream(item, &stream, value, there.is_some());
    }
    let existing = match &there {
        Some(there) => read_stream(item, &there.name)?.unwrap_or_default(),
        None => Vec::new(),
    };
    let whole = afp_info_with(&existing, value).ok_or(io::ErrorKind::InvalidData)?;
    write_stream(item, &stream, &whole, there.is_some())
}

/// As NTFS compares two names. One it folds and this doesn't is met by the write, which makes a new
/// stream and never opens one that's there.
fn is_one_name(a: &[u16], b: &[u16]) -> bool {
    let folded = |name: &[u16]| String::from_utf16(name).map(|name| name.to_uppercase());
    a == b || matches!((folded(a), folded(b)), (Ok(a), Ok(b)) if a == b)
}

pub(crate) fn remove_xattr_at(path: &Path, name: &OsStr) -> io::Result<()> {
    let item = item_at(path)?;
    let wanted = |stream: &[u16]| {
        String::from_utf16(stream)
            .ok()
            .and_then(|stream| xattr_of_stream(&stream))
            .is_some_and(|xattr| name == xattr.as_str())
    };
    match named_streams(&item)?.into_iter().find(|stream| wanted(&stream.name)) {
        Some(there) => remove_stream(&item, &there.name),
        None => Ok(()),
    }
}

/// Each xattr onto the staged item, one class. Before the dates (`apply_staged`'s order).
///
/// ❗ One that has no place here is `Refused`, ❌ not `NotApplicable`: this disk says it keeps xattrs
/// ([`LOCAL_DISK_CAPS`](super::imp::LOCAL_DISK_CAPS)), so only a refusal tells the copy that this
/// drive, or this name, lost one.
///
/// The Mark of the Web ([`MARK_OF_THE_WEB_XATTR`]) is no attribute here, but an extract hands it over
/// as one: it goes on a FILE as its own stream, as Explorer's "Extract all" marks what it pulls out
/// of a downloaded zip. Explorer marks no folder, so neither does this.
pub(crate) fn write_xattrs(item: StagedItem<'_>, xattrs: &[Xattr]) -> ClassOutcome {
    if xattrs.is_empty() {
        return ClassOutcome::Absent;
    }
    let opened;
    let (on, takes_mark) = match item {
        StagedItem::File(file) => (file, true),
        StagedItem::Path(path) | StagedItem::Link(path) => match item_at(path) {
            Ok(item) => {
                opened = item;
                (&opened, false)
            }
            Err(e) => {
                log::debug!(target: "metadata", "couldn't open an item to put xattrs on: {e}");
                return ClassOutcome::Refused;
            }
        },
    };
    xattrs
        .iter()
        .map(|xattr| {
            let is_mark = xattr.name == MARK_OF_THE_WEB_XATTR;
            if is_mark && !(takes_mark && volume_of_open_keeps_extra_streams(on) == Some(true)) {
                return ClassOutcome::NotApplicable;
            }
            let written = if is_mark {
                write_mark_of_the_web(on, &xattr.value)
            } else {
                set_xattr(on, &xattr.name, &xattr.value)
            };
            match written {
                Ok(()) => ClassOutcome::Kept,
                Err(e) => {
                    // allowed-log-private: an xattr key (`com.apple.…`), the triage clue, not a file's name
                    log::debug!(target: "metadata", "couldn't set xattr {:?}: {e}", xattr.name);
                    ClassOutcome::Refused
                }
            }
        })
        .reduce(ClassOutcome::worse)
        .unwrap_or(ClassOutcome::Absent)
}

fn write_mark_of_the_web(file: &File, value: &[u8]) -> io::Result<()> {
    let mark: Vec<u16> = MARK_OF_THE_WEB_XATTR.encode_utf16().collect();
    let there = named_streams(file)?.iter().any(|there| is_one_name(&there.name, &mark));
    write_stream(file, &mark, value, there)
}

/// The item itself, for [`measure_fork`] and [`read_fork_at`].
pub(crate) fn open_for_fork(path: &Path) -> io::Result<File> {
    item_at(path)
}

fn fork_of(file: &File) -> io::Result<Kept> {
    find(file, RESOURCE_FORK_XATTR.as_ref())?.ok_or_else(|| io::ErrorKind::NotFound.into())
}

pub(crate) fn measure_fork(file: &File) -> io::Result<u64> {
    fork_of(file).map(|fork| fork.size)
}

pub(crate) fn read_fork_at(file: &File, buf: &mut [u8], position: usize) -> io::Result<usize> {
    let fork: Vec<u16> = super::super::stream_names::AFP_RESOURCE_STREAM.encode_utf16().collect();
    read_stream_at(file, &fork, buf, position as u64)
}

/// A resource fork from the open source onto the staged item, a chunk in memory at a time.
pub(crate) fn stream_fork(source: &File, _len: u64, item: StagedItem<'_>) -> ClassOutcome {
    let copy_onto = |target: &File| {
        if volume_of_open_keeps_extra_streams(target) != Some(true) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let fork = fork_of(source)?.stream;
        remove_stream(target, &fork)?;
        copy_stream(source, target, &fork)
    };
    let copied = match item {
        StagedItem::File(file) => copy_onto(file),
        StagedItem::Path(path) | StagedItem::Link(path) => item_at(path).and_then(|target| copy_onto(&target)),
    };
    match copied {
        Ok(()) => ClassOutcome::Kept,
        Err(e) => {
            log::debug!(target: "metadata", "couldn't stream a resource fork: {e}");
            ClassOutcome::Refused
        }
    }
}
