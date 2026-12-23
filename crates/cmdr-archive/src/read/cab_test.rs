//! Cabinets end to end: what real cabinet tools wrote (libarchive's fixtures
//! and a gcab one, `test_fixtures::cab_fixture`), the shapes no tool writes on
//! demand through our own writer (`test_fixtures::cab_archive`), and hostile
//! cabinets failing typed.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::read::name::QuarantineReason;
use crate::read::name_lists::{EUROPEAN, EUROPEAN_READ_AS_JAPANESE, JAPANESE, JAPANESE_READ_AS_LATIN, encoded};
use crate::test_fixtures::{
    CAB_FILE1, CAB_FILE2, CAB_GCAB_README, CAB_QUANTUM_BLOCK, CAB_QUANTUM_TEXT, CAB_QUANTUM_ZEROS_LEN, CabFixtureFile,
    CabFixtureFolder, CabFixtureMethod, CabFixtureOptions, cab_archive, cab_fixture, cab_gcab_lines,
    cab_quantum_zero_blocks,
};
use crate::{ArchiveFormat, ArchiveIndex, BytesSource};

fn index_of(bytes: &[u8]) -> Result<(ArchiveIndex, Arc<dyn ArchiveByteSource>), ArchiveError> {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes.to_vec()));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Cab, None)?;
    Ok((index, source))
}

fn names(index: &ArchiveIndex, dir: &str) -> Vec<String> {
    index
        .list(dir)
        .expect("a folder")
        .into_iter()
        .map(|node| node.name)
        .collect()
}

async fn read_all(
    index: &ArchiveIndex,
    source: Arc<dyn ArchiveByteSource>,
    inner: &str,
) -> Result<Vec<u8>, ArchiveError> {
    let mut reader = index.open_read(inner, source, None, &Runtime::current())?;
    let mut out = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

/// Every file the one-pass extract of `root` delivers, in order, with its bytes.
async fn extract_all(
    index: &ArchiveIndex,
    source: Arc<dyn ArchiveByteSource>,
    root: &str,
) -> Result<Vec<(String, Vec<u8>)>, ArchiveError> {
    let mut reader = index.open_subtree_extract(root, source, None, &Runtime::current());
    let mut out = Vec::new();
    while let Some(member) = reader.next_member().await? {
        let mut bytes = Vec::new();
        while let Some(chunk) = reader.next_chunk().await? {
            bytes.extend_from_slice(&chunk);
        }
        assert_eq!(bytes.len() as u64, member.size, "{}", member.inner_path);
        out.push((member.inner_path, bytes));
    }
    Ok(out)
}

/// The zip-style CRC-32 (reflected 0xEDB88320), bit by bit.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Bytes that compress some but not trivially.
fn sample(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut n = 0u32;
    while out.len() < len {
        out.extend_from_slice(
            format!("line {n} of the test_user_1 notes, {}\n", n.wrapping_mul(2_654_435_761)).as_bytes(),
        );
        n += 1;
    }
    out.truncate(len);
    out
}

fn one_folder<'a>(method: CabFixtureMethod, files: Vec<CabFixtureFile<'a>>) -> Vec<CabFixtureFolder<'a>> {
    vec![CabFixtureFolder { method, files }]
}

fn checksummed() -> CabFixtureOptions {
    CabFixtureOptions {
        checksums: true,
        ..CabFixtureOptions::default()
    }
}

// ── What cabinet tools wrote ────────────────────────────────────────────────

#[tokio::test]
async fn makecabs_stored_mszip_and_lzx_cabinets_list_their_tree_and_read_their_files() {
    for (name, has_zero) in [("1", false), ("2", true), ("3", true)] {
        let (index, source) = index_of(cab_fixture(name)).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let mut top = vec!["dir1", "dir2", "empty"];
        if has_zero {
            top.push("zero");
        }
        assert_eq!(names(&index, ""), top, "{name}");
        assert_eq!(names(&index, "dir1"), ["file1"], "{name}: `\\` separates folders");
        let file1 = index.get("dir1/file1").expect("file1");
        assert_eq!(file1.size, Some(CAB_FILE1.len() as u64), "{name}");
        assert_eq!(file1.mode, None, "{name}: DOS attributes aren't a mode");
        assert_eq!(
            read_all(&index, Arc::clone(&source), "dir1/file1")
                .await
                .expect("file1"),
            CAB_FILE1,
            "{name}"
        );
        assert_eq!(
            read_all(&index, Arc::clone(&source), "dir2/file2")
                .await
                .expect("file2"),
            CAB_FILE2,
            "{name}"
        );
        assert!(
            read_all(&index, Arc::clone(&source), "empty")
                .await
                .expect("empty")
                .is_empty()
        );
        if has_zero {
            // 33,000 bytes: two data blocks, makecab's second MSZIP one reaching
            // back into the first's output: a reader that drops the history fails here.
            let zero = read_all(&index, Arc::clone(&source), "zero").await.expect("zero");
            assert_eq!(zero.len(), 33_000, "{name}");
            assert!(zero.iter().all(|&byte| byte == 0), "{name}");
        }
    }
}

