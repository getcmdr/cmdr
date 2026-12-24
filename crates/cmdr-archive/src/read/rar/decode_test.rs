//! Compressed reads end to end: the feeding discipline, bounded chunks, damaged
//! data, the caps that refuse before anything allocates, concurrent reads, and a
//! one-file copy that decodes only that file. Every fixture's bytes against its
//! golden is `golden_test.rs`'s job.

use std::cell::Cell;
use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use cmdr_fs::rt::Runtime;
use jiff::tz::TimeZone;

use super::super::error::ArchiveError;
use super::super::format::ArchiveFormat;
use super::super::index::ArchiveIndex;
use super::super::reader::CHUNK_SIZE;
use super::super::source::{ArchiveByteSource, BytesSource};
use super::decode::{Unpacker, codec_for_run};
use super::entry::{Entry, Kind};
use super::golden::{fixture_bytes, sha256_hex};
use super::test_builder::{Builder, File};

/// `story.txt` in `cmdr5_compressed.rar`, `cmdr4_normal.rar`, and `cmdr4_ppmd.rar`.
const STORY_SHA256: &str = "088d90fac452d523cfde86db9188c20dcd6b7a8a48f8156c2aac855570003b08";
/// `notes.txt` in `cmdr5_compressed.rar`.
const NOTES_SHA256: &str = "078633b9e4719d6cb370af1e8ce34254cd4f462f32e8440ec29f9e11a9f6f0c1";
/// `big_notes.txt` in `cmdr5_two_blocks.rar`: 8,072,146 bytes in two compressed blocks.
const BIG_NOTES_SHA256: &str = "7f1dbd1cd941225510403012617a51b63a40391da575dfcc04b4eeb09f572f88";
const BIG_NOTES_SIZE: u64 = 8_072_146;

/// The walk's entry named `name`.
fn entry(bytes: &[u8], name: &str) -> Entry {
    let (_, parsed) = super::parse_in(&BytesSource::new(bytes.to_vec()), "", &TimeZone::UTC, None).expect("parse");
    parsed
        .entries()
        .iter()
        .find(|e| e.name == name)
        .expect("the entry")
        .clone()
}

fn packed_range(entry: &Entry) -> Range<usize> {
    entry.segments[0].offset as usize..(entry.segments[0].offset + entry.packed_size) as usize
}

fn index_over(source: &Arc<dyn ArchiveByteSource>) -> ArchiveIndex {
    ArchiveIndex::parse(Arc::clone(source), ArchiveFormat::Rar, None).expect("parse")
}

/// Every chunk of a read, in order.
async fn chunks(bytes: Vec<u8>, path: &str) -> Result<Vec<Vec<u8>>, ArchiveError> {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
    let mut reader = index_over(&source).open_read(path, source, None, &Runtime::current())?;
    let mut out = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        out.push(chunk?);
    }
    Ok(out)
}

/// rar5 queues every byte it's given, so the pump feeds a new run only once the
/// decoder drained the last: by the first output it holds the first block plus
/// at most one feed, never the whole member.
#[test]
fn rar5_is_fed_a_block_at_a_time() {
    const FEED: usize = 1024;
    let bytes = fixture_bytes("cmdr5_two_blocks.rar");
    let big = entry(&bytes, "big_notes.txt");
    let packed = &bytes[packed_range(&big)];
    // The first block: a flags byte, a check byte, then its size in
    // `((flags >> 3) & 7) + 1` little-endian bytes.
    let size_len = usize::from((packed[0] >> 3) & 7) + 1;
    let body = packed[2..2 + size_len]
        .iter()
        .rev()
        .fold(0, |n, b| (n << 8) | usize::from(*b));
    let first_block = 2 + size_len + body;
    assert!(first_block + FEED < packed.len(), "the fixture holds two blocks");

    let codec = codec_for_run(&[big.method], BIG_NOTES_SIZE)
        .expect("a codec")
        .expect("compressed");
    let taken = Cell::new(0);
    let taken_at_first_output = Cell::new(None);
    let mut out = Vec::new();
    let mut read = |_member: usize, buf: &mut [u8]| {
        let at = taken.get();
        let n = (packed.len() - at).min(buf.len());
        buf[..n].copy_from_slice(&packed[at..at + n]);
        taken.set(at + n);
        Ok(n)
    };
    let mut unpacker = Unpacker::new(codec, vec![BIG_NOTES_SIZE], &[false], &mut read)
        .expect("a decoder")
        .with_feed_size(FEED);
    let mut emit = |chunk: Vec<u8>| {
        if taken_at_first_output.get().is_none() {
            taken_at_first_output.set(Some(taken.get()));
        }
        assert!(chunk.len() <= CHUNK_SIZE, "a chunk of {}", chunk.len());
        out.extend_from_slice(&chunk);
        Ok(true)
    };
    assert!(unpacker.next_member(&mut emit).expect("unpack"));
    let held = taken_at_first_output.get().expect("output");
    assert!(
        held <= first_block + FEED,
        "fed before the first output: {held}; the first block: {first_block}"
    );
    assert_eq!(sha256_hex(&out), BIG_NOTES_SHA256);
}

