//! The LZH fixtures: libarchive's real archives, and a writer for our own at
//! every header level and method (`compcol`'s encoders, a dev-and-test path
//! only). Re-exported from [`super`].

use std::io::Write;

/// An LZH fixture from libarchive's test suite (`test-fixtures/lha/`, BSD-2, its
/// `COPYING` beside them as `LICENSE-libarchive.txt`), by its short name:
/// `header0` to `header3`, `lh6`, `lh7`, `withjunk`, `filename_cp932`,
/// `filename_utf16`, `bugfix_0`, `dirname_invalid`, `filename_invalid`,
/// `oversize_header`, `symlink_missing_target`. Each is libarchive's
/// `test_read_format_lha_<name>.lzh.uu` (main branch, 2026-11-28), uudecoded. The
/// first seven hold `dir/`, `dir2/` (with `symlink1` and `symlink2`, except in
/// `header3`), and [`LHA_FILE1`] and [`LHA_FILE2`], written by LHa for UNIX
/// (`header3` by a Windows LHA) at header levels 0 to 3 and with `-lh5-`,
/// `-lh6-`, and `-lh7-`; the rest are libarchive's regression cases.
pub fn lha_fixture(name: &str) -> &'static [u8] {
    match name {
        "header0" => include_bytes!("../../test-fixtures/lha/header0.lzh"),
        "header1" => include_bytes!("../../test-fixtures/lha/header1.lzh"),
        "header2" => include_bytes!("../../test-fixtures/lha/header2.lzh"),
        "header3" => include_bytes!("../../test-fixtures/lha/header3.lzh"),
        "lh6" => include_bytes!("../../test-fixtures/lha/lh6.lzh"),
        "lh7" => include_bytes!("../../test-fixtures/lha/lh7.lzh"),
        "withjunk" => include_bytes!("../../test-fixtures/lha/withjunk.lzh"),
        "filename_cp932" => include_bytes!("../../test-fixtures/lha/filename_cp932.lzh"),
        "filename_utf16" => include_bytes!("../../test-fixtures/lha/filename_utf16.lzh"),
        "bugfix_0" => include_bytes!("../../test-fixtures/lha/bugfix_0.lzh"),
        "dirname_invalid" => include_bytes!("../../test-fixtures/lha/dirname_invalid.lzh"),
        "filename_invalid" => include_bytes!("../../test-fixtures/lha/filename_invalid.lzh"),
        "oversize_header" => include_bytes!("../../test-fixtures/lha/oversize_header.lzh"),
        "symlink_missing_target" => include_bytes!("../../test-fixtures/lha/symlink_missing_target.lzh"),
        other => panic!("no LHA fixture named {other}"),
    }
}

/// `file1` in libarchive's LHA fixtures (see [`lha_fixture`]).
pub const LHA_FILE1: &[u8] = b"                          file 1 contents\nhello\nhello\nhello\n";

/// `file2` in libarchive's LHA fixtures (see [`lha_fixture`]).
pub const LHA_FILE2: &[u8] = b"                          file 2 contents\nhello\nhello\nhello\nhello\nhello\nhello\n";

/// One member for [`lha_archive`].
pub struct LhaFixtureMember<'a> {
    /// The member's path, `/` between folders. A method of `-lhd-` makes it a
    /// folder entry.
    pub path: &'a str,
    /// The member's decoded bytes.
    pub data: &'a [u8],
    /// The 5-byte method id: `-lh0-`, `-lh1-`, `-lh2-`, `-lh4-` to `-lh7-`
    /// (encoded with `compcol`), `-lhd-`, or any other id, stored as is.
    pub method: &'a str,
    /// The Unix `st_mode` to record (level 0's `U` block, level 1 to 3's 0x50
    /// header), or nothing.
    pub mode: Option<u16>,
    /// The Unix mtime to record. Level 0 and 1 write it as an extension beside
    /// their DOS time (2024-01-02 03:04:06, written whatever this says); `None`
    /// leaves the DOS time alone there, and writes 0 at level 2 and 3.
    pub unix_time: Option<u32>,
}

