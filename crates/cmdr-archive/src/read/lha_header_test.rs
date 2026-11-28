//! The sans-IO header parser on its own: how many bytes it asks for, the
//! magic check, and the checksum and CRC.

use super::*;
use crate::test_fixtures::{LhaFixtureMember, lha_archive, lha_crc16, lha_fixture};

#[test]
fn the_crc_is_crc_16_arc() {
    // The standard check value for CRC-16/ARC.
    assert_eq!(crc16_update(0, b"123456789"), 0xBB3D);
    assert_eq!(crc16_update(0, b"some bytes"), lha_crc16(b"some bytes"));
    // Incremental equals one-shot.
    assert_eq!(
        crc16_update(crc16_update(0, b"some "), b"bytes"),
        lha_crc16(b"some bytes")
    );
}

#[test]
fn it_asks_for_more_until_the_header_is_whole() {
    for level in 0..=3 {
        let bytes = lha_archive(level, &[LhaFixtureMember::file("docs/a.txt", b"abc", "-lh0-")]);
        // One byte in: no header level can decide with less than its fixed part.
        let mut len = 1;
        let header = loop {
            match parse_header(&bytes[..len]).expect("parses") {
                Step::NeedBytes(n) => {
                    assert!(n > len, "level {level}: always asks for more than it had");
                    len = n;
                }
                Step::Header(header) => break header,
                Step::End => panic!("level {level}: a {len}-byte header prefix is no end"),
            }
        };
        assert_eq!(header.method, Method::Stored, "level {level}");
        assert_eq!(header.original_size, 3, "level {level}");
        assert_eq!(header.data_crc, Some(lha_crc16(b"abc")), "level {level}");
        let data = usize::try_from(header.len).expect("fits");
        assert_eq!(
            &bytes[data..data + 3],
            b"abc",
            "level {level}: the data starts where the header says"
        );
    }
}

#[test]
fn a_zero_byte_or_nothing_is_the_end() {
    assert_eq!(parse_header(&[]), Ok(Step::End));
    assert_eq!(parse_header(&[0, 1, 2]), Ok(Step::End));
}

#[test]
fn the_magic_check_takes_every_level_and_nothing_else() {
    for level in 0..=3 {
        let bytes = lha_archive(level, &[LhaFixtureMember::file("a.txt", b"abc", "-lh5-")]);
        assert!(starts_an_lha_header(&bytes), "level {level}");
    }
    for name in ["header0", "header1", "header2", "header3", "filename_utf16"] {
        assert!(starts_an_lha_header(lha_fixture(name)), "{name}");
    }
    assert!(!starts_an_lha_header(b"PK\x03\x04................................"));
    assert!(!starts_an_lha_header(&[0; 64]));
    assert!(!starts_an_lha_header(b"\x20\x00-lh5-"), "too short to hold a header");
    // A PMarc id is a different archiver's.
    let mut pmarc = lha_archive(2, &[LhaFixtureMember::file("a.txt", b"abc", "-lh5-")]);
    pmarc[2..7].copy_from_slice(b"-pm2-");
    assert!(!starts_an_lha_header(&pmarc));
}

#[test]
fn method_ids_map_to_methods() {
    for (id, method) in [
        (b"-lh0-", Method::Stored),
        (b"-lz4-", Method::Stored),
        (b"-lhd-", Method::Directory),
        (b"-lh1-", Method::Lh1),
        (b"-lh2-", Method::Lh2),
        (b"-lh4-", Method::Lh4),
        (b"-lh5-", Method::Lh5),
        (b"-lh6-", Method::Lh6),
        (b"-lh7-", Method::Lh7),
        (b"-lh3-", Method::Unsupported),
        (b"-lh8-", Method::Unsupported),
        (b"-lzs-", Method::Unsupported),
        (b"-lz5-", Method::Unsupported),
    ] {
        assert_eq!(Method::from_id(id), method, "{}", String::from_utf8_lossy(id));
    }
}

#[test]
fn a_level_1_chain_bigger_than_its_member_is_invalid() {
    let mut bytes = lha_archive(1, &[LhaFixtureMember::file("d/a.txt", b"abc", "-lh0-")]);
    // The compressed size counts the chain; claim less than the chain is.
    bytes[7..11].copy_from_slice(&1u32.to_le_bytes());
    let end = usize::from(bytes[0]) + 2;
    bytes[1] = bytes[2..end].iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
    assert!(matches!(parse_header(&bytes), Err(HeaderError::Invalid(_))));
}

#[test]
fn a_level_1_chain_past_the_cap_is_too_long() {
    // A chain of maximum-size records runs past the cap before it ends.
    let mut bytes = lha_archive(1, &[LhaFixtureMember::file("a.txt", b"", "-lh0-")]);
    let base = usize::from(bytes[0]) + 2;
    bytes.truncate(base - 2);
    for _ in 0..3 {
        bytes.extend_from_slice(&0xffffu16.to_le_bytes());
        bytes.push(0x3f);
        bytes.extend(std::iter::repeat_n(b'x', 0xffff - 3));
    }
    bytes[7..11].copy_from_slice(&u32::MAX.to_le_bytes());
    bytes[1] = bytes[2..base].iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
    assert!(matches!(
        parse_header(&bytes),
        Err(HeaderError::Invalid(_) | HeaderError::TooLong)
    ));
}