/// The decoder an entry of unknown size gets: over the 8 MB, two-block member
/// with its size ignored, `ceiling` bytes allowed.
fn unpack_unsized(ceiling: u64) -> Result<Vec<u8>, ArchiveError> {
    let bytes = fixture_bytes("cmdr5_two_blocks.rar");
    let big = entry(&bytes, "big_notes.txt");
    let packed = &bytes[packed_range(&big)];
    let codec = codec_for_run(&[big.method], u64::MAX)?.expect("compressed");
    let taken = Cell::new(0);
    let mut read = |_member: usize, buf: &mut [u8]| {
        let at = taken.get();
        let n = (packed.len() - at).min(buf.len());
        buf[..n].copy_from_slice(&packed[at..at + n]);
        taken.set(at + n);
        Ok(n)
    };
    let mut unpacker = Unpacker::of_unknown_size(codec, ceiling, false, &mut read)?;
    let mut out = Vec::new();
    unpacker.next_member(&mut |chunk| {
        assert!(chunk.len() <= CHUNK_SIZE, "a chunk of {}", chunk.len());
        out.extend_from_slice(&chunk);
        Ok(true)
    })?;
    Ok(out)
}

/// With no size to stop at, the decode runs to the stream's last block, across
/// blocks and with a short last chunk, and nothing more.
#[test]
fn an_entry_of_unknown_size_unpacks_to_its_last_block() {
    let out = unpack_unsized(BIG_NOTES_SIZE).expect("unpack");
    assert_eq!(out.len() as u64, BIG_NOTES_SIZE);
    assert_eq!(sha256_hex(&out), BIG_NOTES_SHA256);
}

/// Nothing but our ceiling bounds an unsized stream, so one that unpacks past it
/// refuses `TooLarge` rather than run on (a decompression bomb).
#[test]
fn an_entry_of_unknown_size_stops_at_the_ceiling() {
    let err = unpack_unsized(BIG_NOTES_SIZE - 1).expect_err("past the ceiling");
    assert!(matches!(err, ArchiveError::TooLarge(_)), "{err:?}");
}

/// The ceiling scales with the packed size, with a floor for small archives.
#[test]
fn the_unknown_size_ceiling_is_a_ratio_with_a_floor() {
    use super::super::format::rar_unknown_size_limit;
    assert_eq!(rar_unknown_size_limit(0), 4 << 30);
    assert_eq!(rar_unknown_size_limit(1 << 20), 4 << 30);
    assert_eq!(rar_unknown_size_limit(10 << 20), 20 << 30);
    assert_eq!(rar_unknown_size_limit(u64::MAX), u64::MAX);
}