#[tokio::test]
async fn an_lzx_cabinet_reads_byte_for_byte_what_7_zip_extracts() {
    let (index, source) = index_of(cab_fixture("fuzz")).expect("parses");
    assert_eq!(names(&index, ""), ["file", "INSTALL", "random", "zero"]);
    // CRC-32s of `7z x` (7-Zip 25.01, 2026-11-28).
    for (name, len, crc) in [
        ("file", 107, 0x9f0c_4d10),
        ("INSTALL", 1257, 0x0b5f_331d),
        ("random", 1024, 0x38c2_83bc),
    ] {
        let bytes = read_all(&index, Arc::clone(&source), name).await.expect(name);
        assert_eq!((bytes.len(), crc32(&bytes)), (len, crc), "{name}");
    }
    assert_eq!(read_all(&index, source, "zero").await.expect("zero"), vec![0; 1024]);
}

#[tokio::test]
async fn lzx_undoes_the_e8_call_translation_and_takes_a_15_bit_window() {
    let (index, source) = index_of(cab_fixture("lzx_e8")).expect("parses");
    let e8 = read_all(&index, source, "e8.bin").await.expect("e8.bin");
    // libarchive's expectation, `test_read_format_cab_lzx_e8.c`.
    let want: Vec<u8> = [
        [0xe8, 0x00, 0x00, 0x00, 0x00],
        [0xe8, 0x00, 0x00, 0x00, 0x80],
        [0xe8, 0xff, 0xff, 0xff, 0x7f],
        [0xe8, 0xff, 0x00, 0x00, 0x00],
        [0xe8, 0x12, 0x34, 0x56, 0x78],
        [0xe8, 0x87, 0x65, 0x43, 0x21],
    ]
    .concat();
    assert_eq!(e8, want);

    let (index, source) = index_of(cab_fixture("lzx_16bit")).expect("parses");
    assert_eq!(
        read_all(&index, source, "lzx16.bin").await.expect("lzx16.bin"),
        b"ABABABABABABABAB"
    );
}

#[tokio::test]
async fn gcabs_mszip_cabinet_reads_a_four_block_file_and_a_utf8_name() {
    let (index, source) = index_of(cab_fixture("gcab-mszip")).expect("parses");
    assert_eq!(names(&index, ""), ["data", "docs", "café.txt", "empty"]);
    assert_eq!(
        read_all(&index, Arc::clone(&source), "data/lines.txt")
            .await
            .expect("lines"),
        cab_gcab_lines()
    );
    assert_eq!(
        read_all(&index, Arc::clone(&source), "docs/readme.txt")
            .await
            .expect("readme"),
        CAB_GCAB_README
    );
    assert_eq!(
        read_all(&index, Arc::clone(&source), "café.txt").await.expect("café"),
        "café\n".as_bytes()
    );
}

#[test]
fn shift_jis_names_decode_whole_even_with_a_backslash_trail_byte() {
    let (index, _) = index_of(cab_fixture("filename_cp932")).expect("parses");
    // libarchive's expectation, `test_read_format_cab_filename.c`.
    assert_eq!(names(&index, ""), ["表だよ"]);
    assert_eq!(names(&index, "表だよ"), ["一覧表.txt", "漢字.txt"]);
}

