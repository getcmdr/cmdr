//! A single compressed file browses as a one-file folder and reads back whole,
//! against what the real CLIs write.

use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;

use super::super::{ArchiveFormat, ArchiveIndex, BytesSource, SubtreeExtractReader};
use super::*;
use crate::read::reader::CHUNK_SIZE;
use crate::test_fixtures::{COMPRESSED_NOTES, COMPRESSED_TAIL, compressed_fixture};

/// The outer file's date in these tests, distinct from gzip's recorded MTIME.
const OUTER_MODIFIED: i64 = 1_700_000_000;

/// gzip's MTIME in `notes.txt.gz`: 2026-01-02 03:04:05 CET, as `touch -t` set it.
const GZIP_RECORDED_MTIME: i64 = 0x6957_2795;

fn index_named(outer_name: &str, bytes: &[u8]) -> (ArchiveIndex, Arc<dyn ArchiveByteSource>) {
    let format = super::super::format_for_name(outer_name).expect("a compressed suffix");
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes.to_vec()));
    let index =
        ArchiveIndex::parse_named(Arc::clone(&source), format, None, outer_name, Some(OUTER_MODIFIED)).expect("parses");
    (index, source)
}

/// The one entry the folder lists.
fn only_entry(index: &ArchiveIndex) -> super::super::ArchiveNode {
    let listing = index.list("").expect("the root lists");
    assert_eq!(
        listing.len(),
        1,
        "a compressed file holds exactly one file: {listing:?}"
    );
    listing.into_iter().next().expect("one entry")
}

async fn read_whole(index: &ArchiveIndex, inner: &str, source: Arc<dyn ArchiveByteSource>) -> Vec<u8> {
    let mut reader = index
        .open_read(inner, source, None, &Runtime::current())
        .expect("opens");
    let mut out = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        out.extend_from_slice(&chunk.expect("decodes"));
    }
    out
}

async fn drain_subtree(reader: &mut SubtreeExtractReader) -> HashMap<String, (u64, Vec<u8>)> {
    let mut got = HashMap::new();
    while let Some(member) = reader.next_member().await.expect("next_member") {
        let mut data = Vec::new();
        while let Some(chunk) = reader.next_chunk().await.expect("next_chunk") {
            data.extend_from_slice(&chunk);
        }
        got.insert(member.inner_path, (member.size, data));
    }
    got
}

#[tokio::test]
async fn every_format_lists_one_file_and_reads_it_back() {
    for name in [
        "notes.txt.gz",
        "notes.txt.bz2",
        "notes.txt.xz",
        "notes.txt.zst",
        "notes.txt.lz4",
        "notes.txt.br",
        "notes.txt.Z",
    ] {
        let (index, source) = index_named(name, compressed_fixture(name));
        let entry = only_entry(&index);
        assert_eq!(entry.name, "notes.txt", "{name}");
        assert!(!entry.is_dir && !entry.is_symlink && !entry.encrypted, "{name}");
        assert_eq!(
            entry.compressed_size,
            Some(compressed_fixture(name).len() as u64),
            "{name}"
        );
        assert_eq!(
            read_whole(&index, "notes.txt", source).await,
            COMPRESSED_NOTES,
            "{name}"
        );
    }
}

#[test]
fn gzip_names_the_file_from_its_header_even_when_the_outer_name_differs() {
    // `notes.txt.gz` renamed: gzip's FNAME still says `notes.txt`, which is what
    // 7-Zip shows and `gunzip -N` restores.
    let (index, _) = index_named("renamed.dat.gz", compressed_fixture("notes.txt.gz"));
    assert_eq!(only_entry(&index).name, "notes.txt");
}

