//! The sans-IO record parsers on their own: how many bytes they ask for, the
//! magic check, the compression field, and the data block checksum.

use super::*;
use crate::test_fixtures::{
    CabFixtureFile, CabFixtureFolder, CabFixtureMethod, CabFixtureOptions, cab_archive, cab_fixture,
    cab_fixture_checksum,
};

/// Feeds `parse` a growing prefix of `bytes` until it answers a record,
/// checking it always asks for more than it had.
fn parse_growing<T>(bytes: &[u8], mut parse: impl FnMut(&[u8]) -> Result<Step<T>, HeaderError>) -> T {
    let mut len = 0;
    loop {
        match parse(&bytes[..len.min(bytes.len())]).expect("parses") {
            Step::NeedBytes(n) => {
                assert!(n > len, "always asks for more than it had: {n} after {len}");
                assert!(len < bytes.len(), "still wants {n} with all {} in hand", bytes.len());
                // A string's want is its cap, which may run past the file.
                len = n;
            }
            Step::Record(record) => return record,
        }
    }
}

#[test]
fn the_header_asks_for_more_until_it_is_whole_reserve_and_cabinet_names_included() {
    let file = [CabFixtureFile::new("a.txt", b"abc")];
    let options = CabFixtureOptions {
        reserve: Some((20, 3, 5)),
        checksums: true,
        previous: true,
        next: true,
    };
    let bytes = cab_archive(
        &[CabFixtureFolder {
            method: CabFixtureMethod::Stored,
            files: file.into(),
        }],
        &options,
    );
    let header = parse_growing(&bytes, parse_header);
    assert_eq!(
        header,
        CabHeader {
            // 36 fixed, 4 reserve sizes, 20 reserve, then `prev.cab`, `disk 1`,
            // `next.cab`, `disk 3`, each with its NUL.
            len: 36 + 4 + 20 + 9 + 7 + 9 + 7,
            folder_count: 1,
            file_count: 1,
            files_offset: (36 + 4 + 20 + 32 + 8 + 3) as u32,
            folder_reserve: 3,
            data_reserve: 5,
        }
    );
    let folder = match parse_folder(&bytes[header.len..], header.folder_reserve) {
        Step::Record(folder) => folder,
        Step::NeedBytes(n) => panic!("a whole folder, not a want of {n}"),
    };
    assert_eq!(folder.block_count, 1);
    assert_eq!(folder.compression, FolderCompression::Stored);
    let file = parse_growing(&bytes[header.files_offset as usize..], parse_file);
    assert_eq!(file.name, b"a.txt");
    assert_eq!(file.size, 3);
    assert_eq!(file.folder, FolderRef::Index(0));
    assert_eq!(file.len, 16 + 6);
}

#[test]
fn a_real_cabinets_records_parse_where_libarchive_reads_them() {
    let bytes = cab_fixture("1");
    let header = parse_growing(bytes, parse_header);
    assert_eq!((header.folder_count, header.file_count), (1, 3));
    assert_eq!(header.len, 36, "no reserve, no neighbours");
    let Step::Record(folder) = parse_folder(&bytes[header.len..], 0) else {
        panic!("a whole folder");
    };
    assert_eq!(folder.compression, FolderCompression::Stored);
    let data_at = folder.data_offset as usize;
    let Step::Record(block) = parse_data_block(&bytes[data_at..], 0) else {
        panic!("a whole data block header");
    };
    assert_ne!(block.checksum, 0, "makecab writes checksums");
    let data = &bytes[data_at + 8..data_at + 8 + usize::from(block.compressed_len)];
    assert_eq!(data_checksum(&bytes[data_at..data_at + 8], data), block.checksum);
}

#[test]
fn the_checksum_matches_the_specs_description_at_every_length() {
    // Every tail length (0 to 3 bytes past the last whole word), and a reserve.
    for len in 0..12usize {
        let data: Vec<u8> = (0..len as u8).map(|n| n.wrapping_mul(37).wrapping_add(11)).collect();
        let header = [0, 0, 0, 0, len as u8, 0, 7, 0, 0xaa, 0xbb, 0xcc];
        assert_eq!(
            data_checksum(&header, &data),
            cab_fixture_checksum(&header[4..], &data),
            "length {len}"
        );
    }
}

