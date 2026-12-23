//! RAR 5 headers, parsed from byte slices (sans-IO). [`read_header`] answers
//! either a parsed header or "need N bytes from this header's start"; the walk
//! driver (`walk.rs`) owns the I/O. Field layouts follow RARLAB's technote
//! (<https://www.rarlab.com/technote.htm>, § "RAR 5.0 archive format").
//!
//! Every size in a header is attacker-chosen, so each one is checked against what
//! is left of its header before it's used: the header-size vint is at most three
//! bytes (the technote's 2 MiB cap), the extra area must sit inside the header
//! after the fixed fields, and each extra record and name must fit what's left.

use super::super::error::ArchiveError;
use super::checksum::Expected;
use super::vint::{Fields, Step, corrupt, read_vint};

/// The RAR 5 signature's length; headers start right after it.
pub(super) const SIGNATURE_LEN: u64 = 8;

/// The longest header-size vint the technote allows (2 MiB of header).
const MAX_HEADER_SIZE_VINT: usize = 3;

/// The smallest header prefix worth fetching: the CRC plus the longest size vint.
pub(super) const HEADER_PREFIX_LEN: usize = 4 + MAX_HEADER_SIZE_VINT;

// Common header flags (technote § "General archive block format").
const HFL_EXTRA: u64 = 0x1;
const HFL_DATA: u64 = 0x2;
/// "Data area is continuing from previous volume."
pub(super) const HFL_SPLIT_BEFORE: u64 = 0x8;
/// "Data area is continuing in next volume."
pub(super) const HFL_SPLIT_AFTER: u64 = 0x10;

// File header flags (a different set: file flag 0x8 is NOT the split flag).
const FHFL_DIRECTORY: u64 = 0x1;
const FHFL_UTIME: u64 = 0x2;
const FHFL_CRC32: u64 = 0x4;
const FHFL_UNKNOWN_SIZE: u64 = 0x8;

// Encryption flags (the header and the file record share them).
const ENCRYPTION_CHECK: u64 = 0x1;
/// The entry's checksums are stored converted with the hash key.
pub(super) const ENCRYPTION_TWEAKED: u64 = 0x2;

// Main archive header flags.
const MHFL_VOLUME: u64 = 0x1;
const MHFL_VOLUME_NUMBER: u64 = 0x2;

// End of archive flags.
/// "Archive is volume and it is not last volume in the set."
const EHFL_NEXT_VOLUME: u64 = 0x1;

/// Windows FILETIME's epoch (1601-01-01) to the Unix epoch, in seconds.
const FILETIME_TO_UNIX_SECS: i64 = 11_644_473_600;

/// One parsed RAR 5 header.
pub(super) struct Header {
    /// The header's length on disk, CRC and size field included; its data area
    /// (if any) starts right after.
    pub len: usize,
    /// The flags common to every header.
    pub flags: u64,
    /// The data area's length (the packed size, for a file header).
    pub data_size: u64,
    pub body: Body,
}

pub(super) enum Body {
    Main(MainHeader),
    File(Box<FileHeader>),
    /// A service header (`CMT`, `QO`, `ACL`, `STM`, `RR`): never a node.
    Service,
    /// The archive encryption header (`-hp`): every later header is encrypted.
    Encryption(HeaderEncryption),
    /// The end of archive header: the walk stops here. `more_volumes` is its
    /// flag 0x1, "this part is a volume and not the last".
    End {
        more_volumes: bool,
    },
    /// A header type this parser doesn't know, skipped by its sizes.
    Unknown,
}

pub(super) struct MainHeader {
    /// The archive is one part of a multi-volume set.
    pub volume: bool,
    /// Present in every volume but the first.
    pub volume_number: Option<u64>,
}

/// A file header, with its extra records folded in.
pub(super) struct FileHeader {
    /// The raw stored name (UTF-8 bytes, `/`-separated).
    pub name: Vec<u8>,
    pub is_dir: bool,
    /// `None` when file flag 0x8 says the stored size must be ignored.
    pub unpacked_size: Option<u64>,
    pub attributes: u64,
    /// Unix seconds, from the high-precision time record or the header's own
    /// `mtime` field.
    pub mtime: Option<i64>,
    pub checksums: Expected,
    pub compression: Compression,
    pub host_os: HostOs,
    pub encryption: Option<FileEncryption>,
    pub redirection: Option<Redirection>,
}

