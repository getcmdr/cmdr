//! A disk image through the `Volume` trait, on a local parent and on a remote one: browsing,
//! reading, attributes, the check before a copy, and what stops when nobody waits.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use super::*;
use crate::test_fixtures::{DISK_IMAGE_APFS as APFS, DISK_IMAGE_HFS as HFS};
use crate::testing::at;
use cmdr_fs::app_path;
use cmdr_fs::metadata::{MetadataAsk, MetadataClasses};
use cmdr_fs::rt::Runtime;
use cmdr_fs::testing::{AppTestDir, holds_within};
use cmdr_fs::volume::{DiskImageFault, InMemoryVolume, StreamLength, Volume, VolumeError, VolumeReadStream};

fn local_volume(bytes: &[u8]) -> (AppTestDir, ArchiveVolume) {
    let dir = AppTestDir::new("archive-dmg");
    std::fs::write(dir.native().join("app.dmg"), bytes).expect("write the image");
    let parent = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let format = crate::format_for_name("app.dmg").expect("a disk image's suffix");
    let volume = ArchiveVolume::new_at(parent, at(dir.app_path(), "app.dmg"), format, VolumeHost::detached());
    (dir, volume)
}

async fn remote_volume(bytes: &[u8]) -> (Arc<InMemoryVolume>, ArchiveVolume) {
    let parent = Arc::new(InMemoryVolume::new("remote"));
    let path = at(app_path!("/remote"), "app.dmg");
    parent.create_file(&path, bytes).await.expect("load the image");
    let volume = ArchiveVolume::new_at(
        Arc::clone(&parent) as Arc<dyn Volume>,
        path,
        ArchiveFormat::DiskImage(cmdr_fs::archive_format::DiskImageKind::Dmg),
        VolumeHost::detached(),
    );
    (parent, volume)
}

