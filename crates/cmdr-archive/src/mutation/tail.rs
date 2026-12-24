//! The lean append: an edit that only ADDS keeps the original's bytes up to its
//! central directory and rewrites just the tail behind them.
//!
//! The new archive goes into the same sibling temp as a full rewrite, but the
//! temp starts as a copy-on-write clone of the original (APFS) or a byte copy
//! of its entries, cut where the old central directory began. The new entries
//! follow, then the old central directory records VERBATIM, the new entries'
//! records, and a fresh end record. The result is an ordinary zip: entries
//! contiguous, one central directory, no dead bytes, so every reader takes it,
//! `ditto`'s forward scan included. The swap is the full rewrite's atomic
//! rename, so the original stays untouched until then, exactly as before.
//!
//! Why not append past the old end: `ditto -x -k` stops at the old central
//! directory and silently drops every entry behind it
//! (`docs/notes/m-append-spike.md`). DETAILS § "Adding without rewriting".

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use zip::{ZipArchive, ZipWriter};

use super::changeset::{Changeset, MutationError};
use super::original::OriginalZip;
use super::plan::RetainedPlan;

/// Central directory end record signature (`PK\x05\x06`).
const EOCD_SIG: u32 = 0x0605_4b50;
/// ZIP64 end record signature (`PK\x06\x06`).
const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
/// ZIP64 end locator signature (`PK\x06\x07`).
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
/// Central directory file header signature (`PK\x01\x02`).
const CENTRAL_HEADER_SIG: u32 = 0x0201_4b50;
const EOCD_LEN: u64 = 22;
const ZIP64_LOCATOR_LEN: u64 = 20;
/// The ZIP64 end record's fixed part after its signature and size field.
const ZIP64_EOCD_BODY_LEN: u64 = 44;
/// The ZIP64 end record in full: signature, size field, fixed body.
const ZIP64_EOCD_LEN: u64 = 12 + ZIP64_EOCD_BODY_LEN;
/// "Version made by / needed" for a ZIP64 end record: 4.5, the ZIP64 version.
const ZIP64_VERSION: u16 = 45;

/// What a lean append kept of the original, reported through
/// `MutationHooks::on_landed` once the edit has landed. A remote edit
/// reads it to build the new archive on the server from the original's own
/// bytes and upload only the tail (`crates/cmdr-operations/src/archive_edit/DETAILS.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TailRewrite {
    /// The original's first `kept_len` bytes, everything ahead of its central
    /// directory, sit unchanged at the start of the new archive.
    pub kept_len: u64,
    /// The original archive's length.
    pub original_len: u64,
    /// The original central directory, `original_cd_len` bytes at `kept_len`
    /// in the original, sits VERBATIM at `original_cd_moved_to` in the new one.
    pub original_cd_len: u64,
    /// Where the original central directory starts in the new archive.
    pub original_cd_moved_to: u64,
    /// The new archive's length.
    pub new_len: u64,
}

/// Where an archive's central directory sits, as its end records say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ZipEnd {
    pub(super) cd_start: u64,
    pub(super) cd_len: u64,
    pub(super) entries: u64,
    /// The archive comment, raw.
    pub(super) comment: Vec<u8>,
    /// The archive carries ZIP64 end records; the rewrite keeps them.
    pub(super) zip64: bool,
    /// The file's length.
    pub(super) len: u64,
}

/// Whether `changeset` may take the lean append against the archive `src`
/// planned as `plan`: it only adds (files or folders), keeps every original
/// entry under its own name, and writes no name already in the archive. Any
/// other edit removes or renames bytes, so it takes the full rewrite, which
/// physically drops them. So does an add of the archive-root `mimetype`, which
/// an EPUB or OpenDocument reader wants FIRST, where only a rewrite can put it.
pub(super) fn only_adds(changeset: &Changeset, plan: &RetainedPlan, src: &ZipArchive<File>) -> bool {
    let adds_something = !changeset.adds.is_empty() || !changeset.mkdirs.is_empty();
    let keeps_everything = plan.deleted_count == 0
        && plan.entries.len() == src.len()
        && plan.entries.iter().all(|entry| entry.new_name.is_none());
    adds_something
        && keeps_everything
        && !changeset.adds.iter().any(super::mutator::is_root_mimetype)
        && new_names(changeset).all(|name| src.index_for_name_raw(name.as_bytes()).is_none())
}