/// The compression information vint: the walk reads the method and solid bits,
/// `decode.rs` the algorithm version and dictionary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Compression {
    /// The raw vint.
    pub info: u64,
}

impl Compression {
    /// Bits 7–9: 0 means stored.
    pub(super) fn method(self) -> u64 {
        (self.info >> 7) & 0x7
    }

    /// Bit 6: continues the previous file's dictionary.
    pub(super) fn solid(self) -> bool {
        self.info & 0x40 != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HostOs {
    Windows,
    Unix,
    Other(u64),
}

/// The archive encryption header's fields: every later header of this volume
/// is encrypted with the key they derive (technote § "Archive encryption
/// header"). Version 0 is AES-256 with PBKDF2-HMAC-SHA256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HeaderEncryption {
    pub version: u64,
    pub kdf_count: u8,
    pub salt: [u8; 16],
    /// Flag 0x1: the 8-byte password check plus 4 bytes of its SHA-256.
    pub check: Option<[u8; 12]>,
}

/// The file encryption extra record (technote § "File encryption record").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileEncryption {
    pub version: u64,
    pub flags: u64,
    pub kdf_count: u8,
    pub salt: [u8; 16],
    pub iv: [u8; 16],
    pub check: Option<[u8; 12]>,
}

/// The redirection extra record: a link of some kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Redirection {
    pub kind: RedirectionKind,
    /// The link target as stored (UTF-8). ❌ Never joined onto a path.
    pub target: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RedirectionKind {
    /// A Unix symlink (type 1): its target is as `symlink(2)` takes it.
    Symlink,
    /// A Windows symlink or junction (types 2 and 3), spelled Windows' way, or a
    /// type this parser doesn't know, the safe reading of a link we can't place.
    WindowsLink,
    /// A hard link or a file copy (types 4–5): reads its target's bytes.
    HardLink,
}

/// Parses the header at the start of `buf`.
pub(super) fn read_header(buf: &[u8]) -> Result<Step<Header>, ArchiveError> {
    if buf.len() < 5 {
        return Ok(Step::Need(HEADER_PREFIX_LEN));
    }
    let size_field = &buf[4..buf.len().min(HEADER_PREFIX_LEN)];
    let (size, size_len) = match read_vint(size_field)? {
        Some(found) => found,
        None if size_field.len() == MAX_HEADER_SIZE_VINT => {
            return Err(corrupt("a header-size field longer than three bytes"));
        }
        None => return Ok(Step::Need(HEADER_PREFIX_LEN)),
    };
    // A header must hold at least its type and flags, or the walk can't learn
    // anything from it (libarchive reads past such a header; RAR refuses it).
    if size < 2 {
        return Err(corrupt("a header too small to hold its type"));
    }
    // A three-byte vint caps `size` below 2 MiB, so this can't overflow.
    let len = 4 + size_len + size as usize;
    if buf.len() < len {
        return Ok(Step::Need(len));
    }
    let stored_crc = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if crc32fast::hash(&buf[4..len]) != stored_crc {
        return Err(corrupt("a header CRC mismatch"));
    }

    let mut fields = Fields::new(&buf[4 + size_len..len]);
    let kind = fields.vint("header type")?;
    let flags = fields.vint("header flags")?;
    let extra_size = if flags & HFL_EXTRA != 0 {
        fields.len_vint("extra area size")?
    } else {
        0
    };
    let data_size = if flags & HFL_DATA != 0 {
        fields.vint("data size")?
    } else {
        0
    };
    // The extra area is the header's last `extra_size` bytes, after every fixed
    // field: an extra area as long as the whole header overlaps them.
    let at = (size as usize)
        .checked_sub(extra_size)
        .ok_or_else(|| corrupt("an extra area longer than its header"))?;
    let extra = fields.split_off(at, "extra area")?;

    let body = match kind {
        1 => Body::Main(main_header(&mut fields, extra)?),
        2 => Body::File(Box::new(file_header(&mut fields, extra)?)),
        3 => {
            // Parse it anyway, so a malformed service header is caught like a
            // file header would be.
            file_header(&mut fields, extra)?;
            Body::Service
        }
        4 => Body::Encryption(header_encryption(&mut fields)?),
        5 => {
            // Flag 0x1 says more volumes follow. Some writers leave the flags
            // out entirely (libarchive's `rar5_bad_tables` and
            // `rar5_solid_window_grow`, both of which RARLAB's `rar` extracts),
            // which reads as no flags set.
            let end_flags = if fields.remaining() > 0 {
                fields.vint("end of archive flags")?
            } else {
                0
            };
            Body::End {
                more_volumes: end_flags & EHFL_NEXT_VOLUME != 0,
            }
        }
        _ => Body::Unknown,
    };
    Ok(Step::Done(Header {
        len,
        flags,
        data_size,
        body,
    }))
}

