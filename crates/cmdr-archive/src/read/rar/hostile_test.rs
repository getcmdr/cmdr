//! Hostile and edge-case RAR 5 input the fixtures don't cover: every cap, every
//! header-shape refusal, the integrity checks on a read, and the walk's
//! read-ahead fetch count. Each refusal is typed and none panics.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use cmdr_fs::rt::Runtime;
use jiff::tz::TimeZone;

use super::super::error::ArchiveError;
use super::super::format::ArchiveFormat;
use super::super::index::ArchiveIndex;
use super::super::source::{ArchiveByteSource, BytesSource};
use super::golden::{fixture_bytes, sha256_hex};
use super::read_ahead::{MAX_WINDOW, MIN_WINDOW};
use super::test_builder::{Builder, File, frame, framed_with_size, record, vint};

fn parse(bytes: Vec<u8>) -> Result<ArchiveIndex, ArchiveError> {
    ArchiveIndex::parse(Arc::new(BytesSource::new(bytes)), ArchiveFormat::Rar, None)
}

async fn read(bytes: &[u8], path: &str) -> Result<Vec<u8>, ArchiveError> {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes.to_vec()));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Rar, None)?;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_built_stored_archive_lists_and_reads() {
    let bytes = Builder::new()
        .file(&File::stored("docs/notes.txt", b"test_user_1 notes"))
        .file(&File::stored("empty.txt", b""))
        .end()
        .build();
    let index = parse(bytes.clone()).expect("parse");
    let node = index.get("docs/notes.txt").expect("listed");
    assert_eq!(
        (node.size, node.mode, node.modified),
        (Some(17), Some(0o644), Some(1_704_161_045))
    );
    assert_eq!(read(&bytes, "docs/notes.txt").await.unwrap(), b"test_user_1 notes");
    assert_eq!(read(&bytes, "empty.txt").await.unwrap(), b"");
}

#[test]
fn an_eleven_byte_vint_is_corrupt() {
    let mut body = vec![2, 0];
    body.extend([0x80; 10]);
    body.push(0x00);
    let bytes = Builder::new().raw(&frame(&body)).build();
    assert!(is_corrupt(parse(bytes)));
}

#[test]
fn a_header_size_field_longer_than_three_bytes_is_corrupt_and_padding_within_three_is_fine() {
    let main = [1u8, 0, 0];
    let four = Builder::bare()
        .raw(&framed_with_size(&[0x83, 0x80, 0x80, 0x00], &main))
        .end()
        .build();
    assert!(is_corrupt(parse(four)));
    let padded = Builder::bare()
        .raw(&framed_with_size(&[0x83, 0x80, 0x00], &main))
        .end()
        .build();
    assert!(parse(padded).is_ok(), "RAR pads vints it reserved space for");
}

#[test]
fn a_zero_size_header_is_corrupt_and_never_spins() {
    let bytes = Builder::new().raw(&framed_with_size(&[0x00], &[])).build();
    assert!(is_corrupt(parse(bytes)));
}

#[test]
fn an_extra_record_overrunning_its_header_is_corrupt() {
    let mut file = File::stored("notes.txt", b"x");
    // The record claims 50 bytes; the extra area holds three.
    file.extra = vec![50, 0x03, 0x00];
    let bytes = Builder::new().file(&file).end().build();
    assert!(is_corrupt(parse(bytes)));

    // An owner record whose name length runs past its record.
    let mut owner = vint(0x1);
    owner.extend(vint(40));
    owner.extend(b"test_user_1");
    let mut file = File::stored("notes.txt", b"x");
    file.extra = record(0x06, &owner);
    let bytes = Builder::new().file(&file).end().build();
    assert!(is_corrupt(parse(bytes)));
}