#[test]
fn the_compression_field_takes_known_methods_and_windows_only() {
    let cases = [
        (0x0000, FolderCompression::Stored),
        (0x0001, FolderCompression::Mszip),
        (0x1203, FolderCompression::Lzx { window_bits: 18 }),
        (0x0f03, FolderCompression::Lzx { window_bits: 15 }),
        (0x1503, FolderCompression::Lzx { window_bits: 21 }),
        (0x1242, FolderCompression::Quantum { window_bits: 18 }),
        (0x0a02, FolderCompression::Quantum { window_bits: 10 }),
        // A window the codec can't open, and methods that don't exist.
        (0x1603, FolderCompression::Unsupported(0x1603)),
        (0x0e03, FolderCompression::Unsupported(0x0e03)),
        (0x0902, FolderCompression::Unsupported(0x0902)),
        (0x1602, FolderCompression::Unsupported(0x1602)),
        (0x0004, FolderCompression::Unsupported(0x0004)),
        (0x000f, FolderCompression::Unsupported(0x000f)),
    ];
    for (field, want) in cases {
        assert_eq!(FolderCompression::from_type(field), want, "0x{field:04x}");
    }
}

#[test]
fn continuation_markers_name_no_folder_index() {
    let mut record = vec![0u8; 16];
    record.extend_from_slice(b"x\0");
    for (field, want) in [
        (0u16, FolderRef::Index(0)),
        (7, FolderRef::Index(7)),
        (0xfffd, FolderRef::ContinuedFromPrevious),
        (0xfffe, FolderRef::ContinuedToNext),
        (0xffff, FolderRef::ContinuedBoth),
    ] {
        record[8..10].copy_from_slice(&field.to_le_bytes());
        let Ok(Step::Record(file)) = parse_file(&record) else {
            panic!("a whole file record");
        };
        assert_eq!(file.folder, want, "0x{field:04x}");
    }
}

#[test]
fn names_past_their_cap_are_refused_not_buffered() {
    let mut record = vec![0u8; 16];
    record.extend(std::iter::repeat_n(b'a', 256));
    assert!(
        matches!(parse_file(&record), Ok(Step::NeedBytes(273))),
        "256 bytes and no NUL yet"
    );
    record.push(b'a');
    assert_eq!(
        parse_file(&record),
        Err(HeaderError::Invalid("a file name runs past 256 bytes"))
    );
    record.truncate(16 + 256);
    record.push(0);
    assert!(
        matches!(parse_file(&record), Ok(Step::Record(_))),
        "exactly 256 bytes fits"
    );

    // A previous cabinet's name runs on with no NUL.
    let mut header = cab_fixture("1").to_vec();
    header[30] |= 1;
    header.truncate(36);
    header.extend(std::iter::repeat_n(b'n', 300));
    assert_eq!(
        parse_header(&header),
        Err(HeaderError::Invalid("a cabinet name runs past 255 bytes"))
    );
}

#[test]
fn the_signature_and_version_decide_what_a_cabinet_is() {
    assert_eq!(parse_header(b""), Ok(Step::NeedBytes(36)));
    assert_eq!(parse_header(b"MS"), Ok(Step::NeedBytes(36)));
    assert_eq!(parse_header(b"PK\x03\x04"), Err(HeaderError::NotCab));
    let mut v2 = cab_fixture("1").to_vec();
    v2[25] = 2;
    assert_eq!(
        parse_header(&v2),
        Err(HeaderError::UnsupportedVersion { major: 2, minor: 3 })
    );
}

#[test]
fn the_magic_check_takes_real_cabinets_and_nothing_else() {
    for name in ["1", "2", "3", "fuzz", "gcab-mszip", "multi.p2", "skip_across_folders"] {
        assert!(starts_a_cab_header(cab_fixture(name)), "{name}");
    }
    assert!(!starts_a_cab_header(b"MSCF"), "too short to tell");
    let mut nonzero = cab_fixture("1").to_vec();
    nonzero[4] = 1;
    assert!(!starts_a_cab_header(&nonzero), "reserved1 must be zero");
    let mut v2 = cab_fixture("1").to_vec();
    v2[25] = 2;
    assert!(!starts_a_cab_header(&v2));
    assert!(!starts_a_cab_header(
        b"plain text that only looks like a cabinet by name"
    ));
}
