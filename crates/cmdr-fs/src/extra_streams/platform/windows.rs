//! Windows: `GetFileInformationByHandleEx(FileStreamInfo)` on a handle, and the volume's own
//! `FILE_NAMED_STREAMS` flag.

use std::fs::{File, OpenOptions};
use std::io;
use std::mem::offset_of;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;

use windows_sys::Win32::Foundation::{ERROR_HANDLE_EOF, ERROR_MORE_DATA};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_STREAM_INFO, FileStreamInfo, GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
};

use super::records;
pub(crate) use super::records::NamedStream;
pub(crate) use super::stream_io::{copy_stream, read_stream, read_stream_at, remove_stream, write_stream};
use crate::metadata::stream_names::xattr_of_stream;

const _: () = {
    assert!(offset_of!(FILE_STREAM_INFO, NextEntryOffset) == records::NEXT_ENTRY_OFFSET);
    assert!(offset_of!(FILE_STREAM_INFO, StreamNameLength) == records::STREAM_NAME_LENGTH);
    assert!(offset_of!(FILE_STREAM_INFO, StreamSize) == records::STREAM_SIZE);
    assert!(offset_of!(FILE_STREAM_INFO, StreamName) == records::STREAM_NAME);
};

/// The first buffer, in 8-byte words since the records are 8-byte aligned: 1 KiB, a dozen streams.
const FIRST_WORDS: usize = 128;
/// Where a growing buffer stops. NTFS keeps an item's stream list within 256 KiB.
const MOST_WORDS: usize = 64 * 1024;

/// See the re-export in `../mod.rs`.
pub fn holds_extra_stream(file: &File) -> bool {
    judge_streams(file, records::names_an_extra_stream).unwrap_or(false)
}

/// See the re-export in `../mod.rs`.
pub fn holds_extra_stream_at(path: &Path) -> bool {
    open_item_itself(path).is_ok_and(|item| holds_extra_stream(&item))
}

/// See the re-export in `../mod.rs`.
pub fn holds_another_programs_stream(file: &File) -> bool {
    judge_streams(file, records::names_another_programs_stream).unwrap_or(false)
}

/// See the re-export in `../mod.rs`.
pub fn holds_another_programs_stream_at(path: &Path) -> bool {
    open_item_itself(path).is_ok_and(|item| holds_another_programs_stream(&item))
}

/// See the re-export in `../mod.rs`.
pub fn try_holds_extra_stream_at(path: &Path) -> io::Result<bool> {
    or_none_without_streams(path, records::names_an_extra_stream)
}

/// See the re-export in `../mod.rs`.
pub fn try_holds_another_programs_stream_at(path: &Path) -> io::Result<bool> {
    or_none_without_streams(path, records::names_another_programs_stream)
}

fn or_none_without_streams(path: &Path, judge: fn(&[u8]) -> Option<bool>) -> io::Result<bool> {
    let item = open_item_itself(path)?;
    // The refusal reads the same on FAT, which has no streams to list, and on NTFS having trouble.
    // Only the volume tells them apart.
    judge_streams(&item, judge).or_else(|refusal| match volume_of_open_keeps_extra_streams(&item) {
        Some(false) => Ok(false),
        Some(true) | None => Err(refusal),
    })
}

/// What the filesystem lists for an item.
enum Listed {
    Records(Vec<u8>),
    /// A folder with no stream.
    Nothing,
    /// More than NTFS keeps.
    TooMany,
}

/// What `judge` says of `file`'s list of streams.
fn judge_streams(file: &File, judge: fn(&[u8]) -> Option<bool>) -> io::Result<bool> {
    match read_records(file)? {
        Listed::Records(bytes) => judge(&bytes).ok_or_else(|| io::ErrorKind::InvalidData.into()),
        Listed::Nothing => Ok(false),
        // A list this long holds more than the file's bytes and a download mark.
        Listed::TooMany => Ok(true),
    }
}

