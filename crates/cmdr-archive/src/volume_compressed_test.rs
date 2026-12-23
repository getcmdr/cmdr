//! A single compressed file (`notes.txt.gz`) through the `Volume` trait, on a
//! local parent and on a remote one: browsing, the F3 read stream, the copy
//! scan, and the copy's read of unknown length.

use std::sync::Arc;

use super::*;
use crate::test_fixtures::{COMPRESSED_NOTES, COMPRESSED_TAIL, compressed_fixture};
use crate::testing::at;
use cmdr_fs::app_path;
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::{InMemoryVolume, StreamLength, Volume, VolumeReadStream};

/// `fixture` written as `outer_name` in a scratch dir, and a volume over it on a
/// local parent. The dir is returned so it outlives the volume.
fn local_volume(outer_name: &str, fixture: &str) -> (AppTestDir, ArchiveVolume) {
    let dir = AppTestDir::new("archive-compressed");
    std::fs::write(dir.native().join(outer_name), compressed_fixture(fixture)).expect("write the fixture");
    let format = crate::format_for_name(outer_name).expect("a compressed suffix");
    let parent = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let volume = ArchiveVolume::new_at(parent, at(dir.app_path(), outer_name), format, VolumeHost::detached());
    (dir, volume)
}

/// The same, but the bytes live on a remote parent (no local FS access), so
/// every read goes through the parent's `read_range`.
async fn remote_volume(outer_name: &str, fixture: &str) -> (Arc<InMemoryVolume>, ArchiveVolume) {
    let parent = Arc::new(InMemoryVolume::new("remote"));
    let path = at(app_path!("/remote"), outer_name);
    parent
        .create_file(&path, compressed_fixture(fixture))
        .await
        .expect("load the fixture into the parent");
    let format = crate::format_for_name(outer_name).expect("a compressed suffix");
    let volume = ArchiveVolume::new_at(
        Arc::clone(&parent) as Arc<dyn Volume>,
        path,
        format,
        VolumeHost::detached(),
    );
    (parent, volume)
}

async fn drain(stream: &mut dyn VolumeReadStream) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect("decodes"));
    }
    out
}

#[tokio::test]
async fn a_gz_lists_its_one_file_with_an_unknown_size_and_views_it_to_the_end() {
    let (_dir, volume) = local_volume("notes.txt.gz", "notes.txt.gz");
    let listing = volume
        .list_directory(&at(volume.root(), ""), None)
        .await
        .expect("lists");
    assert_eq!(listing.len(), 1);
    let entry = &listing[0];
    assert_eq!(entry.name, "notes.txt");
    assert!(!entry.is_directory);
    // gzip records no trustworthy size, so the listing says it doesn't know.
    assert_eq!(entry.size, None);
    // One file: its per-entry read is already the single decode, so a copy of
    // the folder takes the per-file pipe like a copy of the file.
    assert!(!volume.extraction_is_sequential(&at(volume.root(), "")));

    // F3 streams at once, with no length to promise.
    let mut stream = volume
        .open_read_stream(&at(volume.root(), "notes.txt"))
        .await
        .expect("opens");
    assert_eq!(stream.total_size(), StreamLength::Unknown);
    assert_eq!(drain(stream.as_mut()).await, COMPRESSED_NOTES);
}

#[tokio::test]
async fn a_copy_of_a_gz_file_reads_once_with_no_length_and_reports_its_compressed_progress() {
    // gzip records no trustworthy size, so a copy's read declares none and the
    // engine runs it to its end in one decode; its progress comes from how far
    // the decode is through the compressed file, whose size IS known.
    let (_dir, volume) = local_volume("both.txt.gz", "two-members.txt.gz");
    let whole = [COMPRESSED_NOTES, COMPRESSED_TAIL].concat();
    let mut stream = volume
        .open_read_stream_for_copy(
            &at(volume.root(), "notes.txt"),
            None,
            cmdr_fs::metadata::MetadataAsk::default(),
        )
        .await
        .expect("opens");
    assert_eq!(stream.total_size(), StreamLength::Unknown);
    let compressed = compressed_fixture("two-members.txt.gz").len() as u64;
    assert_eq!(stream.stored_progress().map(|p| p.total), Some(compressed));
    assert_eq!(drain(stream.as_mut()).await, whole);
    assert_eq!(stream.stored_progress().map(|p| p.read), Some(compressed));
}

