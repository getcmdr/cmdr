//! `FileEntry::listed_or_skipped` and the one-row refusal (`NotARow`).

use super::*;

/// ❗ A hostile listing's row no row can hold is skipped and counted, ❌ never failing the
/// folder (loud rule 2); a plain row lists as `from_listed_text` makes it.
#[test]
fn a_row_no_row_can_hold_is_skipped_and_counted() {
    let before = skipped_listed_rows();
    for (name, path) in [("..", "/top/.."), ("a/b", "/top/a/b"), ("ok.txt", "/a/../ok.txt")] {
        assert!(
            FileEntry::listed_or_skipped(name, path, false, false).is_none(),
            "{name:?}"
        );
    }
    assert!(skipped_listed_rows() >= before + 3);
    let row = FileEntry::listed_or_skipped("ok.txt", "/top/ok.txt", false, false).expect("a plain row");
    assert_eq!(
        (row.name.wire(), row.path.wire()),
        ("ok.txt".into(), "/top/ok.txt".into())
    );
}

#[test]
fn a_refused_row_answers_a_one_row_call_as_invalid_name() {
    let name = FileEntry::from_listed_text("a/b", "/top/a/b", false, false).expect_err("a refusal");
    assert!(matches!(
        name.into_volume_error(),
        crate::volume::VolumeError::InvalidName(_)
    ));
    let path = FileEntry::from_listed_text("b", "/a/../b", false, false).expect_err("a refusal");
    assert!(matches!(
        path.into_volume_error(),
        crate::volume::VolumeError::InvalidName(_)
    ));
}
