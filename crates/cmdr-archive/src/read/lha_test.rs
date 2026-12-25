//! LZH archives end to end: what real LHA tools wrote (libarchive's fixtures,
//! `test_fixtures::lha_fixture`), every method and header level through our own
//! writer (`test_fixtures::lha_archive`), and hostile archives failing typed.

use super::*;
use crate::read::name::QuarantineReason;
use crate::test_fixtures::{LHA_FILE1, LHA_FILE2, LhaFixtureMember, lha_archive, lha_crc16, lha_fixture};
use crate::{ArchiveFormat, ArchiveIndex, BytesSource};

fn index_of(bytes: &[u8]) -> Result<(ArchiveIndex, Arc<dyn ArchiveByteSource>), ArchiveError> {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes.to_vec()));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Lha, None)?;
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

/// Bytes that compress some but not trivially: text runs with a counter woven
/// in, so every method's matches and literals both get exercised.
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

// ── What LHA tools wrote ────────────────────────────────────────────────────

/// libarchive's six-member fixtures (LHa for UNIX, levels 0 to 2 and `-lh5-` to
/// `-lh7-`) and `header3` (a Windows LHA, no symlinks).
const STANDARD: [(&str, bool); 7] = [
    ("header0", true),
    ("header1", true),
    ("header2", true),
    ("header3", false),
    ("lh6", true),
    ("lh7", true),
    ("withjunk", true),
];

#[tokio::test]
async fn real_archives_at_every_level_list_their_tree_and_read_their_files() {
    for (name, has_links) in STANDARD {
        let (index, source) = index_of(lha_fixture(name)).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(names(&index, ""), ["dir", "dir2", "file1", "file2"], "{name}");
        let dir2 = names(&index, "dir2");
        if has_links {
            assert_eq!(dir2, ["symlink1", "symlink2"], "{name}: a link drops its `|target`");
            let link = index.get("dir2/symlink1").expect("the link");
            assert!(link.is_symlink && !link.is_dir, "{name}");
        } else {
            assert!(dir2.is_empty(), "{name}");
        }
        let file1 = index.get("file1").expect("file1");
        assert_eq!(file1.size, Some(LHA_FILE1.len() as u64), "{name}");
        // 1970-01-02 00:00:01 UTC, from a Unix time (the `U` block, a 0x54
        // header, the level 2 field, or Windows FILETIMEs).
        assert_eq!(file1.modified, Some(86_401), "{name}");
        assert_eq!(file1.mode, Some(0o644), "{name}");
        let file2_mode = if has_links { 0o666 } else { 0o644 };
        assert_eq!(index.get("file2").expect("file2").mode, Some(file2_mode), "{name}");
        assert_eq!(
            read_all(&index, Arc::clone(&source), "file1").await.expect(name),
            LHA_FILE1
        );
        assert_eq!(read_all(&index, source, "file2").await.expect(name), LHA_FILE2);
    }
}

#[tokio::test]
async fn a_larger_lh5_member_decodes_whole_and_passes_its_crc() {
    let (index, source) = index_of(lha_fixture("bugfix_0")).expect("parses");
    assert_eq!(names(&index, ""), ["f"]);
    let bytes = read_all(&index, source, "f").await.expect("decodes");
    assert_eq!(bytes.len(), 776);
}

#[test]
fn shift_jis_names_decode_whole_even_with_a_backslash_trail_byte() {
    // `表` is `95 5C` in Shift_JIS: a reader that split on `\` before decoding
    // would cut the name in two.
    let (index, _) = index_of(lha_fixture("filename_cp932")).expect("parses");
    assert_eq!(names(&index, ""), ["漢字.txt", "表.txt"]);
}

#[test]
fn utf16_names_win_over_the_byte_names() {
    let (index, _) = index_of(lha_fixture("filename_utf16")).expect("parses");
    assert_eq!(names(&index, ""), ["ÜÖÄüöä", "テスト", "äöüÄÖÜ.txt"]);
    assert_eq!(names(&index, "ÜÖÄüöä"), ["äöüÄÖÜ.txt", "テスト.txt"]);
    assert_eq!(names(&index, "テスト"), ["äöüÄÖÜ.txt"]);
}