#[test]
fn a_nameless_gzip_and_every_other_format_take_the_outer_name_minus_its_suffix() {
    let (index, _) = index_named("Quarterly Report.csv.gz", compressed_fixture("nameless.gz"));
    assert_eq!(only_entry(&index).name, "Quarterly Report.csv");
    let (index, _) = index_named("dump.sql.bz2", compressed_fixture("notes.txt.bz2"));
    assert_eq!(only_entry(&index).name, "dump.sql");
    let (index, _) = index_named("ARCHIVE.Z", compressed_fixture("notes.txt.Z"));
    assert_eq!(only_entry(&index).name, "ARCHIVE");
}

#[test]
fn a_gzip_name_that_isnt_one_clean_component_falls_back_to_the_outer_name() {
    for hostile in ["../escape.txt", "dir/inner.txt", "..", "a\\b.txt", ""] {
        let mut gz = flate2::GzBuilder::new()
            .filename(hostile)
            .write(Vec::new(), flate2::Compression::default());
        gz.write_all(b"payload").expect("write");
        let bytes = gz.finish().expect("finish");
        let (index, _) = index_named("safe.txt.gz", &bytes);
        let entry = only_entry(&index);
        assert_eq!(entry.name, "safe.txt", "FNAME {hostile:?}");
        assert_eq!(entry.path, "safe.txt", "FNAME {hostile:?}");
        assert_eq!(
            index.unlisted_files(),
            0,
            "FNAME {hostile:?}: the file shows, under another name"
        );
    }
}

#[test]
fn gzip_dates_the_file_from_its_header_and_the_rest_from_the_outer_file() {
    let (index, _) = index_named("notes.txt.gz", compressed_fixture("notes.txt.gz"));
    assert_eq!(only_entry(&index).modified, Some(GZIP_RECORDED_MTIME));
    // `gzip -n` records MTIME 0, which means "none".
    let (index, _) = index_named("nameless.gz", compressed_fixture("nameless.gz"));
    assert_eq!(only_entry(&index).modified, Some(OUTER_MODIFIED));
    let (index, _) = index_named("notes.txt.xz", compressed_fixture("notes.txt.xz"));
    assert_eq!(only_entry(&index).modified, Some(OUTER_MODIFIED));
    // No format records a mode.
    assert_eq!(only_entry(&index).mode, None);
}

#[test]
fn only_a_recorded_size_is_listed() {
    let cases: [(&str, &str, Option<u64>); 9] = [
        // xz's index is exact for the whole file, every stream summed.
        ("notes.txt.xz", "notes.txt.xz", Some(COMPRESSED_NOTES.len() as u64)),
        (
            "two-streams.txt.xz",
            "two-streams.txt.xz",
            Some((COMPRESSED_NOTES.len() + COMPRESSED_TAIL.len()) as u64),
        ),
        // zstd and LZ4 headers record the first frame's, when they record one.
        ("notes.txt.zst", "notes.txt.zst", Some(COMPRESSED_NOTES.len() as u64)),
        ("no-size.zst", "no-size.zst", None),
        ("sized.lz4", "sized.lz4", Some(COMPRESSED_NOTES.len() as u64)),
        ("notes.txt.lz4", "notes.txt.lz4", None),
        // gzip's ISIZE isn't trusted (mod 2^32, last member only); the rest
        // record nothing.
        ("notes.txt.gz", "notes.txt.gz", None),
        ("notes.txt.bz2", "notes.txt.bz2", None),
        ("notes.txt.br", "notes.txt.br", None),
    ];
    for (outer, fixture, size) in cases {
        let (index, _) = index_named(outer, compressed_fixture(fixture));
        assert_eq!(only_entry(&index).size, size, "{outer}");
    }
}

