//! LZH / LHA archives (`.lzh`, `.lha`), read-only: a header walk to index, then
//! one member decoded on its own per read.
//!
//! An LZH is a run of members, each a header ([`super::lha_header`], parsed
//! sans-IO) followed by its stored bytes, ended by a zero byte. Every header
//! records its member's stored length, so the index HOPS header to header and
//! never decodes; and a member's bytes are one contiguous range, so a read seeks
//! straight to them. That makes the format random-access, like a zip
//! ([`ArchiveFormat::is_sequential`](super::format::ArchiveFormat::is_sequential)
//! is `false`): no one-pass extract, and an F3 on the last member costs that
//! member alone.
//!
//! The walk reads headers through a 64 KiB window ([`HeaderWindow`]), so a
//! remote archive of small members costs one ranged read per window, not one per
//! member. Names are decoded once the walk has seen every header (an archive
//! picks one byte encoding for all its names, [`NameDecoder`]), then every name
//! goes through the shared sanitizer. Reads check the member's CRC16 and length
//! at its end ([`CheckedMember`]).

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use jiff::tz::TimeZone;

use super::error::ArchiveError;
use super::lha_codec;
use super::lha_header::{self, Header, HeaderError, Method, Mtime, Step, crc16_update};
use super::raw::{MAX_TREE_NODES, RawEntry};
use super::reader::{ArchiveEntryReader, pump_read};
use super::source::{ArchiveByteSource, SourceRangeReader};
use super::zip_times::{dos_wall_clock, wall_clock_to_unix};

/// One member's read handle: where its stored bytes are and how to decode them.
#[derive(Debug, Clone)]
pub(super) struct LhaMember {
    data_offset: u64,
    compressed_size: u64,
    original_size: u64,
    method: Method,
    method_id: [u8; 5],
    crc: Option<u16>,
}

/// The LHA entry store: each file's read handle by its sanitized inner path.
pub(super) struct LhaStore {
    members: HashMap<String, LhaMember>,
}

impl LhaStore {
    pub(super) fn new(members: HashMap<String, LhaMember>) -> Self {
        Self { members }
    }

    /// Opens a streaming reader over the member at `inner`: its stored range,
    /// decoded, CRC- and length-checked at the end. A method this build can't
    /// decode, or one that would buffer past the cap, fails here, before the
    /// reader exists.
    pub(super) fn open_read(
        &self,
        inner: &str,
        total: u64,
        source: Arc<dyn ArchiveByteSource>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        let member = self
            .members
            .get(inner)
            .cloned()
            .ok_or_else(|| ArchiveError::NotFound(inner.to_string()))?;
        let raw = SourceRangeReader::new(source, member.data_offset, member.compressed_size);
        let decoded = lha_codec::open(
            member.method,
            &member.method_id,
            raw,
            member.compressed_size,
            member.original_size,
        )?;
        Ok(ArchiveEntryReader::spawn_with(runtime, Some(total), move |tx| {
            let checked = CheckedMember::new(decoded, member.original_size, member.crc);
            // No limit: the checked reader ends the member, so its length and CRC
            // checks run at the end.
            pump_read(checked, &tx, None, classify_read_error);
        }))
    }
}

/// Parses an LZH into the format-neutral entry list: one hop per header, no
/// decoding. DOS times read as the machine's local wall clock, as the writer
/// wrote them.
pub(super) fn parse(source: &dyn ArchiveByteSource) -> Result<Vec<(RawEntry, LhaMember)>, ArchiveError> {
    parse_in(source, &TimeZone::system())
}

/// [`parse`] with the zone a DOS time is read in, so tests don't depend on the
/// machine's.
pub(super) fn parse_in(
    source: &dyn ArchiveByteSource,
    zone: &TimeZone,
) -> Result<Vec<(RawEntry, LhaMember)>, ArchiveError> {
    let size = source.size();
    let mut window = HeaderWindow::new(source, size);
    let mut headers: Vec<(Header, u64)> = Vec::new();
    let mut offset = 0u64;
    while let Some(header) = next_header(&mut window, offset, headers.is_empty())? {
        let data_offset = offset
            .checked_add(header.len)
            .ok_or_else(|| ArchiveError::Corrupt("LHA member offset overflows".to_string()))?;
        let next = data_offset
            .checked_add(header.compressed_size)
            .ok_or_else(|| ArchiveError::Corrupt("LHA member size overflows".to_string()))?;
        headers.push((header, data_offset));
        if headers.len() > MAX_TREE_NODES {
            return Err(ArchiveError::TooLarge(format!(
                "LHA exceeds the {MAX_TREE_NODES}-entry limit"
            )));
        }
        // A member whose bytes run past the file's end is the last one there is:
        // it lists, and its read fails as truncated, so a cut-off download still
        // shows what it holds.
        if next >= size {
            break;
        }
        offset = next;
    }

    let names = NameDecoder::for_archive(headers.iter().map(|(header, _)| header));
    Ok(headers
        .into_iter()
        .map(|(header, data_offset)| entry(header, data_offset, &names, zone))
        .collect())
}

