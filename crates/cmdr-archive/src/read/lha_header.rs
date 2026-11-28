//! One LZH / LHA member header, parsed sans-IO: [`parse_header`] takes the bytes
//! at a header's start and answers the header, the archive's end, or how many
//! bytes it needs to decide. It never reads; the walk in [`super::lha`] owns the
//! I/O, so this file is the whole format surface a hostile archive meets, and
//! every size or count it reads is checked against the buffer and capped
//! ([`MAX_HEADER_LEN`]) before it's used.
//!
//! Written from the public format descriptions (Okumura and Masuyama's LHa header
//! notes, the LHa for UNIX header document), with libarchive's
//! `archive_read_support_format_lha.c` (BSD-2) read as a cross-check of the field
//! offsets. No code is ported from it.
//!
//! The four header levels share their first 21 bytes (sizes at 7 and 11, a time
//! at 15, the level at 20, the method id `-lh5-` at 2) and differ after:
//!
//! - **Level 0**: a one-byte header size, an 8-bit checksum, the whole path in
//!   the header (`\` separates folders), a CRC16, then an optional extension
//!   (LHa for UNIX's `U` block: mode, uid, gid, Unix mtime). DOS local time.
//! - **Level 1**: level 0's base plus an OS id, then a chain of extended headers
//!   (2-byte sizes) whose bytes the compressed size COUNTS, so the data starts
//!   after the chain and is that much shorter.
//! - **Level 2**: a 2-byte total header size, a Unix time, the OS id, then the
//!   chain; the name lives in extended headers. A header CRC16 covers it all.
//! - **Level 3**: level 2 with 4-byte sizes (the total at offset 24).

/// The longest header (base plus every extended header) this parser accepts. A
/// level 2 header's own size field is 16 bits, so a real header never comes
/// near it; level 3 and level 1's chain could claim more, and past this they're
/// refused as corrupt rather than buffered (libarchive draws the same line).
pub(super) const MAX_HEADER_LEN: usize = 64 * 1024;

/// The bytes every level's fixed part needs before its level byte (offset 20)
/// and method id (offset 2) can be read.
const COMMON_LEN: usize = 22;

/// How a member's bytes are stored, from the header's 5-byte method id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Method {
    /// `-lh0-` or LArc's `-lz4-`: the bytes as they are.
    Stored,
    /// `-lhd-`: a folder (or, with a symlink mode, a link), no data.
    Directory,
    /// `-lh1-`: 4 KiB window, adaptive Huffman.
    Lh1,
    /// `-lh2-`: 8 KiB window, adaptive Huffman.
    Lh2,
    /// `-lh4-`: 4 KiB window, static Huffman.
    Lh4,
    /// `-lh5-`: 8 KiB window, static Huffman (by far the most common).
    Lh5,
    /// `-lh6-`: 32 KiB window, static Huffman.
    Lh6,
    /// `-lh7-`: 64 KiB window, static Huffman.
    Lh7,
    /// Anything else that's still an LHA method id (`-lh3-`, `-lh8-`, `-lhx-`,
    /// LArc's `-lzs-` and `-lz5-`): listed, but its bytes can't be decoded.
    Unsupported,
}

impl Method {
    fn from_id(id: &[u8; 5]) -> Self {
        match &id[1..4] {
            b"lh0" | b"lz4" => Method::Stored,
            b"lhd" => Method::Directory,
            b"lh1" => Method::Lh1,
            b"lh2" => Method::Lh2,
            b"lh4" => Method::Lh4,
            b"lh5" => Method::Lh5,
            b"lh6" => Method::Lh6,
            b"lh7" => Method::Lh7,
            _ => Method::Unsupported,
        }
    }
}

/// A member's modification time as its header records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mtime {
    /// An MS-DOS date and time (level 0 and 1): the writer's local wall clock,
    /// time in the low 16 bits, date in the high.
    Dos(u32),
    /// Unix seconds (level 2 and 3, or a Unix or Windows extension).
    Unix(i64),
}