impl<'a> LhaFixtureMember<'a> {
    /// A file member with no mode and no Unix time.
    pub fn file(path: &'a str, data: &'a [u8], method: &'a str) -> Self {
        Self {
            path,
            data,
            method,
            mode: None,
            unix_time: None,
        }
    }
}

/// The DOS date and time every [`lha_archive`] level 0 and 1 member carries:
/// 2024-01-02 03:04:06, as the `u32` an LHA header stores (time low, date high).
pub const LHA_FIXTURE_DOS_TIME: u32 = {
    let date: u32 = ((2024 - 1980) << 9) | (1 << 5) | 2;
    let time: u32 = (3 << 11) | (4 << 5) | (6 / 2);
    (date << 16) | time
};

/// An LZH archive at header `level` (0 to 3) holding `members`, written the way
/// LHa for UNIX writes one (OS id `U`, a header CRC at level 2 and 3), ending
/// with the zero end mark. Folder names go in the path at level 0 (`\` between
/// folders) and in a 0x02 header (`0xFF` between them) from level 1 on.
pub fn lha_archive(level: u8, members: &[LhaFixtureMember<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for member in members {
        let id: [u8; 5] = member.method.as_bytes().try_into().expect("a 5-byte method id");
        let packed = lha_encode(&id, member.data);
        out.extend(lha_member_header(level, member, &id, packed.len()));
        out.extend(packed);
    }
    out.push(0);
    out
}

/// `data` encoded with the method `id` names (stored when it names no encoder).
fn lha_encode(id: &[u8; 5], data: &[u8]) -> Vec<u8> {
    use compcol::Algorithm;
    use compcol::lha::{Lh1, Lh2, Lh4, Lh5, Lh6, Lh7};
    fn encode(encoder: impl compcol::Encoder, data: &[u8]) -> Vec<u8> {
        let mut writer = compcol::io::EncoderWriter::new(Vec::new(), encoder);
        writer.write_all(data).expect("compcol encodes");
        writer.finish().expect("compcol finishes")
    }
    match id {
        b"-lh1-" => encode(Lh1::encoder_with(()), data),
        b"-lh2-" => encode(Lh2::encoder_with(()), data),
        b"-lh4-" => encode(Lh4::encoder_with(()), data),
        b"-lh5-" => encode(Lh5::encoder_with(()), data),
        b"-lh6-" => encode(Lh6::encoder_with(()), data),
        b"-lh7-" => encode(Lh7::encoder_with(()), data),
        _ => data.to_vec(),
    }
}

/// CRC-16/ARC, the checksum LHA records for data and level 2/3 headers.
pub fn lha_crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0u16, |mut crc, &byte| {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
        }
        crc
    })
}

