//! A cabinet through the `Volume` trait, on a local parent and on a remote one:
//! browsing, the F3 read stream, the copy read's exact length, the copy scan,
//! and the one-pass extract a sequential archive's copy goes through.

use std::sync::Arc;

use super::*;
use crate::test_fixtures::{
    CAB_FILE1, CAB_FILE2, CAB_GCAB_README, CabFixtureFile, CabFixtureFolder, CabFixtureMethod, CabFixtureOptions,
    cab_archive, cab_fixture, cab_gcab_lines,
};
use crate::testing::at;
use cmdr_fs::app_path;
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::{InMemoryVolume, StreamLength, Volume, VolumeError, VolumeReadStream};

fn local_volume(name: &str, bytes: &[u8]) -> (AppTestDir, ArchiveVolume) {
    let dir = AppTestDir::new("archive-cab");
    std::fs::write(dir.native().join(name), bytes).expect("write the fixture");
    let parent = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let format = crate::format_for_name(name).expect("a cabinet suffix");
    let volume = ArchiveVolume::new_at(parent, at(dir.app_path(), name), format, VolumeHost::detached());
    (dir, volume)
}

async fn remote_volume(name: &str, bytes: &[u8]) -> (Arc<InMemoryVolume>, ArchiveVolume) {
    let parent = Arc::new(InMemoryVolume::new("remote"));
    let path = at(app_path!("/remote"), name);
    parent.create_file(&path, bytes).await.expect("load the fixture");
    let format = crate::format_for_name(name).expect("a cabinet suffix");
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

async fn listed(volume: &ArchiveVolume, inner: &str) -> Vec<String> {
    volume
        .list_directory(&at(volume.root(), inner), None)
        .await
        .expect("lists")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect()
}

#[tokio::test]
async fn a_cabinet_browses_views_copies_and_extracts_on_a_local_parent() {
    let (_dir, volume) = local_volume("sample.cab", cab_fixture("3"));
    assert_eq!(listed(&volume, "").await, ["dir1", "dir2", "empty", "zero"]);
    let file1 = at(volume.root(), "dir1/file1");
    assert!(
        volume.extraction_is_sequential(&file1),
        "a cabinet's files share their folder's stream"
    );
    let meta = volume.get_metadata(&file1).await.expect("metadata");
    assert_eq!(meta.size, Some(CAB_FILE1.len() as u64));

    let mut view = volume.open_read_stream(&file1).await.expect("opens");
    assert_eq!(view.total_size(), StreamLength::Known(CAB_FILE1.len() as u64));
    assert_eq!(drain(view.as_mut()).await, CAB_FILE1);

    let mut copy = volume
        .open_read_stream_for_copy(
            &at(volume.root(), "dir2/file2"),
            None,
            cmdr_fs::metadata::MetadataAsk::default(),
        )
        .await
        .expect("opens");
    assert_eq!(copy.total_size(), StreamLength::Known(CAB_FILE2.len() as u64));
    assert_eq!(drain(copy.as_mut()).await, CAB_FILE2);

    let scan = volume.scan_for_copy(&at(volume.root(), "")).await.expect("scans");
    assert_eq!(scan.file_count, 4);
    assert_eq!(scan.total_bytes, (33_000 + CAB_FILE1.len() + CAB_FILE2.len()) as u64);

    let mut extract = volume
        .open_sequential_extract(&[at(volume.root(), "")])
        .await
        .expect("opens the extract");
    let mut landed = Vec::new();
    while let Some(file) = extract.next_file().await.expect("next_file") {
        let mut stream = extract.current_stream();
        landed.push((file.source_path, drain(stream.as_mut()).await.len()));
    }
    // In the folder's stream order: `empty`, `zero`, then the two files.
    assert_eq!(
        landed,
        [
            (at(volume.root(), "empty"), 0),
            (at(volume.root(), "zero"), 33_000),
            (at(volume.root(), "dir1/file1"), CAB_FILE1.len()),
            (at(volume.root(), "dir2/file2"), CAB_FILE2.len()),
        ]
    );
}

#[tokio::test]
async fn every_compression_browses_and_reads_through_a_remote_parent() {
    let (parent, volume) = remote_volume("remote.cab", cab_fixture("gcab-mszip")).await;
    assert_eq!(listed(&volume, "").await, ["data", "docs", "café.txt", "empty"]);
    let mut stream = volume
        .open_read_stream(&at(volume.root(), "data/lines.txt"))
        .await
        .expect("opens");
    assert_eq!(drain(stream.as_mut()).await, cab_gcab_lines());
    let mut stream = volume
        .open_read_stream(&at(volume.root(), "docs/readme.txt"))
        .await
        .expect("opens");
    assert_eq!(drain(stream.as_mut()).await, CAB_GCAB_README);
    assert!(!parent.read_range_log().is_empty(), "read past the parent");

    for fixture in ["1", "3"] {
        let (_parent, volume) = remote_volume("remote.cab", cab_fixture(fixture)).await;
        let mut stream = volume
            .open_read_stream(&at(volume.root(), "dir2/file2"))
            .await
            .expect("opens");
        assert_eq!(drain(stream.as_mut()).await, CAB_FILE2, "{fixture}");
    }
}

#[tokio::test]
async fn a_file_continued_in_another_cabinet_lists_but_reads_as_not_supported() {
    let (_dir, volume) = local_volume("part1.cab", cab_fixture("multi.p1"));
    assert_eq!(listed(&volume, "").await, ["ones"]);
    let read = volume.open_read_stream(&at(volume.root(), "ones")).await;
    assert!(matches!(read, Err(VolumeError::NotSupported)), "{:?}", read.err());
}

#[tokio::test]
async fn a_remote_cabinets_directory_is_one_ranged_read() {
    let files: Vec<CabFixtureFile<'_>> = (0..50).map(|_| CabFixtureFile::new("same.txt", b"x")).collect();
    let bytes = cab_archive(
        &[CabFixtureFolder {
            method: CabFixtureMethod::Stored,
            files,
        }],
        &CabFixtureOptions::default(),
    );
    let (parent, volume) = remote_volume("many.cab", &bytes).await;
    assert_eq!(listed(&volume, "").await, ["same.txt"]);
    assert_eq!(parent.read_range_log().len(), 1, "{:?}", parent.read_range_log());
}
