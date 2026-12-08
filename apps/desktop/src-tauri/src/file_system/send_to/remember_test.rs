//! Which picks "Send to" remembers, and what counts as a folder for it.

use cmdr_fs::file_extension::NameKind;

use super::remember::{PickedFrom, kind_by_name, rows_hold_a_folder, should_remember};

#[test]
fn send_to_and_other_are_always_remembered() {
    for rows_hold_a_folder in [false, true] {
        assert!(should_remember(PickedFrom::SendTo, rows_hold_a_folder));
        assert!(should_remember(PickedFrom::Other, rows_hold_a_folder));
    }
}

#[test]
fn a_listed_app_is_remembered_only_for_a_folder() {
    assert!(should_remember(PickedFrom::Listed, true));
    assert!(!should_remember(PickedFrom::Listed, false));
}

/// A package is an item macOS shows as a file: `Notes.rtfd` alone is files, whether the
/// answer comes from the name or from macOS (#772's review: the two paths disagreed).
#[test]
fn a_package_counts_as_a_file() {
    assert!(!rows_hold_a_folder([NameKind::Package]));
    assert!(!rows_hold_a_folder([NameKind::File, NameKind::Package]));
    assert!(rows_hold_a_folder([NameKind::File, NameKind::Folder]));
    assert!(!rows_hold_a_folder([]));
}

/// Before macOS answers, the menu reads the right-clicked row's kind off its name: the
/// frontend's `isDirectory` is true for a package, which must still count as a file.
#[test]
fn a_package_read_off_its_name_is_not_a_folder() {
    assert!(!rows_hold_a_folder([kind_by_name("Notes.rtfd", true)]));
    assert!(!rows_hold_a_folder([kind_by_name("Test Editor.app", true)]));
    assert!(rows_hold_a_folder([kind_by_name("Photos", true)]));
    assert!(!rows_hold_a_folder([kind_by_name("photo.jpg", false)]));
}
