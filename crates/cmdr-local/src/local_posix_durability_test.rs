//! What `write_from_stream` makes durable, and what it leaves to the caller's
//! `flush_writes`: each file handed to the drive as it lands, one device barrier
//! for all of them at the close (#1145).

#![cfg(unix)] // the POSIX volume's `fsync` and its device barriers

use super::*;
use crate::test_support::at;
use cmdr_fs::app_path;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, StreamWritten, Volume, WriteMode};

#[tokio::test]
async fn test_write_from_stream_multichunk_is_durable_and_correct() {
    use std::fs;

    // A multi-chunk payload (> InMemory's 64 KiB chunk) exercises the chunk
    // loop and the finish (`sync_to_drive` + the barrier notes) that lands
    // after it. We can't spy on `fsync` from a unit test, so this pins the
    // regression that matters: the function returns normally and the file is
    // fully + correctly written through the finish path. The barrier count is
    // `write_from_stream_owes_one_barrier_per_device_not_per_file` below.
    let vol_dir = TestDir::new("write_from_stream_durable_test");

    // 200 KiB of deterministic bytes => ~4 chunks at 64 KiB each.
    let payload: Vec<u8> = (0..200 * 1024).map(|i| (i % 251) as u8).collect();

    let source = InMemoryVolume::new("Source");
    source.create_file(app_path!("/big.bin"), &payload).await.unwrap();

    let stream = source.open_read_stream(app_path!("/big.bin")).await.unwrap();
    let size = stream.total_size();
    let volume = LocalPosixVolume::local_folder("Test", vol_dir.to_str().unwrap(), VolumeHost::detached());
    let bytes = volume
        .write_from_stream(
            &at(&volume, "imported.bin"),
            WriteMode::CreateOrReplace,
            size,
            stream,
            &|_| std::ops::ControlFlow::Continue(()),
        )
        .await
        .unwrap();

    assert_eq!(bytes.bytes, payload.len() as u64);
    assert_eq!(fs::read(vol_dir.join("imported.bin")).unwrap(), payload);
}

/// #1145: streaming many small files in costs no device barrier per file; the
/// caller's `flush_writes` pays one for the device they all landed on (none on
/// Linux, whose `fdatasync` already flushed the drive's cache). The interval is
/// pushed out of reach so only the close counts.
#[tokio::test]
async fn write_from_stream_owes_one_barrier_per_device_not_per_file() {
    const FILES: usize = 50;
    let vol_dir = TestDir::new("write_from_stream_barriers");
    let source = InMemoryVolume::new("Source");
    let volume = LocalPosixVolume::local_folder("Test", vol_dir.to_str().unwrap(), VolumeHost::detached())
        .with_barrier_interval(std::time::Duration::MAX);
    for i in 0..FILES {
        let name = format!("/f{i}.txt");
        source.create_file(&at(&volume, &name[1..]), b"small").await.unwrap();
        let stream = source.open_read_stream(&at(&volume, &name[1..])).await.unwrap();
        let size = stream.total_size();
        volume
            .write_from_stream(&at(&volume, &name[1..]), WriteMode::CreateNew, size, stream, &|_| {
                std::ops::ControlFlow::Continue(())
            })
            .await
            .unwrap();
    }
    assert_eq!(volume.barriers_issued(), 0, "no barrier while the files stream in");

    volume.flush_writes().await.unwrap();
    let expected = if cfg!(target_os = "macos") { 1 } else { 0 };
    assert_eq!(volume.barriers_issued(), expected);
    assert_eq!(cmdr_fs::dir_read::read_dir(&*vol_dir).unwrap().count(), FILES);
}

/// Streams one small file into `name` on `volume`.
async fn stream_in(volume: &LocalPosixVolume, name: &str, mode: WriteMode) -> StreamWritten {
    let source = InMemoryVolume::new("Source");
    source.create_file(app_path!("/src"), b"new bytes").await.unwrap();
    let stream = source.open_read_stream(app_path!("/src")).await.unwrap();
    let size = stream.total_size();
    volume
        .write_from_stream(&at(volume, name), mode, size, stream, &|_| {
            std::ops::ControlFlow::Continue(())
        })
        .await
        .unwrap()
}

/// A sync that refuses doesn't fail the write (its bytes are written either
/// way), but it fails the next `flush_writes`, so a move keeps the batch's
/// sources and a copy ends unconfirmed. Where no barrier follows the sync
/// (Linux, a network mount), that flush is the only place it can surface; it
/// used to be logged and nothing else.
#[tokio::test]
async fn a_written_file_whose_sync_fails_fails_the_flush() {
    let vol_dir = TestDir::new("write_from_stream_sync_fails");
    let volume = LocalPosixVolume::local_folder("Test", vol_dir.to_str().unwrap(), VolumeHost::detached())
        .with_barrier_interval(std::time::Duration::MAX);
    volume.barriers().script_syncs(|path| {
        path.ends_with("bad.txt")
            .then(|| std::io::Error::from_raw_os_error(libc::EIO))
    });
    stream_in(&volume, "good.txt", WriteMode::CreateNew).await;
    stream_in(&volume, "bad.txt", WriteMode::CreateNew).await;

    let err = volume.flush_writes().await.unwrap_err();
    assert!(
        matches!(
            err,
            cmdr_fs::volume::VolumeError::IoError {
                raw_os_error: Some(libc::EIO),
                ..
            }
        ),
        "{err:?}"
    );
    assert!(volume.flush_writes().await.is_ok(), "answered once");
}

/// The write says it too, to its own caller, since another operation's flush can take the volume's
/// one answer. ❌ Not where the filesystem offers no sync: that proves nothing lost.
#[tokio::test]
async fn a_written_file_whose_sync_fails_says_so_itself() {
    let vol_dir = TestDir::new("write_from_stream_says_unsynced");
    let volume = LocalPosixVolume::local_folder("Test", vol_dir.to_str().unwrap(), VolumeHost::detached())
        .with_barrier_interval(std::time::Duration::MAX);
    volume.barriers().script_syncs(|path| {
        let refused = [("lost.txt", libc::EIO), ("no_sync.txt", libc::EINVAL)];
        let refused = refused.into_iter().find(|(name, _)| path.ends_with(name));
        refused.map(|(_, errno)| std::io::Error::from_raw_os_error(errno))
    });
    for (name, unsynced) in [("good.txt", false), ("lost.txt", true), ("no_sync.txt", false)] {
        assert_eq!(
            stream_in(&volume, name, WriteMode::CreateNew).await.is_unsynced(),
            unsynced,
            "{name}"
        );
    }
}

/// A link has no bytes to sync, but the folder that names it has an entry to: the flush covers a
/// link that was made on a temp name and then renamed, as every landing makes one, however long
/// ago the last pass ran.
#[tokio::test]
async fn a_flush_covers_a_link_that_landed() {
    let vol_dir = TestDir::new("flush_covers_a_link");
    let volume = LocalPosixVolume::local_folder("Test", vol_dir.to_str().unwrap(), VolumeHost::detached())
        .with_barrier_interval(std::time::Duration::ZERO);
    let (temp, landed) = (at(&volume, "link.tmp"), at(&volume, "link"));
    volume
        .create_symlink(&temp, std::path::Path::new("nowhere"))
        .await
        .unwrap();
    volume.rename(&temp, &landed, false).await.unwrap();
    assert_eq!(volume.barriers_issued(), 0, "nothing runs before the link has its name");

    volume.flush_writes().await.unwrap();
    let expected = if cfg!(target_os = "macos") { 1 } else { 0 };
    assert_eq!(volume.barriers_issued(), expected);
}