/// An accented byte and the letter after it are often one clean Shift_JIS
/// character, so each of these cabinets, all written by `lcab`, used to list its
/// one name as Japanese, a letter short (#2215).
#[tokio::test]
async fn an_accented_name_alone_in_a_cabinet_never_reads_as_japanese() {
    for (fixture, name, data) in [
        ("lcab-bokmal", "bokmål.txt", "norsk\n"),
        ("lcab-portugues", "português.txt", "lusofono\n"),
        ("lcab-espanol", "español.txt", "hispano\n"),
        ("lcab-ubersicht", "Übersicht.pdf", "deutsch\n"),
    ] {
        let (index, source) = index_of(cab_fixture(fixture)).expect("parses");
        assert_eq!(names(&index, ""), [name], "{fixture}");
        assert_eq!(
            read_all(&index, source, name).await.expect("reads"),
            data.as_bytes(),
            "{fixture}"
        );
    }
}

fn as_text(files: Vec<(String, Vec<u8>)>) -> Vec<(String, String)> {
    files
        .into_iter()
        .map(|(path, bytes)| (path, String::from_utf8(bytes).expect("UTF-8")))
        .collect()
}

/// What an extract delivers when each file of a cabinet holds its own path, so one
/// that reads another's bytes shows.
fn holding_their_own_paths(paths: &[&str]) -> Vec<(String, String)> {
    paths
        .iter()
        .map(|path| (path.to_string(), format!("{path}\n")))
        .collect()
}

#[tokio::test]
async fn a_russian_and_a_chinese_cabinet_list_and_extract_their_own_names() {
    for (fixture, folder, files) in [
        ("lcab-cp1251", "Документы", ["Привет.txt", "Фото.jpg", "Музыка.mp3"]),
        ("lcab-gbk", "文件", ["照片.jpg", "文档.doc", "音乐.mp3"]),
    ] {
        let (index, source) = index_of(cab_fixture(fixture)).expect("parses");
        let nested = format!("{folder}/{}", files[0]);
        let mut paths: Vec<&str> = files.into_iter().chain([nested.as_str()]).collect();
        paths.sort_unstable();

        let mut extracted = as_text(extract_all(&index, source, "").await.expect("extracts"));
        extracted.sort();
        assert_eq!(extracted, holding_their_own_paths(&paths), "{fixture}");
        assert_eq!(names(&index, folder), [files[0]], "{fixture}");
    }
}

/// gcab sets the UTF-8 flag on every name outside ASCII and writes its bytes as they
/// are, so the flag alone made `bokm\xE5l.txt` and `bokm\xF8l.txt` one row.
#[tokio::test]
async fn a_name_flagged_utf8_that_isnt_reads_in_the_cabinets_code_page() {
    let (index, source) = index_of(cab_fixture("gcab-latin1-flagged")).expect("parses");
    let extracted = as_text(extract_all(&index, source, "").await.expect("extracts"));
    assert_eq!(
        extracted,
        holding_their_own_paths(&["bokmål.txt", "bokmøl.txt", "español.txt"])
    );
}

/// Two files whose names decode alike: neither may vanish from an extract.
#[tokio::test]
async fn a_name_that_decodes_to_a_flagged_one_keeps_a_row_of_its_own() {
    let cab = cab_archive(
        &one_folder(
            CabFixtureMethod::Stored,
            vec![
                CabFixtureFile {
                    name: b"caf\xE9.txt",
                    ..CabFixtureFile::new("", b"code page")
                },
                CabFixtureFile {
                    attributes: 0xA0,
                    ..CabFixtureFile::new("café.txt", b"flagged")
                },
            ],
        ),
        &CabFixtureOptions::default(),
    );
    let (index, source) = index_of(&cab).expect("parses");
    let extracted = as_text(extract_all(&index, source, "").await.expect("extracts"));
    assert_eq!(
        extracted,
        [("café (1).txt", "code page"), ("café.txt", "flagged")].map(|(name, data)| (name.into(), data.into()))
    );
}

/// A name whose flag is wrong has no say in how the files without the flag read.
#[test]
fn a_wrong_utf8_flag_leaves_the_other_names_as_they_were() {
    let file = |name, attributes| CabFixtureFile {
        name,
        attributes,
        ..CabFixtureFile::new("", b"")
    };
    let cab = cab_archive(
        &one_folder(
            CabFixtureMethod::Stored,
            vec![
                file(b"bokm\xE5l.txt", 0xA0),
                file("løfte.txt".as_bytes(), 0xA0),
                file("žába.txt".as_bytes(), 0x20),
            ],
        ),
        &CabFixtureOptions::default(),
    );
    let (index, _) = index_of(&cab).expect("parses");
    assert_eq!(names(&index, ""), ["bokmål.txt", "løfte.txt", "žába.txt"]);
}