/// One parsed member header. Names are raw: the walk decodes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Header {
    /// Bytes from the header's first byte to the member's data.
    pub(super) len: u64,
    /// The method id as written (`-lh5-`), for messages.
    pub(super) method_id: [u8; 5],
    pub(super) method: Method,
    /// The member's stored length: what follows the header.
    pub(super) compressed_size: u64,
    /// The member's decoded length.
    pub(super) original_size: u64,
    pub(super) mtime: Option<Mtime>,
    /// The writer's OS id (`M` MS-DOS, `U` Unix, `w` Windows, `A` Amiga, …).
    pub(super) os: Option<u8>,
    /// The file name's bytes (the base header's, or extended header 0x01's), with
    /// whatever folder separators the writer put in it (`\`, `/`, or `0xFF`).
    pub(super) file_name: Vec<u8>,
    /// The folder's bytes from extended header 0x02, `0xFF` between components.
    pub(super) dir_name: Vec<u8>,
    /// The file name in UTF-16 (extended header 0x44), which wins over the bytes.
    pub(super) file_name_utf16: Option<Vec<u16>>,
    /// The folder in UTF-16 (0x45), `0xFFFF` between components.
    pub(super) dir_name_utf16: Option<Vec<u16>>,
    /// The Windows code page the byte names are in (0x46), when recorded.
    pub(super) codepage: Option<u32>,
    /// The Unix `st_mode` (type and permission bits), when recorded.
    pub(super) unix_mode: Option<u32>,
    /// The CRC16 of the decoded data, when recorded (a level 0 header can omit it).
    pub(super) data_crc: Option<u16>,
}

/// What [`parse_header`] made of the bytes at a header's start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step {
    /// The archive ends here: a zero byte (LHa's end mark) or no bytes at all.
    End,
    /// Call again with at least this many bytes from the header's start. Always
    /// more than the buffer held, and never past [`MAX_HEADER_LEN`].
    NeedBytes(usize),
    /// A whole header.
    Header(Box<Header>),
}

/// Why a header didn't parse. Typed so the walk can tell "this isn't an LHA at
/// all" (the first header) from a damaged one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeaderError {
    /// No `-lh?-` / `-lz?-` method id where one belongs.
    NotLha,
    /// A header level past 3.
    UnsupportedLevel(u8),
    /// A size or length that contradicts the header around it.
    Invalid(&'static str),
    /// A header longer than [`MAX_HEADER_LEN`].
    TooLong,
    /// A level 0 or 1 header whose 8-bit checksum doesn't add up.
    BadChecksum,
    /// A level 2 or 3 header whose CRC16 doesn't match.
    BadCrc,
}

impl std::fmt::Display for HeaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HeaderError::NotLha => f.write_str("no LHA method id"),
            HeaderError::UnsupportedLevel(level) => write!(f, "LHA header level {level}"),
            HeaderError::Invalid(what) => write!(f, "invalid LHA header: {what}"),
            HeaderError::TooLong => write!(f, "LHA header past the {MAX_HEADER_LEN}-byte cap"),
            HeaderError::BadChecksum => f.write_str("LHA header checksum mismatch"),
            HeaderError::BadCrc => f.write_str("LHA header CRC mismatch"),
        }
    }
}

/// Whether `bytes` (a file's first bytes) start an LHA member header: a method
/// id at offset 2 and a level the parser reads, with that level's size field
/// plausible. The boundary detector's magic check.
pub(crate) fn starts_an_lha_header(bytes: &[u8]) -> bool {
    if bytes.len() < COMMON_LEN || bytes[0] == 0 || method_id(bytes).is_none() {
        return false;
    }
    match bytes[20] {
        // A level 0 base is at least 24 bytes and level 1's 27, counted from
        // offset 2 in the size byte.
        0 => bytes[0] >= 22,
        1 => bytes[0] >= 25,
        2 => le16(bytes, 0) >= 26,
        3 => le16(bytes, 0) == 4,
        _ => false,
    }
}

/// The 5-byte method id at offset 2 when it's an LHA one: `-lh` or LArc's `-lz`,
/// one id character, `-`.
fn method_id(bytes: &[u8]) -> Option<[u8; 5]> {
    let id: [u8; 5] = bytes.get(2..7)?.try_into().ok()?;
    let lha = id[0] == b'-' && id[1] == b'l' && id[4] == b'-' && id[3].is_ascii_alphanumeric();
    (lha && matches!(id[2], b'h' | b'z')).then_some(id)
}

/// Parses the header at the start of `buf` (see [`Step`]).
pub(super) fn parse_header(buf: &[u8]) -> Result<Step, HeaderError> {
    if buf.first().is_none_or(|&byte| byte == 0) {
        return Ok(Step::End);
    }
    if buf.len() < COMMON_LEN {
        return Ok(Step::NeedBytes(COMMON_LEN));
    }
    let id = method_id(buf).ok_or(HeaderError::NotLha)?;
    match buf[20] {
        0 => level_0(buf, id),
        1 => level_1(buf, id),
        2 => level_2(buf, id),
        3 => level_3(buf, id),
        level => Err(HeaderError::UnsupportedLevel(level)),
    }
}