#[tokio::test]
async fn only_the_file_of_unknown_size_counts_as_one() {
    let (_gz_dir, gz) = local_volume("notes.txt.gz", "notes.txt.gz");
    assert_eq!(gz.unknown_length_files(&at(gz.root(), "")).await, 1);
    assert_eq!(gz.unknown_length_files(&at(gz.root(), "notes.txt")).await, 1);
    let (_xz_dir, xz) = local_volume("notes.txt.xz", "notes.txt.xz");
    assert_eq!(xz.unknown_length_files(&at(xz.root(), "notes.txt")).await, 0);
}

#[tokio::test]
async fn an_xz_declares_its_exact_size_as_the_stream_length() {
    let (_dir, volume) = local_volume("notes.txt.xz", "notes.txt.xz");
    let meta = volume
        .get_metadata(&at(volume.root(), "notes.txt"))
        .await
        .expect("metadata");
    assert_eq!(meta.size, Some(COMPRESSED_NOTES.len() as u64));
    let mut stream = volume
        .open_read_stream(&at(volume.root(), "notes.txt"))
        .await
        .expect("opens");
    assert_eq!(stream.total_size(), StreamLength::Known(COMPRESSED_NOTES.len() as u64));
    assert_eq!(drain(stream.as_mut()).await, COMPRESSED_NOTES);
}

#[tokio::test]
async fn the_copy_scan_counts_the_one_file() {
    let (_dir, volume) = local_volume("both.txt.gz", "two-members.txt.gz");
    let scan = volume.scan_for_copy(&at(volume.root(), "")).await.expect("scans");
    assert_eq!(scan.file_count, 1);
    assert_eq!(scan.dir_count, 1, "the archive's own folder");
    // Its size is unknown, and the scan's byte total doesn't pretend otherwise
    // with a guess: the copy learns it's unknown from `unknown_length_files`.
    assert_eq!(scan.total_bytes, 0);
}

#[tokio::test]
async fn every_format_browses_and_reads_through_a_remote_parent() {
    for name in [
        "notes.txt.gz",
        "notes.txt.bz2",
        "notes.txt.xz",
        "notes.txt.zst",
        "notes.txt.lz4",
        "notes.txt.br",
        "notes.txt.Z",
    ] {
        let (parent, volume) = remote_volume(name, name).await;
        let listing = volume
            .list_directory(&at(volume.root(), ""), None)
            .await
            .expect("lists");
        assert_eq!(
            listing.iter().map(|e| e.name.wire().into_owned()).collect::<Vec<_>>(),
            ["notes.txt"],
            "{name}"
        );
        let mut stream = volume
            .open_read_stream(&at(volume.root(), "notes.txt"))
            .await
            .expect("opens");
        assert_eq!(drain(stream.as_mut()).await, COMPRESSED_NOTES, "{name}");
        assert!(!parent.read_range_log().is_empty(), "{name} read past the parent");
    }
}

#[tokio::test]
async fn a_remote_gz_takes_its_name_from_the_outer_file_when_gzip_records_none() {
    let (_parent, volume) = remote_volume("Quarterly Report.csv.gz", "nameless.gz").await;
    let listing = volume
        .list_directory(&at(volume.root(), ""), None)
        .await
        .expect("lists");
    assert_eq!(listing[0].name, "Quarterly Report.csv");
}

#[tokio::test]
async fn a_mislabeled_file_reads_as_an_error_never_an_empty_file() {
    let dir = AppTestDir::new("archive-compressed");
    std::fs::write(dir.native().join("fake.txt.zst"), b"plain text, not zstd").expect("write");
    let parent = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let volume = ArchiveVolume::new_at(
        parent,
        at(dir.app_path(), "fake.txt.zst"),
        ArchiveFormat::Compressed(cmdr_fs::archive_format::Compression::Zstd),
        VolumeHost::detached(),
    );
    // zstd's header is read at open, so a non-zstd file fails the read typed
    // (never a panic, never an empty "success").
    let listing = volume
        .list_directory(&at(volume.root(), ""), None)
        .await
        .expect("lists");
    let opened = volume
        .open_read_stream(&at(volume.root(), &listing[0].name.wire()))
        .await;
    let failed = match opened {
        Err(_) => true,
        Ok(mut stream) => {
            let mut failed = false;
            while let Some(chunk) = stream.next_chunk().await {
                failed |= chunk.is_err();
            }
            failed
        }
    };
    assert!(failed, "a file that isn't zstd must not read as an empty success");
}
