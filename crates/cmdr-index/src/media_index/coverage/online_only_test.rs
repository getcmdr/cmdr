//! The per-folder counts of photos only the cloud has: what each kind of pass may change.

use std::collections::HashSet;

use cmdr_fs::testing::test_volume_id;

use super::*;

fn counts(rows: &[(&str, u64)]) -> HashMap<String, u64> {
    rows.iter().map(|(dir, count)| (dir.to_string(), *count)).collect()
}

fn folders(of: &[&str]) -> Vec<String> {
    of.iter().map(|dir| dir.to_string()).collect()
}

#[test]
fn before_a_pass_asked_the_number_is_unknown_not_zero() {
    let vol = test_volume_id("online-only-unasked");
    assert!(cached(&vol).is_none());
    assert_eq!(subtrees(&vol, &folders(&["/a"])), [None]);

    // A tick saw three folders, not the drive, so it can't start the count.
    let walked = HashSet::from(["/a".to_string()]);
    patch_walked_dirs(&vol, WalkedDirs::for_test(&walked), &counts(&[("/a", 3)]));
    assert!(cached(&vol).is_none());

    // A pass that found none did ask.
    replace(&vol, HashMap::new());
    assert_eq!(subtrees(&vol, &folders(&["/a"])), [Some(0)]);
    forget(&vol);
}

#[test]
fn a_folder_counts_everything_below_it() {
    let vol = test_volume_id("online-only-subtrees");
    replace(&vol, counts(&[("/a", 1), ("/a/b", 2), ("/c", 4)]));
    assert_eq!(cached(&vol).expect("asked").total, 7);
    assert_eq!(
        subtrees(&vol, &folders(&["/", "/a", "/a/b", "/d"])),
        [Some(7), Some(3), Some(2), Some(0)]
    );
    forget(&vol);
}

#[test]
fn a_tick_replaces_only_the_folders_it_walked() {
    let vol = test_volume_id("online-only-patch");
    replace(&vol, counts(&[("/a", 5), ("/b", 2), ("/c", 1)]));
    // `/a` lost four to downloads, all of `/b` came down, and nobody walked `/c`.
    let walked = HashSet::from(["/a".to_string(), "/b".to_string()]);
    patch_walked_dirs(&vol, WalkedDirs::for_test(&walked), &counts(&[("/a", 1)]));
    let now = cached(&vol).expect("asked");
    assert_eq!(now.per_folder, counts(&[("/a", 1), ("/c", 1)]));
    assert_eq!(now.total, 2);
    assert_eq!(subtrees(&vol, &folders(&["/"])), [Some(2)], "the sums follow");
    forget(&vol);
}

#[test]
fn a_photo_freed_mid_pass_is_added_and_an_excluded_folder_is_dropped() {
    let vol = test_volume_id("online-only-edit");
    replace(&vol, counts(&[("/a", 1)]));
    add(&vol, &counts(&[("/a", 1), ("/b", 1)]));
    assert_eq!(cached(&vol).expect("asked").total, 3);
    forget_folders(&vol, &|dir| dir == "/a");
    assert_eq!(cached(&vol).expect("asked").per_folder, counts(&[("/b", 1)]));
    forget(&vol);
}