#[test]
fn more_entries_than_the_cap_is_too_large() {
    let mut builder = Builder::new();
    let names: Vec<String> = (0..6).map(|i| format!("f{i}.txt")).collect();
    for name in &names {
        builder.file(&File::stored(name, b"x"));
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

#[test]
fn a_header_crc_mismatch_is_corrupt() {
    let mut bytes = Builder::new().file(&File::stored("notes.txt", b"hello")).end().build();
    let at = bytes.windows(9).position(|w| w == b"notes.txt").expect("name");
    bytes[at] ^= 0x20;
    assert!(is_corrupt(parse(bytes)));
}

#[test]
fn the_main_header_must_follow_the_signature() {
    let mut builder = Builder::bare();
    builder.file(&File::stored("notes.txt", b"x")).end();
    assert!(is_corrupt(parse(builder.build())));
    // Nothing at all after the signature.
    assert!(is_corrupt(parse(Builder::bare().build())));
}

#[test]
fn a_file_continuing_from_a_previous_volume_is_corrupt_in_the_first_one() {
    let mut file = File::stored("spanning.bin", b"tail");
    file.header_flags = 0x8;
    let bytes = Builder::new().file(&file).end().build();
    assert!(is_corrupt(parse(bytes)));
}

#[test]
fn a_truncated_header_at_the_end_is_corrupt() {
    let mut bytes = Builder::new().file(&File::stored("notes.txt", b"x")).build();
    let header = super::test_builder::file_header(&File::stored("later.txt", b"y"));
    bytes.extend_from_slice(&header[..header.len() - 3]);
    assert!(is_corrupt(parse(bytes)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn data_past_the_end_lists_but_reads_corrupt() {
    let mut bytes = Builder::new().file(&File::stored("notes.txt", b"0123456789")).build();
    bytes.truncate(bytes.len() - 4);
    let index = parse(bytes.clone()).expect("the listing still works");
    assert_eq!(index.get("notes.txt").and_then(|n| n.size), Some(10));
    assert!(is_corrupt(read(&bytes, "notes.txt").await));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_entry_whose_sizes_disagree_reads_corrupt() {
    let mut file = File::stored("notes.txt", b"0123456789");
    file.unpacked = Some(1_000);
    let bytes = Builder::new().file(&file).end().build();
    assert!(is_corrupt(read(&bytes, "notes.txt").await));
}

/// An entry of unknown size (what `rar -si` writes) lists as unknown, ❌ never a
/// made-up `0`, and reads its bytes through a stream that declares no length and
/// says how far it is through the packed data, whose size IS known. A copy counts
/// it among its unknown-length files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_entry_of_unknown_size_lists_unknown_and_reads_with_stored_progress() {
    let content = b"0123456789".repeat(30_000);
    let mut file = File::stored("notes.txt", &content);
    file.unknown_size = true;
    let bytes = Builder::new()
        .file(&file)
        .file(&File::stored("other.txt", b"x"))
        .end()
        .build();
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Rar, None).expect("parse");
    assert_eq!(index.get("notes.txt").and_then(|n| n.size), None);
    assert_eq!(index.copy_size(None), None);
    assert_eq!(index.unknown_length_files(""), 1, "the folder holds one");
    assert_eq!(index.unknown_length_files("notes.txt"), 1);
    assert_eq!(index.unknown_length_files("other.txt"), 0);

    let mut reader = index
        .open_read("notes.txt", source, None, &Runtime::current())
        .expect("open");
    assert_eq!(reader.total_size(), None, "no length declared");
    let mut out = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        out.extend_from_slice(&chunk.expect("chunk"));
    }
    assert_eq!(out, content);
    let progress = reader.stored_progress().expect("stored progress");
    assert_eq!(progress.total, content.len() as u64, "the packed size");
    assert_eq!(progress.read, progress.total, "read to the end");
}

/// A one-pass write declares each member's length before its bytes, so a
/// folder extract holding an entry of unknown size refuses typed, ❌ never
/// skipping it; the copy reads that file alone instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_one_pass_extract_holding_an_entry_of_unknown_size_refuses_typed() {
    let mut file = File::stored("dir/notes.txt", b"0123456789");
    file.unknown_size = true;
    let bytes = Builder::new().file(&file).end().build();
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Rar, None).expect("parse");
    let mut extract = index.open_subtree_extract("dir", source, None, &Runtime::current());
    assert!(matches!(extract.next_member().await, Err(ArchiveError::Unsupported(_))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_solid_member_with_no_group_before_it_reads_corrupt() {
    let mut file = File::stored("notes.txt", b"x");
    file.compression = 0x40;
    let bytes = Builder::new().file(&file).end().build();
    assert!(is_corrupt(read(&bytes, "notes.txt").await));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flipped_data_byte_fails_the_crc() {
    let mut bytes = Builder::new()
        .file(&File::stored("notes.txt", b"test_user_1 notes"))
        .end()
        .build();
    let at = bytes.windows(11).position(|w| w == b"test_user_1").expect("data");
    bytes[at] ^= 0x01;
    assert!(is_corrupt(read(&bytes, "notes.txt").await));
}

/// `rar -htb` records BLAKE2sp and no CRC32: the real fixture verifies, and a
/// flipped data byte fails it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blake2sp_only_entry_verifies_and_a_flipped_byte_fails_it() {
    let bytes = fixture_bytes("cmdr5_blake2_stored.rar");
    let walked = super::walk::walk(
        &BytesSource::new(bytes.clone()),
        &super::walk::Bounds::entries(100),
        &TimeZone::UTC,
        None,
    )
    .expect("walk");
    let notes = walked
        .entries
        .iter()
        .find(|e| e.name == "notes.txt")
        .expect("notes.txt");
    assert!(notes.checksums.crc32.is_none() && notes.checksums.blake2sp.is_some());
    let content = read(&bytes, "notes.txt").await.expect("verifies");
    assert_eq!(
        sha256_hex(&content),
        "078633b9e4719d6cb370af1e8ce34254cd4f462f32e8440ec29f9e11a9f6f0c1"
    );
    let mut flipped = bytes;
    flipped[notes.segments[0].offset as usize] ^= 0x01;
    assert!(is_corrupt(read(&flipped, "notes.txt").await));
}

/// A byte source that counts its reads and the bytes they fetched.
pub(super) struct CountingSource {
    bytes: Vec<u8>,
    pub(super) reads: AtomicUsize,
    pub(super) fetched: AtomicU64,
}

impl CountingSource {
    pub(super) fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            reads: AtomicUsize::new(0),
            fetched: AtomicU64::new(0),
        }
    }
}

impl ArchiveByteSource for CountingSource {
    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let start = (offset as usize).min(self.bytes.len());
        let n = (self.bytes.len() - start).min(buf.len());
        buf[..n].copy_from_slice(&self.bytes[start..start + n]);
        self.fetched.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// Many small files: the walk fetches windows, not one read per header, which
/// is what keeps a remote listing from paying a round trip per file.
#[test]
fn many_small_files_list_in_a_few_reads() {
    let mut builder = Builder::new();
    let names: Vec<String> = (0..2_000).map(|i| format!("docs/note_{i:04}.txt")).collect();
    for name in &names {
        builder.file(&File::stored(name, b"test_user_1"));
    }
    let bytes = builder.end().build();
    assert!(bytes.len() > 100 * 1024, "spans several windows: {}", bytes.len());
    let source = CountingSource::new(bytes);
    let walked = super::walk::walk(&source, &super::walk::Bounds::entries(10_000), &TimeZone::UTC, None).expect("walk");
    assert_eq!(walked.entries.len(), 2_000);
    let reads = source.reads.load(Ordering::Relaxed);
    assert!(reads <= 4, "{reads} reads for 2,000 headers");
}

/// Big files: a skip past each window shrinks the next, so listing doesn't read
/// the data it skips.
#[test]
fn big_files_list_without_reading_their_data() {
    let big = vec![0x5a; 3 * MAX_WINDOW];
    let mut builder = Builder::new();
    let names: Vec<String> = (0..8).map(|i| format!("big_{i}.bin")).collect();
    for name in &names {
        builder.file(&File::stored(name, &big));
    }
    let bytes = builder.end().build();
    let total = bytes.len() as u64;
    let source = CountingSource::new(bytes);
    super::walk::walk(&source, &super::walk::Bounds::entries(100), &TimeZone::UTC, None).expect("walk");
    let fetched = source.fetched.load(Ordering::Relaxed);
    // The first window plus a shrinking window per header, far below the data.
    assert!(fetched < 128 * 1024, "bytes fetched: {fetched} of {total}");
    assert!(fetched >= MIN_WINDOW as u64);
}