fn lha_member_header(level: u8, member: &LhaFixtureMember<'_>, id: &[u8; 5], packed: usize) -> Vec<u8> {
    let crc = lha_crc16(member.data);
    let (dir, file) = match member.path.rsplit_once('/') {
        Some((dir, file)) => (dir, file),
        None => ("", member.path),
    };
    let original = member.data.len() as u32;
    match level {
        0 => {
            let name = member.path.replace('/', "\\");
            let mut header = vec![0, 0];
            header.extend_from_slice(id);
            header.extend_from_slice(&(packed as u32).to_le_bytes());
            header.extend_from_slice(&original.to_le_bytes());
            header.extend_from_slice(&LHA_FIXTURE_DOS_TIME.to_le_bytes());
            header.extend_from_slice(&[0x20, 0, name.len() as u8]);
            header.extend_from_slice(name.as_bytes());
            header.extend_from_slice(&crc.to_le_bytes());
            if let Some(time) = member.unix_time {
                header.extend_from_slice(&[b'U', 0]);
                header.extend_from_slice(&time.to_le_bytes());
                header.extend_from_slice(&member.mode.unwrap_or(0).to_le_bytes());
                header.extend_from_slice(&[0xe9, 0x03, 0xe9, 0x03]);
            }
            lha_seal_base(header)
        }
        1 => {
            let mut records: Vec<(u8, Vec<u8>)> = Vec::new();
            if !dir.is_empty() {
                records.push((0x02, lha_dir_bytes(dir)));
            }
            if let Some(mode) = member.mode {
                records.push((0x50, mode.to_le_bytes().to_vec()));
            }
            if let Some(time) = member.unix_time {
                records.push((0x54, time.to_le_bytes().to_vec()));
            }
            let chain = lha_chain(&records, 2);
            let mut header = vec![0, 0];
            header.extend_from_slice(id);
            // Level 1's compressed size counts the extended headers after the base.
            header.extend_from_slice(&((packed + chain.len() - 2) as u32).to_le_bytes());
            header.extend_from_slice(&original.to_le_bytes());
            header.extend_from_slice(&LHA_FIXTURE_DOS_TIME.to_le_bytes());
            header.extend_from_slice(&[0x20, 1, file.len() as u8]);
            header.extend_from_slice(file.as_bytes());
            header.extend_from_slice(&crc.to_le_bytes());
            header.push(b'U');
            // The chain's first size field closes the base header.
            header.extend_from_slice(&chain[..2]);
            let mut header = lha_seal_base(header);
            header.extend_from_slice(&chain[2..]);
            header
        }
        2 | 3 => {
            let size_len = if level == 2 { 2 } else { 4 };
            let mut records: Vec<(u8, Vec<u8>)> = vec![(0x00, vec![0, 0]), (0x01, file.as_bytes().to_vec())];
            if !dir.is_empty() {
                records.push((0x02, lha_dir_bytes(dir)));
            }
            if let Some(mode) = member.mode {
                records.push((0x50, mode.to_le_bytes().to_vec()));
            }
            let chain = lha_chain(&records, size_len);
            let mut header = Vec::new();
            header.extend_from_slice(if level == 2 { &[0, 0] } else { &[4, 0] });
            header.extend_from_slice(id);
            header.extend_from_slice(&(packed as u32).to_le_bytes());
            header.extend_from_slice(&original.to_le_bytes());
            header.extend_from_slice(&member.unix_time.unwrap_or(0).to_le_bytes());
            header.extend_from_slice(&[0x20, level]);
            header.extend_from_slice(&crc.to_le_bytes());
            header.push(b'U');
            if level == 3 {
                header.extend_from_slice(&[0, 0, 0, 0]);
            }
            let crc_at = header.len() + size_len + 1;
            header.extend_from_slice(&chain);
            let total = header.len();
            if level == 2 {
                header[..2].copy_from_slice(&(total as u16).to_le_bytes());
            } else {
                header[24..28].copy_from_slice(&(total as u32).to_le_bytes());
            }
            let header_crc = lha_crc16(&header);
            header[crc_at..crc_at + 2].copy_from_slice(&header_crc.to_le_bytes());
            header
        }
        other => panic!("no LHA header level {other}"),
    }
}

/// A level 0 or 1 base header with its size byte and checksum filled in.
fn lha_seal_base(mut header: Vec<u8>) -> Vec<u8> {
    header[0] = (header.len() - 2) as u8;
    header[1] = header[2..].iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
    header
}

/// A folder path as an LHA 0x02 header holds it: `0xFF` after every component.
fn lha_dir_bytes(dir: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = dir.bytes().map(|byte| if byte == b'/' { 0xff } else { byte }).collect();
    bytes.push(0xff);
    bytes
}

/// An extended-header chain: each record's size field (counting itself), type,
/// and data, then a zero size.
fn lha_chain(records: &[(u8, Vec<u8>)], size_len: usize) -> Vec<u8> {
    let mut chain = Vec::new();
    for (kind, data) in records {
        let size = size_len + 1 + data.len();
        chain.extend_from_slice(&(size as u32).to_le_bytes()[..size_len]);
        chain.push(*kind);
        chain.extend_from_slice(data);
    }
    chain.extend_from_slice(&vec![0; size_len]);
    chain
}
