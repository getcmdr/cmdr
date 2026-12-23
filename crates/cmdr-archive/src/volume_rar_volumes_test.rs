//! A multi-volume RAR set through the whole `ArchiveVolume`: its parts on a
//! local disk (each part a `pread` of its own) and behind an `InMemoryVolume`
//! parent with no local access (each part found by `get_metadata` and read by
//! `read_range` through the parent), listed whole, read across parts, copied
//! out as a folder, and refused by name when a part is missing. Plus the index
//! cache's check of the later parts.

use cmdr_fs::app_path;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use super::*;
use crate::testing::at;
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, Volume, VolumeError};

const FIXTURE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/test-fixtures/rar");

/// The stored RAR 5 set: `notes.txt`, `spanning.bin` across all three parts,
/// `hidden.txt` in the last.
const SET: [&str; 3] = [
    "cmdr5_volumes.part1.rar",
    "cmdr5_volumes.part2.rar",
    "cmdr5_volumes.part3.rar",
];
/// The same files in RAR 4's old naming.
const OLD_STYLE_SET: [&str; 3] = [
    "cmdr4_old_volumes.rar",
    "cmdr4_old_volumes.r00",
    "cmdr4_old_volumes.r01",
];

/// `spanning.bin`'s content, by its golden SHA-256.
const SPANNING_SHA256: &str = "72b2edcaccdf4ecd0eaa17793d674d6cd813d37719e4fea106b1a8c09454ee35";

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

/// The one-pass extract of the whole archive: each member's name and SHA-256.
async fn copy_out(volume: &ArchiveVolume) -> Result<Vec<(String, String)>, VolumeError> {
    let mut extract = volume.open_sequential_extract(&[at(volume.root(), "")]).await?;
    let mut out = Vec::new();
    while let Some(file) = extract.next_file().await? {
        let mut stream = extract.current_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend_from_slice(&chunk?);
        }
        let name = file
            .source_path
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        out.push((name, sha256_hex(&bytes)));
    }
    Ok(out)
}

async fn root_names(volume: &ArchiveVolume) -> Result<Vec<String>, VolumeError> {
    let entries = volume.list_directory(&at(volume.root(), ""), None).await?;
    Ok(entries.into_iter().map(|e| e.name.wire().into_owned()).collect())
}

/// The set lists whole, its spanning file reads byte-identical, and a folder
/// copy delivers all three files.
async fn lists_reads_and_copies_out(volume: &ArchiveVolume) {
    assert_eq!(
        root_names(volume).await.expect("list"),
        ["hidden.txt", "notes.txt", "spanning.bin"]
    );
    let spanning = read_all(volume, "spanning.bin").await.expect("read across parts");
    assert_eq!(sha256_hex(&spanning), SPANNING_SHA256);
    let copied = copy_out(volume).await.expect("copy out");
    let names: Vec<&str> = copied.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["notes.txt", "spanning.bin", "hidden.txt"]);
    assert_eq!(copied[1].1, SPANNING_SHA256);
}

fn local(dir: &AppTestDir, parts: &[&str]) -> ArchiveVolume {
    for part in parts {
        std::fs::write(dir.native().join(part), fixture(part)).expect("write a part");
    }
    ArchiveVolume::new_at(
        Arc::new(InMemoryVolume::new("parent").with_local_fs_access()),
        at(dir.app_path(), parts[0]),
        ArchiveFormat::Rar,
        VolumeHost::detached(),
    )
}

async fn remote_on(parent: Arc<dyn Volume>, memory: &InMemoryVolume, parts: &[&str]) -> ArchiveVolume {
    for part in parts {
        let path = at(app_path!("/remote"), part);
        memory.create_file(&path, &fixture(part)).await.expect("load a part");
    }
    ArchiveVolume::new_at(
        parent,
        at(app_path!("/remote"), parts[0]),
        ArchiveFormat::Rar,
        VolumeHost::detached(),
    )
}

