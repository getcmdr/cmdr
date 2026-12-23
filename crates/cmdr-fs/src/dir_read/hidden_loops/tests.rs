use std::fs;
use std::path::Path;

use super::*;
use crate::dir_read::{walk, walk_sizes};
use crate::metadata::{CarriedMetadata, StagedItem, StagedTimes, apply_staged};
use crate::testing::{FolderIds, TestDir, hide_links_under, skip_without_symlinks, symlink};
use crate::volume::descent::MAX_WALK_DEPTH;

/// `laps_without_an_id` for a way of one folder.
const ONE_FOLDER_LAPS: usize = 16;

/// share/
///   beside/other.txt
///   album/
///     a.txt
///     sub/b.txt
///     up   -> ..          (above the walk's root)
///     here -> .
///     sub/back -> ..
///     link -> ../beside   (no loop)
fn share() -> TestDir {
    let dir = TestDir::new("hidden_loops");
    let album = dir.join("album");
    fs::create_dir_all(album.join("sub")).expect("mkdir");
    fs::create_dir(dir.join("beside")).expect("mkdir");
    fs::write(dir.join("beside").join("other.txt"), b"other").expect("write");
    fs::write(album.join("a.txt"), b"a").expect("write");
    fs::write(album.join("sub").join("b.txt"), b"bb").expect("write");
    symlink("..", album.join("up")).expect("symlink");
    symlink(".", album.join("here")).expect("symlink");
    symlink("..", album.join("sub").join("back")).expect("symlink");
    symlink(Path::new("..").join("beside"), album.join("link")).expect("symlink");
    dir
}

fn dated(folder: &Path, date: SystemTime) {
    let times = StagedTimes {
        modified: Some(date),
        accessed: None,
    };
    apply_staged(StagedItem::Path(folder), &CarriedMetadata::default(), times);
}

fn names(root: &Path, walk: &mut crate::dir_read::Walk) -> Vec<String> {
    let mut found: Vec<String> = walk
        // Far more than any fixture holds, so an endless walk fails instead of hanging.
        .take(100)
        .map(|entry| entry.expect("readable"))
        .filter(|entry| entry.depth() > 0)
        .map(|entry| {
            let under = entry.path().strip_prefix(root).expect("under the root");
            under.to_string_lossy().replace('\\', "/")
        })
        .collect();
    found.sort();
    found
}

/// #2224: each folder once, whatever the mount says of ids. A link to a folder beside isn't a
/// loop, and its files still count.
#[test]
fn a_walk_takes_each_folder_once_and_still_follows_a_link_that_is_no_loop() {
    if skip_without_symlinks() {
        return;
    }
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath, FolderIds::Repeated] {
        let dir = share();
        let _hidden = hide_links_under(&dir, ids);
        let album = dir.join("album");
        for start in [walk::<&Path>, walk_sizes::<&Path>] {
            let mut walk = start(&album);
            assert_eq!(
                names(&album, &mut walk),
                ["a.txt", "link", "link/other.txt", "sub", "sub/b.txt"],
                "{ids:?}"
            );
            assert_eq!(walk.loops_left_out(), 3, "{ids:?}: `up`, `here`, and `sub/back`");
        }
    }
}

/// Two links that lead to each other's folders: each is followed once.
#[test]
fn two_links_that_lead_to_each_other_stop_on_the_way_back() {
    if skip_without_symlinks() {
        return;
    }
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
        let dir = TestDir::new("hidden_loops_pair");
        let top = dir.join("top");
        for name in ["one", "two"] {
            fs::create_dir_all(top.join(name)).expect("mkdir");
            fs::write(top.join(name).join(format!("{name}.txt")), name).expect("write");
        }
        // Both folders first: a Windows link to a folder that isn't there yet is a file link.
        for (name, other) in [("one", "two"), ("two", "one")] {
            symlink(Path::new("..").join(other), top.join(name).join("to")).expect("symlink");
        }
        let _hidden = hide_links_under(&dir, ids);
        assert_eq!(
            names(&top, &mut walk(&top)),
            [
                "one",
                "one/one.txt",
                "one/to",
                "one/to/two.txt",
                "two",
                "two/to",
                "two/to/one.txt",
                "two/two.txt"
            ],
            "{ids:?}"
        );
    }
}