/// How `name`, encoded in `encoding`, lists when it's alone in a cabinet.
fn listed_alone(name: &str, encoding: &'static encoding_rs::Encoding) -> String {
    let bytes = encoded(name, encoding);
    let file = CabFixtureFile {
        name: &bytes,
        ..CabFixtureFile::new("", b"")
    };
    let cab = cab_archive(
        &[CabFixtureFolder {
            method: CabFixtureMethod::Stored,
            files: vec![file],
        }],
        &CabFixtureOptions::default(),
    );
    let (index, _) = index_of(&cab).expect("parses");
    names(&index, "").concat()
}

#[test]
fn european_and_japanese_names_each_alone_read_right_but_for_the_known_ones() {
    for (list, encoding, misread) in [
        (EUROPEAN, encoding_rs::WINDOWS_1252, EUROPEAN_READ_AS_JAPANESE),
        (JAPANESE, encoding_rs::SHIFT_JIS, JAPANESE_READ_AS_LATIN),
    ] {
        let wrong: Vec<&str> = list
            .iter()
            .copied()
            .filter(|name| listed_alone(name, encoding) != *name)
            .collect();
        assert_eq!(wrong, misread, "{}", encoding.name());
    }
}

#[test]
fn a_dos_time_reads_as_the_writers_wall_clock() {
    let (entries, _) = parse_in(&BytesSource::new(cab_fixture("gcab-mszip").to_vec()), &TimeZone::UTC).expect("parses");
    // gcab recorded 03:04:06 (it writes the UTC wall clock where makecab writes
    // the local one); read in UTC, that wall clock is the instant.
    let modified = entries[0].0.modified.expect("a date");
    assert_eq!(modified, 1_704_164_646, "2024-01-02 03:04:06 UTC");
    let in_stockholm = TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").expect("a valid POSIX zone");
    let (entries, _) = parse_in(&BytesSource::new(cab_fixture("gcab-mszip").to_vec()), &in_stockholm).expect("parses");
    assert_eq!(
        entries[0].0.modified,
        Some(1_704_164_646 - 3600),
        "the same wall clock, an hour earlier"
    );
}

#[tokio::test]
async fn files_in_two_folders_each_read_from_their_own_folder() {
    let (index, source) = index_of(cab_fixture("skip_across_folders")).expect("parses");
    assert_eq!(names(&index, ""), ["a", "b"]);
    let b = read_all(&index, Arc::clone(&source), "b").await.expect("b");
    assert_eq!(b, (0..40).collect::<Vec<u8>>());
    assert_eq!(read_all(&index, source, "a").await.expect("a").len(), 20);
}

#[tokio::test]
async fn a_multi_cabinet_set_lists_each_part_and_reads_its_split_file_as_unsupported() {
    for part in ["multi.p1", "multi.p2"] {
        let (index, source) = index_of(cab_fixture(part)).unwrap_or_else(|e| panic!("{part}: {e:?}"));
        assert_eq!(names(&index, ""), ["ones"], "{part}");
        assert_eq!(index.get("ones").expect("ones").size, Some(512), "{part}");
        assert!(
            matches!(
                read_all(&index, Arc::clone(&source), "ones").await,
                Err(ArchiveError::Unsupported(_))
            ),
            "{part}"
        );
        assert!(
            matches!(extract_all(&index, source, "").await, Err(ArchiveError::Unsupported(_))),
            "{part}: the one-pass extract refuses before decoding"
        );
    }
}

#[tokio::test]
async fn libarchives_lzx_regression_cases_read_or_fail_typed() {
    let (index, source) = index_of(cab_fixture("lzx_literal_control")).expect("parses");
    assert_eq!(read_all(&index, source, "x").await.expect("x"), [0, 0]);
    // A match into history the stream hasn't produced: libarchive refuses it;
    // compcol reads the zeroed window. Either way, nothing panics or escapes.
    for name in ["lzx_invalid_history", "lzx_oob", "skip_malformed"] {
        let Ok((index, source)) = index_of(cab_fixture(name)) else {
            continue;
        };
        for node in index.list("").expect("the root") {
            if !node.is_dir {
                let read = read_all(&index, Arc::clone(&source), &node.path).await;
                assert!(
                    matches!(
                        read,
                        Ok(_) | Err(ArchiveError::Corrupt(_) | ArchiveError::Unsupported(_))
                    ),
                    "{name}/{}: {read:?}",
                    node.path
                );
            }
        }
        let _ = extract_all(&index, source, "").await;
    }
}

