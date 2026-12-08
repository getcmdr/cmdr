//! A RAR through the whole `ArchiveVolume`: a real `.rar` on disk (the local
//! `pread` path) and the same bytes behind an `InMemoryVolume` parent with no
//! local access (every byte through the parent's `read_range`), browsed, read,
//! and copied out as a folder (the one-pass route every RAR folder copy takes).

use cmdr_fs::app_path;
use std::sync::Arc;

use super::*;
use crate::DEFAULT_TAIL_CACHE_LEN;
use crate::read::rar_test_builder::{Builder, File};
use crate::testing::at;
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};

const FIXTURE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/test-fixtures/rar");

/// `cmdr5_basic.rar`'s root.
const CMDR5_BASIC_ROOT: &[&str] = &["docs", "empty_dir", "empty.txt", "notes.txt", "precise.txt", "run.sh"];

/// `notes.txt`'s content in `cmdr5_basic.rar` and `cmdr4_stored.rar`, by its
/// golden SHA-256.
const NOTES_SHA256: &str = "078633b9e4719d6cb370af1e8ce34254cd4f462f32e8440ec29f9e11a9f6f0c1";

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(std::path::Path::new(FIXTURE_DIR).join(name)).expect("read fixture")
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

async fn read_all(volume: &ArchiveVolume, inner: &str) -> Result<Vec<u8>, VolumeError> {
    let mut stream = volume.open_read_stream(&at(volume.root(), inner)).await?;
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

/// The one-pass extract of `inner`, as `(member path, content)` in archive order.
async fn extract_all(volume: &ArchiveVolume, inner: &str) -> Vec<(String, Vec<u8>)> {
    let mut extract = volume
        .open_sequential_extract(&[at(volume.root(), inner)])
        .await
        .expect("open the extract");
    let mut out = Vec::new();
    while let Some(file) = extract.next_file().await.expect("next member") {
        let mut stream = extract.current_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend_from_slice(&chunk.expect("member bytes"));
        }
        let name = file
            .source_path
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        out.push((name, bytes));
    }
    out
}

fn names(entries: &[FileEntry]) -> Vec<String> {
    entries.iter().map(|e| e.name.wire().into_owned()).collect()
}

async fn remote(bytes: &[u8]) -> (Arc<InMemoryVolume>, ArchiveVolume) {
    let parent = Arc::new(InMemoryVolume::new("remote"));
    let archive_path = app_path!("/remote/cmdr5_basic.rar");
    parent.create_file(archive_path, bytes).await.expect("load the archive");
    let volume = ArchiveVolume::new_at(
        Arc::clone(&parent) as Arc<dyn Volume>,
        archive_path.to_owned(),
        ArchiveFormat::Rar,
        VolumeHost::detached(),
    );
    (parent, volume)
}

/// Lists the root (expecting `root_names`), reads `notes.txt` and `empty.txt`,
/// and copies `docs` out one-pass: `cmdr5_basic.rar` and `cmdr4_stored.rar`
/// hold the same files, `precise.txt` aside.
async fn browse_read_and_copy_out(volume: &ArchiveVolume, root_names: &[&str]) {
    let root = volume
        .list_directory(&at(volume.root(), ""), None)
        .await
        .expect("list root");
    assert_eq!(names(&root), root_names);
    let run = root.iter().find(|e| e.name == "run.sh").expect("run.sh");
    assert!(!run.is_directory && !run.is_symlink);
    assert_eq!(
        sha256_hex(&read_all(volume, "notes.txt").await.expect("read")),
        NOTES_SHA256
    );
    assert_eq!(read_all(volume, "empty.txt").await.expect("read"), b"");

    let copied = extract_all(volume, "docs").await;
    let mut copied_names: Vec<&str> = copied.iter().map(|(name, _)| name.as_str()).collect();
    copied_names.sort_unstable();
    assert_eq!(copied_names, vec!["extra.txt", "guide.txt", "notes.txt", "readme.txt"]);
    assert!(copied.iter().all(|(_, bytes)| !bytes.is_empty()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_rar_browses_reads_and_copies_out_a_folder() {
    let dir = AppTestDir::new("archive-rar");
    std::fs::write(dir.native().join("cmdr5_basic.rar"), fixture("cmdr5_basic.rar")).expect("write");
    let volume = ArchiveVolume::new_at(
        Arc::new(InMemoryVolume::new("parent").with_local_fs_access()),
        at(dir.app_path(), "cmdr5_basic.rar"),
        ArchiveFormat::Rar,
        VolumeHost::detached(),
    );
    assert!(
        volume.extraction_is_sequential(volume.root()),
        "every RAR folder copy goes one-pass"
    );
    browse_read_and_copy_out(&volume, CMDR5_BASIC_ROOT).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_rar_browses_reads_and_copies_out_through_read_range() {
    let (parent, volume) = remote(&fixture("cmdr5_basic.rar")).await;
    browse_read_and_copy_out(&volume, CMDR5_BASIC_ROOT).await;
    assert!(
        !parent.read_range_log().is_empty(),
        "every byte came through the parent"
    );
}

/// RAR 4's blocks ride the same walk, store, and one-pass producer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_rar4_browses_reads_and_copies_out_through_read_range() {
    let (parent, volume) = remote(&fixture("cmdr4_stored.rar")).await;
    browse_read_and_copy_out(&volume, &["docs", "empty_dir", "empty.txt", "notes.txt", "run.sh"]).await;
    assert!(
        !parent.read_range_log().is_empty(),
        "every byte came through the parent"
    );
}

/// `story.txt`'s content in `cmdr5_compressed.rar` and `cmdr4_normal.rar`.
const STORY_SHA256: &str = "088d90fac452d523cfde86db9188c20dcd6b7a8a48f8156c2aac855570003b08";

/// Compressed members decode through the volume, RAR 5 and RAR 4, from a remote
/// parent: one at a time, and as a folder copy (the one-pass route).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_compressed_rar_reads_and_copies_out() {
    for name in ["cmdr5_compressed.rar", "cmdr4_normal.rar"] {
        let (parent, volume) = remote(&fixture(name)).await;
        let story = read_all(&volume, "story.txt").await.expect("read");
        assert_eq!(sha256_hex(&story), STORY_SHA256, "{name}");
        let copied = extract_all(&volume, "").await;
        let sums: Vec<(&str, String)> = copied
            .iter()
            .map(|(name, bytes)| (name.as_str(), sha256_hex(bytes)))
            .collect();
        assert_eq!(
            sums,
            [
                ("story.txt", STORY_SHA256.to_string()),
                ("notes.txt", NOTES_SHA256.to_string())
            ],
            "{name}"
        );
        assert!(
            !parent.read_range_log().is_empty(),
            "every byte came through the parent"
        );
    }
}

/// The same from a local file (the `pread` path).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_compressed_rar_reads() {
    let dir = AppTestDir::new("archive-rar-compressed");
    std::fs::write(dir.native().join("story.rar"), fixture("cmdr5_compressed.rar")).expect("write");
    let volume = ArchiveVolume::new_at(
        Arc::new(InMemoryVolume::new("parent").with_local_fs_access()),
        at(dir.app_path(), "story.rar"),
        ArchiveFormat::Rar,
        VolumeHost::detached(),
    );
    let story = read_all(&volume, "story.txt").await.expect("read");
    assert_eq!(sha256_hex(&story), STORY_SHA256);
}

/// What a RAR can't serve (here RAR 5's ARM filter, which compcol lacks)
/// reaches the user as the typed refusal, ❌ never a password prompt or a
/// "damaged" verdict.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unservable_entry_refuses_not_supported_through_the_volume() {
    let (_parent, volume) = remote(&fixture("rar5_arm.rar")).await;
    let err = read_all(&volume, "elf-Linux-ARMv7-ls")
        .await
        .expect_err("an ARM-filtered member");
    assert!(matches!(err, VolumeError::NotSupported), "{err:?}");
}