/// `Some(Step::NeedBytes(n))` when `buf` is shorter than `n`, after checking `n`
/// against the cap.
fn need(buf: &[u8], n: usize) -> Result<Option<Step>, HeaderError> {
    if n > MAX_HEADER_LEN {
        return Err(HeaderError::TooLong);
    }
    Ok((buf.len() < n).then_some(Step::NeedBytes(n)))
}

/// A header with only the base fields filled in; each level adds the rest.
fn base(buf: &[u8], id: [u8; 5]) -> Header {
    Header {
        len: 0,
        method_id: id,
        method: Method::from_id(&id),
        compressed_size: u64::from(le32(buf, 7)),
        original_size: u64::from(le32(buf, 11)),
        mtime: None,
        os: None,
        file_name: Vec::new(),
        dir_name: Vec::new(),
        file_name_utf16: None,
        dir_name_utf16: None,
        codepage: None,
        unix_mode: None,
        data_crc: None,
    }
}

/// The 8-bit sum level 0 and 1 headers carry at offset 1, over bytes 2 to the
/// end of the base header.
fn checksum_matches(buf: &[u8], header_size: usize) -> bool {
    let sum = buf[2..header_size]
        .iter()
        .fold(0u8, |sum, &byte| sum.wrapping_add(byte));
    sum == buf[1]
}

fn level_0(buf: &[u8], id: [u8; 5]) -> Result<Step, HeaderError> {
    const FIXED: usize = 24;
    if let Some(step) = need(buf, FIXED)? {
        return Ok(step);
    }
    let header_size = usize::from(buf[0]) + 2;
    let name_len = usize::from(buf[21]);
    // After the name come the CRC16 and an optional extension. A header exactly
    // two bytes short of holding the CRC is one that records none.
    let has_crc = header_size >= FIXED + name_len;
    if !has_crc && header_size + 2 != FIXED + name_len {
        return Err(HeaderError::Invalid("level 0 name runs past the header"));
    }
    if let Some(step) = need(buf, header_size)? {
        return Ok(step);
    }
    if !checksum_matches(buf, header_size) {
        return Err(HeaderError::BadChecksum);
    }
    let mut header = base(buf, id);
    header.len = header_size as u64;
    header.mtime = Some(Mtime::Dos(le32(buf, 15)));
    header.file_name = buf[22..22 + name_len].to_vec();
    if has_crc {
        header.data_crc = Some(le16(buf, 22 + name_len));
        let extension = &buf[FIXED + name_len..header_size];
        header.os = extension.first().copied();
        // LHa for UNIX's block: `U`, a minor version, then mtime, mode, uid, gid.
        if extension.len() == 12 && extension[0] == b'U' {
            header.mtime = Some(Mtime::Unix(i64::from(le32(extension, 2))));
            header.unix_mode = Some(u32::from(le16(extension, 6)));
        }
    }
    Ok(Step::Header(Box::new(header)))
}

fn level_1(buf: &[u8], id: [u8; 5]) -> Result<Step, HeaderError> {
    const FIXED: usize = 27;
    if let Some(step) = need(buf, FIXED)? {
        return Ok(step);
    }
    let header_size = usize::from(buf[0]) + 2;
    let name_len = usize::from(buf[21]);
    if header_size < FIXED + name_len {
        return Err(HeaderError::Invalid("level 1 name runs past the header"));
    }
    if let Some(step) = need(buf, header_size)? {
        return Ok(step);
    }
    if !checksum_matches(buf, header_size) {
        return Err(HeaderError::BadChecksum);
    }
    let mut header = base(buf, id);
    header.mtime = Some(Mtime::Dos(le32(buf, 15)));
    header.file_name = buf[22..22 + name_len].to_vec();
    header.data_crc = Some(le16(buf, 22 + name_len));
    header.os = Some(buf[24 + name_len]);
    // The chain starts at the base header's last two bytes (the first "next
    // header size"), and the compressed size counts every record of it.
    // Level 1 carries no header CRC: its base header's checksum is the check.
    let chain = match ext_chain(buf, header_size - 2, 2, MAX_HEADER_LEN, &mut header)? {
        ChainEnd::NeedBytes(n) => return Ok(Step::NeedBytes(n)),
        ChainEnd::At { end, .. } => end,
    };
    let records = (chain - header_size) as u64;
    header.compressed_size = header
        .compressed_size
        .checked_sub(records)
        .ok_or(HeaderError::Invalid("level 1 extended headers outsize the member"))?;
    header.len = chain as u64;
    Ok(Step::Header(Box::new(header)))
}