/// A share that spans filesystems repeats ids, and a snapshot has its volume's id and date: a
/// real folder with the id and date of one above it is walked.
#[test]
fn a_real_folder_with_the_id_and_date_of_one_above_it_goes_in() {
    let dir = TestDir::new("hidden_loops_repeat");
    let snapshot = dir.join("volume").join("snapshots").join("monday");
    fs::create_dir_all(&snapshot).expect("mkdir");
    fs::write(snapshot.join("only-here.txt"), b"x").expect("write");
    // The snapshot holds the empty folder the snapshots go in, as a btrfs one does.
    fs::create_dir(snapshot.join("snapshots")).expect("mkdir");

    let volume = Place::at_the_top(&dir.join("volume"));
    let facts = FolderFacts::from(&NodeStat::lstat(&dir.join("volume")).expect("stat"));
    let Entering::Into(Some(snapshots)) = volume.enter(&dir.join("volume").join("snapshots"), &FolderFacts::UNKNOWN)
    else {
        panic!("an ordinary folder goes in");
    };
    assert!(matches!(snapshots.enter(&snapshot, &facts), Entering::Into(Some(_))));
}

/// Filesystems nested under one name, each with the id of the one above it: one more lap reaches
/// that id too, so the id alone called the first real folder a loop, and a copy went without it.
#[test]
fn real_folders_of_one_name_and_one_id_are_all_walked() {
    let dir = TestDir::new("hidden_loops_nested_ids");
    let mut folder = dir.join("data");
    for level in 0..4 {
        fs::create_dir_all(&folder).expect("mkdir");
        fs::write(folder.join(format!("{level}.txt")), b"x").expect("write");
        folder.push("data");
    }
    let _hidden = hide_links_under(&dir, FolderIds::Repeated);
    let top = dir.join("data");
    let mut walk = walk(&top);
    assert_eq!(
        names(&top, &mut walk),
        [
            "0.txt",
            "data",
            "data/1.txt",
            "data/data",
            "data/data/2.txt",
            "data/data/data",
            "data/data/data/3.txt"
        ]
    );
    assert_eq!(walk.loops_left_out(), 0);
}

/// The same with nothing in the folders but each other, so one lap on holds what the last did:
/// only the dates tell them from a loop, which is one folder and has one date.
#[test]
fn bare_folders_of_one_name_and_one_id_are_all_walked() {
    let dir = TestDir::new("hidden_loops_bare_ids");
    let mut folders = vec![dir.join("data")];
    for _ in 0..4 {
        folders.push(folders[folders.len() - 1].join("data"));
    }
    fs::create_dir_all(&folders[4]).expect("mkdir");
    for (level, folder) in folders.iter().enumerate() {
        let date = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + level as u64);
        dated(folder, date);
    }
    let _hidden = hide_links_under(&dir, FolderIds::Repeated);
    let mut walk = walk(&folders[0]);
    assert_eq!(names(&folders[0], &mut walk).len(), 4);
    assert_eq!(walk.loops_left_out(), 0);
    assert!(folders.iter().all(|folder| leads_back_to(folder).is_none()));
}

/// Sixteen laps of a long name don't fit in a path on macOS, so fewer have to prove the loop,
/// or the walk runs through it until a path is too long.
#[test]
fn a_loop_through_a_long_name_is_left_out_without_ids() {
    if skip_without_symlinks() {
        return;
    }
    let dir = TestDir::new("hidden_loops_long");
    let album = dir.join("a".repeat(120));
    fs::create_dir(&album).expect("mkdir");
    fs::write(album.join("a.txt"), b"x").expect("write");
    symlink(".", album.join("u".repeat(120))).expect("symlink");
    let _hidden = hide_links_under(&dir, FolderIds::MadeUpPerPath);
    let mut walk = walk(&album);
    assert_eq!(names(&album, &mut walk), ["a.txt"]);
    assert_eq!(walk.loops_left_out(), 1);
}

/// Folders of one name and one date, nested as deep as a person might, on a mount with no ids
/// to tell them apart.
#[test]
fn nested_folders_of_one_name_and_one_date_are_all_walked() {
    let dir = TestDir::new("hidden_loops_same");
    let mut deepest = dir.to_path_buf();
    for _ in 0..ONE_FOLDER_LAPS {
        deepest.push("backup");
    }
    fs::create_dir_all(&deepest).expect("mkdir");
    fs::write(deepest.join("note.txt"), b"x").expect("write");
    let date = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let times = StagedTimes {
        modified: Some(date),
        accessed: None,
    };
    for folder in deepest.ancestors().take(ONE_FOLDER_LAPS) {
        apply_staged(StagedItem::Path(folder), &CarriedMetadata::default(), times);
    }
    let mut place = Place::at_the_top(&dir);
    place.dates = Descent::root(Some(date));
    let same = FolderFacts {
        id: None,
        modified: Some(date),
    };
    for folder in deepest
        .ancestors()
        .take(ONE_FOLDER_LAPS)
        .collect::<Vec<_>>()
        .iter()
        .rev()
    {
        let Entering::Into(Some(next)) = place.enter(folder, &same) else {
            panic!("a real folder goes in");
        };
        place = next;
    }
    assert_eq!(place.ids.depth(), ONE_FOLDER_LAPS);
}

