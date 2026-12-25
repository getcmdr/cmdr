//! How many entries an archive's directory lists, with no tree built and no limit on the
//! count: how Compress checks an archive it made that [`ArchiveIndex::parse`](super::ArchiveIndex::parse)
//! would turn down for its size (getcmdr/cmdr#2306).
//!
//! ❌ Only for an archive this app just wrote, never for one that came from anywhere else. What
//! keeps a crafted archive from taking all memory is the limits a parse has, and these counts
//! have none of them.

use std::sync::Arc;

use super::error::ArchiveError;
use super::format::ArchiveFormat;
use super::source::ArchiveByteSource;

const END_OF_DIRECTORY: u32 = 0x0605_4b50;
const ZIP64_LOCATOR: u32 = 0x0706_4b50;
const ZIP64_END_OF_DIRECTORY: u32 = 0x0606_4b50;
const DIRECTORY_ENTRY: u32 = 0x0201_4b50;
const END_OF_DIRECTORY_LEN: u64 = 22;
const ZIP64_LOCATOR_LEN: u64 = 20;
const ZIP64_END_OF_DIRECTORY_LEN: u64 = 56;
const DIRECTORY_ENTRY_LEN: usize = 46;
/// How much of a zip's directory is held at a time. Longer than the longest entry (its three
/// length fields are `u16`), so a whole one always fits.
const WINDOW: usize = 1024 * 1024;

/// How many entries `source` lists, folders and `__MACOSX` ones included. `sevenz_memory_kib`
/// is what reading a 7z's header may take, which its writer knows.
///
/// # Errors
///
/// `Corrupt` for a directory that isn't whole: cut short, or holding another number of entries
/// than it says. `Io` for a read that failed.
pub(crate) fn count_entries(
    source: Arc<dyn ArchiveByteSource>,
    format: ArchiveFormat,
    password: Option<&str>,
    sevenz_memory_kib: usize,
) -> Result<u64, ArchiveError> {
    match format {
        ArchiveFormat::Zip | ArchiveFormat::Ooxml => count_zip(source.as_ref()),
        ArchiveFormat::SevenZ => super::sevenz::count_entries(source, password, sevenz_memory_kib),
        // Compress writes no other format.
        _ => Err(ArchiveError::Unsupported(
            "counting entries without a parse".to_string(),
        )),
    }
}

fn corrupt(what: &str) -> ArchiveError {
    ArchiveError::Corrupt(what.to_string())
}

fn read_exact_at(source: &dyn ArchiveByteSource, mut offset: u64, mut buf: &mut [u8]) -> Result<(), ArchiveError> {
    while !buf.is_empty() {
        let read = source.read_at(offset, buf)?;
        if read == 0 {
            return Err(corrupt("the zip's directory is cut short"));
        }
        offset += read as u64;
        buf = &mut buf[read..];
    }
    Ok(())
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(std::array::from_fn(|index| bytes[at + index]))
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(std::array::from_fn(|index| bytes[at + index]))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(std::array::from_fn(|index| bytes[at + index]))
}

/// Where a zip's directory lies, and how many entries it says it has.
struct Directory {
    start: u64,
    end: u64,
    entries: u64,
}

/// Reads the end records of a zip with no comment, which is what Compress writes: the last one
/// sits exactly at the file's end, so a cut-off file has none.
fn find_directory(source: &dyn ArchiveByteSource) -> Result<Directory, ArchiveError> {
    let no_end = || corrupt("the zip doesn't end in its directory's end record");
    let end_at = source.size().checked_sub(END_OF_DIRECTORY_LEN).ok_or_else(no_end)?;
    let mut end = [0u8; END_OF_DIRECTORY_LEN as usize];
    read_exact_at(source, end_at, &mut end)?;
    if u32_at(&end, 0) != END_OF_DIRECTORY || u16_at(&end, 20) != 0 {
        return Err(no_end());
    }
    if let Some(locator_at) = end_at.checked_sub(ZIP64_LOCATOR_LEN) {
        let mut locator = [0u8; ZIP64_LOCATOR_LEN as usize];
        read_exact_at(source, locator_at, &mut locator)?;
        if u32_at(&locator, 0) == ZIP64_LOCATOR {
            let zip64_at = u64_at(&locator, 8);
            if zip64_at
                .checked_add(ZIP64_END_OF_DIRECTORY_LEN)
                .is_none_or(|end| end > locator_at)
            {
                return Err(no_end());
            }
            let mut zip64 = [0u8; ZIP64_END_OF_DIRECTORY_LEN as usize];
            read_exact_at(source, zip64_at, &mut zip64)?;
            if u32_at(&zip64, 0) != ZIP64_END_OF_DIRECTORY {
                return Err(no_end());
            }
            return directory_before(zip64_at, u64_at(&zip64, 48), u64_at(&zip64, 40), u64_at(&zip64, 32));
        }
    }
    directory_before(
        end_at,
        u64::from(u32_at(&end, 16)),
        u64::from(u32_at(&end, 12)),
        u64::from(u16_at(&end, 10)),
    )
}

/// The directory of `len` bytes at `start`, which has to end where its own end record begins.
fn directory_before(end: u64, start: u64, len: u64, entries: u64) -> Result<Directory, ArchiveError> {
    if start.checked_add(len) != Some(end) {
        return Err(corrupt("the zip's directory isn't where its end record says"));
    }
    Ok(Directory { start, end, entries })
}

/// Walks a zip's directory entry by entry, holding [`WINDOW`] bytes of it at a time.
fn count_zip(source: &dyn ArchiveByteSource) -> Result<u64, ArchiveError> {
    let directory = find_directory(source)?;
    let mut window: Vec<u8> = Vec::new();
    // Where the window's first byte sits in the file, and how far into it the walk is.
    let (mut window_at, mut position) = (directory.start, 0usize);
    let mut counted = 0u64;
    while window_at + (position as u64) < directory.end {
        let left = window.len() - position;
        let length = (left >= DIRECTORY_ENTRY_LEN).then(|| {
            let entry = &window[position..];
            DIRECTORY_ENTRY_LEN
                + usize::from(u16_at(entry, 28))
                + usize::from(u16_at(entry, 30))
                + usize::from(u16_at(entry, 32))
        });
        let Some(length) = length.filter(|length| *length <= left) else {
            // The next stretch, from this entry's first byte.
            window_at += position as u64;
            let rest = directory.end - window_at;
            let take = usize::try_from(rest).map_or(WINDOW, |rest| rest.min(WINDOW));
            if take <= left {
                return Err(corrupt("the zip's directory is cut short"));
            }
            window.resize(take, 0);
            read_exact_at(source, window_at, &mut window)?;
            position = 0;
            continue;
        };
        if u32_at(&window, position) != DIRECTORY_ENTRY {
            return Err(corrupt("the zip's directory holds something that isn't an entry"));
        }
        position += length;
        counted += 1;
    }
    if counted != directory.entries {
        return Err(corrupt(
            "the zip's directory holds another number of entries than it says",
        ));
    }
    Ok(counted)
}

#[cfg(test)]
#[path = "count_test.rs"]
mod tests;