#[test]
fn a_latin1_name_from_a_unix_writer_reads_as_latin1() {
    let (index, _) = index_of(lha_fixture("filename_invalid")).expect("parses");
    assert_eq!(names(&index, ""), ["café.txt"]);
    let (index, _) = index_of(lha_fixture("dirname_invalid")).expect("parses");
    assert_eq!(names(&index, "dé"), ["a.txt"]);
}

#[tokio::test]
async fn a_link_with_no_target_still_lists_and_the_next_member_reads() {
    let (index, source) = index_of(lha_fixture("symlink_missing_target")).expect("parses");
    assert_eq!(names(&index, ""), ["bad_symlink", "second"]);
    assert!(index.get("bad_symlink").expect("the link").is_symlink);
    assert_eq!(read_all(&index, source, "second").await.expect("reads"), b"hello world");
}

#[test]
fn an_oversized_header_fails_the_parse_typed() {
    // 18 good members, then a level 3 header claiming far more than any header
    // holds: refused before it's buffered.
    assert!(matches!(
        index_of(lha_fixture("oversize_header")),
        Err(ArchiveError::Corrupt(_))
    ));
}

// ── Every method and level, through our own writer ──────────────────────────

const METHODS: [&str; 7] = ["-lh0-", "-lh1-", "-lh2-", "-lh4-", "-lh5-", "-lh6-", "-lh7-"];

#[tokio::test]
async fn every_method_round_trips_at_every_header_level() {
    let big = sample(300_000);
    for level in 0..=3 {
        for method in METHODS {
            let members = [
                LhaFixtureMember::file("docs/big.txt", &big, method),
                LhaFixtureMember::file("tiny.txt", b"hi", method),
                LhaFixtureMember::file("empty.txt", b"", method),
            ];
            let label = format!("level {level} {method}");
            let (index, source) = index_of(&lha_archive(level, &members)).unwrap_or_else(|e| panic!("{label}: {e:?}"));
            assert_eq!(names(&index, ""), ["docs", "empty.txt", "tiny.txt"], "{label}");
            assert_eq!(
                index.get("docs/big.txt").expect("big").size,
                Some(big.len() as u64),
                "{label}"
            );
            assert_eq!(
                read_all(&index, Arc::clone(&source), "docs/big.txt")
                    .await
                    .expect(&label),
                big,
                "{label}"
            );
            assert_eq!(
                read_all(&index, Arc::clone(&source), "tiny.txt").await.expect(&label),
                b"hi",
                "{label}"
            );
            assert_eq!(
                read_all(&index, source, "empty.txt").await.expect(&label),
                b"",
                "{label}"
            );
        }
    }
}

#[tokio::test]
async fn a_member_streams_in_bounded_chunks() {
    let big = sample(1_000_000);
    let (index, source) =
        index_of(&lha_archive(2, &[LhaFixtureMember::file("big.txt", &big, "-lh5-")])).expect("parses");
    let mut reader = index
        .open_read("big.txt", source, None, &Runtime::current())
        .expect("opens");
    assert_eq!(
        reader.total_size(),
        Some(big.len() as u64),
        "an LHA member declares its exact size"
    );
    let mut total = 0;
    while let Some(chunk) = reader.next_chunk().await {
        let chunk = chunk.expect("decodes");
        assert!(chunk.len() <= crate::read::reader::CHUNK_SIZE);
        total += chunk.len();
    }
    assert_eq!(total, big.len());
}

#[test]
fn folders_modes_and_times_come_from_the_headers() {
    for level in 0..=3 {
        let members = [
            LhaFixtureMember {
                path: "bin",
                data: b"",
                method: "-lhd-",
                mode: Some(0o040_755),
                unix_time: Some(1_700_000_000),
            },
            LhaFixtureMember {
                path: "bin/run.sh",
                data: b"#!/bin/sh\n",
                method: "-lh5-",
                // setuid on the way in; only the permission bits travel.
                mode: Some(0o104_755),
                unix_time: Some(1_700_000_100),
            },
        ];
        let (index, _) = index_of(&lha_archive(level, &members)).expect("parses");
        let bin = index.get("bin").expect("bin");
        assert!(bin.is_dir, "level {level}");
        let run = index.get("bin/run.sh").expect("run.sh");
        assert_eq!(run.mode, Some(0o755), "level {level}");
        assert_eq!(run.modified, Some(1_700_000_100), "level {level}");
    }
}

