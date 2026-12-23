use std::fs;
use std::path::Path;

use super::*;
use crate::dir_read::{walk, walk_sizes};
use crate::metadata::{CarriedMetadata, StagedItem, StagedTimes, apply_staged};
use crate::testing::{FolderIds, TestDir, hide_links_under, skip_without_symlinks, symlink};
use crate::volume::descent::MAX_WALK_DEPTH;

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
    for ids in [FolderIds::Kept, FolderIds::MadeUpPerPath] {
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
        for (name, other) in [("one", "two"), ("two", "one")] {
            fs::create_dir_all(top.join(name)).expect("mkdir");
            fs::write(top.join(name).join(format!("{name}.txt")), name).expect("write");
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

/// Folders of one name and one date, nested as deep as a person might, on a mount with no ids
/// to tell them apart.
#[test]
fn nested_folders_of_one_name_and_one_date_are_all_walked() {
    let dir = TestDir::new("hidden_loops_same");
    let mut deepest = dir.to_path_buf();
    for _ in 0..LAPS_WITHOUT_AN_ID {
        deepest.push("backup");
    }
    fs::create_dir_all(&deepest).expect("mkdir");
    fs::write(deepest.join("note.txt"), b"x").expect("write");
    let date = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let times = StagedTimes {
        modified: Some(date),
        accessed: None,
    };
    for folder in deepest.ancestors().take(LAPS_WITHOUT_AN_ID) {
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
        .take(LAPS_WITHOUT_AN_ID)
        .collect::<Vec<_>>()
        .iter()
        .rev()
    {
        let Entering::Into(Some(next)) = place.enter(folder, &same) else {
            panic!("a real folder goes in");
        };
        place = next;
    }
    assert_eq!(place.ids.depth(), LAPS_WITHOUT_AN_ID);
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
    deepest.extend(std::iter::repeat_n("loop", LAPS_WITHOUT_AN_ID + 2));
    fs::create_dir_all(&deepest).expect("mkdir");
    fs::create_dir(dir.join("album").join("link")).expect("mkdir");
    let date = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let times = StagedTimes {
        modified: Some(date),
        accessed: None,
    };
    for folder in deepest.ancestors().take(LAPS_WITHOUT_AN_ID + 3) {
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