async fn remote(parts: &[&str]) -> (Arc<InMemoryVolume>, ArchiveVolume) {
    let parent = Arc::new(InMemoryVolume::new("remote"));
    let volume = remote_on(Arc::clone(&parent) as Arc<dyn Volume>, &parent, parts).await;
    (parent, volume)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_set_lists_reads_and_copies_out_whole() {
    for (label, parts) in [("rar5", SET), ("rar4-old-names", OLD_STYLE_SET)] {
        let dir = AppTestDir::new(&format!("archive-rar-set-{label}"));
        lists_reads_and_copies_out(&local(&dir, &parts)).await;
    }
}

/// Once a listing parsed the set, the cache names its later parts, which is
/// what the content watch widens its filter to: a rewrite of `part3` alone
/// refreshes the open panes (`watch::event_path_targets_set` holds the match).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_parsed_set_names_its_later_parts_for_the_content_watch() {
    let dir = AppTestDir::new("archive-rar-set-watch");
    let volume = local(&dir, &SET);
    assert!(volume.cache.later_part_names().is_empty(), "nothing parsed yet");
    root_names(&volume).await.expect("list");
    assert_eq!(volume.cache.later_part_names(), [SET[1], SET[2]]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_set_lists_reads_and_copies_out_through_the_parent() {
    for parts in [SET, OLD_STYLE_SET] {
        let (parent, volume) = remote(&parts).await;
        lists_reads_and_copies_out(&volume).await;
        // No local access: every byte of every part came through the parent.
        assert!(!parent.read_range_log().is_empty());
    }
}

/// Through a parent that holds handles: the parse's seeks, the read across
/// parts, and the one-pass copy all read right, nothing goes by range, and
/// every handle (the first part's and each later part's own) gets closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_set_reads_through_held_handles_and_closes_every_one() {
    let parent = Arc::new(InMemoryVolume::new("remote").with_random_readers());
    let volume = remote_on(Arc::clone(&parent) as Arc<dyn Volume>, &parent, &SET).await;
    lists_reads_and_copies_out(&volume).await;
    assert!(parent.read_range_log().is_empty());
    let opened = parent.random_reader_log().opened;
    assert!(opened >= SET.len(), "one handle per part at least: {opened}");
    cmdr_fs::testing::wait_until_async(std::time::Duration::from_secs(10), "every held handle closes", || {
        let log = parent.random_reader_log();
        log.closed == log.opened
    })
    .await;
}

/// A deleted middle part: the listing names it, local and remote alike, and so
/// does a read of a file stored partly in it once the set was listed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_part_is_named_at_browse_and_at_copy() {
    let dir = AppTestDir::new("archive-rar-set-missing");
    let volume = local(&dir, &[SET[0], SET[2]]);
    assert_eq!(missing_part(root_names(&volume).await), Some(SET[1].to_string()));

    let (_parent, volume) = remote(&[SET[0], SET[2]]).await;
    assert_eq!(missing_part(root_names(&volume).await), Some(SET[1].to_string()));

    let dir = AppTestDir::new("archive-rar-set-gone-later");
    let volume = local(&dir, &SET);
    root_names(&volume).await.expect("the whole set lists");
    std::fs::remove_file(dir.native().join(SET[2])).expect("delete the last part");
    assert_eq!(
        missing_part(read_all(&volume, "spanning.bin").await),
        Some(SET[2].to_string())
    );
    assert_eq!(missing_part(copy_out(&volume).await), Some(SET[2].to_string()));
}

/// A drive that leaves while its set is being read takes every part along. That's the drive's
/// fault, ❌ never a missing part: "put it back beside the others" can't help.
#[cfg(unix)] // Windows won't delete a file that's being read, so it can't play a drive that left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_set_whose_drive_left_is_not_a_missing_part() {
    let dir = AppTestDir::new("archive-rar-set-drive-left");
    let folder = dir.native().to_path_buf();
    let volume = local(&dir, &SET).with_read_hook(Arc::new(move || {
        for part in SET {
            // From the second read on they're gone already.
            let _ = std::fs::remove_file(folder.join(part));
        }
    }));

    let err = root_names(&volume).await.expect_err("the drive left");

    assert!(
        matches!(
            &err,
            VolumeError::IoError {
                raw_os_error: Some(2),
                ..
            }
        ),
        "{err:?}"
    );
    assert!(!err.is_archive_verdict());
}