// ── What no tool writes on demand ───────────────────────────────────────────

#[tokio::test]
async fn quantum_folders_decode_one_block_and_many() {
    let one = cab_archive(
        &one_folder(
            CabFixtureMethod::Raw {
                type_compress: 0x1242,
                blocks: vec![(CAB_QUANTUM_BLOCK.to_vec(), CAB_QUANTUM_TEXT.len() as u16)],
            },
            vec![CabFixtureFile::new("qtm.txt", CAB_QUANTUM_TEXT)],
        ),
        &checksummed(),
    );
    let (index, source) = index_of(&one).expect("parses");
    assert_eq!(
        read_all(&index, source, "qtm.txt").await.expect("qtm.txt"),
        CAB_QUANTUM_TEXT
    );

    let blocks = cab_quantum_zero_blocks();
    assert_eq!(blocks.len(), 16);
    let last = (CAB_QUANTUM_ZEROS_LEN - 15 * 32 * 1024) as u16;
    let sized: Vec<(Vec<u8>, u16)> = blocks
        .into_iter()
        .enumerate()
        .map(|(n, block)| (block, if n == 15 { last } else { 0x8000 }))
        .collect();
    let zeros = vec![0u8; CAB_QUANTUM_ZEROS_LEN];
    // Two files: the second starts mid-folder, past several frames.
    let (head, tail) = zeros.split_at(100_000);
    let many = cab_archive(
        &one_folder(
            CabFixtureMethod::Raw {
                type_compress: 0x1202,
                blocks: sized,
            },
            vec![CabFixtureFile::new("head", head), CabFixtureFile::new("tail", tail)],
        ),
        &checksummed(),
    );
    let (index, source) = index_of(&many).expect("parses");
    assert_eq!(read_all(&index, Arc::clone(&source), "tail").await.expect("tail"), tail);
    assert_eq!(read_all(&index, source, "head").await.expect("head"), head);
}

#[tokio::test]
async fn stored_and_mszip_folders_round_trip_through_our_writer_with_reserves_and_checksums() {
    let big = sample(100_000);
    for method in [CabFixtureMethod::Stored, CabFixtureMethod::Mszip] {
        let options = CabFixtureOptions {
            reserve: Some((20, 3, 5)),
            checksums: true,
            ..CabFixtureOptions::default()
        };
        let bytes = cab_archive(
            &one_folder(
                method,
                vec![
                    CabFixtureFile::new("docs\\a.txt", b"first"),
                    CabFixtureFile::new("big.bin", &big),
                    CabFixtureFile::new("docs\\b.txt", b"last"),
                ],
            ),
            &options,
        );
        let (index, source) = index_of(&bytes).expect("parses");
        assert_eq!(names(&index, ""), ["docs", "big.bin"]);
        assert_eq!(
            read_all(&index, Arc::clone(&source), "big.bin").await.expect("big"),
            big
        );
        assert_eq!(
            read_all(&index, Arc::clone(&source), "docs/b.txt").await.expect("b"),
            b"last"
        );
        assert_eq!(read_all(&index, source, "docs/a.txt").await.expect("a"), b"first");
    }
}

#[tokio::test]
async fn a_file_streams_in_bounded_chunks() {
    let big = sample(1_000_000);
    let bytes = cab_archive(
        &one_folder(CabFixtureMethod::Mszip, vec![CabFixtureFile::new("big.bin", &big)]),
        &checksummed(),
    );
    let (index, source) = index_of(&bytes).expect("parses");
    let mut reader = index
        .open_read("big.bin", source, None, &Runtime::current())
        .expect("opens");
    assert_eq!(reader.total_size(), Some(big.len() as u64));
    let mut got = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        let chunk = chunk.expect("a chunk");
        assert!(chunk.len() <= crate::read::reader::CHUNK_SIZE);
        got.extend_from_slice(&chunk);
    }
    assert_eq!(got, big);
}

