//! A cabinet's records, parsed sans-IO: each parser takes the bytes at a
//! record's start and answers the record or how many bytes it needs to decide
//! ([`Step::NeedBytes`]). None of them reads; the walk in [`super::cab`] owns the
//! I/O, so this file is the whole format surface a hostile cabinet meets, and
//! every size, count, and string it reads is checked against the buffer and
//! capped before it's used.
//!
//! Written from Microsoft's public "Cabinet File Format" specification
//! (MS-CAB), with libarchive's `archive_read_support_format_cab.c` (BSD-2)
//! read as a cross-check of the field offsets. No code is ported from it.
//!
//! A cabinet is one `CFHEADER`, then its `CFFOLDER`s, then (at the header's
//! `coffFiles`) its `CFFILE`s, then each folder's `CFDATA` blocks. A FOLDER is a
//! compression unit: its files are cut, at `uoffFolderStart`, out of the one
//! byte stream its data blocks decode to.
//!
//! - **CFHEADER** (36 bytes, then optional parts by flag): the `MSCF` signature,
//!   the folder and file counts, the offset of the first CFFILE, the version
//!   (1.3), and the flags: reserve sizes present (a per-cabinet reserve area,
//!   then the per-folder and per-data-block reserve lengths), a previous cabinet
//!   (its name and disk), a next one.
//! - **CFFOLDER** (8 bytes plus its reserve): where its first data block is, how
//!   many there are, and the compression (`typeCompress`: the method in the low
//!   nibble, the window in bits 8 to 12 for LZX and Quantum).
//! - **CFFILE** (16 bytes plus a NUL-terminated name): its size, its offset in
//!   its folder's decoded stream, the folder (or a continuation marker), a DOS
//!   date and time, and attributes (`_A_NAME_IS_UTF` says the name is UTF-8).
//! - **CFDATA** (8 bytes plus its reserve, then the data): a checksum (0 when
//!   not computed), the stored and decoded lengths. A decoded length of 0 marks
//!   a block that continues in the next cabinet.

use std::fmt;

/// The four bytes every cabinet starts with.
const SIGNATURE: [u8; 4] = *b"MSCF";

/// The fixed part of the CFHEADER, before its optional parts.
const HEADER_LEN: usize = 36;
/// The fixed part of a CFFOLDER, before its reserve.
const FOLDER_LEN: usize = 8;
/// The fixed part of a CFFILE, before its name.
const FILE_LEN: usize = 16;
/// The fixed part of a CFDATA header, before its reserve.
const DATA_LEN: usize = 8;

/// The longest file name a CFFILE may hold, its NUL not counted (the spec's
/// `CB_MAX_FILENAME`). Past it the record is refused, not buffered.
const MAX_NAME_LEN: usize = 256;
/// The longest previous or next cabinet (or disk) name, NUL not counted
/// (`CB_MAX_CABINET_NAME` and `CB_MAX_DISK_NAME`, 256 with the NUL).
const MAX_CABINET_NAME_LEN: usize = 255;

const FLAG_PREV_CABINET: u16 = 0x0001;
const FLAG_NEXT_CABINET: u16 = 0x0002;
const FLAG_RESERVE_PRESENT: u16 = 0x0004;

/// `_A_NAME_IS_UTF`: the file's name is UTF-8, not the writer's code page.
pub(super) const ATTR_NAME_IS_UTF: u16 = 0x80;

/// What a parser made of the bytes at a record's start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step<T> {
    /// Call again with at least this many bytes from the record's start. Always
    /// more than the buffer held, and bounded by the record's own caps.
    NeedBytes(usize),
    /// A whole record.
    Record(T),
}

/// Why a record didn't parse. Typed so the walk can tell "this isn't a cabinet
/// at all" from a damaged one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeaderError {
    /// No `MSCF` signature where the cabinet starts.
    NotCab,
    /// A major version other than 1 (every cabinet so far is 1.3).
    UnsupportedVersion { major: u8, minor: u8 },
    /// A length or string that contradicts the record around it.
    Invalid(&'static str),
}

impl fmt::Display for HeaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HeaderError::NotCab => f.write_str("not a cabinet"),
            HeaderError::UnsupportedVersion { major, minor } => write!(f, "cabinet version {major}.{minor}"),
            HeaderError::Invalid(why) => write!(f, "cabinet header: {why}"),
        }
    }
}

/// The CFHEADER, with what the walk needs from its optional parts. Which files
/// continue into another cabinet, the walk reads off the files
/// themselves (their folder markers), not the header's flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CabHeader {
    /// Bytes from the cabinet's start to its first CFFOLDER.
    pub(super) len: usize,
    pub(super) folder_count: u16,
    pub(super) file_count: u16,
    /// Where the first CFFILE starts.
    pub(super) files_offset: u32,
    /// The reserve bytes after each CFFOLDER's fixed part.
    pub(super) folder_reserve: u8,
    /// The reserve bytes after each CFDATA header's fixed part.
    pub(super) data_reserve: u8,
}