fn main_header(fields: &mut Fields<'_>, extra: Fields<'_>) -> Result<MainHeader, ArchiveError> {
    let archive_flags = fields.vint("archive flags")?;
    let volume_number = if archive_flags & MHFL_VOLUME_NUMBER != 0 {
        Some(fields.vint("volume number")?)
    } else {
        None
    };
    // The locator and metadata records carry nothing the listing needs; walk
    // them only so an overrunning record is caught.
    for_each_record(extra, |_, _| Ok(()))?;
    Ok(MainHeader {
        volume: archive_flags & MHFL_VOLUME != 0,
        volume_number,
    })
}

fn file_header(fields: &mut Fields<'_>, extra: Fields<'_>) -> Result<FileHeader, ArchiveError> {
    let file_flags = fields.vint("file flags")?;
    let unpacked_size = fields.vint("unpacked size")?;
    let attributes = fields.vint("attributes")?;
    let header_mtime = if file_flags & FHFL_UTIME != 0 {
        Some(i64::from(fields.u32("mtime")?))
    } else {
        None
    };
    let crc32 = if file_flags & FHFL_CRC32 != 0 {
        Some(fields.u32("data CRC32")?)
    } else {
        None
    };
    let compression = Compression {
        info: fields.vint("compression information")?,
    };
    let host_os = match fields.vint("host OS")? {
        0 => HostOs::Windows,
        1 => HostOs::Unix,
        other => HostOs::Other(other),
    };
    let name_len = fields.len_vint("name length")?;
    let name = fields.bytes(name_len, "name")?.to_vec();

    let mut header = FileHeader {
        name,
        is_dir: file_flags & FHFL_DIRECTORY != 0,
        unpacked_size: (file_flags & FHFL_UNKNOWN_SIZE == 0).then_some(unpacked_size),
        attributes,
        mtime: header_mtime,
        checksums: Expected { crc32, blake2sp: None },
        compression,
        host_os,
        encryption: None,
        redirection: None,
    };
    for_each_record(extra, |kind, mut record| {
        match kind {
            0x01 => header.encryption = Some(encryption_record(&mut record)?),
            0x02 => {
                // Hash type 0 is BLAKE2sp, the only one defined; skip others.
                if record.vint("hash type")? == 0 {
                    header.checksums.blake2sp = Some(record.array("BLAKE2sp hash")?);
                }
            }
            0x03 => {
                if let Some(mtime) = time_record(&mut record)? {
                    header.mtime = Some(mtime);
                }
            }
            0x04 => {
                record.vint("file version flags")?;
                record.vint("file version number")?;
            }
            0x05 => header.redirection = Some(redirection_record(&mut record)?),
            0x06 => owner_record(&mut record)?,
            // Service data (0x07) and types added after this parser: skipped.
            _ => {}
        }
        Ok(())
    })?;
    Ok(header)
}

/// Walks the extra area's records: `size` (from the type on), `type`, data.
/// Each record's bytes reach `each` as their own cursor, so a field can't read
/// into the next record.
fn for_each_record(
    mut extra: Fields<'_>,
    mut each: impl FnMut(u64, Fields<'_>) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    while extra.remaining() > 0 {
        let size = extra.len_vint("extra record size")?;
        let mut record = Fields::new(extra.bytes(size, "extra record")?);
        let kind = record.vint("extra record type")?;
        each(kind, record)?;
    }
    Ok(())
}