#[tokio::test]
async fn the_one_pass_extract_decodes_each_folder_once_in_file_order() {
    struct Counting {
        bytes: Vec<u8>,
        starts: Vec<u64>,
        decodes: AtomicUsize,
    }
    impl ArchiveByteSource for Counting {
        fn size(&self) -> u64 {
            self.bytes.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            if self.starts.contains(&offset) {
                self.decodes.fetch_add(1, Ordering::Relaxed);
            }
            BytesSource::new(self.bytes.clone()).read_at(offset, buf)
        }
    }
    let (a, b, c) = (sample(70_000), sample(50_000), sample(3_000));
    let folders = vec![
        CabFixtureFolder {
            method: CabFixtureMethod::Mszip,
            files: vec![
                CabFixtureFile::new("one\\a.bin", &a),
                CabFixtureFile::new("one\\empty", b""),
                CabFixtureFile::new("one\\b.bin", &b),
            ],
        },
        CabFixtureFolder {
            method: CabFixtureMethod::Stored,
            files: vec![CabFixtureFile::new("two\\c.bin", &c)],
        },
    ];
    let bytes = cab_archive(&folders, &checksummed());
    let (_, layout) = parse(&BytesSource::new(bytes.clone())).expect("parses");
    let starts = layout
        .folders
        .iter()
        .map(|folder| u64::from(folder.data_offset))
        .collect();
    let source = Arc::new(Counting {
        bytes,
        starts,
        decodes: AtomicUsize::new(0),
    });
    let dyn_source: Arc<dyn ArchiveByteSource> = source.clone();
    let index = ArchiveIndex::parse(Arc::clone(&dyn_source), ArchiveFormat::Cab, None).expect("parses");
    let files = extract_all(&index, dyn_source, "").await.expect("extracts");
    let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["one/a.bin", "one/empty", "one/b.bin", "two/c.bin"]);
    assert_eq!(files[0].1, a);
    assert_eq!(files[2].1, b);
    assert_eq!(files[3].1, c);
    assert_eq!(
        source.decodes.load(Ordering::Relaxed),
        2,
        "one decode per folder, not per file"
    );
}

#[tokio::test]
async fn overlapping_files_each_read_their_own_bytes_in_one_pass() {
    // Two records over the same bytes, one inside the other: a cabinet no tool
    // writes, but the extract must still hand each its range.
    let data = sample(40_000);
    let mut bytes = cab_archive(
        &one_folder(
            CabFixtureMethod::Stored,
            vec![
                CabFixtureFile::new("a", &data[..30_000]),
                CabFixtureFile::new("b", &data[30_000..]),
            ],
        ),
        &CabFixtureOptions::default(),
    );
    // Point `b` back to offset 100 of the folder.
    let header_files_at = u32::from_le_bytes(bytes[16..20].try_into().expect("four bytes")) as usize;
    let b_record = header_files_at + 16 + 2;
    bytes[b_record + 4..b_record + 8].copy_from_slice(&100u32.to_le_bytes());
    let (index, source) = index_of(&bytes).expect("parses");
    let files = extract_all(&index, source, "").await.expect("extracts");
    // `a` first (offset 0), then `b`, which starts behind where `a` left the
    // decoder, so the folder decodes again.
    assert_eq!(files[0], ("a".to_string(), data[..30_000].to_vec()));
    assert_eq!(files[1], ("b".to_string(), data[100..10_100].to_vec()));
}

#[test]
fn prev_and_next_flags_parse_and_an_empty_cabinet_lists_nothing() {
    let options = CabFixtureOptions {
        previous: true,
        next: true,
        ..CabFixtureOptions::default()
    };
    let (index, _) = index_of(&cab_archive(&[], &options)).expect("parses");
    assert!(names(&index, "").is_empty());
}

// ── Hostile and broken cabinets ─────────────────────────────────────────────

#[test]
fn traversal_names_quarantine_and_absolute_ones_clamp() {
    let bytes = cab_archive(
        &one_folder(
            CabFixtureMethod::Stored,
            vec![
                CabFixtureFile::new("..\\evil.txt", b"x"),
                CabFixtureFile::new("ok\\..\\..\\evil2.txt", b"x"),
                CabFixtureFile::new("\\abs.txt", b"x"),
            ],
        ),
        &CabFixtureOptions::default(),
    );
    let (index, _) = index_of(&bytes).expect("parses");
    assert_eq!(names(&index, ""), ["abs.txt"]);
    let quarantined: Vec<&QuarantineReason> = index.quarantined().iter().map(|(_, why)| why).collect();
    assert_eq!(quarantined.len(), 2);
    assert!(
        quarantined
            .iter()
            .all(|why| matches!(why, QuarantineReason::ParentTraversal))
    );
}