fn level_2(buf: &[u8], id: [u8; 5]) -> Result<Step, HeaderError> {
    const FIXED: usize = 24;
    if let Some(step) = need(buf, FIXED)? {
        return Ok(step);
    }
    let header_size = usize::from(le16(buf, 0));
    if header_size < FIXED + 2 {
        return Err(HeaderError::Invalid("level 2 header shorter than its fixed part"));
    }
    if let Some(step) = need(buf, header_size)? {
        return Ok(step);
    }
    unix_level(buf, id, FIXED, 2, header_size)
}

fn level_3(buf: &[u8], id: [u8; 5]) -> Result<Step, HeaderError> {
    const FIXED: usize = 28;
    if let Some(step) = need(buf, FIXED)? {
        return Ok(step);
    }
    if le16(buf, 0) != 4 {
        return Err(HeaderError::Invalid("level 3 size field width isn't 4"));
    }
    let header_size = usize::try_from(le32(buf, 24)).map_err(|_| HeaderError::TooLong)?;
    if header_size < FIXED + 4 {
        return Err(HeaderError::Invalid("level 3 header shorter than its fixed part"));
    }
    if let Some(step) = need(buf, header_size)? {
        return Ok(step);
    }
    unix_level(buf, id, FIXED, 4, header_size)
}

/// Levels 2 and 3 after their fixed part: a Unix time, the OS id, the chain
/// (with `size_len`-byte sizes) inside `header_size`, and the header CRC16.
fn unix_level(buf: &[u8], id: [u8; 5], fixed: usize, size_len: usize, header_size: usize) -> Result<Step, HeaderError> {
    let mut header = base(buf, id);
    header.len = header_size as u64;
    header.mtime = Some(Mtime::Unix(i64::from(le32(buf, 15))));
    header.data_crc = Some(le16(buf, 21));
    header.os = Some(buf[23]);
    let crc_at = match ext_chain(buf, fixed, size_len, header_size, &mut header)? {
        // The whole header is in `buf` already (the caller asked for
        // `header_size`), and the chain may not reach past it.
        ChainEnd::NeedBytes(_) => return Err(HeaderError::Invalid("extended headers run past the header")),
        ChainEnd::At { crc_at, .. } => crc_at,
    };
    // The CRC is over the whole header with its own two bytes read as zero.
    if let Some(at) = crc_at {
        let stored = le16(buf, at);
        let crc = crc16_update(
            crc16_update(crc16_update(0, &buf[..at]), &[0, 0]),
            &buf[at + 2..header_size],
        );
        if crc != stored {
            return Err(HeaderError::BadCrc);
        }
    }
    Ok(Step::Header(Box::new(header)))
}

/// Where the chain stopped.
enum ChainEnd {
    /// The chain ends (after its zero size field) at `end`; `crc_at` is where
    /// the header-CRC record's two CRC bytes sit, when it has one.
    At { end: usize, crc_at: Option<usize> },
    /// The buffer ended mid-chain; call again with this many bytes.
    NeedBytes(usize),
}

/// Extended header type ids this parser reads.
mod ext {
    pub(super) const HEADER_CRC: u8 = 0x00;
    pub(super) const FILE_NAME: u8 = 0x01;
    pub(super) const DIR_NAME: u8 = 0x02;
    pub(super) const WINDOWS_TIMES: u8 = 0x41;
    pub(super) const FILE_SIZE: u8 = 0x42;
    pub(super) const FILE_NAME_UTF16: u8 = 0x44;
    pub(super) const DIR_NAME_UTF16: u8 = 0x45;
    pub(super) const CODEPAGE: u8 = 0x46;
    pub(super) const UNIX_MODE: u8 = 0x50;
    pub(super) const UNIX_MTIME: u8 = 0x54;
    pub(super) const OS2_ATTRIBUTES: u8 = 0x7f;
    pub(super) const UNIX_ATTRIBUTES: u8 = 0xff;
}