#[tokio::test]
async fn only_an_exact_size_is_declared_as_the_read_length() {
    // xz's size is exact, so the copy engine may hold the stream to it. A zstd
    // header's is the first frame's only: a concatenation decodes to more, so the
    // read declares no length and runs to the stream's end.
    let (index, source) = index_named("notes.txt.xz", compressed_fixture("notes.txt.xz"));
    let reader = index
        .open_read("notes.txt", source, None, &Runtime::current())
        .expect("opens");
    assert_eq!(reader.total_size(), Some(COMPRESSED_NOTES.len() as u64));

    let (index, source) = index_named("two-frames.txt.zst", compressed_fixture("two-frames.txt.zst"));
    assert_eq!(only_entry(&index).size, Some(COMPRESSED_NOTES.len() as u64));
    let reader = index
        .open_read("two-frames.txt", Arc::clone(&source), None, &Runtime::current())
        .expect("opens");
    assert_eq!(reader.total_size(), None);
    let whole = [COMPRESSED_NOTES, COMPRESSED_TAIL].concat();
    assert_eq!(read_whole(&index, "two-frames.txt", source).await, whole);
}

#[tokio::test]
async fn the_one_file_has_no_one_pass_producer() {
    // One member, so its per-entry read is already the single decode: the copy
    // engine never routes here, and the extractor yields nothing if asked.
    let (index, source) = index_named("notes.txt.xz", compressed_fixture("notes.txt.xz"));
    let mut reader = index.open_subtree_extract("", source, None, &Runtime::current());
    assert!(drain_subtree(&mut reader).await.is_empty());
    // A one-pass member's length is declared up front, so a file of unknown
    // length refuses typed before any producer would run.
    let (index, source) = index_named("notes.txt.gz", compressed_fixture("notes.txt.gz"));
    let mut reader = index.open_subtree_extract("", source, None, &Runtime::current());
    assert!(matches!(reader.next_member().await, Err(ArchiveError::Unsupported(_))));
}

#[tokio::test]
async fn a_read_of_unknown_length_reports_how_far_it_is_through_the_compressed_bytes() {
    for (name, inner, expected) in [
        ("notes.txt.gz", "notes.txt", COMPRESSED_NOTES.to_vec()),
        ("notes.txt.br", "notes.txt", COMPRESSED_NOTES.to_vec()),
        (
            "two-frames.txt.zst",
            "two-frames.txt",
            [COMPRESSED_NOTES, COMPRESSED_TAIL].concat(),
        ),
    ] {
        let bytes = compressed_fixture(name);
        let (index, source) = index_named(name, bytes);
        let mut reader = index
            .open_read(inner, source, None, &Runtime::current())
            .expect("opens");
        assert_eq!(reader.total_size(), None, "{name}: one decode, no measured length");
        let total = bytes.len() as u64;
        let mut last = reader.stored_progress().expect("a stored total to base progress on");
        assert_eq!(last.total, total, "{name}");
        let mut out = Vec::new();
        while let Some(chunk) = reader.next_chunk().await {
            out.extend_from_slice(&chunk.expect("decodes"));
            let now = reader.stored_progress().expect("still reported");
            assert!(
                now.read >= last.read && now.read <= total,
                "{name}: {last:?} then {now:?}"
            );
            last = now;
        }
        assert_eq!(out, expected, "{name}");
        assert_eq!(
            reader.stored_progress().map(|p| p.read),
            Some(total),
            "{name}: done means all of it"
        );
    }
}

#[tokio::test]
async fn a_read_of_known_length_reports_no_stored_progress() {
    let (index, source) = index_named("notes.txt.xz", compressed_fixture("notes.txt.xz"));
    let reader = index
        .open_read("notes.txt", source, None, &Runtime::current())
        .expect("opens");
    assert_eq!(reader.total_size(), Some(COMPRESSED_NOTES.len() as u64));
    assert_eq!(reader.stored_progress(), None);
}

#[test]
fn only_a_file_without_an_exact_size_counts_as_unknown_length() {
    for (name, unknown) in [
        ("notes.txt.gz", 1),
        ("notes.txt.bz2", 1),
        ("notes.txt.br", 1),
        ("notes.txt.Z", 1),
        // A first frame's size is listed, never promised: still unknown.
        ("notes.txt.zst", 1),
        ("notes.txt.xz", 0),
    ] {
        let (index, _) = index_named(name, compressed_fixture(name));
        let inner = only_entry(&index).name;
        assert_eq!(index.unknown_length_files(""), unknown, "{name}: the folder");
        assert_eq!(index.unknown_length_files(&inner), unknown, "{name}: the file");
        assert_eq!(index.unknown_length_files("other.txt"), 0, "{name}: not a file in it");
    }
}

