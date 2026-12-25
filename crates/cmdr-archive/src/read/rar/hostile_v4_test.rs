//! Hostile and edge-case RAR 4 input the fixtures don't cover, through the walk
//! and the readers: every block-shape refusal, the split and encryption flags,
//! DOS times in the injected zone, and the integrity checks on a read. Each
//! refusal is typed and none panics.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use cmdr_fs::rt::Runtime;
use jiff::tz::{Offset, TimeZone};

use super::super::error::ArchiveError;
use super::super::index::ArchiveIndex;
use super::super::links::LinkPointsAt;
use super::super::source::{ArchiveByteSource, BytesSource};
use super::entry::{Entry, Kind, Method};
use super::golden::fixture_bytes;
use super::hostile_test::CountingSource;
use super::rar3_streams::lz_unknown_filter;
use super::test_builder::{Builder4, File4, block4, file4_header};

fn parse_in(bytes: Vec<u8>, zone: &TimeZone) -> Result<ArchiveIndex, ArchiveError> {
    ArchiveIndex::from_rar(super::parse_in(&BytesSource::new(bytes), "", zone, None)?)
}

fn parse(bytes: Vec<u8>) -> Result<ArchiveIndex, ArchiveError> {
    parse_in(bytes, &TimeZone::UTC)
}

async fn read(bytes: &[u8], path: &str) -> Result<Vec<u8>, ArchiveError> {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes.to_vec()));
    let index = parse(bytes.to_vec())?;
    let mut reader = index.open_read(path, source, None, &Runtime::current())?;
    let mut out = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

fn is_corrupt<T: std::fmt::Debug>(result: Result<T, ArchiveError>) -> bool {
    matches!(result, Err(ArchiveError::Corrupt(_)))
}

fn is_unsupported<T: std::fmt::Debug>(result: Result<T, ArchiveError>) -> bool {
    matches!(result, Err(ArchiveError::Unsupported(_)))
}

