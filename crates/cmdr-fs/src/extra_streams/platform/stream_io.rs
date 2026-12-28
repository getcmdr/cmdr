//! Reading, writing, and removing one named stream of an open item.
//!
//! Three promises, each kept by every open here:
//!
//! - **The item's own stream, ❌ never a link's target's** (`FILE_FLAG_OPEN_REPARSE_POINT`), at the
//!   path the handle in hand gives, so nothing that took the name since is reached.
//! - **The item's dates stay.** NTFS stamps the file when a handle that wrote to any of its streams
//!   closes. A handle that opens to write says "leave the dates alone" before its first byte
//!   ([`freeze_dates`]), so nothing has to be put back, and a write that stops halfway moved nothing.
//! - **An online-only file stays in the cloud**: a stream is on this disk, and the open asks for no
//!   recall.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::windows::ffi::OsStringExt as _;
use std::os::windows::fs::{FileExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::PathBuf;

use super::records::names_one_stream;
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_APPEND_DATA, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_NAME_NORMALIZED, FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
    FILE_WRITE_DATA, FileDispositionInfo, GetFileSizeEx, GetFinalPathNameByHandleW, SetFileInformationByHandle,
    SetFileTime,
};

/// The longest value written over, since it's held in memory to put back should the write fail: a
/// sidecar's cap, far past any tag or comment. Only a resource fork is ever longer.
const PUT_BACK_UP_TO: u64 = 16 * 1024 * 1024;

/// How much of a stream a copy holds at once.
const COPY_CHUNK: usize = 1 << 20;

/// The bytes of `item`'s stream `name`; `None` when it has none by that name.
pub(crate) fn read_stream(item: &File, name: &[u16]) -> io::Result<Option<Vec<u8>>> {
    let Some(mut stream) = open_to_read(item, name)? else {
        return Ok(None);
    };
    let mut value = Vec::new();
    stream.read_to_end(&mut value)?;
    Ok(Some(value))
}

/// Up to `buf.len()` bytes of `item`'s stream `name` from `position`: how many, `0` past its end.
pub(crate) fn read_stream_at(item: &File, name: &[u16], buf: &mut [u8], position: u64) -> io::Result<usize> {
    let stream = open_to_read(item, name)?.ok_or(io::ErrorKind::NotFound)?;
    stream.seek_read(buf, position)
}

