//! Windows: `std`'s reader, whose `FindClose` answer is only `debug_assert`ed, so its drop never
//! panics; and the bulk listing a size walk reads ([`list_with_sizes`]).

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::offset_of;
use std::os::windows::ffi::OsStringExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;

use windows_sys::Win32::Foundation::{
    ERROR_INVALID_FUNCTION, ERROR_INVALID_LEVEL, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, ERROR_NOT_SUPPORTED,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_EXTD_DIR_INFO, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileIdExtdDirectoryInfo, GetFileInformationByHandleEx,
};

use super::bulk_records::{self, Record};
use super::{SizedEntry, SizedListing};
use crate::file_identity::{DeviceId, FileId, SizedNode};

pub(crate) use super::std_reader::{RawEntry, Stream, remove_dir_all};

const _: () = {
    assert!(offset_of!(FILE_ID_EXTD_DIR_INFO, NextEntryOffset) == bulk_records::NEXT_ENTRY_OFFSET);
    assert!(offset_of!(FILE_ID_EXTD_DIR_INFO, EndOfFile) == bulk_records::END_OF_FILE);
    assert!(offset_of!(FILE_ID_EXTD_DIR_INFO, FileAttributes) == bulk_records::FILE_ATTRIBUTES);
    assert!(offset_of!(FILE_ID_EXTD_DIR_INFO, FileNameLength) == bulk_records::FILE_NAME_LENGTH);
    assert!(offset_of!(FILE_ID_EXTD_DIR_INFO, ReparsePointTag) == bulk_records::REPARSE_POINT_TAG);
    assert!(offset_of!(FILE_ID_EXTD_DIR_INFO, FileId) == bulk_records::FILE_ID);
    assert!(offset_of!(FILE_ID_EXTD_DIR_INFO, FileName) == bulk_records::FILE_NAME);
};

/// The buffer each call fills, in 8-byte words since the records are 8-byte aligned: 64 KiB,
/// some 500 entries a call.
const BUFFER_WORDS: usize = 8 * 1024;

/// Reads the folder's own records through one handle on it (`FileIdExtdDirectoryInfo`): the
/// same facts Explorer lists, plus each entry's 128-bit id.
pub(crate) fn list_with_sizes(folder: &Path) -> SizedListing {
    let Ok(handle) = open_folder(folder) else {
        return SizedListing::Failed;
    };
    let mut buffer = vec![0u64; BUFFER_WORDS];
    let mut found = Vec::new();
    loop {
        match next_records(&handle, &mut buffer) {
            Ok(Some(records)) => found.extend(records),
            Ok(None) => break,
            Err(e) if refuses_the_class(&e) => return SizedListing::NotOffered,
            Err(_) => return SizedListing::Failed,
        }
    }
    // The records number nodes, not volumes: the folder's own volume completes each id.
    let Some(device) = DeviceId::of_open(&handle) else {
        return SizedListing::NotOffered;
    };
    SizedListing::Listed(found.into_iter().map(|record| sized_entry(record, device)).collect())
}

fn sized_entry(record: Record, device: DeviceId) -> SizedEntry {
    SizedEntry {
        name: OsString::from_wide(&record.name),
        kind: record.kind,
        node: SizedNode::listed(record.len, FileId::from_listing(device, record.node)),
    }
}

/// A handle that lists `folder` (a final link followed, as `std::fs::read_dir` does) and shares
/// everything.
fn open_folder(folder: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        // ❗ With a trailing separator: Win32 drops trailing spaces and dots off a path's last
        // name, so a plain `C:\x\new ` would open its sibling `C:\x\new` and count that instead.
        // One dot before the separator still drops (`C:\x\new.\` is `C:\x\new\`), as it does for
        // `std::fs::read_dir`: only a verbatim path tells those two apart.
        .open(folder.join(""))
}

/// The next records of `folder`'s listing, or `None` past the last.
fn next_records(folder: &File, buffer: &mut [u64]) -> io::Result<Option<Vec<Record>>> {
    let size = u32::try_from(size_of_val(buffer)).expect("64 KiB fits");
    bulk_records::forget(buffer);
    // SAFETY: `folder` owns the open handle for this whole call, and `buffer` is writable,
    // 8-byte aligned, and exactly `size` bytes, which the call never writes past.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            folder.as_raw_handle(),
            FileIdExtdDirectoryInfo,
            buffer.as_mut_ptr().cast(),
            size,
        )
    };
    if ok == 0 {
        let e = io::Error::last_os_error();
        return if is_code(&e, ERROR_NO_MORE_FILES) {
            Ok(None)
        } else {
            Err(e)
        };
    }
    // SAFETY: the same `size` bytes, initialized (zeroed at first, then written by the call),
    // read as `u8`, which any bytes are, while `buffer` stays borrowed.
    let bytes = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), size_of_val(buffer)) };
    match bulk_records::records(bytes) {
        Some(records) => Ok(Some(records)),
        None => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// Whether the filesystem doesn't offer this listing at all, rather than failing this folder.
fn refuses_the_class(e: &io::Error) -> bool {
    [
        ERROR_INVALID_PARAMETER,
        ERROR_INVALID_FUNCTION,
        ERROR_NOT_SUPPORTED,
        ERROR_INVALID_LEVEL,
    ]
    .iter()
    .any(|code| is_code(e, *code))
}

fn is_code(e: &io::Error, code: u32) -> bool {
    e.raw_os_error().and_then(|raw| u32::try_from(raw).ok()) == Some(code)
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