/// Walks the extended header chain from `start` (a size field), filling
/// `header` in record order (a later record wins), and stopping at a zero size.
/// Each record is `size` bytes counting its own size field, then a type byte,
/// then data; none may reach past `limit`, which is never past
/// [`MAX_HEADER_LEN`], so every `NeedBytes` this answers is within the cap.
fn ext_chain(
    buf: &[u8],
    start: usize,
    size_len: usize,
    limit: usize,
    header: &mut Header,
) -> Result<ChainEnd, HeaderError> {
    debug_assert!(limit <= MAX_HEADER_LEN, "the chain limit is the cap or below it");
    let mut at = start;
    let mut crc_at = None;
    loop {
        let field_end = at + size_len;
        if field_end > limit {
            return Err(HeaderError::Invalid("extended headers run past their limit"));
        }
        if buf.len() < field_end {
            return Ok(ChainEnd::NeedBytes(field_end));
        }
        let size = if size_len == 2 {
            usize::from(le16(buf, at))
        } else {
            usize::try_from(le32(buf, at)).map_err(|_| HeaderError::TooLong)?
        };
        if size == 0 {
            return Ok(ChainEnd::At { end: field_end, crc_at });
        }
        if size <= size_len {
            return Err(HeaderError::Invalid("an extended header shorter than its size field"));
        }
        let end = at.checked_add(size).ok_or(HeaderError::TooLong)?;
        if end > limit {
            return Err(HeaderError::Invalid("an extended header runs past its limit"));
        }
        if buf.len() < end {
            return Ok(ChainEnd::NeedBytes(end));
        }
        let (kind, data) = (buf[field_end], &buf[field_end + 1..end]);
        if kind == ext::HEADER_CRC && data.len() >= 2 {
            crc_at = Some(field_end + 1);
        }
        read_record(kind, data, header);
        at = end;
    }
}

/// Applies one extended header record to `header`. A record whose data has the
/// wrong length for its type is skipped, as LHa's own readers skip it.
fn read_record(kind: u8, data: &[u8], header: &mut Header) {
    match kind {
        ext::FILE_NAME => header.file_name = data.to_vec(),
        ext::DIR_NAME => header.dir_name = data.to_vec(),
        ext::FILE_NAME_UTF16 if data.len().is_multiple_of(2) => header.file_name_utf16 = Some(utf16_units(data)),
        ext::DIR_NAME_UTF16 if data.len().is_multiple_of(2) => header.dir_name_utf16 = Some(utf16_units(data)),
        ext::CODEPAGE if data.len() == 4 => header.codepage = Some(le32(data, 0)),
        ext::UNIX_MODE if data.len() == 2 => header.unix_mode = Some(u32::from(le16(data, 0))),
        ext::UNIX_MTIME if data.len() == 4 => header.mtime = Some(Mtime::Unix(i64::from(le32(data, 0)))),
        // Creation, modification, and access FILETIMEs; the middle one is ours.
        ext::WINDOWS_TIMES if data.len() == 24 => {
            if let Some(seconds) = filetime_to_unix(le64(data, 8)) {
                header.mtime = Some(Mtime::Unix(seconds));
            }
        }
        // 64-bit sizes for a member past 4 GiB.
        ext::FILE_SIZE if data.len() == 16 => {
            header.compressed_size = le64(data, 0);
            header.original_size = le64(data, 8);
        }
        ext::OS2_ATTRIBUTES if data.len() == 16 => header.unix_mode = Some(u32::from(le16(data, 2))),
        ext::UNIX_ATTRIBUTES if data.len() == 20 => header.unix_mode = Some(le32(data, 0)),
        // The header CRC is checked over the whole header; the DOS attribute,
        // time zone, owner names, and comments aren't anything a listing shows.
        _ => {}
    }
}

/// A Windows FILETIME (100 ns ticks since 1601) as Unix seconds; `None` for 0.
fn filetime_to_unix(ticks: u64) -> Option<i64> {
    const SECONDS_1601_TO_1970: i64 = 11_644_473_600;
    let seconds = i64::try_from(ticks / 10_000_000).ok()?;
    (ticks != 0).then(|| seconds - SECONDS_1601_TO_1970)
}

fn utf16_units(data: &[u8]) -> Vec<u16> {
    data.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

/// CRC-16/ARC (reflected polynomial `0xA001`, initial value 0): what LHA uses
/// for both a member's data and a level 2/3 header.
pub(super) fn crc16_update(crc: u16, bytes: &[u8]) -> u16 {
    bytes.iter().fold(crc, |crc, &byte| {
        (crc >> 8) ^ CRC16_TABLE[usize::from((crc as u8) ^ byte)]
    })
}

const CRC16_TABLE: [u16; 256] = {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u16;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

// Callers have bounds-checked `at` against the buffer before every read.
fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn le64(bytes: &[u8], at: usize) -> u64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(word)
}

#[cfg(test)]
#[path = "lha_header_test.rs"]
mod tests;
