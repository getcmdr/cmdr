//! The Linux arm against the real `trash` crate: where an item lands, and that a restore
//! leaves no record behind. Each test removes what it trashed, even on a panic.

use super::*;
use cmdr_fs::testing::TestDir;
use std::fs;

/// Removes a trashed item and its record on drop.
struct Landed(Option<PathBuf>);

impl Drop for Landed {
    fn drop(&mut self) {
        if let Some(item) = &self.0 {
            if let Some(record) = xdg::record_of(item) {
                let _ = fs::remove_file(record);
            }
            let _ = fs::remove_dir_all(item).or_else(|_| fs::remove_file(item));
        }
    }
}

#[test]
fn a_trashed_file_reports_where_it_landed() {
    let dir = TestDir::new("linux_trash_landed");
    let file = dir.join("landed.txt");
    fs::write(&file, "content").unwrap();

    let landed = Landed(move_to_trash_sync(&file).unwrap());
    let in_trash = landed.0.as_deref().expect("the XDG layout shows where it landed");
    assert!(fs::symlink_metadata(&file).is_err(), "it left its folder");
    assert_eq!(
        fs::read_to_string(in_trash).unwrap(),
        "content",
        "{}",
        in_trash.display()
    );
    assert!(xdg::record_of(in_trash).is_some(), "its record sits beside it");
}

#[test]
fn a_second_trash_of_the_same_name_lands_in_its_own_slot() {
    let dir = TestDir::new("linux_trash_twice");
    let file = dir.join("twice.txt");
    fs::write(&file, "first").unwrap();
    let first = Landed(move_to_trash_sync(&file).unwrap());
    fs::write(&file, "second").unwrap();
    let second = Landed(move_to_trash_sync(&file).unwrap());

    let (first, second) = (first.0.as_deref().unwrap(), second.0.as_deref().unwrap());
    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(first).unwrap(), "first");
    assert_eq!(fs::read_to_string(second).unwrap(), "second");
}

#[test]
fn a_restore_renames_the_folder_back_and_drops_its_record() {
    let dir = TestDir::new("linux_trash_restore");
    let folder = dir.join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("inner.txt"), "x").unwrap();

    let mut landed = Landed(move_to_trash_sync(&folder).unwrap());
    let in_trash = landed.0.clone().expect("a location");
    let record = xdg::record_of(&in_trash).expect("a record");

    // What the rollback runner does: one rename back, then the tidy-up.
    fs::rename(&in_trash, &folder).unwrap();
    landed.0 = None;
    forget_restored(&in_trash);
    assert_eq!(fs::read_to_string(folder.join("inner.txt")).unwrap(), "x");
    assert!(
        fs::symlink_metadata(&record).is_err(),
        "the desktop's trash lists nothing gone"
    );
}