fn header_encryption(fields: &mut Fields<'_>) -> Result<HeaderEncryption, ArchiveError> {
    let version = fields.vint("encryption version")?;
    let flags = fields.vint("encryption flags")?;
    let kdf_count = fields.u8("KDF count")?;
    let salt = fields.array("salt")?;
    let check = if flags & ENCRYPTION_CHECK != 0 {
        Some(fields.array("password check value")?)
    } else {
        None
    };
    Ok(HeaderEncryption {
        version,
        kdf_count,
        salt,
        check,
    })
}

fn encryption_record(record: &mut Fields<'_>) -> Result<FileEncryption, ArchiveError> {
    let version = record.vint("encryption version")?;
    let flags = record.vint("encryption flags")?;
    let kdf_count = record.u8("KDF count")?;
    let salt = record.array("salt")?;
    let iv = record.array("IV")?;
    let check = if flags & ENCRYPTION_CHECK != 0 {
        Some(record.array("password check value")?)
    } else {
        None
    };
    Ok(FileEncryption {
        version,
        flags,
        kdf_count,
        salt,
        iv,
        check,
    })
}

/// The high-precision time record's mtime, as Unix seconds.
fn time_record(record: &mut Fields<'_>) -> Result<Option<i64>, ArchiveError> {
    let flags = record.vint("time flags")?;
    let unix = flags & 0x1 != 0;
    let mut read_time = |present: bool, what: &str| -> Result<Option<i64>, ArchiveError> {
        if !present {
            return Ok(None);
        }
        Ok(Some(if unix {
            i64::from(record.u32(what)?)
        } else {
            // 100 ns ticks since 1601; dividing first keeps it in range.
            (record.u64(what)? / 10_000_000) as i64 - FILETIME_TO_UNIX_SECS
        }))
    };
    let mtime = read_time(flags & 0x2 != 0, "mtime")?;
    read_time(flags & 0x4 != 0, "ctime")?;
    read_time(flags & 0x8 != 0, "atime")?;
    // Nanoseconds follow only Unix times, and add under a second: the listing
    // keeps whole seconds, but the fields must still fit the record.
    if unix && flags & 0x10 != 0 {
        for bit in [0x2, 0x4, 0x8] {
            if flags & bit != 0 {
                record.u32("time nanoseconds")?;
            }
        }
    }
    Ok(mtime)
}

fn redirection_record(record: &mut Fields<'_>) -> Result<Redirection, ArchiveError> {
    let kind = match record.vint("redirection type")? {
        4 | 5 => RedirectionKind::HardLink,
        1 => RedirectionKind::Symlink,
        _ => RedirectionKind::WindowsLink,
    };
    record.vint("redirection flags")?;
    let len = record.len_vint("link target length")?;
    let target = record.bytes(len, "link target")?.to_vec();
    Ok(Redirection { kind, target })
}

fn owner_record(record: &mut Fields<'_>) -> Result<(), ArchiveError> {
    let flags = record.vint("owner flags")?;
    if flags & 0x1 != 0 {
        let len = record.len_vint("user name length")?;
        record.bytes(len, "user name")?;
    }
    if flags & 0x2 != 0 {
        let len = record.len_vint("group name length")?;
        record.bytes(len, "group name")?;
    }
    if flags & 0x4 != 0 {
        record.vint("user ID")?;
    }
    if flags & 0x8 != 0 {
        record.vint("group ID")?;
    }
    Ok(())
}

/// Decodes a stored RAR 5 name. Names are UTF-8, except that a Unix name with
/// bytes that weren't valid text carries them mapped to U+E080–U+E0FF, plus a
/// U+FFFE marker anywhere in the string (technote § "File header"): those map
/// back to their bytes, decoded best-effort. The sanitizer sees the result.
pub(super) fn decode_name(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    if !text.contains('\u{FFFE}') {
        return text.into_owned();
    }
    let mut bytes = Vec::with_capacity(raw.len());
    for c in text.chars() {
        match c {
            '\u{FFFE}' => {}
            '\u{E080}'..='\u{E0FF}' => bytes.push((u32::from(c) - 0xE000) as u8),
            _ => {
                let mut utf8 = [0u8; 4];
                bytes.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
#[path = "v5_test.rs"]
mod tests;