/// How a folder's data blocks are compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FolderCompression {
    /// Stored as is.
    Stored,
    /// MSZIP: each block a deflate stream, with the history carried across.
    Mszip,
    /// Quantum, with a window of `2^window_bits` bytes (10 to 21).
    Quantum { window_bits: u8 },
    /// LZX, with a window of `2^window_bits` bytes (15 to 21).
    Lzx { window_bits: u8 },
    /// A method or window this reader doesn't decode, as recorded. Its files
    /// list, and their reads are typed `Unsupported`.
    Unsupported(u16),
}

impl FolderCompression {
    fn from_type(type_compress: u16) -> Self {
        let window_bits = ((type_compress >> 8) & 0x1f) as u8;
        match type_compress & 0x000f {
            0 => FolderCompression::Stored,
            1 => FolderCompression::Mszip,
            2 if (10..=21).contains(&window_bits) => FolderCompression::Quantum { window_bits },
            3 if (15..=21).contains(&window_bits) => FolderCompression::Lzx { window_bits },
            _ => FolderCompression::Unsupported(type_compress),
        }
    }
}

/// One CFFOLDER.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CabFolder {
    /// Where its first CFDATA block starts.
    pub(super) data_offset: u32,
    /// How many CFDATA blocks it has in this cabinet.
    pub(super) block_count: u16,
    pub(super) compression: FolderCompression,
}

/// Which folder a CFFILE's bytes are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FolderRef {
    /// A folder of this cabinet, by index.
    Index(u16),
    /// The file started in the previous cabinet (`0xFFFD`); its folder is this
    /// cabinet's first.
    ContinuedFromPrevious,
    /// The file goes on in the next cabinet (`0xFFFE`); its folder is this
    /// cabinet's last.
    ContinuedToNext,
    /// Both (`0xFFFF`): this cabinet holds only its middle.
    ContinuedBoth,
}

/// One CFFILE. The name is raw: the walk decodes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CabFile {
    /// Bytes from the record's start to the next record.
    pub(super) len: usize,
    /// The file's decoded size.
    pub(super) size: u32,
    /// Where the file starts in its folder's decoded stream.
    pub(super) folder_offset: u32,
    pub(super) folder: FolderRef,
    /// The MS-DOS date and time: the writer's local wall clock.
    pub(super) date: u16,
    pub(super) time: u16,
    pub(super) attributes: u16,
    /// The name's bytes, NUL not included, `\` between folders.
    pub(super) name: Vec<u8>,
}

/// One CFDATA header (the data follows it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DataBlock {
    /// The recorded checksum, 0 when the writer computed none.
    pub(super) checksum: u32,
    /// The stored bytes after the header.
    pub(super) compressed_len: u16,
    /// What they decode to; 0 marks a block that continues in the next cabinet.
    pub(super) uncompressed_len: u16,
    /// The header's length, its reserve included.
    pub(super) header_len: usize,
}

/// Whether `bytes` (a file's first bytes) start a cabinet: the `MSCF` signature,
/// the zero `reserved1` field the spec requires, and major version 1. Enough to
/// tell a `.cab` from a mislabeled file without parsing further.
pub(crate) fn starts_a_cab_header(bytes: &[u8]) -> bool {
    bytes.len() > 25 && bytes[..4] == SIGNATURE && bytes[4..8] == [0; 4] && bytes[25] == 1
}

/// Parses the CFHEADER at the cabinet's start.
pub(super) fn parse_header(buf: &[u8]) -> Result<Step<CabHeader>, HeaderError> {
    if !buf.starts_with(&SIGNATURE[..buf.len().min(4)]) {
        return Err(HeaderError::NotCab);
    }
    if buf.len() < HEADER_LEN {
        return Ok(Step::NeedBytes(HEADER_LEN));
    }
    let (minor, major) = (buf[24], buf[25]);
    if major != 1 {
        return Err(HeaderError::UnsupportedVersion { major, minor });
    }
    let flags = u16_at(buf, 30);
    let mut pos = HEADER_LEN;
    let (mut folder_reserve, mut data_reserve) = (0, 0);
    if flags & FLAG_RESERVE_PRESENT != 0 {
        if buf.len() < pos + 4 {
            return Ok(Step::NeedBytes(pos + 4));
        }
        let header_reserve = usize::from(u16_at(buf, pos));
        folder_reserve = buf[pos + 2];
        data_reserve = buf[pos + 3];
        pos += 4 + header_reserve;
    }
    let names = usize::from(flags & FLAG_PREV_CABINET != 0) * 2 + usize::from(flags & FLAG_NEXT_CABINET != 0) * 2;
    for _ in 0..names {
        match nul_terminated(buf, pos, MAX_CABINET_NAME_LEN, "a cabinet name runs past 255 bytes")? {
            Some(end) => pos = end,
            None => return Ok(Step::NeedBytes(pos + MAX_CABINET_NAME_LEN + 1)),
        }
    }
    if buf.len() < pos {
        return Ok(Step::NeedBytes(pos));
    }
    Ok(Step::Record(CabHeader {
        len: pos,
        folder_count: u16_at(buf, 26),
        file_count: u16_at(buf, 28),
        files_offset: u32_at(buf, 16),
        folder_reserve,
        data_reserve,
    }))
}