/// The laps are held against each other, and the folder itself may show more than they do: Samba
/// leaves a relative link out of a listing where it dangles along the path as given (seen on
/// 4.19.5 through GVFS), and the loop beside one was walked a lap too far.
#[test]
fn a_loop_whose_laps_show_less_than_the_folder_is_still_one() {
    let dir = TestDir::new("hidden_loops_fewer");
    let mut deepest = dir.join("album");
    // As many laps as the proof asks for past the first: a real chain, since a link can't be
    // made to list differently along the way.
    deepest.extend(std::iter::repeat_n("loop", ONE_FOLDER_LAPS + 2));
    fs::create_dir_all(&deepest).expect("mkdir");
    fs::create_dir(dir.join("album").join("link")).expect("mkdir");
    let date = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let times = StagedTimes {
        modified: Some(date),
        accessed: None,
    };
    for folder in deepest.ancestors().take(ONE_FOLDER_LAPS + 3) {
        apply_staged(StagedItem::Path(folder), &CarriedMetadata::default(), times);
    }
    let album = Place::at_the_top(&dir.join("album"));
    let lap = dir.join("album").join("loop");
    let facts = FolderFacts::from(&NodeStat::lstat(&lap).expect("stat"));
    assert!(matches!(album.enter(&lap, &facts), Entering::LoopsBack));

    // One entry the folder above lacks, and it's a folder of its own.
    fs::write(lap.join("own.txt"), b"x").expect("write");
    apply_staged(StagedItem::Path(&lap), &CarriedMetadata::default(), times);
    assert!(matches!(album.enter(&lap, &facts), Entering::Into(Some(_))));
}

/// With nothing to tell folders apart, the walk ends at the depth backstop with an error,
/// ❌ never silently short.
#[test]
fn a_folder_that_says_nothing_ends_at_the_depth_backstop() {
    let dir = TestDir::new("hidden_loops_deep");
    let mut place = Place::at_the_top(&dir);
    let mut folder = dir.to_path_buf();
    for _ in 0..MAX_WALK_DEPTH {
        folder.push("d");
        let Entering::Into(Some(next)) = place.enter(&folder, &FolderFacts::UNKNOWN) else {
            panic!("within the backstop");
        };
        place = next;
    }
    folder.push("d");
    assert!(matches!(place.enter(&folder, &FolderFacts::UNKNOWN), Entering::TooDeep));
    assert_eq!(OsErrorClass::of_io(&too_deep_error()), Some(OsErrorClass::LinkLoop));
}

/// A known local disk shows its links, so a walk there checks nothing per folder.
#[test]
fn a_local_disk_asks_nothing() {
    let dir = TestDir::new("hidden_loops_local");
    let device = crate::file_identity::device_of(&fs::metadata(&dir).expect("stat"));
    assert!(LoopGuard::default().start(&dir, device).is_none());
}

/// An Overwrite clears the folder it replaced with this: walked, a link back up would take the
/// files beside that folder. Nothing goes, so what the caller set aside is still whole.
#[test]
fn removing_a_folder_with_a_link_back_up_refuses_and_leaves_it_whole() {
    if skip_without_symlinks() {
        return;
    }
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
        let dir = share();
        let _hidden = hide_links_under(&dir, ids);
        let album = dir.join("album");
        // A folder that holds the links, and one that is one.
        for doomed in [album.clone(), album.join("up")] {
            let refused = crate::dir_read::remove_dir_all(&doomed).expect_err("a loop is refused");
            assert_eq!(OsErrorClass::of_io(&refused), Some(OsErrorClass::LinkLoop), "{ids:?}");
            assert!(album.join("a.txt").exists() && album.join("sub").join("b.txt").exists());
            assert!(dir.join("beside").join("other.txt").exists());
        }
    }
}

/// A mount that isn't a known local disk but shows its links: they go as links.
#[test]
fn removing_a_folder_whose_links_show_takes_the_links_alone() {
    if skip_without_symlinks() {
        return;
    }
    let dir = share();
    let _mount = crate::testing::mount_showing_links_under(&dir);
    crate::dir_read::remove_dir_all(dir.join("album")).expect("removed");
    assert!(!dir.join("album").exists());
    assert!(dir.join("beside").join("other.txt").exists());
}