/// Every entry name the edit may write: each added file, its sidecar, each new
/// folder (as `add_directory` stores it, slash-ended), and a sourced folder's
/// sidecar. A clash takes the full rewrite, which refuses it as before.
fn new_names(changeset: &Changeset) -> impl Iterator<Item = String> + '_ {
    let files = changeset.adds.iter().flat_map(|add| {
        let name = add.inner_path.trim_matches('/');
        [name.to_string(), super::mutator::sidecar_entry_name(name)]
    });
    let dirs = changeset.mkdirs.iter().flat_map(|dir| {
        let name = dir.trim_matches('/');
        [format!("{name}/"), super::mutator::sidecar_entry_name(name)]
    });
    files.chain(dirs)
}

impl ZipEnd {
    /// Reads `file`'s end records, or `None` for a layout the lean append
    /// doesn't take: no end record that ends exactly at the file's end (bytes
    /// trailing it), a multi-disk archive, ZIP64 extensible data, or a central
    /// directory that doesn't end right where the end records begin. That last
    /// check also catches an archive whose offsets count from a prepended stub
    /// rather than the file's start, which new records would contradict. Each
    /// of those takes the full rewrite.
    pub(super) fn read(file: &mut File) -> io::Result<Option<Self>> {
        let len = file.metadata()?.len();
        if len < EOCD_LEN {
            return Ok(None);
        }
        let window = len.min(EOCD_LEN + u64::from(u16::MAX));
        let mut tail = vec![0u8; window as usize];
        file.seek(SeekFrom::Start(len - window))?;
        file.read_exact(&mut tail)?;
        let Some(at) = last_end_record(&tail) else {
            return Ok(None);
        };
        let eocd_pos = len - window + at as u64;
        let record = &tail[at..];
        let disk = u16_at(record, 4);
        let cd_disk = u16_at(record, 6);
        let entries_here = u16_at(record, 8);
        let entries = u16_at(record, 10);
        let cd_len = u32_at(record, 12);
        let cd_start = u32_at(record, 16);
        let comment = record[EOCD_LEN as usize..].to_vec();
        if disk != 0 || cd_disk != 0 || entries_here != entries {
            return Ok(None);
        }

        let mut end = ZipEnd {
            cd_start: u64::from(cd_start),
            cd_len: u64::from(cd_len),
            entries: u64::from(entries),
            comment,
            zip64: false,
            len,
        };
        let mut cd_end = eocd_pos;
        if eocd_pos >= ZIP64_LOCATOR_LEN {
            let mut locator = [0u8; ZIP64_LOCATOR_LEN as usize];
            file.seek(SeekFrom::Start(eocd_pos - ZIP64_LOCATOR_LEN))?;
            file.read_exact(&mut locator)?;
            if u32_at(&locator, 0) == ZIP64_LOCATOR_SIG {
                let Some(zip64) = read_zip64_end(file, &locator, eocd_pos - ZIP64_LOCATOR_LEN)? else {
                    return Ok(None);
                };
                (end.cd_start, end.cd_len, end.entries, cd_end) = zip64;
                end.zip64 = true;
            }
        }
        let saturated = entries == u16::MAX || cd_len == u32::MAX || cd_start == u32::MAX;
        if (saturated && !end.zip64) || end.cd_start.checked_add(end.cd_len) != Some(cd_end) {
            return Ok(None);
        }
        if end.entries > 0 {
            let mut sig = [0u8; 4];
            file.seek(SeekFrom::Start(end.cd_start))?;
            file.read_exact(&mut sig)?;
            if u32::from_le_bytes(sig) != CENTRAL_HEADER_SIG {
                return Ok(None);
            }
        }
        Ok(Some(end))
    }
}