/// Makes `value` the whole of `item`'s stream `name`, which `is_there` already or has to be made.
/// ❗ One that turned up meanwhile is refused, ❌ never written over: nobody has said whose it is.
///
/// Written where it is, since NTFS renames no stream over one that holds something. When that
/// fails, what it held is put back, and one this made goes again. One too long to put back
/// ([`PUT_BACK_UP_TO`]) is refused untouched.
pub(crate) fn write_stream(item: &File, name: &[u16], value: &[u8], is_there: bool) -> io::Result<()> {
    let stream = open_to_write(item, name, is_there)?;
    let held = if is_there {
        let len = stream_len(&stream)?;
        if len > PUT_BACK_UP_TO {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let mut held = vec![0; usize::try_from(len).map_err(|_| io::ErrorKind::FileTooLarge)?];
        read_whole(&stream, &mut held)?;
        Some(held)
    } else {
        None
    };
    let written = fill(&stream, value).and_then(|()| flush(&stream));
    if written.is_err() {
        // Best effort: whatever refused the write may refuse this too.
        let put_back = match &held {
            Some(held) => fill(&stream, held),
            // Cut short, it would read as a whole value.
            None => {
                drop(stream);
                remove_stream(item, name)
            }
        };
        if let Err(e) = put_back {
            log::warn!(target: "metadata", "a stream whose write failed isn't what it was: {e}");
        }
    }
    written
}

/// Removes `item`'s stream `name`; one that's gone already is no failure.
pub(crate) fn remove_stream(item: &File, name: &[u16]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.access_mode(DELETE | FILE_WRITE_ATTRIBUTES);
    let stream = match open(&mut options, item, name) {
        Ok(stream) => stream,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    freeze_dates(&stream)?;
    let gone = FILE_DISPOSITION_INFO { DeleteFile: true };
    let size = u32::try_from(size_of::<FILE_DISPOSITION_INFO>()).expect("one byte");
    // SAFETY: `stream` owns the open handle for this whole call, and `gone` is a live value of the
    // type and size this information class reads.
    let ok = unsafe {
        SetFileInformationByHandle(
            stream.as_raw_handle(),
            FileDispositionInfo,
            (&raw const gone).cast(),
            size,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Copies `source`'s stream `name` onto `target`, where it must be new, a chunk at a time. One cut
/// short goes again.
pub(crate) fn copy_stream(source: &File, target: &File, name: &[u16]) -> io::Result<()> {
    let mut from = open_to_read(source, name)?.ok_or(io::ErrorKind::NotFound)?;
    let mut to = open_to_write(target, name, false)?;
    let copied = copy_all(&mut from, &mut to).and_then(|()| flush(&to));
    if copied.is_err() {
        drop(to);
        let _ = remove_stream(target, name);
    }
    copied
}

fn copy_all(from: &mut File, to: &mut File) -> io::Result<()> {
    let mut chunk = vec![0; COPY_CHUNK];
    loop {
        match from.read(&mut chunk)? {
            0 => return Ok(()),
            read => to.write_all(&chunk[..read])?,
        }
    }
}

/// `value` from the start, and nothing after it.
fn fill(stream: &File, value: &[u8]) -> io::Result<()> {
    let mut at = 0;
    while at < value.len() {
        match stream.seek_write(&value[at..], at as u64)? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            written => at += written,
        }
    }
    stream.set_len(value.len() as u64)
}

/// The length of the stream `stream` has open, ❌ not the file's.
fn stream_len(stream: &File) -> io::Result<u64> {
    let mut len = 0;
    // SAFETY: `stream` owns the open handle for this whole call, and `len` is a live out-param.
    if unsafe { GetFileSizeEx(stream.as_raw_handle(), &raw mut len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    u64::try_from(len).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn read_whole(stream: &File, buf: &mut [u8]) -> io::Result<()> {
    let mut at = 0;
    while at < buf.len() {
        match stream.seek_read(&mut buf[at..], at as u64)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            read => at += read,
        }
    }
    Ok(())
}

/// A copy's file is on the drive before its streams go on, and a move deletes the original next. A
/// filesystem that can't flush says so for the file too.
fn flush(stream: &File) -> io::Result<()> {
    match stream.sync_data() {
        Err(e) if !crate::durable::is_sync_unsupported(&e) => Err(e),
        _ => Ok(()),
    }
}

fn open_to_read(item: &File, name: &[u16]) -> io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.access_mode(FILE_READ_DATA);
    match open(&mut options, item, name) {
        Ok(stream) => Ok(Some(stream)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn open_to_write(item: &File, name: &[u16], is_there: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(!is_there)
        .access_mode(FILE_READ_DATA | FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_ATTRIBUTES);
    let stream = open(&mut options, item, name)?;
    if let Err(e) = freeze_dates(&stream) {
        drop(stream);
        if !is_there {
            let _ = remove_stream(item, name);
        }
        return Err(e);
    }
    Ok(stream)
}

fn open(options: &mut OpenOptions, item: &File, name: &[u16]) -> io::Result<File> {
    if !names_one_stream(name) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut path = path_of_open(item)?.into_os_string();
    path.push(":");
    path.push(OsString::from_wide(name));
    // Said in full, so no name can be read as another kind of stream.
    path.push(":$DATA");
    options
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL)
        .open(path)
}

/// Nothing done through `handle` moves the item's Modified or Accessed date: `SetFileTime` with all
/// bits set, right after the open (Microsoft's documentation of it).
fn freeze_dates(handle: &File) -> io::Result<()> {
    let as_they_are = FILETIME {
        dwLowDateTime: u32::MAX,
        dwHighDateTime: u32::MAX,
    };
    // SAFETY: `handle` owns the open handle for this whole call, a null creation date means "as it
    // is", and both dates are one live value.
    let ok = unsafe {
        SetFileTime(
            handle.as_raw_handle(),
            std::ptr::null(),
            &raw const as_they_are,
            &raw const as_they_are,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The open item's path, verbatim (`\\?\C:\…`), so past `MAX_PATH` too, and exactly its name.
fn path_of_open(item: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 512];
    loop {
        let capacity = u32::try_from(buffer.len()).map_err(|_| io::ErrorKind::InvalidData)?;
        // SAFETY: `item` owns the open handle for this whole call, and `buffer` is a live, writable
        // array of `capacity` UTF-16 units.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                item.as_raw_handle(),
                buffer.as_mut_ptr(),
                capacity,
                FILE_NAME_NORMALIZED,
            )
        };
        let len = usize::try_from(len).map_err(|_| io::ErrorKind::InvalidData)?;
        if len == 0 {
            return Err(io::Error::last_os_error());
        }
        if len < buffer.len() {
            buffer.truncate(len);
            return Ok(OsString::from_wide(&buffer).into());
        }
        // Too small: `len` is the size needed, the terminating NUL included.
        buffer.resize(len, 0);
    }
}
