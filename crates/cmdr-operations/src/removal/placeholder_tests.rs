use std::fs;
use std::sync::Arc;

use super::{Cleared, clear_locally, clear_on_volume, judge};
use crate::transfer::volume::held_volume::{HeldVolume, busy_error};
use cmdr_fs::app_path;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::testing::{TestDir, skip_without_symlinks, symlink};
use cmdr_fs::volume::{InMemoryVolume, Volume};

/// Only the empty file goes; everything else that can stand at the name stays as it was.
#[test]
fn on_a_disk_only_a_plain_empty_file_goes() {
    let dir = TestDir::new("placeholder_local");
    let [empty, saved, folder, nothing] = ["empty", "saved", "folder", "nothing"].map(|name| dir.join(name));
    fs::write(&empty, b"").unwrap();
    fs::write(&saved, b"x").unwrap();
    fs::create_dir(&folder).unwrap();

    assert_eq!(clear_locally(&empty), Cleared::Yes);
    assert_eq!(clear_locally(&saved), Cleared::NotOurs);
    assert_eq!(clear_locally(&folder), Cleared::NotOurs);
    assert_eq!(clear_locally(&nothing), Cleared::Yes, "nothing is in the way");

    assert!(!empty.exists());
    assert_eq!(fs::read(&saved).unwrap(), b"x");
    assert!(folder.is_dir());
}

/// A link to an empty file is somebody's link, ❌ never read as what it leads to.
#[test]
fn on_a_disk_a_link_to_an_empty_file_stays() {
    if skip_without_symlinks() {
        return;
    }
    let dir = TestDir::new("placeholder_local_link");
    fs::write(dir.join("empty"), b"").unwrap();
    symlink(dir.join("empty"), dir.join("link")).unwrap();
    assert_eq!(clear_locally(&dir.join("link")), Cleared::NotOurs);
    assert!(fs::symlink_metadata(dir.join("link")).is_ok());
    assert!(dir.join("empty").exists());
}

/// ❗ A size nobody can tell is no proof of an empty file.
#[test]
fn an_unknown_size_cant_tell() {
    let entry = |size, is_directory, is_symlink| FileEntry {
        size,
        ..FileEntry::test_row("x (1).txt", "/x (1).txt", is_directory, is_symlink)
    };
    assert_eq!(judge(&entry(Some(0), false, false)), Cleared::Yes);
    assert_eq!(judge(&entry(Some(1), false, false)), Cleared::NotOurs);
    assert_eq!(judge(&entry(None, false, false)), Cleared::CantTell);
    for (is_directory, is_symlink) in [(true, false), (false, true), (true, true)] {
        for size in [None, Some(0)] {
            assert_eq!(judge(&entry(size, is_directory, is_symlink)), Cleared::NotOurs);
        }
    }
}

#[tokio::test]
async fn on_a_volume_only_a_plain_empty_file_goes_and_a_refusal_cant_tell() {
    let store = Arc::new(InMemoryVolume::new("Disk"));
    for (path, bytes) in [
        (app_path!("/empty"), &b""[..]),
        (app_path!("/saved"), b"x"),
        (app_path!("/in use"), b""),
    ] {
        store.create_file(path, bytes).await.unwrap();
    }
    store.create_directory(app_path!("/folder")).await.unwrap();
    let volume = HeldVolume::over(&store).holding("/in use", 1, busy_error());

    assert_eq!(clear_on_volume(&volume, app_path!("/empty")).await, Cleared::Yes);
    assert_eq!(clear_on_volume(&volume, app_path!("/saved")).await, Cleared::NotOurs);
    assert_eq!(clear_on_volume(&volume, app_path!("/folder")).await, Cleared::NotOurs);
    assert_eq!(clear_on_volume(&volume, app_path!("/in use")).await, Cleared::CantTell);
    assert_eq!(clear_on_volume(&volume, app_path!("/nothing")).await, Cleared::Yes);

    assert_eq!(volume.tried(), ["/empty", "/in use"], "only those two were tried");
    assert!(!store.exists(app_path!("/empty")).await);
    assert!(store.exists(app_path!("/saved")).await);
    assert!(store.exists(app_path!("/folder")).await);
}