/// The header at `offset`, or `None` at the archive's end. `first` says whether
/// it's the archive's first, where bytes that aren't an LHA header mean the
/// file isn't one.
fn next_header(window: &mut HeaderWindow<'_>, offset: u64, first: bool) -> Result<Option<Header>, ArchiveError> {
    let mut want = INITIAL_HEADER_READ;
    loop {
        let bytes = window.view(offset, want)?;
        let short = bytes.len() < want;
        match lha_header::parse_header(bytes) {
            Ok(Step::End) => return Ok(None),
            Ok(Step::Header(header)) => return Ok(Some(*header)),
            Ok(Step::NeedBytes(_)) if short => {
                return Err(ArchiveError::Corrupt(
                    "LHA header cut off by the end of the file".to_string(),
                ));
            }
            Ok(Step::NeedBytes(n)) => want = n,
            Err(HeaderError::NotLha) if first => return Err(ArchiveError::NotAnArchive),
            Err(HeaderError::UnsupportedLevel(level)) => {
                return Err(ArchiveError::Unsupported(format!("LHA header level {level}")));
            }
            Err(err) => return Err(ArchiveError::Corrupt(err.to_string())),
        }
    }
}

/// Bytes read for a header before the parser says how many it needs: enough for
/// any level 0 or 1 base header and most level 2 ones in one go.
const INITIAL_HEADER_READ: usize = 512;

/// How much the header walk reads at a time. Headers of small members sit close
/// together, so one window covers many of them.
const HEADER_WINDOW: usize = 64 * 1024;

/// A read-ahead window over the source for the header walk.
struct HeaderWindow<'a> {
    source: &'a dyn ArchiveByteSource,
    size: u64,
    start: u64,
    bytes: Vec<u8>,
}

impl<'a> HeaderWindow<'a> {
    fn new(source: &'a dyn ArchiveByteSource, size: u64) -> Self {
        Self {
            source,
            size,
            start: 0,
            bytes: Vec::new(),
        }
    }

    /// Up to `len` bytes at `offset`, fewer only where the file ends.
    fn view(&mut self, offset: u64, len: usize) -> Result<&[u8], ArchiveError> {
        let end = offset.saturating_add(len as u64).min(self.size).max(offset);
        if offset < self.start || end > self.start + self.bytes.len() as u64 {
            self.fill(offset, (end - offset).max(HEADER_WINDOW as u64))?;
        }
        let from = usize::try_from(offset - self.start).unwrap_or(usize::MAX);
        let to = usize::try_from(end - self.start)
            .unwrap_or(usize::MAX)
            .min(self.bytes.len());
        Ok(self.bytes.get(from..to).unwrap_or_default())
    }