#[test]
fn a_dos_time_reads_as_the_writers_wall_clock() {
    // Levels 0 and 1 with no Unix extension carry only the DOS time,
    // 2024-01-02 03:04:06 local. Read in UTC+2, that's 01:04:06 UTC.
    let zone = TimeZone::fixed(jiff::tz::offset(2));
    for level in [0, 1] {
        let bytes = lha_archive(level, &[LhaFixtureMember::file("a.txt", b"a", "-lh0-")]);
        let (entries, _) = parse_in(&BytesSource::new(bytes), &zone).expect("parses");
        assert_eq!(entries[0].0.modified, Some(1_704_157_446), "level {level}");
        // No mode was recorded, so none is claimed.
        assert_eq!(entries[0].0.mode, None, "level {level}");
    }
}

#[test]
fn ff_and_backslash_separate_folders_in_level_0_and_1_names() {
    let mut bytes = lha_archive(0, &[LhaFixtureMember::file("a/b/c.txt", b"x", "-lh0-")]);
    assert!(bytes.windows(7).any(|w| w == b"a\\b\\c.t"), "level 0 writes `\\`");
    let (index, _) = index_of(&bytes).expect("parses");
    assert_eq!(names(&index, "a/b"), ["c.txt"]);

    // The same path with `0xFF` (a level 0/1 writer's quirk) in place of `\`.
    let at = bytes.windows(2).position(|w| w == b"a\\").expect("the name");
    bytes[at + 1] = 0xff;
    bytes[at + 3] = 0xff;
    fix_level_0_checksum(&mut bytes);
    let (index, _) = index_of(&bytes).expect("parses");
    assert_eq!(names(&index, "a/b"), ["c.txt"]);
}

#[test]
fn utf8_names_stay_utf8() {
    let (index, _) = index_of(&lha_archive(
        2,
        &[LhaFixtureMember::file("文書/ノート.txt", b"x", "-lh0-")],
    ))
    .expect("parses");
    assert_eq!(names(&index, "文書"), ["ノート.txt"]);
}

#[test]
fn an_empty_archive_lists_nothing() {
    let (index, _) = index_of(&[0]).expect("parses");
    assert!(names(&index, "").is_empty());
}

// ── Hostile and broken archives ─────────────────────────────────────────────

/// Recomputes a single-member level 0 archive's header checksum after a patch.
fn fix_level_0_checksum(bytes: &mut [u8]) {
    let end = usize::from(bytes[0]) + 2;
    bytes[1] = bytes[2..end].iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
}

#[test]
fn traversal_names_quarantine_and_absolute_ones_clamp() {
    let members = [
        LhaFixtureMember::file("../evil.txt", b"x", "-lh0-"),
        LhaFixtureMember::file("ok/../../evil2.txt", b"x", "-lh0-"),
        LhaFixtureMember::file("/abs.txt", b"x", "-lh0-"),
    ];
    for level in 0..=3 {
        let (index, _) = index_of(&lha_archive(level, &members)).expect("parses");
        assert_eq!(names(&index, ""), ["abs.txt"], "level {level}");
        let quarantined: Vec<&QuarantineReason> = index.quarantined().iter().map(|(_, why)| why).collect();
        assert_eq!(quarantined.len(), 2, "level {level}");
        assert!(
            quarantined
                .iter()
                .all(|why| matches!(why, QuarantineReason::ParentTraversal)),
            "level {level}"
        );
    }
}

#[test]
fn a_file_that_isnt_an_lha_is_not_an_archive() {
    assert!(matches!(
        index_of(b"PK\x03\x04 definitely a zip, not an lzh"),
        Err(ArchiveError::NotAnArchive)
    ));
    assert!(matches!(index_of(&[0x55; 64]), Err(ArchiveError::NotAnArchive)));
}

#[tokio::test]
async fn a_bad_data_crc_fails_the_read_typed() {
    for method in ["-lh0-", "-lh5-"] {
        let mut bytes = lha_archive(2, &[LhaFixtureMember::file("a.txt", &sample(5_000), method)]);
        // Level 2 keeps the data CRC at 21, inside the header CRC: fix both.
        bytes[21] ^= 0xff;
        reseal(&mut bytes, 2);
        let (index, source) = index_of(&bytes).expect("the header still parses");
        assert!(
            matches!(read_all(&index, source, "a.txt").await, Err(ArchiveError::Corrupt(_))),
            "{method}"
        );
    }
}