#[tokio::test]
async fn a_large_file_streams_in_bounded_chunks() {
    // A decompression bomb in miniature: 8 MiB of zeros is a few KiB of gzip. It
    // must reach the consumer in bounded chunks, never as one buffer.
    let plain = vec![0u8; 8 * 1024 * 1024];
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gz.write_all(&plain).expect("write");
    let bytes = gz.finish().expect("finish");
    assert!(bytes.len() < 64 * 1024);
    let (index, source) = index_named("zeros.bin.gz", &bytes);
    let mut reader = index
        .open_read("zeros.bin", source, None, &Runtime::current())
        .expect("opens");
    let mut total = 0usize;
    while let Some(chunk) = reader.next_chunk().await {
        let chunk = chunk.expect("decodes");
        assert!(chunk.len() <= CHUNK_SIZE);
        total += chunk.len();
    }
    assert_eq!(total, plain.len());
}

#[tokio::test]
async fn a_corrupt_stream_reads_as_an_error_not_a_short_file() {
    let mut bytes = compressed_fixture("notes.txt.bz2").to_vec();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0xff;
    let (index, source) = index_named("notes.txt.bz2", &bytes);
    let mut reader = index
        .open_read("notes.txt", source, None, &Runtime::current())
        .expect("opens");
    let mut failed = false;
    while let Some(chunk) = reader.next_chunk().await {
        if chunk.is_err() {
            failed = true;
            break;
        }
    }
    assert!(failed, "a corrupt bzip2 stream must surface an error");
}

#[tokio::test]
async fn a_path_other_than_the_one_file_is_not_found() {
    let (index, source) = index_named("notes.txt.gz", compressed_fixture("notes.txt.gz"));
    assert!(matches!(
        index.open_read("other.txt", source, None, &Runtime::current()),
        Err(ArchiveError::NotFound(_))
    ));
    assert!(index.list("notes.txt").is_none());
}

#[test]
fn a_gzip_with_a_broken_header_is_corrupt() {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(vec![0x1f, 0x8b, 0x08]));
    let parsed = ArchiveIndex::parse_named(
        source,
        ArchiveFormat::Compressed(Compression::Gzip),
        None,
        "short.gz",
        None,
    );
    assert!(matches!(parsed, Err(ArchiveError::Corrupt(_))), "{parsed:?}");
}

#[test]
fn the_header_size_readers_follow_the_format_specs() {
    // zstd: single-segment, one-byte content size.
    assert_eq!(zstd_frame_content_size(&[0x28, 0xb5, 0x2f, 0xfd, 0x20, 42]), Some(42));
    // zstd: window byte, then a two-byte size offset by 256.
    assert_eq!(
        zstd_frame_content_size(&[0x28, 0xb5, 0x2f, 0xfd, 0x40, 0x00, 1, 0]),
        Some(257)
    );
    // zstd: no size recorded, or a header cut short.
    assert_eq!(zstd_frame_content_size(&[0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x00]), None);
    assert_eq!(zstd_frame_content_size(&[0x28, 0xb5, 0x2f, 0xfd, 0xc0, 0x00, 1]), None);
    // LZ4: version 01 with the content-size flag, then BD, then eight bytes.
    let mut lz4 = vec![0x04, 0x22, 0x4d, 0x18, 0x48, 0x40];
    lz4.extend_from_slice(&1234u64.to_le_bytes());
    assert_eq!(lz4_frame_content_size(&lz4), Some(1234));
    lz4[4] = 0x40;
    assert_eq!(lz4_frame_content_size(&lz4), None);
}