/// rar3 decodes its input as it arrives, so where a feed ends changes nothing: LZ,
/// PPMd, a filter, and solid members, whose end marker is read from the last feed.
#[test]
fn rar3_unpacks_the_same_from_feeds_of_any_size() {
    for fixture in ["cmdr4_normal.rar", "cmdr4_ppmd.rar", "cmdr4_x86.rar", "cmdr4_solid.rar"] {
        let bytes = fixture_bytes(fixture);
        let (_, parsed) = super::parse_in(&BytesSource::new(bytes.clone()), "", &TimeZone::UTC, None).expect("parse");
        let files: Vec<&Entry> = parsed.entries().iter().filter(|e| e.kind == Kind::File).collect();
        for feed in [1, 7, 4096] {
            for run in files.chunk_by(|a, b| a.group_start == b.group_start) {
                let methods: Vec<_> = run.iter().map(|entry| entry.method).collect();
                let sizes: Vec<u64> = run.iter().map(|entry| entry.size.expect("a size")).collect();
                let Some(codec) = codec_for_run(&methods, sizes.iter().sum()).expect("a codec") else {
                    continue;
                };
                let mut packed: Vec<&[u8]> = run.iter().map(|entry| &bytes[packed_range(entry)]).collect();
                let mut read = |member: usize, buf: &mut [u8]| {
                    let (now, later) = packed[member].split_at(packed[member].len().min(buf.len()));
                    buf[..now.len()].copy_from_slice(now);
                    packed[member] = later;
                    Ok(now.len())
                };
                let mut unpacker = Unpacker::new(codec, sizes, &vec![false; run.len()], &mut read)
                    .expect("a decoder")
                    .with_feed_size(feed);
                for entry in run {
                    let mut out = Vec::new();
                    let mut emit = |chunk: Vec<u8>| {
                        out.extend_from_slice(&chunk);
                        Ok(true)
                    };
                    assert!(unpacker.next_member(&mut emit).expect("unpack"));
                    assert_eq!(
                        Some(crc32fast::hash(&out)),
                        entry.checksums.crc32,
                        "{fixture} {}, feeds of {feed}",
                        entry.name
                    );
                }
            }
        }
    }
}

/// A RAR 4 decoder needs a size (only RAR 5 writes entries without one).
#[test]
fn a_rar4_decoder_of_unknown_size_refuses() {
    let mut read = |_member: usize, _buf: &mut [u8]| Ok(0);
    let unpacker = Unpacker::of_unknown_size(super::decode::Codec::Rar3, 1 << 30, false, &mut read);
    assert!(matches!(unpacker, Err(ArchiveError::Unsupported(_))));
}

/// A big member streams in full chunks through `open_read`, and reads its packed
/// bytes once: no re-reads, nothing past its own data.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_big_compressed_member_streams_in_bounded_chunks_reading_its_data_once() {
    let bytes = fixture_bytes("cmdr5_two_blocks.rar");
    let big = entry(&bytes, "big_notes.txt");
    let recording = Arc::new(Recording::new(bytes));
    let source: Arc<dyn ArchiveByteSource> = Arc::clone(&recording) as Arc<dyn ArchiveByteSource>;
    let index = index_over(&source);
    recording.clear();
    let mut reader = index
        .open_read("big_notes.txt", source, None, &Runtime::current())
        .expect("open");
    let mut out = Vec::new();
    let mut sizes = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        let chunk = chunk.expect("chunk");
        sizes.push(chunk.len());
        out.extend_from_slice(&chunk);
    }
    assert_eq!(sha256_hex(&out), BIG_NOTES_SHA256);
    let (last, full) = sizes.split_last().expect("chunks");
    assert!(
        full.iter().all(|n| *n == CHUNK_SIZE) && *last <= CHUNK_SIZE,
        "{sizes:?}"
    );
    let read: u64 = recording.ranges().iter().map(|r| r.end - r.start).sum();
    assert_eq!(read, big.packed_size, "each packed byte read once");
    let data = packed_range(&big);
    assert!(
        recording
            .ranges()
            .iter()
            .all(|r| r.start >= data.start as u64 && r.end <= data.end as u64)
    );
}

/// A damaged compressed byte fails the read `Corrupt`, ❌ never success with wrong
/// bytes: in RAR 5, in RAR 4's LZ and PPMd, and late in a big member (after many
/// chunks went out, which is where the copy engine's cleanup takes over).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_compressed_byte_is_corrupt() {
    for (fixture, name, at_fraction) in [
        ("cmdr5_compressed.rar", "story.txt", 0.5),
        ("cmdr4_normal.rar", "story.txt", 0.5),
        ("cmdr4_ppmd.rar", "story.txt", 0.5),
        ("cmdr4_x86.rar", "test_program.bin", 0.5),
        ("cmdr5_x86.rar", "test_program.bin", 0.5),
        ("cmdr5_two_blocks.rar", "big_notes.txt", 0.99),
    ] {
        let mut bytes = fixture_bytes(fixture);
        let range = packed_range(&entry(&bytes, name));
        let at = range.start + ((range.len() as f64) * at_fraction) as usize;
        bytes[at] ^= 0x55;
        let result = chunks(bytes, name).await;
        assert!(matches!(result, Err(ArchiveError::Corrupt(_))), "{fixture}: {result:?}");
    }
}

