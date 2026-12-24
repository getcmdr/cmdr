//! A share Windows reaches at a drive letter and at its UNC root (#1905): the letter serves
//! whichever root registered first, and a path is served at the root it's spelled at.
//! Everything here is registry work over app paths, so it runs on every OS.

use std::path::Path;
use std::sync::Arc;

use super::VolumeManager;
use super::test_support::{RetiringVolume, root_on_any_host as app};
use crate::file_system::volume::{InMemoryVolume, Volume};
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{VolumeId, smb_volume_id};

const LETTER: &str = "Z:/";
const UNC: &str = "//testnas.local/public/";

fn share_id() -> VolumeId {
    smb_volume_id("testnas.local", 445, "public")
}

fn rooted(root: &str) -> Arc<dyn Volume> {
    RetiringVolume::at(root).0
}

/// The root the share is served at: what its paths are read against, and what ⏏ acts on.
fn active_root(manager: &VolumeManager, id: &VolumeId) -> String {
    manager.get(id).expect("registered").root().wire().into_owned()
}

/// The two doors a root arrives through: the direct session's (`register`) and the drive
/// watcher's (`register_if_absent`).
type Door = fn(&VolumeManager, &VolumeId, &str);

const DOORS: [Door; 2] = [
    |manager, id, root| manager.register(id, rooted(root)),
    |manager, id, root| {
        manager.register_if_absent(id, rooted(root));
    },
];

#[test]
fn a_mapped_letter_serves_the_share_whichever_root_registered_first() {
    for order in [[LETTER, UNC], [UNC, LETTER]] {
        for first in DOORS {
            for second in DOORS {
                let manager = VolumeManager::new();
                first(&manager, &share_id(), order[0]);
                second(&manager, &share_id(), order[1]);
                assert_eq!(active_root(&manager, &share_id()), LETTER, "registered as {order:?}");
                assert!(
                    manager.find_by_app_root(&app(UNC)).is_some(),
                    "the share's own root stays known"
                );
            }
        }
    }
}

/// The issue's steps: open, ⏏ (the share keeps answering at its UNC root), open again.
#[test]
fn a_share_mapped_again_after_a_disconnect_is_back_on_its_letter() {
    let manager = VolumeManager::new();
    let id = share_id();
    let (session, retired) = RetiringVolume::at(LETTER);
    manager.register(&id, session);
    manager.register_if_absent(&id, rooted(UNC));

    let _ = manager.remove_root(Path::new(LETTER));
    assert_eq!(
        active_root(&manager, &id),
        UNC,
        "precondition: the share outlived its letter"
    );

    manager.register_if_absent(&id, rooted(LETTER));
    assert_eq!(active_root(&manager, &id), LETTER);
    assert!(!retired(), "the share's live session moved with it");
}

/// The switcher's row for a share on two letters is the first by name, so ⏏ there has to find
/// that one in the registry too.
#[test]
fn of_two_letters_the_first_by_name_serves() {
    for order in [["V:/", "W:/"], ["W:/", "V:/"]] {
        let manager = VolumeManager::new();
        for root in order {
            manager.register_if_absent(&share_id(), rooted(root));
        }
        assert_eq!(active_root(&manager, &share_id()), "V:/", "registered as {order:?}");
    }
}

/// ❗ macOS and Linux: two mounts of one share keep the first registered, as before, and so does
/// anything on Windows that isn't a share (a cloned disk's two letters are two disks).
#[test]
fn every_other_pair_of_roots_keeps_the_one_registered_first() {
    let disk = test_volume_id("vol-clone");
    for (id, first, second) in [
        (share_id(), "/Volumes/public-1", "/Volumes/public"),
        (share_id(), "/run/user/1000/gvfs/public", "/mnt/public"),
        (disk.clone(), "/Volumes/Backup 1", "/Volumes/Backup"),
        (disk, "F:/", "E:/"),
    ] {
        for door in DOORS {
            let manager = VolumeManager::new();
            door(&manager, &id, first);
            door(&manager, &id, second);
            assert_eq!(active_root(&manager, &id), first, "{first} then {second}");
        }
    }
}