/// Recomputes a single-member level 2 or 3 archive's header CRC after a patch.
fn reseal(bytes: &mut [u8], level: u8) {
    // Our writer puts the CRC record first: its data starts past the fixed
    // part, the record's size field, and its type byte.
    let (len, at) = match level {
        2 => (usize::from(u16::from_le_bytes([bytes[0], bytes[1]])), 24 + 2 + 1),
        _ => (
            usize::try_from(u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]])).expect("fits"),
            28 + 4 + 1,
        ),
    };
    bytes[at..at + 2].copy_from_slice(&[0, 0]);
    let crc = lha_crc16(&bytes[..len]);
    bytes[at..at + 2].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn a_bad_header_checksum_or_crc_fails_the_parse_typed() {
    let mut level_0 = lha_archive(0, &[LhaFixtureMember::file("a.txt", b"abc", "-lh0-")]);
    level_0[1] ^= 0x01;
    assert!(matches!(index_of(&level_0), Err(ArchiveError::Corrupt(_))));

    let mut level_2 = lha_archive(2, &[LhaFixtureMember::file("a.txt", b"abc", "-lh0-")]);
    level_2[27] ^= 0x01;
    assert!(matches!(index_of(&level_2), Err(ArchiveError::Corrupt(_))));
}

#[tokio::test]
async fn truncation_fails_typed_at_the_header_or_at_the_read() {
    let data = sample(20_000);
    let whole = lha_archive(
        1,
        &[
            LhaFixtureMember::file("a.txt", &data, "-lh5-"),
            LhaFixtureMember::file("b.txt", &data, "-lh5-"),
        ],
    );
    // Cut inside the second member's header: the walk can't place it.
    let (index, _) = index_of(&whole).expect("whole parses");
    let second_header = usize::try_from(index.get("a.txt").expect("a").compressed_size.expect("sized")).expect("fits")
        + usize::from(whole[0])
        + 2
        + 5; // past a.txt's extended headers (level 1 counts them in the data's span)
    assert!(matches!(
        index_of(&whole[..second_header]),
        Err(ArchiveError::Corrupt(_))
    ));

    // Cut inside the last member's data: it lists, and its read fails typed.
    for cut in [whole.len() - 50, whole.len() - 2] {
        let (index, source) = index_of(&whole[..cut]).expect("a cut-off last member still lists");
        assert_eq!(names(&index, ""), ["a.txt", "b.txt"]);
        assert_eq!(
            read_all(&index, Arc::clone(&source), "a.txt")
                .await
                .expect("a.txt is whole"),
            data
        );
        assert!(
            matches!(read_all(&index, source, "b.txt").await, Err(ArchiveError::Corrupt(_))),
            "cut at {cut}"
        );
    }
}

#[tokio::test]
async fn an_unsupported_method_lists_but_reads_typed() {
    let bytes = lha_archive(
        2,
        &[
            LhaFixtureMember::file("new.bin", b"0123456789", "-lh8-"),
            LhaFixtureMember::file("larc.bin", b"0123456789", "-lzs-"),
            LhaFixtureMember::file("ok.txt", b"fine", "-lh5-"),
        ],
    );
    let (index, source) = index_of(&bytes).expect("parses");
    assert_eq!(names(&index, ""), ["larc.bin", "new.bin", "ok.txt"]);
    for unsupported in ["new.bin", "larc.bin"] {
        assert!(
            matches!(
                read_all(&index, Arc::clone(&source), unsupported).await,
                Err(ArchiveError::Unsupported(_))
            ),
            "{unsupported}"
        );
    }
    assert_eq!(read_all(&index, source, "ok.txt").await.expect("reads"), b"fine");
}

#[tokio::test]
async fn a_member_past_the_buffer_cap_refuses_typed_before_reading() {
    // A header claiming a 300 MiB `-lh5-` payload: the decoder would buffer all
    // of it, so the read refuses up front (and the file needn't hold it).
    let mut bytes = lha_archive(2, &[LhaFixtureMember::file("huge.bin", b"tiny", "-lh5-")]);
    let claimed = 300u32 * 1024 * 1024;
    bytes[7..11].copy_from_slice(&claimed.to_le_bytes());
    reseal(&mut bytes, 2);
    let (index, source) = index_of(&bytes).expect("lists");
    assert!(matches!(
        read_all(&index, source, "huge.bin").await,
        Err(ArchiveError::TooLarge(_))
    ));
}

