//! F5 out of a single compressed file (`notes.txt.gz` browsed as a folder
//! holding `notes.txt`), through `copy_single_path` like any copy: the one file
//! by itself (the per-file pipe), and the folder's root (the one-pass extract).
//! gzip records no trustworthy size, so both paths lean on the archive measuring
//! one; an xz records it, so it doesn't. An LZH is random-access, so its copy
//! reads member by member through the same entry point; a cabinet is
//! sequential, so its folder copies in one pass.

use super::test_support::make_state;
use super::*;
use crate::testing::TestOperations;
use crate::transfer::transfer_driver::LeafProgressLedger;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_archive::ArchiveVolume;
use cmdr_archive::test_fixtures::{
    CAB_FILE1, CAB_FILE2, COMPRESSED_NOTES, COMPRESSED_TAIL, LHA_FILE1, LHA_FILE2, cab_fixture, compressed_fixture,
    lha_fixture,
};
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};

/// `fixture` on disk as `outer_name`, and an archive volume over it on a local
/// parent. The dir is returned so it outlives the volume.
fn compressed_source(outer_name: &str, fixture: &str) -> (TestDir, PathBuf, Arc<dyn Volume>) {
    let dir = TestDir::new("compressed-copy");
    let path = dir.join(outer_name);
    std::fs::write(&path, compressed_fixture(fixture)).expect("write the fixture");
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let format = cmdr_archive::format_for_name(outer_name).expect("a compressed suffix");
    let volume: Arc<dyn Volume> = Arc::new(ArchiveVolume::new(parent, path.clone(), format, VolumeHost::detached()));
    (dir, path, volume)
}

async fn read_dest(dest: &Arc<dyn Volume>, path: &str) -> Result<Vec<u8>, VolumeError> {
    let mut stream = dest
        .open_read_stream(AppPath::from_normalized(path).expect("a canonical path"))
        .await?;
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

async fn copy(
    source: &Arc<dyn Volume>,
    source_path: &Path,
    is_dir: bool,
    dest: &Arc<dyn Volume>,
    dest_path: &str,
) -> Result<u64, PathedVolumeError> {
    let engine = TestOperations::new();
    let state = make_state(&engine);
    copy_single_path(
        source,
        &crate::testing::app_path_of(source_path),
        Some(is_dir),
        SourceFileFacts::default(),
        dest,
        AppPath::from_normalized(dest_path).expect("a canonical path"),
        &state,
        &CreatedPaths::default(),
        &LeafProgressLedger::silent_source(Arc::clone(&state)),
        None,
        WriteStaging::Stage,
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f5_on_the_file_inside_a_gz_copies_it_whole() {
    // A multi-member gzip, so the copy also proves the decode runs past the
    // first member and the measured length covers it.
    let (_dir, archive, source) = compressed_source("both.txt.gz", "two-members.txt.gz");
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
    let bytes = copy(&source, &archive.join("notes.txt"), false, &dest, "/notes.txt")
        .await
        .expect("the copy lands");
    let whole = [COMPRESSED_NOTES, COMPRESSED_TAIL].concat();
    assert_eq!(bytes, whole.len() as u64);
    assert_eq!(read_dest(&dest, "/notes.txt").await.expect("landed"), whole);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f5_on_the_file_inside_every_format_copies_it() {
    for name in [
        "notes.txt.bz2",
        "notes.txt.xz",
        "notes.txt.zst",
        "notes.txt.lz4",
        "notes.txt.br",
        "notes.txt.Z",
    ] {
        let (_dir, archive, source) = compressed_source(name, name);
        let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
        copy(&source, &archive.join("notes.txt"), false, &dest, "/notes.txt")
            .await
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(
            read_dest(&dest, "/notes.txt").await.expect("landed"),
            COMPRESSED_NOTES,
            "{name}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copying_the_folder_itself_extracts_the_one_file_in_one_pass() {
    let (_dir, archive, source) = compressed_source("notes.txt.gz", "notes.txt.gz");
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
    let bytes = copy(&source, &archive, true, &dest, "/out")
        .await
        .expect("the extract lands");
    assert_eq!(bytes, COMPRESSED_NOTES.len() as u64);
    assert_eq!(
        read_dest(&dest, "/out/notes.txt").await.expect("landed"),
        COMPRESSED_NOTES
    );
}

/// An LZH (`sample.lzh`, libarchive's level 2 fixture) on disk, browsed as a folder.
fn lha_source() -> (TestDir, PathBuf, Arc<dyn Volume>) {
    let dir = TestDir::new("lha-copy");
    let path = dir.join("sample.lzh");
    std::fs::write(&path, lha_fixture("header2")).expect("write the fixture");
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let format = cmdr_archive::format_for_name("sample.lzh").expect("an LZH suffix");
    let volume: Arc<dyn Volume> = Arc::new(ArchiveVolume::new(parent, path.clone(), format, VolumeHost::detached()));
    (dir, path, volume)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f5_out_of_an_lzh_copies_a_file_and_the_whole_archive_member_by_member() {
    let (_dir, archive, source) = lha_source();
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
    let bytes = copy(&source, &archive.join("file1"), false, &dest, "/file1")
        .await
        .expect("the file lands");
    assert_eq!(bytes, LHA_FILE1.len() as u64);
    assert_eq!(read_dest(&dest, "/file1").await.expect("landed"), LHA_FILE1);

    // The archive's root: random-access, so the planner copies member by member.
    copy(&source, &archive, true, &dest, "/out")
        .await
        .expect("the tree lands");
    assert_eq!(read_dest(&dest, "/out/file1").await.expect("landed"), LHA_FILE1);
    assert_eq!(read_dest(&dest, "/out/file2").await.expect("landed"), LHA_FILE2);
}

/// A cabinet (`sample.cab`, libarchive's LZX fixture) on disk, browsed as a folder.
fn cab_source() -> (TestDir, PathBuf, Arc<dyn Volume>) {
    let dir = TestDir::new("cab-copy");
    let path = dir.join("sample.cab");
    std::fs::write(&path, cab_fixture("3")).expect("write the fixture");
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let format = cmdr_archive::format_for_name("sample.cab").expect("a cabinet suffix");
    let volume: Arc<dyn Volume> = Arc::new(ArchiveVolume::new(parent, path.clone(), format, VolumeHost::detached()));
    (dir, path, volume)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn f5_out_of_a_cab_copies_a_file_and_the_whole_cabinet_in_one_pass() {
    let (_dir, archive, source) = cab_source();
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
    let bytes = copy(&source, &archive.join("dir2/file2"), false, &dest, "/file2")
        .await
        .expect("the file lands");
    assert_eq!(bytes, CAB_FILE2.len() as u64);
    assert_eq!(read_dest(&dest, "/file2").await.expect("landed"), CAB_FILE2);

    // The cabinet's root: sequential, so the planner extracts its folder in one pass.
    copy(&source, &archive, true, &dest, "/out")
        .await
        .expect("the tree lands");
    assert_eq!(read_dest(&dest, "/out/dir1/file1").await.expect("landed"), CAB_FILE1);
    assert_eq!(read_dest(&dest, "/out/dir2/file2").await.expect("landed"), CAB_FILE2);
    assert_eq!(read_dest(&dest, "/out/zero").await.expect("landed"), vec![0; 33_000]);
    assert!(read_dest(&dest, "/out/empty").await.expect("landed").is_empty());
}
