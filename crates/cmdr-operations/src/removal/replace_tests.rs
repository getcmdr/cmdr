use std::fs;

use super::*;
use cmdr_fs::testing::{TestDir, skip_without_symlinks, symlink};

/// A name in other capitals or another Unicode form is the same file where the drive says so, and
/// another file (or none) where it doesn't.
#[test]
fn a_name_in_another_spelling_is_whatever_the_drive_makes_of_it() {
    if skip_without_symlinks() {
        return;
    }
    for (stands, spelled) in [("photo.jpg", "PHOTO.JPG"), ("caf\u{e9}.jpg", "cafe\u{301}.jpg")] {
        let dir = TestDir::new("replace_other_spelling");
        let place = dir.join(stands);
        fs::write(&place, b"it").unwrap();
        symlink(dir.join(spelled), dir.join("link")).unwrap();
        let one_file = dir.join(spelled).exists();
        let expected = if one_file {
            Replacing::WouldLoseIt
        } else {
            Replacing::Unrelated
        };
        assert_eq!(replacing_locally(&dir.join("link"), &place), expected, "{spelled}");
        // And with the place spelled the other way, which is how a clash names it.
        if one_file {
            symlink(&place, dir.join("straight")).unwrap();
            let other_way = replacing_locally(&dir.join("straight"), &dir.join(spelled));
            assert_eq!(other_way, Replacing::WouldLoseIt, "{spelled}");
        }
    }
}

/// Without ids, the same path is still the same file, and names that fold together may be one.
#[test]
fn without_ids_a_path_can_prove_the_loss_but_never_the_difference() {
    if skip_without_symlinks() {
        return;
    }
    let dir = TestDir::new("replace_no_ids");
    let (place, other) = (dir.join("photo.jpg"), dir.join("other.jpg"));
    fs::write(&place, b"it").unwrap();
    fs::write(&other, b"other").unwrap();
    symlink(&place, dir.join("to_it")).unwrap();
    symlink(&other, dir.join("elsewhere")).unwrap();
    symlink(dir.join("gone.jpg"), dir.join("dangling")).unwrap();
    let _unknown = cmdr_fs::testing::hide_identity_of(&[&place, &other]);
    let asked = |link: &str| replacing_locally(&dir.join(link), &place);
    assert_eq!(asked("to_it"), Replacing::WouldLoseIt);
    assert_eq!(asked("elsewhere"), Replacing::CantTell);
    assert_eq!(asked("dangling"), Replacing::Unrelated, "nothing is no file at all");
}

/// Reached through a linked folder, a relative target still counts from where the link really is.
#[test]
fn a_relative_link_is_read_from_the_folder_it_really_sits_in() {
    if skip_without_symlinks() {
        return;
    }
    let dir = TestDir::new("replace_relative");
    fs::create_dir_all(dir.join("deep").join("album")).unwrap();
    fs::write(dir.join("deep").join("photo.jpg"), b"it").unwrap();
    fs::write(dir.join("photo.jpg"), b"another").unwrap();
    symlink(dir.join("deep").join("album"), dir.join("shortcut")).unwrap();
    let up: PathBuf = ["..", "photo.jpg"].iter().collect();
    symlink(up, dir.join("deep").join("album").join("link")).unwrap();
    let link = dir.join("shortcut").join("link");
    let place = dir.join("deep").join("photo.jpg");
    assert_eq!(replacing_locally(&link, &place), Replacing::WouldLoseIt);
    assert_eq!(replacing_locally(&link, &dir.join("photo.jpg")), Replacing::Unrelated);
}

/// A link kept inside the folder it would replace, leading out of it, loses nothing it leads to.
#[test]
fn a_link_out_of_the_folder_it_would_replace_is_unrelated() {
    if skip_without_symlinks() {
        return;
    }
    let dir = TestDir::new("replace_from_inside");
    fs::create_dir_all(dir.join("x")).unwrap();
    fs::write(dir.join("x").join("inside.txt"), b"in").unwrap();
    fs::write(dir.join("outside.txt"), b"out").unwrap();
    let link = dir.join("x").join("x");
    symlink(dir.join("outside.txt"), &link).unwrap();
    assert_eq!(replacing_locally(&link, &dir.join("x")), Replacing::Unrelated);
    fs::remove_file(&link).unwrap();
    symlink("inside.txt", &link).unwrap();
    assert_eq!(replacing_locally(&link, &dir.join("x")), Replacing::WouldLoseIt);
}

#[test]
fn what_is_no_link_cant_be_followed() {
    let dir = TestDir::new("replace_no_link");
    fs::write(dir.join("a.txt"), b"a").unwrap();
    fs::write(dir.join("b.txt"), b"b").unwrap();
    let answer = replacing_locally(&dir.join("a.txt"), &dir.join("b.txt"));
    assert_eq!(answer, Replacing::CantTell);
}

/// A target no disk could hold leads nowhere, ❌ never "can't tell": a name too long, and on Windows
/// a drive that isn't there and a name with characters it doesn't take.
#[test]
fn a_link_to_a_place_that_cant_exist_is_broken() {
    if skip_without_symlinks() {
        return;
    }
    let dir = TestDir::new("replace_impossible");
    let place = dir.join("photo.jpg");
    fs::write(&place, b"it").unwrap();
    let mut targets = vec![PathBuf::from("x".repeat(300))];
    if cfg!(windows) {
        let free = ('D'..='Z').rev().map(|letter| format!("{letter}:\\"));
        let free = free.into_iter().find(|drive| !Path::new(drive).exists());
        targets.push(PathBuf::from(free.expect("a drive letter nobody uses")).join("photo.jpg"));
        targets.push(PathBuf::from("what?.jpg"));
    }
    for (nth, target) in targets.iter().enumerate() {
        let link = dir.join(format!("link {nth}"));
        symlink(target, &link).unwrap();
        assert_eq!(replacing_locally(&link, &place), Replacing::Unrelated, "{target:?}");
    }
}

/// A mount that numbers its entries afresh at each look (sshfs) still has one entry at one path.
#[test]
fn one_path_is_one_entry_though_its_id_changed() {
    let dir = TestDir::new("replace_new_ids");
    let (photo, other) = (dir.join("photo.jpg"), dir.join("other.jpg"));
    fs::write(&photo, b"it").unwrap();
    fs::write(&other, b"other").unwrap();
    let mut place = LocalPlace::find(&photo).unwrap();
    let id_now = place.id.take();
    place.id = FileId::at(&other, Follow::NotLinks);
    assert!(place.id != id_now, "the double's id is another one");
    assert!(place.is(&place.at.clone(), id_now));
}
