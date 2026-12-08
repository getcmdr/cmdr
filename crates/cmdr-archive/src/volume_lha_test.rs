//! An LZH through the `Volume` trait, on a local parent and on a remote one:
//! browsing, the F3 read stream, the copy read's exact length, and the copy
//! scan. An LZH is random-access, so a copy reads member by member (no one-pass
//! extract).

use std::sync::Arc;

use super::*;
use crate::test_fixtures::{LHA_FILE1, LHA_FILE2, LhaFixtureMember, lha_archive, lha_fixture};
use crate::testing::at;
use cmdr_fs::app_path;
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::{InMemoryVolume, StreamLength, Volume, VolumeReadStream};

fn local_volume(name: &str, bytes: &[u8]) -> (AppTestDir, ArchiveVolume) {
    let dir = AppTestDir::new("archive-lha");
    std::fs::write(dir.native().join(name), bytes).expect("write the fixture");
    let parent = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let format = crate::format_for_name(name).expect("an LZH suffix");
    let volume = ArchiveVolume::new_at(parent, at(dir.app_path(), name), format, VolumeHost::detached());
    (dir, volume)
}

async fn remote_volume(name: &str, bytes: &[u8]) -> (Arc<InMemoryVolume>, ArchiveVolume) {
    let parent = Arc::new(InMemoryVolume::new("remote"));
    let path = at(app_path!("/remote"), name);
    parent.create_file(&path, bytes).await.expect("load the fixture");
    let format = crate::format_for_name(name).expect("an LZH suffix");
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
async fn an_lzh_browses_views_and_copies_on_a_local_parent() {
    let (_dir, volume) = local_volume("sample.lzh", lha_fixture("header2"));
    assert_eq!(listed(&volume, "").await, ["dir", "dir2", "file1", "file2"]);
    let file1 = at(volume.root(), "file1");
    assert!(
        !volume.extraction_is_sequential(&file1),
        "an LZH member reads on its own"
    );
    let meta = volume.get_metadata(&file1).await.expect("metadata");
    assert_eq!(meta.size, Some(LHA_FILE1.len() as u64));

    let mut view = volume.open_read_stream(&file1).await.expect("opens");
    assert_eq!(view.total_size(), StreamLength::Known(LHA_FILE1.len() as u64));
    assert_eq!(drain(view.as_mut()).await, LHA_FILE1);

    let mut copy = volume
        .open_read_stream_for_copy(
            &at(volume.root(), "file2"),
            None,
            cmdr_fs::metadata::MetadataAsk::default(),
        )
        .await
        .expect("opens");
    assert_eq!(copy.total_size(), StreamLength::Known(LHA_FILE2.len() as u64));
    assert_eq!(drain(copy.as_mut()).await, LHA_FILE2);

    let scan = volume.scan_for_copy(&at(volume.root(), "")).await.expect("scans");
    // Two files and two links; `dir` and `dir2` are folders.
    assert_eq!(scan.file_count, 4);
    assert_eq!(scan.total_bytes, (LHA_FILE1.len() + LHA_FILE2.len()) as u64);
}

#[tokio::test]
async fn every_level_browses_and_reads_through_a_remote_parent() {
    let big: Vec<u8> = (0..200_000u32).flat_map(|n| (n % 251).to_le_bytes()).collect();
    for level in 0..=3 {
        let bytes = lha_archive(
            level,
            &[
                LhaFixtureMember::file("docs/big.bin", &big, "-lh5-"),
                LhaFixtureMember::file("top.txt", b"top", "-lh0-"),
            ],
        );
        let (parent, volume) = remote_volume("remote.lha", &bytes).await;
        assert_eq!(listed(&volume, "").await, ["docs", "top.txt"], "level {level}");
        assert_eq!(listed(&volume, "docs").await, ["big.bin"], "level {level}");
        let mut stream = volume
            .open_read_stream(&at(volume.root(), "docs/big.bin"))
            .await
            .expect("opens");
        assert_eq!(drain(stream.as_mut()).await, big, "level {level}");
        assert!(
            !parent.read_range_log().is_empty(),
            "level {level} read past the parent"
        );
    }
}