/// Every stream `file` holds beside its own bytes.
///
/// # Errors
///
/// `Unsupported` on a volume that keeps none (FAT, exFAT, some shares), or why the list didn't read.
pub(crate) fn named_streams(file: &File) -> io::Result<Vec<NamedStream>> {
    let records = read_records(file).map_err(|refusal| match volume_of_open_keeps_extra_streams(file) {
        Some(false) => io::ErrorKind::Unsupported.into(),
        Some(true) | None => refusal,
    })?;
    match records {
        Listed::Records(bytes) => records::named_streams(&bytes),
        Listed::Nothing => Some(Vec::new()),
        Listed::TooMany => None,
    }
    .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

fn read_records(file: &File) -> io::Result<Listed> {
    let mut words = FIRST_WORDS;
    while words <= MOST_WORDS {
        let mut buffer = vec![0u64; words];
        let size = u32::try_from(size_of_val(buffer.as_slice())).expect("at most 512 KiB");
        // SAFETY: `file` owns the open handle for this whole call, and `buffer` is writable, 8-byte
        // aligned, and exactly `size` bytes, which the call never writes past.
        let ok = unsafe {
            GetFileInformationByHandleEx(file.as_raw_handle(), FileStreamInfo, buffer.as_mut_ptr().cast(), size)
        };
        if ok != 0 {
            return Ok(Listed::Records(
                buffer.iter().flat_map(|word| word.to_ne_bytes()).collect(),
            ));
        }
        let refusal = io::Error::last_os_error();
        match refusal.raw_os_error().and_then(|code| u32::try_from(code).ok()) {
            Some(ERROR_MORE_DATA) => words *= 4,
            Some(ERROR_HANDLE_EOF) => return Ok(Listed::Nothing),
            _ => return Err(refusal),
        }
    }
    Ok(Listed::TooMany)
}

/// See the re-export in `../mod.rs`.
pub fn carry_other_streams(from: &File, to: &File) -> bool {
    let streams = match named_streams(from) {
        Ok(streams) => streams,
        // A drive without streams has none to carry.
        Err(e) => return e.kind() == io::ErrorKind::Unsupported,
    };
    let others: Vec<_> = streams
        .into_iter()
        .map(|stream| (String::from_utf16_lossy(&stream.name), stream))
        .filter(|(name, _)| xattr_of_stream(name).is_none())
        .collect();
    // ❗ Asked first, as every write here: nobody can say what a drive without streams makes of a
    // name with a `:` in it.
    let has_room = others.is_empty() || volume_of_open_keeps_extra_streams(to) == Some(true);
    let mut carried_all = true;
    for (name, stream) in others {
        let copied = if has_room {
            copy_stream(from, to, &stream.name)
        } else {
            Err(io::ErrorKind::Unsupported.into())
        };
        if let Err(e) = copied {
            log::debug!(target: "metadata", "an item's stream stayed behind: {e}");
            carried_all &= !records::counts(&name, stream.size);
        }
    }
    carried_all
}

/// See the re-export in `../mod.rs`.
pub fn carry_other_streams_at(from: &Path, to: &Path) -> bool {
    match (open_item_itself(from), open_item_itself(to)) {
        (Ok(from), Ok(to)) => carry_other_streams(&from, &to),
        _ => false,
    }
}

/// See the re-export in `../mod.rs`.
pub fn wears_every_stream_of(copy: &Path, original: &Path) -> bool {
    let streams_at = |path| open_item_itself(path).and_then(|item| named_streams(&item));
    let wanted = match streams_at(original) {
        Ok(wanted) => wanted,
        // A drive without streams has none to miss.
        Err(e) => return e.kind() == io::ErrorKind::Unsupported,
    };
    let there = streams_at(copy).unwrap_or_default();
    wanted
        .iter()
        .filter(|stream| records::counts(&String::from_utf16_lossy(&stream.name), stream.size))
        .all(|stream| there.contains(stream))
}

pub(crate) fn keeps_extra_streams(path: &Path) -> Option<bool> {
    volume_of_open_keeps_extra_streams(&open_where_it_leads(path).ok()?)
}

/// `FILE_NAMED_STREAMS`: the volume keeps alternate data streams (NTFS, ReFS, most SMB servers;
/// not FAT or exFAT). `winnt.h`'s value; `windows-sys` files it under a feature this crate doesn't
/// need.
const FILE_NAMED_STREAMS: u32 = 0x0004_0000;

/// See the re-export in `../mod.rs`.
pub fn volume_of_open_keeps_extra_streams(file: &File) -> Option<bool> {
    let mut flags: u32 = 0;
    // SAFETY: `file` owns the open handle for this whole call; every buffer argument is null with a
    // zero length, and `flags` is a live out-param.
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut flags,
            std::ptr::null_mut(),
            0,
        )
    };
    (ok != 0).then_some(flags & FILE_NAMED_STREAMS != 0)
}

/// The item itself (a folder too, a link as the link), shared with everyone, its bytes unread.
pub(crate) fn open_item_itself(path: &Path) -> io::Result<File> {
    open_for_attributes(path, FILE_FLAG_OPEN_REPARSE_POINT)
}

/// What `path` leads to, links followed: ❗ a junction or a volume's folder mount (`C:\mnt\stick`)
/// sits on one volume and holds another's files, and only the other can say what they keep.
fn open_where_it_leads(path: &Path) -> io::Result<File> {
    open_for_attributes(path, 0)
}

fn open_for_attributes(path: &Path, links: u32) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | links);
    crate::disk::open_with(&options, path)
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