/// The ZIP64 end record the `locator` (read at `locator_pos`) points to, as
/// `(cd_start, cd_len, entries, record_pos)`, or `None` when it isn't the
/// plain single-disk shape sitting right before the locator.
fn read_zip64_end(file: &mut File, locator: &[u8], locator_pos: u64) -> io::Result<Option<(u64, u64, u64, u64)>> {
    let record_pos = u64_at(locator, 8);
    let total_disks = u32_at(locator, 16);
    if u32_at(locator, 4) != 0 || total_disks > 1 || record_pos.checked_add(ZIP64_EOCD_LEN) != Some(locator_pos) {
        return Ok(None);
    }
    let mut record = [0u8; ZIP64_EOCD_LEN as usize];
    file.seek(SeekFrom::Start(record_pos))?;
    file.read_exact(&mut record)?;
    let plain = u32_at(&record, 0) == ZIP64_EOCD_SIG
        && u64_at(&record, 4) == ZIP64_EOCD_BODY_LEN
        && u32_at(&record, 16) == 0
        && u32_at(&record, 20) == 0
        && u64_at(&record, 24) == u64_at(&record, 32);
    Ok(plain.then(|| {
        (
            u64_at(&record, 48),
            u64_at(&record, 40),
            u64_at(&record, 32),
            record_pos,
        )
    }))
}

/// The offset in `tail` of the LAST end record that ends exactly at the end of
/// `tail` (its comment running to the last byte). The last one, so a stray
/// signature inside a comment or an older end record further back can't
/// redirect the edit to a stale directory.
fn last_end_record(tail: &[u8]) -> Option<usize> {
    let last_start = tail.len().checked_sub(EOCD_LEN as usize)?;
    (0..=last_start).rev().find(|&at| {
        u32_at(tail, at) == EOCD_SIG && at + EOCD_LEN as usize + usize::from(u16_at(tail, at + 20)) == tail.len()
    })
}

/// Opens the lean append's temp at `temp`, holding the original's first
/// `kept_len` bytes and nothing after, positioned at its end: a clone cut short
/// where the filesystem can clone, else a byte copy of just those bytes.
///
/// ❗ The clone goes by the zip's PATH, so it may be of a file another app put
/// there: the caller looks again before it writes behind it.
pub(super) fn start_from_original(original: &OriginalZip, temp: &Path, kept_len: u64) -> io::Result<File> {
    if let Some(mut clone) = cmdr_fs::clone_file::clone_writable(original.path(), temp)? {
        clone.set_len(kept_len)?;
        clone.seek(SeekFrom::Start(kept_len))?;
        return Ok(clone);
    }
    let mut out = cmdr_fs::disk::open_with(OpenOptions::new().read(true).write(true).create_new(true), temp)?;
    let copied = io::copy(&mut original.reader()?.take(kept_len), &mut out)?;
    if copied != kept_len {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the archive ended before its entries did",
        ));
    }
    Ok(out)
}

/// Finishes the lean append: `writer` has written the new entries after the
/// original's kept bytes, so this writes the original's central directory
/// (streamed from `original`, verbatim), the new entries' records, and one end
/// record for all of them, then cuts the temp there.
pub(super) fn finish(
    writer: ZipWriter<File>,
    original: &OriginalZip,
    end: &ZipEnd,
) -> Result<(File, TailRewrite), MutationError> {
    // The writer's own directory and end record name only the new entries;
    // read them back, then write over them.
    let mut temp = writer.finish().map_err(MutationError::Zip)?;
    let added = ZipEnd::read(&mut temp)
        .map_err(MutationError::Io)?
        .ok_or_else(|| MutationError::Io(io::Error::other("the new entries' directory didn't read back")))?;
    let mut added_records =
        vec![0u8; usize::try_from(added.cd_len).map_err(|e| MutationError::Io(io::Error::other(e)))?];
    temp.seek(SeekFrom::Start(added.cd_start)).map_err(MutationError::Io)?;
    temp.read_exact(&mut added_records).map_err(MutationError::Io)?;

    temp.seek(SeekFrom::Start(added.cd_start)).map_err(MutationError::Io)?;
    let mut source = original.reader().map_err(MutationError::OpenOriginal)?;
    source
        .seek(SeekFrom::Start(end.cd_start))
        .map_err(MutationError::OpenOriginal)?;
    let copied = io::copy(&mut source.take(end.cd_len), &mut temp).map_err(MutationError::Io)?;
    if copied != end.cd_len {
        return Err(MutationError::Io(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the archive ended before its central directory did",
        )));
    }
    temp.write_all(&added_records).map_err(MutationError::Io)?;
    let directory = Directory {
        start: added.cd_start,
        len: end.cd_len + added.cd_len,
        entries: end.entries + added.entries,
    };
    write_end(&mut temp, &directory, &end.comment, end.zip64).map_err(MutationError::Io)?;
    let new_len = temp.stream_position().map_err(MutationError::Io)?;
    temp.set_len(new_len).map_err(MutationError::Io)?;
    let rewrite = TailRewrite {
        kept_len: end.cd_start,
        original_len: end.len,
        original_cd_len: end.cd_len,
        original_cd_moved_to: added.cd_start,
        new_len,
    };
    Ok((temp, rewrite))
}