/// A file header for `file` with its `UNP_SIZE` replaced, CRC kept right.
fn with_unpacked_size(file: &File4<'_>, size: u32) -> Vec<u8> {
    let mut header = file4_header(file);
    header[11..15].copy_from_slice(&size.to_le_bytes());
    let flags = u16::from_le_bytes([header[3], header[4]]);
    block4(0x74, flags, &header[7..])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_built_stored_archive_lists_and_reads() {
    let bytes = Builder4::new()
        .file(&File4::stored("docs\\notes.txt", b"test_user_1 notes"))
        .file(&File4::stored("empty.txt", b""))
        .end()
        .build();
    let index = parse(bytes.clone()).expect("parse");
    let node = index.get("docs/notes.txt").expect("a `\\` separates folders");
    assert_eq!(
        (node.size, node.mode, node.modified),
        (Some(17), Some(0o644), Some(1_704_161_044))
    );
    assert_eq!(read(&bytes, "docs/notes.txt").await.unwrap(), b"test_user_1 notes");
    assert_eq!(read(&bytes, "empty.txt").await.unwrap(), b"");
}

/// A DOS time is the writer's wall clock: read in UTC+2, the same field is two
/// hours earlier.
#[test]
fn dos_times_read_in_the_given_zone() {
    let bytes = Builder4::new().file(&File4::stored("notes.txt", b"x")).end().build();
    let zone = TimeZone::fixed(Offset::from_seconds(2 * 3600).expect("a valid offset"));
    let modified = |zone: &TimeZone| {
        parse_in(bytes.clone(), zone)
            .expect("parse")
            .get("notes.txt")
            .and_then(|n| n.modified)
    };
    assert_eq!(modified(&zone), Some(1_704_161_044 - 7_200));
    assert_eq!(modified(&TimeZone::UTC), Some(1_704_161_044));
}

#[test]
fn the_main_header_must_follow_the_signature_and_come_once() {
    let mut no_main = Builder4::bare();
    no_main.file(&File4::stored("notes.txt", b"x")).end();
    assert!(is_corrupt(parse(no_main.build())));
    assert!(is_corrupt(parse(Builder4::bare().build())));
    let twice = Builder4::new().raw(&block4(0x73, 0, &[0; 6])).end().build();
    assert!(is_corrupt(parse(twice)));
}

#[test]
fn a_head_size_below_seven_stops_the_walk_corrupt() {
    let mut bytes = Builder4::new().file(&File4::stored("notes.txt", b"x")).build();
    let mut tiny = block4(0x7b, 0, &[]);
    tiny[5..7].copy_from_slice(&3u16.to_le_bytes());
    bytes.extend(tiny);
    assert!(is_corrupt(parse(bytes)));
}

#[test]
fn a_corrupted_head_crc_on_a_real_archive_is_corrupt() {
    let mut bytes = fixture_bytes("cmdr4_stored.rar");
    let at = bytes.windows(9).position(|w| w == b"notes.txt").expect("name");
    bytes[at] ^= 0x20;
    assert!(is_corrupt(parse(bytes)));
}

#[test]
fn a_file_continuing_from_a_previous_volume_is_corrupt_in_the_first_one() {
    let mut file = File4::stored("spanning.bin", b"tail");
    file.flags = 0x01;
    let first = Builder4::with_main(0x01 | 0x100).file(&file).end().build();
    assert!(is_corrupt(parse(first)));
    let single = Builder4::new().file(&file).end().build();
    assert!(is_corrupt(parse(single)));
    // A part that doesn't say it's the first, opened on its own.
    let later = Builder4::with_main(0x01).file(&file).end().build();
    assert!(is_unsupported(parse(later)));
}

#[test]
fn more_entries_than_the_cap_is_too_large() {
    let mut builder = Builder4::new();
    let names: Vec<String> = (0..6).map(|i| format!("f{i}.txt")).collect();
    for name in &names {
        builder.file(&File4::stored(name, b"x"));
    }
    let bytes = builder.end().build();
    let result = super::parse_capped(&BytesSource::new(bytes.clone()), 5, &TimeZone::UTC, None);
    assert!(
        matches!(result, Err(ArchiveError::TooManyItems { max: 5 })),
        "{:?}",
        result.map(|_| ())
    );
    assert!(super::parse_capped(&BytesSource::new(bytes), 6, &TimeZone::UTC, None).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_past_the_end_lists_but_reads_corrupt() {
    let mut bytes = Builder4::new().file(&File4::stored("notes.txt", b"0123456789")).build();
    bytes.truncate(bytes.len() - 4);
    let index = parse(bytes.clone()).expect("the listing still works");
    assert_eq!(index.get("notes.txt").and_then(|n| n.size), Some(10));
    assert!(is_corrupt(read(&bytes, "notes.txt").await));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_entry_whose_sizes_disagree_reads_corrupt() {
    let file = File4::stored("notes.txt", b"0123456789");
    let bytes = Builder4::new()
        .raw(&with_unpacked_size(&file, 1_000))
        .raw(file.data)
        .end()
        .build();
    assert!(is_corrupt(read(&bytes, "notes.txt").await));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flipped_data_byte_fails_the_crc() {
    let mut bytes = Builder4::new()
        .file(&File4::stored("notes.txt", b"test_user_1 notes"))
        .end()
        .build();
    let at = bytes.windows(11).position(|w| w == b"test_user_1").expect("data");
    bytes[at] ^= 0x01;
    assert!(is_corrupt(read(&bytes, "notes.txt").await));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_solid_member_with_no_group_before_it_reads_corrupt() {
    let mut file = File4::stored("notes.txt", b"x");
    file.flags = 0x10;
    let bytes = Builder4::new().file(&file).end().build();
    assert!(is_corrupt(read(&bytes, "notes.txt").await));
}

/// Every compressed member RAR's own archives hold alone (LZ, PPMd, x86 filters), as
/// its packed bytes, and the size and CRC they unpack to.
fn packed_members() -> Vec<(String, Vec<u8>, (u32, u32))> {
    let mut members = Vec::new();
    for fixture in ["cmdr4_normal.rar", "cmdr4_ppmd.rar", "cmdr4_x86.rar"] {
        let bytes = fixture_bytes(fixture);
        let (_, parsed) = super::parse_in(&BytesSource::new(bytes.clone()), "", &TimeZone::UTC, None).expect("parse");
        let compressed = |entry: &&Entry| entry.kind == Kind::File && entry.method != Method::Stored;
        for entry in parsed.entries().iter().filter(compressed) {
            let [segment] = &entry.segments[..] else {
                panic!("in one part");
            };
            let packed = &bytes[segment.offset as usize..(segment.offset + segment.len) as usize];
            let size = entry.size.expect("a size") as u32;
            let crc = entry.checksums.crc32.expect("a CRC");
            members.push((format!("{fixture} {}", entry.name), packed.to_vec(), (size, crc)));
        }
    }
    assert!(members.len() >= 3, "one of each kind");
    members
}

async fn read_packed(packed: &[u8], unpacked: (u32, u32)) -> Result<Vec<u8>, ArchiveError> {
    let mut file = File4::stored("m", packed);
    file.method = 0x33;
    file.unpacked = Some(unpacked);
    read(&Builder4::new().file(&file).end().build(), "m").await
}

/// Data that ends early, a size or a checksum that isn't the data's, and a damaged
/// byte: ❌ never a file that looks finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compressed_data_that_isnt_what_the_header_says_never_reads_as_a_file() {
    for (name, packed, (size, crc)) in packed_members() {
        let whole = read_packed(&packed, (size, crc)).await.expect("sound");
        assert_eq!(whole.len(), size as usize, "{name}");
        for (what, claimed) in [
            ("a byte less", (size - 1, crc)),
            ("a byte more", (size + 1, crc)),
            ("far more", (u32::MAX, crc)),
            ("another checksum", (size, crc ^ 1)),
        ] {
            let read = read_packed(&packed, claimed).await;
            assert!(is_corrupt(read), "{name}: {what}");
        }
        for eighth in 0..8 {
            let cut = &packed[..packed.len() * eighth / 8];
            assert!(
                is_corrupt(read_packed(cut, (size, crc)).await),
                "{name}: {eighth}/8 of it"
            );
        }
        for at in (0..packed.len()).step_by(packed.len() / 40 + 1) {
            let mut damaged = packed.clone();
            damaged[at] ^= 0x10;
            // A bit nothing reads may differ (a PPMd coder's last bytes), no other.
            if let Ok(read) = read_packed(&damaged, (size, crc)).await {
                assert!(read == whole, "{name}: other bytes with byte {at} damaged");
            }
        }
    }
}

/// A filter this reader has no program for: refused as unsupported, not run past.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_filter_is_unsupported() {
    let data = b"eight by";
    let read = read_packed(&lz_unknown_filter(data), (8, crc32fast::hash(data))).await;
    assert!(is_unsupported(read));
}

/// What this reader can't serve lists and refuses typed: a split file whose
/// next part the archive never names (its main header isn't a volume's), data in
/// RAR 2.0's cipher, and RAR 1.5 data.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn split_old_cipher_and_old_algorithm_entries_list_and_refuse_unsupported() {
    let mut split = File4::stored("split.bin", b"head");
    split.flags = 0x02;
    let mut locked = File4::stored("locked.txt", b"0123456789abcdef");
    locked.flags = 0x04;
    locked.unp_ver = 20;
    let mut packed = File4::stored("packed.txt", b"x");
    packed.method = 0x33;
    packed.unp_ver = 15;
    let bytes = Builder4::new().file(&locked).file(&packed).file(&split).end().build();
    let index = parse(bytes.clone()).expect("parse");
    assert!(index.get("locked.txt").expect("listed").encrypted);
    for path in ["split.bin", "locked.txt", "packed.txt"] {
        assert!(is_unsupported(read(&bytes, path).await), "{path}");
    }
}

/// The read-ahead serves RAR 4 blocks too: many small files list in a few
/// reads, not one per header.
#[test]
fn many_small_files_list_in_a_few_reads() {
    let mut builder = Builder4::new();
    let names: Vec<String> = (0..2_000).map(|i| format!("docs\\note_{i:04}.txt")).collect();
    for name in &names {
        builder.file(&File4::stored(name, b"test_user_1"));
    }
    let bytes = builder.end().build();
    assert!(bytes.len() > 100 * 1024, "spans several windows: {}", bytes.len());
    let source = CountingSource::new(bytes);
    let walked = super::walk::walk(&source, &super::walk::Bounds::entries(10_000), &TimeZone::UTC, None).expect("walk");
    assert_eq!(walked.entries.len(), 2_000);
    let reads = source.reads.load(Ordering::Relaxed);
    assert!(reads <= 4, "{reads} reads for 2,000 headers");
}

/// A Unix symlink's data is its target, which is never served as a file's bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_unix_symlinks_data_is_its_target_and_no_file() {
    let mut link = File4::stored("link", b"notes.txt");
    link.attributes = 0o120_777;
    let bytes = Builder4::new().file(&link).end().build();
    assert!(
        parse(bytes.clone())
            .expect("parse")
            .get("link")
            .expect("listed")
            .is_symlink
    );
    assert!(matches!(read(&bytes, "link").await, Err(ArchiveError::IsALink(_))));
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes.clone()));
    let target = parse(bytes)
        .expect("parse")
        .link_target("link", source, None, &Runtime::current())
        .await;
    assert_eq!(target, Ok(Some(LinkPointsAt::Target("notes.txt".into()))));
}

/// Files of one solid group are planned together, ❌ never each from the group's start:
/// for these that's two billion steps before the first byte, past the test runner's time
/// limit, and nothing in them would see a cancel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_solid_group_of_many_files_starts_right_away() {
    let mut builder = Builder4::new();
    for at in 0..60_000 {
        let name = format!("f{at}");
        let mut file = File4::stored(&name, b"");
        file.method = 0x33;
        file.flags = if at > 0 { 0x10 } else { 0 };
        builder.file(&file);
    }
    let bytes = builder.end().build();
    let index = parse(bytes.clone()).expect("parse");
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
    let mut extract = index.open_subtree_extract("", source, None, &Runtime::current());
    let first = extract.next_member().await.expect("no error").expect("a member");
    assert_eq!(first.inner_path, "f0");
}