async fn drain(stream: &mut dyn VolumeReadStream) -> Result<Vec<u8>, VolumeError> {
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

async fn browses_and_reads(volume: &ArchiveVolume) {
    let names: Vec<String> = volume
        .list_directory(volume.root(), None)
        .await
        .expect("lists")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect();
    for name in ["Folder", "hello.txt", "link", "escape"] {
        assert!(names.iter().any(|held| held == name), "{name} in {names:?}");
    }
    let hello = at(volume.root(), "hello.txt");
    let size = volume
        .get_metadata(&hello)
        .await
        .expect("metadata")
        .size
        .expect("a size");
    let mut view = volume.open_read_stream(&hello).await.expect("opens");
    assert_eq!(view.total_size(), StreamLength::Known(size));
    assert_eq!(drain(view.as_mut()).await.expect("reads").len() as u64, size);

    // A link is its text, wherever that points, and has nothing to read.
    let escape = volume
        .get_metadata(&at(volume.root(), "escape"))
        .await
        .expect("metadata");
    assert!(escape.is_symlink);
    assert!(volume.open_read_stream(&at(volume.root(), "escape")).await.is_err());
}

#[tokio::test]
async fn an_image_browses_and_reads_on_a_local_parent_and_a_remote_one() {
    for image in [HFS, APFS] {
        let (_dir, local) = local_volume(image);
        browses_and_reads(&local).await;
        let (_parent, remote) = remote_volume(image).await;
        browses_and_reads(&remote).await;
    }
}

/// The attributes come with the file, off a remote parent too.
#[tokio::test]
async fn a_copied_file_brings_its_attributes() {
    let (_dir, local) = local_volume(HFS);
    let (_parent, remote) = remote_volume(APFS).await;
    for volume in [&local, &remote] {
        let ask = MetadataAsk {
            values: MetadataClasses::XATTRS,
            ..MetadataAsk::default()
        };
        let stream = volume
            .open_read_stream_for_copy(&at(volume.root(), "hello.txt"), None, ask)
            .await
            .expect("opens");
        let xattrs = stream.metadata(MetadataClasses::XATTRS).xattrs;
        assert!(
            xattrs.iter().any(|xattr| xattr.name == *"com.example.note"),
            "{} attributes",
            xattrs.len()
        );
    }
}

/// On this machine the check runs and settles it; far away it doesn't, and the copy says so.
#[tokio::test]
async fn only_a_local_image_is_checked_before_a_copy() {
    let (_dir, local) = local_volume(HFS);
    local.check_before_copying_out(&|_| {}).await.expect("whole");
    assert!(!local.copies_go_unchecked());

    let (_parent, remote) = remote_volume(HFS).await;
    remote.check_before_copying_out(&|_| {}).await.expect("nothing to do");
    assert!(remote.copies_go_unchecked());
}

#[tokio::test]
async fn a_damaged_image_lists_and_gives_nothing() {
    // Somewhere the listing doesn't read, and that isn't a codec's padding.
    let mut found = None;
    for at in (0..HFS.len()).step_by(HFS.len() / 100) {
        let mut spoiled = HFS.to_vec();
        spoiled[at] ^= 0x10;
        let source: Arc<dyn ArchiveByteSource> = Arc::new(crate::BytesSource::new(spoiled.clone()));
        let Ok(index) = ArchiveIndex::parse(
            Arc::clone(&source),
            ArchiveFormat::DiskImage(cmdr_fs::archive_format::DiskImageKind::Dmg),
            None,
        ) else {
            continue;
        };
        if index.check_whole(source, &Runtime::current(), |_| {}).await.is_err() {
            found = Some(spoiled);
            break;
        }
    }
    let spoiled = found.expect("a flip the listing doesn't notice");
    let (_dir, volume) = local_volume(&spoiled);
    let checked = volume.check_before_copying_out(&|_| {}).await;
    assert!(
        matches!(
            checked,
            Err(VolumeError::DiskImage {
                fault: DiskImageFault::Damaged,
                ..
            })
        ),
        "{checked:?}"
    );
    let mut stream = volume
        .open_read_stream(&at(volume.root(), "hello.txt"))
        .await
        .expect("opens");
    let read = drain(stream.as_mut()).await;
    assert!(
        matches!(
            read,
            Err(VolumeError::DiskImage {
                fault: DiskImageFault::Damaged,
                ..
            })
        ),
        "{read:?}"
    );
}

#[tokio::test]
async fn an_encrypted_image_says_so() {
    let mut image = vec![0; 4096];
    image[..8].copy_from_slice(b"encrcdsa");
    let (_dir, volume) = local_volume(&image);
    let listed = volume.list_directory(volume.root(), None).await;
    assert!(
        matches!(
            listed,
            Err(VolumeError::DiskImage {
                fault: DiskImageFault::Encrypted,
                ..
            })
        ),
        "{:?}",
        listed.err()
    );
}

#[tokio::test]
async fn nothing_in_an_image_can_be_changed() {
    let (_dir, volume) = local_volume(HFS);
    let hello = at(volume.root(), "hello.txt");
    assert!(matches!(volume.delete(&hello).await, Err(VolumeError::NotSupported)));
    assert!(matches!(
        volume.create_file(&at(volume.root(), "new.txt"), b"x").await,
        Err(VolumeError::NotSupported)
    ));
    assert!(matches!(
        volume.create_directory(&at(volume.root(), "new")).await,
        Err(VolumeError::NotSupported)
    ));
}

/// Holds the parse's first read until the test lets go, and counts the reads.
#[derive(Default)]
struct Hold {
    open: Mutex<bool>,
    changed: Condvar,
    reads: AtomicU64,
}

/// Leaving a folder while its archive opens stops the parse at its next read, on the blocking
/// pool, where a dropped future alone stops nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_nobody_waits_for_stops_reading() {
    let hold = Arc::new(Hold::default());
    let (_dir, volume) = local_volume(HFS);
    let held = Arc::clone(&hold);
    let volume = Arc::new(volume.with_read_hook(Arc::new(move || {
        held.reads.fetch_add(1, Ordering::SeqCst);
        let open = held.open.lock().expect("no panics here");
        drop(held.changed.wait_while(open, |open| !*open).expect("no panics here"));
    })));
    let reading = Arc::downgrade(&hold);
    let listing = {
        let volume = Arc::clone(&volume);
        tokio::spawn(async move { volume.list_directory(volume.root(), None).await.map(drop) })
    };
    let reads = || hold.reads.load(Ordering::SeqCst);
    assert!(
        holds_within(Duration::from_secs(60), || reads() == 1),
        "the parse began"
    );
    listing.abort();
    assert!(listing.await.expect_err("dropped").is_cancelled());
    drop(volume);
    *hold.open.lock().expect("no panics here") = true;
    hold.changed.notify_all();
    // The hook, and with it the source, goes when the parse ends.
    assert!(
        holds_within(Duration::from_secs(60), || reading.strong_count() == 1),
        "the parse let go"
    );
    assert_eq!(reads(), 1, "and read nothing more");
}