/// A central directory, for its end records.
pub(super) struct Directory {
    pub(super) start: u64,
    pub(super) len: u64,
    pub(super) entries: u64,
}

/// Writes the end records for `directory` at the writer's position: ZIP64 ones
/// first when `zip64` is asked or a count or offset no longer fits the classic
/// record (whose fields then say "see ZIP64", all ones), then the classic
/// record with `comment`.
pub(super) fn write_end(out: &mut impl Write, directory: &Directory, comment: &[u8], zip64: bool) -> io::Result<()> {
    let entries16 = u16::try_from(directory.entries).ok().filter(|&n| n != u16::MAX);
    let len32 = u32::try_from(directory.len).ok().filter(|&n| n != u32::MAX);
    let start32 = u32::try_from(directory.start).ok().filter(|&n| n != u32::MAX);
    let comment_len = u16::try_from(comment.len()).map_err(io::Error::other)?;
    if zip64 || entries16.is_none() || len32.is_none() || start32.is_none() {
        let record_pos = directory.start + directory.len;
        let mut record = Vec::with_capacity((ZIP64_EOCD_LEN + ZIP64_LOCATOR_LEN) as usize);
        record.extend_from_slice(&ZIP64_EOCD_SIG.to_le_bytes());
        record.extend_from_slice(&ZIP64_EOCD_BODY_LEN.to_le_bytes());
        record.extend_from_slice(&ZIP64_VERSION.to_le_bytes());
        record.extend_from_slice(&ZIP64_VERSION.to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&directory.entries.to_le_bytes());
        record.extend_from_slice(&directory.entries.to_le_bytes());
        record.extend_from_slice(&directory.len.to_le_bytes());
        record.extend_from_slice(&directory.start.to_le_bytes());
        record.extend_from_slice(&ZIP64_LOCATOR_SIG.to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&record_pos.to_le_bytes());
        record.extend_from_slice(&1u32.to_le_bytes());
        out.write_all(&record)?;
    }
    let entries = entries16.unwrap_or(u16::MAX);
    let mut record = Vec::with_capacity(EOCD_LEN as usize + comment.len());
    record.extend_from_slice(&EOCD_SIG.to_le_bytes());
    record.extend_from_slice(&0u16.to_le_bytes());
    record.extend_from_slice(&0u16.to_le_bytes());
    record.extend_from_slice(&entries.to_le_bytes());
    record.extend_from_slice(&entries.to_le_bytes());
    record.extend_from_slice(&len32.unwrap_or(u32::MAX).to_le_bytes());
    record.extend_from_slice(&start32.unwrap_or(u32::MAX).to_le_bytes());
    record.extend_from_slice(&comment_len.to_le_bytes());
    record.extend_from_slice(comment);
    out.write_all(&record)
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    let mut word = [0u8; 4];
    word.copy_from_slice(&bytes[at..at + 4]);
    u32::from_le_bytes(word)
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(word)
}

#[cfg(test)]
#[path = "tail_test.rs"]
mod tail_test;
