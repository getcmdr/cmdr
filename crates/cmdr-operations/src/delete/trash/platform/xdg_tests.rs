//! The XDG trash layout against folders shaped like one, so the slot rules are pinned on
//! every OS. Linux's own arm (`linux_tests.rs`) checks them against the `trash` crate.

use super::*;
use cmdr_fs::testing::TestDir;
use std::fs;

/// What the `trash` crate does for one item: claim a record, then move the item in.
fn crate_style_trash(trash: &Path, original: &Path, encoded: &str) -> Slot {
    let slot = next_free_slot(trash, original.file_name().unwrap()).unwrap();
    fs::create_dir_all(slot.info.parent().unwrap()).unwrap();
    fs::create_dir_all(slot.item.parent().unwrap()).unwrap();
    fs::write(
        &slot.info,
        format!("[Trash Info]\nPath={encoded}\nDeletionDate=2026-12-15T17:00:00\n"),
    )
    .unwrap();
    fs::rename(original, &slot.item).unwrap();
    slot
}

#[test]
fn a_missing_trash_folder_answers_the_first_try() {
    let dir = TestDir::new("xdg_missing_trash");
    let trash = dir.join(".Trash-1000");
    let slot = next_free_slot(&trash, OsStr::new("a.txt")).unwrap();
    assert_eq!(slot.item, trash.join("files/a.txt"));
    assert_eq!(slot.info, trash.join("info/a.txt.trashinfo"));
}

#[test]
fn a_taken_name_moves_on_to_the_first_free_try_like_the_crate() {
    let dir = TestDir::new("xdg_taken");
    let trash = dir.join("Trash");
    fs::create_dir_all(trash.join("files")).unwrap();
    fs::create_dir_all(trash.join("info")).unwrap();
    // `a.txt` has a record, `a.txt.2` only an entry (both block a try), `a.txt.4` is beyond a gap.
    fs::write(trash.join("info/a.txt.trashinfo"), "[Trash Info]\n").unwrap();
    fs::write(trash.join("files/a.txt.2"), "").unwrap();
    fs::write(trash.join("files/a.txt.4"), "").unwrap();
    let slot = next_free_slot(&trash, OsStr::new("a.txt")).unwrap();
    assert_eq!(slot.item, trash.join("files/a.txt.3"));
    assert_eq!(slot.info, trash.join("info/a.txt.3.trashinfo"));
}

#[test]
fn a_claimed_slot_holds_the_item_its_record_names() {
    let dir = TestDir::new("xdg_holds");
    let trash = dir.join("Trash");
    let original = dir.join("my notes %.txt");
    fs::write(&original, "x").unwrap();
    let encoded = format!("{}/my%20notes%20%25.txt", dir.display());
    let slot = crate_style_trash(&trash, &original, &encoded);
    assert!(holds(&slot, &original));
    assert!(
        !holds(&slot, &dir.join("other.txt")),
        "a record naming another path isn't ours"
    );
}

#[test]
fn a_slot_without_its_item_or_a_valid_record_holds_nothing() {
    let dir = TestDir::new("xdg_holds_nothing");
    let trash = dir.join("Trash");
    let original = dir.join("a.txt");
    let slot = slot_at(&trash, OsStr::new("a.txt"), 1);
    fs::create_dir_all(slot.info.parent().unwrap()).unwrap();
    fs::create_dir_all(slot.item.parent().unwrap()).unwrap();
    let record = format!("[Trash Info]\nPath={}\n", original.display());
    fs::write(&slot.info, &record).unwrap();
    assert!(!holds(&slot, &original), "no item in files/");
    fs::write(&slot.item, "").unwrap();
    assert!(holds(&slot, &original));
    fs::write(&slot.info, format!("[Other]\nPath={}\n", original.display())).unwrap();
    assert!(!holds(&slot, &original), "not a trash record");
    fs::write(&slot.info, "[Trash Info]\nPath=/a%2\n").unwrap();
    assert!(!holds(&slot, &original), "a broken escape");
}

#[test]
fn percent_decoding_keeps_non_utf8_bytes() {
    assert_eq!(percent_decode(b"/a%FF%2fb").unwrap(), b"/a\xff/b");
    assert_eq!(percent_decode(b"%zz"), None);
    assert_eq!(percent_decode(b"%4"), None);
}

#[test]
fn the_record_of_an_item_in_each_trash_shape_is_found() {
    let dir = TestDir::new("xdg_record_of");
    for trash in [dir.join("Trash"), dir.join(".Trash-1000"), dir.join(".Trash/1000")] {
        fs::create_dir_all(trash.join("files")).unwrap();
        fs::create_dir_all(trash.join("info")).unwrap();
        fs::write(trash.join("info/a.txt.2.trashinfo"), "[Trash Info]\nPath=/a.txt\n").unwrap();
        assert_eq!(
            record_of(&trash.join("files/a.txt.2")),
            Some(trash.join("info/a.txt.2.trashinfo")),
            "{}",
            trash.display()
        );
    }
}

#[test]
fn a_plain_folder_called_files_is_never_mistaken_for_a_trash() {
    let dir = TestDir::new("xdg_not_a_trash");
    // A project folder with `files/` and `info/` beside each other, even a `.trashinfo`-named file.
    for folder in [dir.join("project"), dir.join(".Trash-me"), dir.join("x/1000")] {
        fs::create_dir_all(folder.join("files")).unwrap();
        fs::create_dir_all(folder.join("info")).unwrap();
        fs::write(folder.join("info/a.txt.trashinfo"), "[Trash Info]\nPath=/a.txt\n").unwrap();
        assert_eq!(record_of(&folder.join("files/a.txt")), None, "{}", folder.display());
    }
    // A trash-shaped folder whose `info/` entry isn't a record.
    let trash = dir.join("Trash");
    fs::create_dir_all(trash.join("info")).unwrap();
    fs::write(trash.join("info/b.txt.trashinfo"), "notes").unwrap();
    assert_eq!(record_of(&trash.join("files/b.txt")), None);
}