#[test]
fn a_file_that_isnt_a_cabinet_is_not_an_archive_and_version_2_is_unsupported() {
    assert!(matches!(
        index_of(b"PK\x03\x04 a zip, not a cab"),
        Err(ArchiveError::NotAnArchive)
    ));
    assert!(matches!(index_of(b"MS"), Err(ArchiveError::NotAnArchive)));
    assert!(matches!(index_of(b""), Err(ArchiveError::NotAnArchive)));
    let mut v2 = cab_fixture("1").to_vec();
    v2[25] = 2;
    assert!(matches!(index_of(&v2), Err(ArchiveError::Unsupported(_))));
}

#[test]
fn a_file_naming_a_missing_folder_fails_the_parse_typed() {
    let mut file = CabFixtureFile::new("a.txt", b"abc");
    file.folder_field = Some(3);
    let bytes = cab_archive(
        &one_folder(CabFixtureMethod::Stored, vec![file]),
        &CabFixtureOptions::default(),
    );
    assert!(matches!(index_of(&bytes), Err(ArchiveError::Corrupt(_))));
}

#[tokio::test]
async fn an_unknown_method_or_window_lists_but_reads_typed() {
    for type_compress in [0x0007, 0x1903, 0x1702] {
        let bytes = cab_archive(
            &one_folder(
                CabFixtureMethod::Raw {
                    type_compress,
                    blocks: vec![(b"abc".to_vec(), 3)],
                },
                vec![CabFixtureFile::new("a.txt", b"abc")],
            ),
            &CabFixtureOptions::default(),
        );
        let (index, source) = index_of(&bytes).expect("parses");
        assert_eq!(names(&index, ""), ["a.txt"], "0x{type_compress:04x}");
        assert!(
            matches!(
                read_all(&index, Arc::clone(&source), "a.txt").await,
                Err(ArchiveError::Unsupported(_))
            ),
            "0x{type_compress:04x}"
        );
        assert!(
            matches!(extract_all(&index, source, "").await, Err(ArchiveError::Unsupported(_))),
            "0x{type_compress:04x}"
        );
    }
}

#[tokio::test]
async fn a_bad_checksum_fails_the_read_typed() {
    let mut bytes = cab_archive(
        &one_folder(
            CabFixtureMethod::Mszip,
            vec![CabFixtureFile::new("a.txt", &sample(5_000))],
        ),
        &checksummed(),
    );
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    let (index, source) = index_of(&bytes).expect("parses");
    assert!(matches!(
        read_all(&index, source, "a.txt").await,
        Err(ArchiveError::Corrupt(_))
    ));
}

#[tokio::test]
async fn damaged_blocks_fail_the_read_typed() {
    // A stored block that decodes to a length its header doesn't say.
    let short = cab_archive(
        &one_folder(
            CabFixtureMethod::Raw {
                type_compress: 0,
                blocks: vec![(b"ab".to_vec(), 3)],
            },
            vec![CabFixtureFile::new("a.txt", b"abc")],
        ),
        &CabFixtureOptions::default(),
    );
    // An MSZIP block without its `CK`, and one whose deflate stream is noise.
    let unsigned = cab_archive(
        &one_folder(
            CabFixtureMethod::Raw {
                type_compress: 1,
                blocks: vec![(b"XKabc".to_vec(), 3)],
            },
            vec![CabFixtureFile::new("a.txt", b"abc")],
        ),
        &CabFixtureOptions::default(),
    );
    let noise = cab_archive(
        &one_folder(
            CabFixtureMethod::Raw {
                type_compress: 1,
                blocks: vec![(b"CK\xff\xff\xff\xff".to_vec(), 3)],
            },
            vec![CabFixtureFile::new("a.txt", b"abc")],
        ),
        &CabFixtureOptions::default(),
    );
    // A file that runs past what its folder decodes to.
    let mut past_end = cab_archive(
        &one_folder(CabFixtureMethod::Stored, vec![CabFixtureFile::new("a.txt", b"abc")]),
        &CabFixtureOptions::default(),
    );
    let files_at = u32::from_le_bytes(past_end[16..20].try_into().expect("four bytes")) as usize;
    past_end[files_at..files_at + 4].copy_from_slice(&10u32.to_le_bytes());
    for (what, bytes) in [
        ("short", short),
        ("unsigned", unsigned),
        ("noise", noise),
        ("past end", past_end),
    ] {
        let (index, source) = index_of(&bytes).expect("parses");
        let read = read_all(&index, Arc::clone(&source), "a.txt").await;
        assert!(matches!(read, Err(ArchiveError::Corrupt(_))), "{what}: {read:?}");
        let extract = extract_all(&index, source, "").await;
        assert!(matches!(extract, Err(ArchiveError::Corrupt(_))), "{what}: {extract:?}");
    }
}