#[test]
fn level_2_and_3_size_fields_that_lie_fail_typed() {
    // A level 2 extended header claiming more than the header holds.
    let mut bytes = lha_archive(2, &[LhaFixtureMember::file("a.txt", b"abc", "-lh0-")]);
    bytes[24..26].copy_from_slice(&0xfff0u16.to_le_bytes());
    assert!(matches!(index_of(&bytes), Err(ArchiveError::Corrupt(_))));

    // A level 2 header size shorter than its fixed part.
    let mut bytes = lha_archive(2, &[LhaFixtureMember::file("a.txt", b"abc", "-lh0-")]);
    bytes[0..2].copy_from_slice(&10u16.to_le_bytes());
    assert!(matches!(index_of(&bytes), Err(ArchiveError::Corrupt(_))));

    // A level 3 header claiming 2 GiB.
    let mut bytes = lha_archive(3, &[LhaFixtureMember::file("a.txt", b"abc", "-lh0-")]);
    bytes[24..28].copy_from_slice(&0x8000_0000u32.to_le_bytes());
    assert!(matches!(index_of(&bytes), Err(ArchiveError::Corrupt(_))));

    // A member size that walks the offset off the end of `u64` is a cut-off
    // last member, never a wrap.
    let mut bytes = lha_archive(3, &[LhaFixtureMember::file("a.txt", b"abc", "-lh0-")]);
    bytes[7..11].copy_from_slice(&u32::MAX.to_le_bytes());
    reseal(&mut bytes, 3);
    let (index, _) = index_of(&bytes).expect("lists");
    assert_eq!(names(&index, ""), ["a.txt"]);
}

#[test]
fn a_header_level_past_3_is_unsupported() {
    let mut bytes = lha_archive(2, &[LhaFixtureMember::file("a.txt", b"abc", "-lh0-")]);
    bytes[20] = 4;
    assert!(matches!(index_of(&bytes), Err(ArchiveError::Unsupported(_))));
}

#[test]
fn every_prefix_and_every_byte_flip_of_a_small_archive_parses_or_fails_typed() {
    // A cheap in-tree stand-in for the fuzz target: no panic, no hang, anywhere.
    for level in 0..=3 {
        let members = [
            LhaFixtureMember::file("d/a.txt", b"hello hello hello", "-lh5-"),
            LhaFixtureMember::file("b.txt", b"x", "-lh1-"),
        ];
        let whole = lha_archive(level, &members);
        for cut in 0..whole.len() {
            let _ = index_of(&whole[..cut]);
        }
        for at in 0..whole.len() {
            let mut flipped = whole.clone();
            flipped[at] ^= 0xa5;
            let _ = index_of(&flipped);
        }
    }
}

#[test]
fn the_header_walk_reads_small_members_through_one_window() {
    struct Counting(Vec<u8>, std::sync::atomic::AtomicUsize);
    impl ArchiveByteSource for Counting {
        fn size(&self) -> u64 {
            self.0.len() as u64
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            self.1.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            BytesSource::new(self.0.clone()).read_at(offset, buf)
        }
    }
    let paths: Vec<String> = (0..200).map(|n| format!("notes/{n}.txt")).collect();
    let members: Vec<LhaFixtureMember<'_>> = paths
        .iter()
        .map(|path| LhaFixtureMember::file(path, b"small", "-lh0-"))
        .collect();
    let bytes = lha_archive(2, &members);
    assert!(bytes.len() < HEADER_WINDOW);
    let source = Counting(bytes, std::sync::atomic::AtomicUsize::new(0));
    assert_eq!(parse(&source).expect("parses").0.len(), 200);
    assert_eq!(
        source.1.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "one window read, not one per member"
    );
}

#[test]
fn each_name_routes_to_lha() {
    for name in ["old.lzh", "old.LHA", "game.lha"] {
        assert_eq!(crate::format_for_name(name), Some(ArchiveFormat::Lha), "{name}");
    }
}