/// A solid group's LAST member reads through a remote parent, decoded from the
/// group's start, and so does a folder copy of the whole group (one decode).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_solid_rar_reads_and_copies_out() {
    let (parent, volume) = remote(&fixture("cmdr5_solid.rar")).await;
    let story = read_all(&volume, "story.txt").await.expect("the group's last member");
    assert_eq!(sha256_hex(&story), STORY_SHA256);
    let members = extract_all(&volume, "docs").await;
    let sizes: Vec<(String, usize)> = members.into_iter().map(|(name, bytes)| (name, bytes.len())).collect();
    assert_eq!(sizes.len(), 4, "docs/ holds four files: {sizes:?}");
    assert!(sizes.contains(&("readme.txt".to_string(), 33)), "{sizes:?}");
    assert!(
        !parent.read_range_log().is_empty(),
        "every byte came through the parent"
    );
}

/// A remote listing of an archive of many small files reads forward windows,
/// so its cost is a handful of ranged reads, not one per header.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_listing_of_many_small_files_takes_a_handful_of_ranged_reads() {
    let names: Vec<String> = (0..12_000).map(|i| format!("docs/note_{i:05}.txt")).collect();
    let mut builder = Builder::new();
    for name in &names {
        builder.file(&File::stored(name, b"test_user_1"));
    }
    let bytes = builder.end().build();
    assert!(bytes.len() as u64 > 2 * DEFAULT_TAIL_CACHE_LEN, "past the tail cache");
    let (parent, volume) = remote(&bytes).await;
    let listed = volume
        .list_directory(&at(volume.root(), "docs"), None)
        .await
        .expect("list");
    assert_eq!(listed.len(), 12_000);
    let reads = parent.read_range_log().len();
    assert!(
        reads <= 6,
        "{reads} ranged reads for 12,000 headers: {:?}",
        parent.read_range_log()
    );
}

/// An entry whose header says its size is unknown (`rar -si`) reaches the copy
/// the way a single `.gz` does: no listed size (❌ never a made-up `0`), counted
/// among the copy's unknown-length files, and a stream that declares `Unknown`
/// and reports how far it is through the packed bytes, which the bar rides on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_of_unknown_size_lists_unknown_and_streams_unknown_with_stored_progress() {
    use cmdr_fs::volume::StreamLength;
    let (_parent, volume) = remote(&fixture("patched5_unknown_size.rar")).await;
    let root = volume
        .list_directory(&at(volume.root(), ""), None)
        .await
        .expect("list root");
    let story = root.iter().find(|e| e.name == "story.txt").expect("story.txt");
    assert_eq!(story.size, None);
    let notes = root.iter().find(|e| e.name == "notes.txt").expect("notes.txt");
    assert_eq!(notes.size, Some(51));
    assert_eq!(volume.unknown_length_files(volume.root()).await, 1);
    assert_eq!(volume.unknown_length_files(&at(volume.root(), "notes.txt")).await, 0);

    let mut stream = volume
        .open_read_stream(&at(volume.root(), "story.txt"))
        .await
        .expect("open");
    assert_eq!(stream.total_size(), StreamLength::Unknown);
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend_from_slice(&chunk.expect("chunk"));
    }
    let progress = stream.stored_progress().expect("stored progress");
    assert!(progress.total > 0 && progress.read == progress.total, "{progress:?}");
    assert_eq!(
        sha256_hex(&bytes),
        "088d90fac452d523cfde86db9188c20dcd6b7a8a48f8156c2aac855570003b08"
    );
}