#[tokio::test]
async fn an_mszip_block_cannot_expand_past_its_header_length() {
    // 64 KiB of zeros deflates to a few bytes; the header claims 10.
    let mut encoder = flate2::write::DeflateEncoder::new(b"CK".to_vec(), flate2::Compression::default());
    io::Write::write_all(&mut encoder, &[0u8; 65_536]).expect("deflate");
    let bomb = encoder.finish().expect("deflate");
    let bytes = cab_archive(
        &one_folder(
            CabFixtureMethod::Raw {
                type_compress: 1,
                blocks: vec![(bomb, 10)],
            },
            vec![CabFixtureFile::new("a.bin", &[0u8; 10])],
        ),
        &CabFixtureOptions::default(),
    );
    let (index, source) = index_of(&bytes).expect("parses");
    assert!(matches!(
        read_all(&index, source, "a.bin").await,
        Err(ArchiveError::Corrupt(_))
    ));
}

#[tokio::test]
async fn truncation_fails_typed_at_the_directory_or_at_the_read() {
    let whole = cab_archive(
        &one_folder(
            CabFixtureMethod::Mszip,
            vec![
                CabFixtureFile::new("a.txt", &sample(50_000)),
                CabFixtureFile::new("b.txt", b"tail"),
            ],
        ),
        &checksummed(),
    );
    for cut in [10, 36, 40, 50, 60, whole.len() - 1000, whole.len() - 1] {
        match index_of(&whole[..cut]) {
            Err(err) => assert!(matches!(err, ArchiveError::Corrupt(_)), "cut at {cut}: {err:?}"),
            Ok((index, source)) => {
                let read = read_all(&index, source, "b.txt").await;
                assert!(matches!(read, Err(ArchiveError::Corrupt(_))), "cut at {cut}: {read:?}");
            }
        }
    }
}

#[tokio::test]
async fn every_prefix_and_every_byte_flip_of_a_small_cabinet_parses_or_fails_typed() {
    // A cheap in-tree stand-in for the fuzz target: no panic, no hang, anywhere.
    for name in ["1", "2", "3"] {
        let whole = cab_fixture(name);
        for cut in 0..whole.len() {
            let _ = index_of(&whole[..cut]);
        }
        for at in 0..whole.len() {
            let mut flipped = whole.to_vec();
            flipped[at] ^= 0xa5;
            if let Ok((index, source)) = index_of(&flipped) {
                for path in ["dir1/file1", "dir2/file2", "zero"] {
                    let _ = read_all(&index, Arc::clone(&source), path).await;
                }
            }
        }
    }
}

#[test]
fn the_directory_walk_reads_a_small_cabinet_in_one_window() {
    struct Counting(Vec<u8>, AtomicUsize);
    impl ArchiveByteSource for Counting {
        fn size(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            self.1.fetch_add(1, Ordering::Relaxed);
            BytesSource::new(self.0.clone()).read_at(offset, buf)
        }
    }
    let paths: Vec<String> = (0..200).map(|n| format!("notes\\{n}.txt")).collect();
    let files: Vec<CabFixtureFile<'_>> = paths.iter().map(|path| CabFixtureFile::new(path, b"small")).collect();
    let bytes = cab_archive(
        &one_folder(CabFixtureMethod::Stored, files),
        &CabFixtureOptions::default(),
    );
    assert!(bytes.len() < DIRECTORY_WINDOW);
    let source = Counting(bytes, AtomicUsize::new(0));
    assert_eq!(parse(&source).expect("parses").0.len(), 200);
    assert_eq!(
        source.1.load(Ordering::Relaxed),
        1,
        "one window read, not one per record"
    );
}