/// Parses a CFFOLDER followed by `reserve` reserve bytes; the record is
/// `FOLDER_LEN + reserve` long.
pub(super) fn parse_folder(buf: &[u8], reserve: u8) -> Step<CabFolder> {
    let len = folder_len(reserve);
    if buf.len() < len {
        return Step::NeedBytes(len);
    }
    Step::Record(CabFolder {
        data_offset: u32_at(buf, 0),
        block_count: u16_at(buf, 4),
        compression: FolderCompression::from_type(u16_at(buf, 6)),
    })
}

/// A CFFOLDER's length with `reserve` reserve bytes.
pub(super) fn folder_len(reserve: u8) -> usize {
    FOLDER_LEN + usize::from(reserve)
}

/// Parses a CFFILE.
pub(super) fn parse_file(buf: &[u8]) -> Result<Step<CabFile>, HeaderError> {
    if buf.len() <= FILE_LEN {
        return Ok(Step::NeedBytes(FILE_LEN + 1));
    }
    let Some(end) = nul_terminated(buf, FILE_LEN, MAX_NAME_LEN, "a file name runs past 256 bytes")? else {
        return Ok(Step::NeedBytes(FILE_LEN + MAX_NAME_LEN + 1));
    };
    let folder = match u16_at(buf, 8) {
        0xfffd => FolderRef::ContinuedFromPrevious,
        0xfffe => FolderRef::ContinuedToNext,
        0xffff => FolderRef::ContinuedBoth,
        index => FolderRef::Index(index),
    };
    Ok(Step::Record(CabFile {
        len: end,
        size: u32_at(buf, 0),
        folder_offset: u32_at(buf, 4),
        folder,
        date: u16_at(buf, 10),
        time: u16_at(buf, 12),
        attributes: u16_at(buf, 14),
        name: buf[FILE_LEN..end - 1].to_vec(),
    }))
}

/// Parses a CFDATA header followed by `reserve` reserve bytes.
pub(super) fn parse_data_block(buf: &[u8], reserve: u8) -> Step<DataBlock> {
    let header_len = data_header_len(reserve);
    if buf.len() < header_len {
        return Step::NeedBytes(header_len);
    }
    Step::Record(DataBlock {
        checksum: u32_at(buf, 0),
        compressed_len: u16_at(buf, 4),
        uncompressed_len: u16_at(buf, 6),
        header_len,
    })
}

/// A CFDATA header's length with `reserve` reserve bytes.
pub(super) fn data_header_len(reserve: u8) -> usize {
    DATA_LEN + usize::from(reserve)
}

/// The checksum a CFDATA block records, over its `header` (all of it: the
/// checksum field itself is skipped here) and its `data`: the spec's
/// `CSUMCompute` over the data with a zero seed, then over the header's lengths
/// and reserve, seeded with that.
pub(super) fn data_checksum(header: &[u8], data: &[u8]) -> u32 {
    csum(header.get(4..).unwrap_or_default(), csum(data, 0))
}

/// The spec's `CSUMCompute`: each whole little-endian `u32` XORed in, then the
/// last one to three bytes with the FIRST of them most significant.
fn csum(bytes: &[u8], seed: u32) -> u32 {
    let (words, rest) = bytes.as_chunks::<4>();
    let sum = words.iter().fold(seed, |sum, word| sum ^ u32::from_le_bytes(*word));
    let tail = rest.iter().fold(0u32, |acc, &byte| (acc << 8) | u32::from(byte));
    sum ^ tail
}

/// The end (just past the NUL) of a NUL-terminated string at `pos` of at most
/// `max` bytes, `None` when the buffer stops before deciding, or `Invalid` when
/// the string runs past `max`.
fn nul_terminated(buf: &[u8], pos: usize, max: usize, too_long: &'static str) -> Result<Option<usize>, HeaderError> {
    let window = buf.get(pos..).unwrap_or_default();
    match window.iter().take(max + 1).position(|&byte| byte == 0) {
        Some(nul) => Ok(Some(pos + nul + 1)),
        None if window.len() > max => Err(HeaderError::Invalid(too_long)),
        None => Ok(None),
    }
}

fn u16_at(buf: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([buf[at], buf[at + 1]])
}

fn u32_at(buf: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]])
}

#[cfg(test)]
#[path = "cab_header_test.rs"]
mod tests;