    /// Refills the window with up to `len` bytes from `offset` (fewer where the
    /// file ends, or where the source stops short).
    fn fill(&mut self, offset: u64, len: u64) -> Result<(), ArchiveError> {
        let len = len.min(self.size.saturating_sub(offset));
        self.start = offset;
        self.bytes.clear();
        self.bytes.resize(usize::try_from(len).unwrap_or(HEADER_WINDOW), 0);
        let mut filled = 0;
        while filled < self.bytes.len() {
            let n = self.source.read_at(offset + filled as u64, &mut self.bytes[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        self.bytes.truncate(filled);
        Ok(())
    }
}

/// The parsed header as a format-neutral entry plus its read handle.
fn entry(header: Header, data_offset: u64, names: &NameDecoder, zone: &TimeZone) -> (RawEntry, LhaMember) {
    const S_IFMT: u32 = 0o170_000;
    const S_IFDIR: u32 = 0o040_000;
    const S_IFLNK: u32 = 0o120_000;
    let file_type = header.unix_mode.map(|mode| mode & S_IFMT);
    let is_symlink = file_type == Some(S_IFLNK);
    let mut name = names.path(&header);
    // A link records its target after a `|` in its own name (`link|../target`);
    // the target isn't anything a listing needs.
    if is_symlink && let Some(bar) = name.find('|') {
        name.truncate(bar);
    }
    // `-lhd-` is a folder; so is a stored member with a folder name and no file
    // name, which some writers make for an empty folder.
    let is_dir = !is_symlink
        && (header.method == Method::Directory
            || file_type == Some(S_IFDIR)
            || (header.method == Method::Stored
                && header.file_name.is_empty()
                && header.file_name_utf16.as_ref().is_none_or(Vec::is_empty)
                && !header.dir_name.is_empty()));
    let modified = header.mtime.and_then(|mtime| match mtime {
        Mtime::Unix(seconds) => Some(seconds),
        Mtime::Dos(word) => {
            let (time, date) = ((word & 0xffff) as u16, (word >> 16) as u16);
            dos_wall_clock(date, time).and_then(|wall| wall_clock_to_unix(wall, zone))
        }
    });
    let size = if is_dir { 0 } else { header.original_size };
    let raw = RawEntry {
        name,
        is_dir,
        is_symlink,
        size: Some(size),
        compressed_size: header.compressed_size,
        modified,
        // LHA has no encryption.
        encrypted: false,
        // The low nine bits of what the archive recorded; setuid, setgid, and
        // sticky never travel out of an untrusted archive.
        mode: header.unix_mode.map(|mode| mode & 0o777).filter(|mode| *mode != 0),
        xattrs: Vec::new(),
        sidecar_bytes: None,
    };
    let member = LhaMember {
        data_offset,
        compressed_size: header.compressed_size,
        original_size: if is_symlink { 0 } else { header.original_size },
        method: header.method,
        method_id: header.method_id,
        crc: header.data_crc,
    };
    (raw, member)
}

/// The byte encoding an archive's names are in, decided once for the archive
/// (where a header doesn't say) so its names read consistently:
///
/// 1. A UTF-16 name (extended header 0x44 / 0x45) is exact and wins.
/// 2. A header's Windows code page (0x46): UTF-8, Shift_JIS (932), or CP437.
/// 3. Otherwise, the archive's: UTF-8 when every such name is valid UTF-8, else
///    Shift_JIS when every one decodes as it cleanly (LHA was, above all, the
///    Japanese archiver), else each header's OS default: CP437 for MS-DOS, OS/2,
///    and a level 0 header (which names no OS), Windows-1252 for the rest (Amiga,
///    Unix, and Windows writers wrote Latin-1 or its Windows superset).
///
/// Best-effort and total, like zip's: every byte string decodes to something.
struct NameDecoder {
    archive: Option<ByteEncoding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ByteEncoding {
    Utf8,
    ShiftJis,
    Cp437,
    Windows1252,
}

impl NameDecoder {
    fn for_archive<'h>(headers: impl Iterator<Item = &'h Header> + Clone) -> Self {
        let undecided = || {
            headers
                .clone()
                .filter(|header| codepage_encoding(header.codepage).is_none())
                .flat_map(|header| [&header.dir_name, &header.file_name])
                .filter(|bytes| !bytes.is_ascii())
        };
        let archive = if undecided().all(|bytes| std::str::from_utf8(&sep_ff(bytes)).is_ok()) {
            Some(ByteEncoding::Utf8)
        } else if undecided().all(|bytes| decodes_cleanly(encoding_rs::SHIFT_JIS, &sep_ff(bytes))) {
            Some(ByteEncoding::ShiftJis)
        } else {
            None
        };
        Self { archive }
    }

    /// The member's full path as text: its folder, then its file name.
    fn path(&self, header: &Header) -> String {
        let bytes_encoding = codepage_encoding(header.codepage)
            .or(self.archive)
            .unwrap_or(match header.os {
                None | Some(b'M' | b'2') => ByteEncoding::Cp437,
                Some(_) => ByteEncoding::Windows1252,
            });
        let dir = match &header.dir_name_utf16 {
            Some(units) => utf16_text(units),
            None => decode(bytes_encoding, &sep_ff(&header.dir_name)),
        };
        let file = match &header.file_name_utf16 {
            Some(units) => utf16_text(units),
            None => decode(bytes_encoding, &sep_ff(&header.file_name)),
        };
        // The sanitizer collapses a doubled separator and drops a trailing one.
        if dir.is_empty() { file } else { format!("{dir}/{file}") }
    }
}

/// The encoding a recorded Windows code page names, when it's one we decode.
fn codepage_encoding(codepage: Option<u32>) -> Option<ByteEncoding> {
    match codepage? {
        65001 => Some(ByteEncoding::Utf8),
        932 => Some(ByteEncoding::ShiftJis),
        437 => Some(ByteEncoding::Cp437),
        1252 => Some(ByteEncoding::Windows1252),
        _ => None,
    }
}

/// `bytes` with LHA's `0xFF` folder separator turned into `/`. Safe before
/// decoding: `0xFF` is never part of a UTF-8 or Shift_JIS character.
fn sep_ff(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .map(|&byte| if byte == 0xff { b'/' } else { byte })
        .collect()
}

fn decodes_cleanly(encoding: &'static encoding_rs::Encoding, bytes: &[u8]) -> bool {
    encoding
        .decode_without_bom_handling_and_without_replacement(bytes)
        .is_some()
}

fn decode(encoding: ByteEncoding, bytes: &[u8]) -> String {
    match encoding {
        ByteEncoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        ByteEncoding::ShiftJis => encoding_rs::SHIFT_JIS.decode_without_bom_handling(bytes).0.into_owned(),
        ByteEncoding::Windows1252 => encoding_rs::WINDOWS_1252
            .decode_without_bom_handling(bytes)
            .0
            .into_owned(),
        ByteEncoding::Cp437 => oem_cp::decode_string_complete_table(bytes, &oem_cp::code_table::DECODING_TABLE_CP437),
    }
}

/// A UTF-16 name as text, `0xFFFF` (LHA's folder separator there) as `/`, and an
/// unpaired surrogate as U+FFFD.
fn utf16_text(units: &[u16]) -> String {
    let units = units
        .iter()
        .map(|&unit| if unit == 0xffff { u16::from(b'/') } else { unit });
    char::decode_utf16(units)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// A member's decoded bytes, checked against its header at the end: exactly
/// `expected` bytes, whose CRC16 matches the recorded one.
struct CheckedMember {
    inner: Box<dyn Read + Send>,
    expected: u64,
    crc: Option<u16>,
    seen: u64,
    running: u16,
}

impl CheckedMember {
    fn new(inner: Box<dyn Read + Send>, expected: u64, crc: Option<u16>) -> Self {
        Self {
            inner,
            expected,
            crc,
            seen: 0,
            running: 0,
        }
    }
}

/// A member whose decoded bytes don't match its header: too short, too long, or
/// a CRC that differs. Carried in an `io::Error` and typed back by
/// [`classify_read_error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberMismatch {
    Length,
    Crc,
}

impl std::fmt::Display for MemberMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MemberMismatch::Length => f.write_str("LHA member length doesn't match its header"),
            MemberMismatch::Crc => f.write_str("LHA member CRC doesn't match its header"),
        }
    }
}

impl std::error::Error for MemberMismatch {}

impl Read for CheckedMember {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 {
            if self.seen != self.expected {
                return Err(io::Error::other(MemberMismatch::Length));
            }
            if self.crc.is_some_and(|crc| crc != self.running) {
                return Err(io::Error::other(MemberMismatch::Crc));
            }
            return Ok(0);
        }
        self.seen += n as u64;
        if self.seen > self.expected {
            return Err(io::Error::other(MemberMismatch::Length));
        }
        self.running = crc16_update(self.running, &buf[..n]);
        Ok(n)
    }
}

/// Types a read failure: a header mismatch or a decoder fault is a damaged
/// member (`Corrupt`), anything else the byte source's (`ArchiveError::from`).
fn classify_read_error(err: io::Error) -> ArchiveError {
    if let Some(mismatch) = err.get_ref().and_then(|inner| inner.downcast_ref::<MemberMismatch>()) {
        return ArchiveError::Corrupt(mismatch.to_string());
    }
    lha_codec::classify(&err).unwrap_or_else(|| ArchiveError::from(err))
}

#[cfg(test)]
#[path = "lha_test.rs"]
mod tests;