/// A RAR 5 header asking for a window over the cap, on data that big, refuses
/// `TooLarge` at open, before a decoder exists (so before its window is
/// allocated) and before a packed byte is read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_over_cap_dictionary_refuses_before_allocating() {
    let mut file = File::stored("huge.bin", b"x");
    // Method 3, version 0, a 2 GiB dictionary (N = 14), claiming 3 GiB of data.
    file.compression = (3 << 7) | (14 << 10);
    file.unpacked = Some(3 << 30);
    let bytes = Builder::new().file(&file).end().build();
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
    let index = index_over(&source);
    let opened = index.open_read("huge.bin", source, None, &Runtime::current());
    assert!(matches!(opened, Err(ArchiveError::TooLarge(_))), "{:?}", opened.err());
}

/// Two compressed entries decode side by side, each with its own decoder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_compressed_entries_read_concurrently() {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(fixture_bytes("cmdr5_compressed.rar")));
    let index = index_over(&source);
    let runtime = Runtime::current();
    let mut story = index
        .open_read("story.txt", Arc::clone(&source), None, &runtime)
        .expect("story");
    let mut notes = index
        .open_read("notes.txt", Arc::clone(&source), None, &runtime)
        .expect("notes");
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let (mut a_done, mut b_done) = (false, false);
    while !(a_done && b_done) {
        if !a_done {
            match story.next_chunk().await {
                Some(chunk) => a.extend_from_slice(&chunk.expect("story chunk")),
                None => a_done = true,
            }
        }
        if !b_done {
            match notes.next_chunk().await {
                Some(chunk) => b.extend_from_slice(&chunk.expect("notes chunk")),
                None => b_done = true,
            }
        }
    }
    assert_eq!(sha256_hex(&a), STORY_SHA256);
    assert_eq!(sha256_hex(&b), NOTES_SHA256);
}

/// A one-pass copy of one compressed file decodes that file only: the other
/// entry's packed bytes are never read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_one_pass_copy_reads_only_the_wanted_members_data() {
    let bytes = fixture_bytes("cmdr5_compressed.rar");
    let story = packed_range(&entry(&bytes, "story.txt"));
    let recording = Arc::new(Recording::new(bytes));
    let source: Arc<dyn ArchiveByteSource> = Arc::clone(&recording) as Arc<dyn ArchiveByteSource>;
    let index = index_over(&source);
    recording.clear();
    let mut extract = index.open_subtree_extract("notes.txt", source, None, &Runtime::current());
    let member = extract.next_member().await.expect("member").expect("one");
    assert_eq!(member.inner_path, "notes.txt");
    let mut out = Vec::new();
    while let Some(chunk) = extract.next_chunk().await.expect("chunk") {
        out.extend_from_slice(&chunk);
    }
    assert_eq!(sha256_hex(&out), NOTES_SHA256);
    assert!(extract.next_member().await.expect("end").is_none());
    let ranges = recording.ranges();
    assert!(!ranges.is_empty());
    assert!(
        ranges
            .iter()
            .all(|r| r.end <= story.start as u64 || r.start >= story.end as u64),
        "story.txt's data stayed unread: {ranges:?}"
    );
}

/// A byte source that records every range read through it.
pub(super) struct Recording {
    bytes: Vec<u8>,
    ranges: Mutex<Vec<Range<u64>>>,
}

impl Recording {
    pub(super) fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            ranges: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn clear(&self) {
        self.ranges.lock().expect("lock").clear();
    }

    pub(super) fn ranges(&self) -> Vec<Range<u64>> {
        self.ranges.lock().expect("lock").clone()
    }
}

impl ArchiveByteSource for Recording {
    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let start = (offset as usize).min(self.bytes.len());
        let n = (self.bytes.len() - start).min(buf.len());
        buf[..n].copy_from_slice(&self.bytes[start..start + n]);
        self.ranges.lock().expect("lock").push(offset..offset + n as u64);
        Ok(n)
    }
}
