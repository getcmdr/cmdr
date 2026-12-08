//! `FileEntry.label`: a row whose shown name isn't a file name (`FileEntry::labeled`).

use super::*;

fn wire_name(row: &FileEntry) -> String {
    let json = serde_json::to_value(row).expect("a row serializes");
    json["name"].as_str().expect("the wire's name is text").to_owned()
}

/// A ref named `feature/foo` lists as its label on the wire, byte for byte what the `String`
/// name sent, while `name` is the path's own last name.
#[test]
fn a_labeled_row_sends_its_label_as_name_and_keeps_its_last_name() {
    let row =
        FileEntry::labeled_at_text("feature/foo", "/r/.git/branches/feature/foo", true, false).expect("a ref row");
    assert_eq!(row.name, "foo");
    assert_eq!(row.listed_name(), "feature/foo");
    assert_eq!(wire_name(&row), "feature/foo");
    assert_eq!(row.path.wire(), "/r/.git/branches/feature/foo");
}

#[test]
fn an_unlabeled_row_lists_by_its_name() {
    let row = FileEntry::test_row("a.txt", "/x/a.txt", false, false);
    assert_eq!(row.label, None);
    assert_eq!(row.listed_name(), "a.txt");
    assert_eq!(wire_name(&row), "a.txt");
}

/// A root has no last name: a device's or a scheme root's row is named by its label when
/// that's one plain name, else by a scheme root's authority, and no row stands at a root with
/// neither.
#[test]
fn a_root_row_is_named_by_its_label_or_refused() {
    let row = FileEntry::labeled_at_text("Pixel 7", "sftp://host", true, false).expect("a root row");
    assert_eq!(
        (row.name.wire(), row.listed_name()),
        ("Pixel 7".into(), "Pixel 7".into())
    );
    let row = FileEntry::labeled_at_text("Office/Main", "sftp://host", true, false).expect("a scheme root");
    assert_eq!(
        (row.name.wire(), row.listed_name()),
        ("host".into(), "Office/Main".into()),
        "a scheme root stands on its authority"
    );
    assert!(matches!(
        FileEntry::labeled_at_text("Office/Main", "/", true, false),
        Err(NotARow::Name(_))
    ));
    assert!(matches!(
        FileEntry::labeled_at_text("x", "/a/../b", true, false),
        Err(NotARow::Path(_))
    ));
}

/// The flags a name decides read the label, as they read the `String` name the row held.
#[test]
fn a_labeled_rows_flags_read_its_label() {
    let row = FileEntry::labeled_at_text(".hidden tag", "/r/tags/x", true, false).expect("a row");
    assert!(row.is_hidden);
    let row = FileEntry::labeled_at_text("v1.app", "/r/tags/x", true, false).expect("a row");
    assert!(row.is_package);
    let row = FileEntry::labeled_at_text("v1", "/r/tags/x.app", true, false).expect("a row");
    assert!(!row.is_package, "the path's last name decides nothing a label shows");
}

/// The label never crosses back: `Deserialize` leaves it `None`, so an unlabeled row
/// round-trips as before.
#[test]
fn deserialize_leaves_the_label_unset() {
    let row = FileEntry::test_row("a.txt", "/x/a.txt", false, false);
    let back: FileEntry = serde_json::from_value(serde_json::to_value(&row).expect("serializes")).expect("reads");
    assert_eq!((back.label, back.name.wire()), (None, "a.txt".into()));
}

/// A listing skips and counts a labeled row no row can hold, as it skips a plain one.
#[test]
fn a_listing_skips_a_labeled_row_no_row_can_hold() {
    let before = skipped_listed_rows();
    assert!(FileEntry::labeled_or_skipped("Office/Main", "/", true, false).is_none());
    assert!(skipped_listed_rows() > before);
    let row = FileEntry::labeled_or_skipped("stash@{0}: WIP on a/b", "/r/stash/0", true, false).expect("a stash row");
    assert_eq!(
        (row.name.wire(), row.listed_name()),
        ("0".into(), "stash@{0}: WIP on a/b".into())
    );
}