/// A pane on `//server/share/x`, or on the share's second letter, keeps listing beside the
/// letter that serves: its paths are read against the root they're spelled at.
#[tokio::test]
async fn a_path_is_served_at_the_root_it_is_spelled_at() {
    let manager = VolumeManager::new();
    for root in [UNC, "W:/", "V:/"] {
        manager.register_if_absent(&share_id(), rooted(root));
    }
    for (path, root) in [
        ("V:/", "V:/"),
        ("V:/sub/a.txt", "V:/"),
        ("W:/sub/a.txt", "W:/"),
        (UNC, UNC),
        ("//testnas.local/public/sub", UNC),
        // Nothing of this share's: the volume answers for it, as before.
        ("X:/sub", "V:/"),
        ("//testnas.local/other/sub", "V:/"),
    ] {
        let served = manager
            .resolve(share_id().as_str(), &app(path))
            .await
            .volume
            .expect("served");
        assert_eq!(&*served.root().wire(), root, "{path}");
        let inline = manager.resolve_local_only(share_id().as_str(), &app(path));
        assert_eq!(&*inline.volume.expect("served").root().wire(), root, "{path}, sync");
    }
    assert_eq!(active_root(&manager, &share_id()), "V:/", "a lookup moves nothing");
}

#[tokio::test]
async fn a_second_mount_elsewhere_is_still_served_at_the_active_root() {
    let manager = VolumeManager::new();
    manager.register(&share_id(), rooted("/Volumes/public"));
    manager.register(&share_id(), rooted("/Volumes/public-1"));
    let served = manager.resolve(share_id().as_str(), &app("/Volumes/public-1/x")).await;
    assert_eq!(&*served.volume.expect("served").root().wire(), "/Volumes/public");
}

/// ❗ `Z:` maps another share before the first one's leave is heard: both hold the letter, and the
/// leave takes it from the one that left. By the path alone it took either, so the share just
/// opened could lose its volume.
#[test]
fn a_reused_letter_is_taken_from_the_share_that_left_it() {
    let next = smb_volume_id("testnas.local", 445, "next");
    // Each manager hashes its ids its own way, so a path-only lookup picks wrong in some.
    for _ in 0..32 {
        let manager = VolumeManager::new();
        manager.register(&share_id(), rooted(LETTER));
        manager.register_if_absent(&share_id(), rooted(UNC));
        manager.register(&next, rooted(LETTER));

        let _ = manager.remove_root_where(Path::new(LETTER), |id| *id == share_id());
        assert_eq!(active_root(&manager, &share_id()), UNC);
        assert_eq!(active_root(&manager, &next), LETTER);
        // Heard twice: nothing left to take, ❌ never the new share's.
        let _ = manager.remove_root_where(Path::new(LETTER), |id| *id == share_id());
        assert_eq!(active_root(&manager, &next), LETTER);
    }
}

/// Every mapping makes this pair, so it's no news for the log.
#[test]
fn a_shares_letter_beside_its_unc_root_is_no_warning() {
    let level = |id: &VolumeId, a: &str, b: &str| super::identity_conflict_level(id, &app(a), &app(b));
    assert_eq!(level(&share_id(), UNC, LETTER), log::Level::Info);
    assert_eq!(level(&share_id(), "V:/", LETTER), log::Level::Info);
    assert_eq!(level(&test_volume_id("vol-clone"), "E:/", "F:/"), log::Level::Warn);
}

/// A volume that can't move keeps serving where it is rather than losing its registration.
#[test]
fn a_backend_that_cant_move_stays_at_its_root() {
    let manager = VolumeManager::new();
    manager.register(&share_id(), Arc::new(InMemoryVolume::new("public").with_root(UNC)));
    manager.register_if_absent(&share_id(), rooted(LETTER));
    assert_eq!(active_root(&manager, &share_id()), UNC);
    assert!(
        manager.find_by_app_root(&app(LETTER)).is_some(),
        "the letter is known all the same"
    );
}