/// The part a `MissingArchivePart` names, `None` for any other outcome.
fn missing_part<T>(result: Result<T, VolumeError>) -> Option<String> {
    match result {
        Err(VolumeError::MissingArchivePart(name)) => Some(name),
        _ => None,
    }
}

/// A later part replaced after the listing (here by another set's part of the
/// same size): the cache's check of the later parts drops the stale index, so
/// the next look re-parses and sees the new part, which doesn't continue the
/// set. Without the check, the listing would keep the old part's offsets.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replaced_later_part_invalidates_the_cached_listing() {
    let dir = AppTestDir::new("archive-rar-set-replaced");
    let volume = local(&dir, &SET);
    root_names(&volume).await.expect("the whole set lists");
    let foreign = fixture("cmdr5_volumes_encrypted.part2.rar");
    assert_eq!(
        foreign.len(),
        fixture(SET[1]).len(),
        "same size, so only the mtime tells"
    );
    let replaced = dir.native().join(SET[1]);
    std::fs::write(&replaced, foreign).expect("replace the middle part");
    // A distinct mtime whatever the filesystem's resolution, as a later write has.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(&replaced)
        .and_then(|file| file.set_modified(later))
        .expect("date the replacement");
    assert!(
        matches!(root_names(&volume).await, Err(VolumeError::ArchiveDamaged(_))),
        "the replaced part re-parses"
    );
}

/// Remotely, a listing trusts the cached later parts (each check is a round
/// trip), and a read checks them: a part resized since the listing re-parses
/// before the read uses its offsets.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_read_checks_the_later_parts_a_listing_trusts() {
    let (parent, volume) = remote(&SET).await;
    root_names(&volume).await.expect("the whole set lists");
    let path = at(app_path!("/remote"), SET[2]);
    let mut shorter = fixture(SET[2]);
    shorter.truncate(shorter.len() - 1);
    parent.delete(&path).await.expect("drop the last part");
    parent
        .create_file(&path, &shorter)
        .await
        .expect("write it back shorter");
    let listed = root_names(&volume).await.expect("a listing trusts the cache");
    assert_eq!(listed.len(), 3);
    assert!(
        read_all(&volume, "spanning.bin").await.is_err(),
        "a read re-parses the changed set instead of trusting its old offsets"
    );
}

/// A parent whose `get_metadata` fails for one part as a dropped connection
/// would: the listing fails with that, ❌ never as a missing part.
struct DroppingOnePart {
    inner: Arc<InMemoryVolume>,
    part: AppPathBuf,
}

impl Volume for DroppingOnePart {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn root(&self) -> &AppPath {
        self.inner.root()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.inner.list_directory(path, on_progress)
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        if path == &*self.part {
            return Box::pin(async { Err(VolumeError::ConnectionTimeout("the share dropped".into())) });
        }
        self.inner.get_metadata(path)
    }

    fn read_range<'a>(
        &'a self,
        path: &'a AppPath,
        offset: u64,
        len: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, VolumeError>> + Send + 'a>> {
        self.inner.read_range(path, offset, len)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_part_the_parent_cant_reach_is_not_a_missing_part() {
    let memory = Arc::new(InMemoryVolume::new("remote"));
    let parent = Arc::new(DroppingOnePart {
        inner: Arc::clone(&memory),
        part: at(app_path!("/remote"), SET[1]),
    });
    let volume = remote_on(parent, &memory, &SET).await;
    let err = root_names(&volume).await.expect_err("the part didn't answer");
    assert!(
        !matches!(err, VolumeError::MissingArchivePart(_)),
        "a dropped connection read as a missing part: {err:?}"
    );
}
