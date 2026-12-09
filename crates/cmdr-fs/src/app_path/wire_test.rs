//! The wire text: a row text read through the listed doors hands back the same bytes, so a
//! carrier that held a `String` (a `FileEntry.path`, a `FileEntry.name`) and now holds the
//! typed value sends, stores, logs, and compares exactly what it did.

use std::borrow::Cow;

use proptest::prelude::*;

use super::super::*;
use crate::app_name;
use crate::log_private::LogPrivate;

fn escape_range(c: u32) -> char {
    char::from_u32(c).expect("plane 16 private use is a scalar value")
}

/// Row path texts a listing makes: canonical, a root with its `/`, loose bridge shapes an
/// archive or a Windows native row carries, and literal escape-range code points of both
/// alphabets.
fn row_paths() -> Vec<String> {
    vec![
        "/".to_string(),
        "/t0/nested/deep.txt".to_string(),
        "/inbox/12:00 notes.txt".to_string(),
        "/inbox/back\\slash.txt".to_string(),
        format!("/x/caf{}", escape_range(0x10_FEE9)),
        format!("/x/{}a", escape_range(0x10_E800)),
        format!("sftp://u@h:22/srv/x{}", escape_range(0x10_FEFF)),
        "sftp://u@h:22/".to_string(),
        "nfs://nas:2049/volume1%2Fdata/".to_string(),
        "mtp://mtp-0-1/65537/DCIM/IMG_1.JPG".to_string(),
        "dir/drop.txt".to_string(),
        "a".to_string(),
        "/a//b/".to_string(),
        "C:\\x\\a.zip\\dir".to_string(),
        "//x".to_string(),
    ]
}

fn row_names() -> Vec<String> {
    vec![
        "plain.txt".to_string(),
        "caf\u{e9}.txt".to_string(),
        ".bashrc".to_string(),
        "12:00 notes".to_string(),
        "back\\slash".to_string(),
        "foo\\..".to_string(),
        format!("caf{}.txt", escape_range(0x10_FEFF)),
        format!("caf{}.txt", escape_range(0x10_FE80)),
        format!("caf{}.txt", escape_range(0x10_E800)),
        [0x10_FEF4, 0x10_FE8F, 0x10_FEBB, 0x10_FEBF]
            .into_iter()
            .map(escape_range)
            .collect(),
    ]
}

#[test]
fn a_listed_row_path_hands_back_its_own_text_on_the_wire() {
    for text in row_paths() {
        let row = AppPath::from_listed_row(&text).unwrap_or_else(|e| panic!("{text:?}: {e}"));
        assert_eq!(row.wire(), text.as_str(), "{text:?}");
        assert!(*row == *text.as_str(), "{text:?} compares equal to its own text");
        let json = serde_json::to_string(&row.into_owned()).expect("serializes");
        assert_eq!(json, serde_json::to_string(&text).expect("serializes"), "{text:?}");
    }
}

#[test]
fn a_listed_row_name_hands_back_its_own_text_on_the_wire() {
    for text in row_names() {
        let name = AppName::from_listed_text(&text).unwrap_or_else(|e| panic!("{text:?}: {e}"));
        assert_eq!(name.wire(), text.as_str(), "{text:?}");
        assert_eq!(name.to_text().as_deref(), Ok(text.as_str()), "{text:?}");
        let owned = name.into_owned();
        assert!(owned == text, "{text:?} compares equal to its own text");
        let json = serde_json::to_string(&owned).expect("serializes");
        assert_eq!(json, serde_json::to_string(&text).expect("serializes"), "{text:?}");
        let back: AppNameBuf = serde_json::from_str(&json).expect("reads back");
        assert_eq!(back, owned, "{text:?}");
    }
}

/// A name that isn't Unicode text (a raw byte) is stored and sent as its own escaped spelling,
/// with escapes live, and reads back as the same name, ❌ never a U+FFFD look-alike.
#[test]
fn a_name_that_isnt_unicode_text_round_trips_as_its_own_escaped_spelling() {
    let name = AppNameBuf::from_native_bytes(b"caf\xe9").expect("one plain name");
    assert_eq!(name.to_text().as_deref(), Ok(name.as_str()));
    assert_eq!(name.wire(), name.as_str());
    assert!(!name.wire().contains('\u{FFFD}'));
    let back = AppName::from_listed_text(&name.wire())
        .expect("reads back")
        .into_owned();
    assert_eq!(back, name);
}

/// The text comparisons are exact by text, as the `String` was: ❌ never the component-wise
/// `Eq` two app paths share.
#[test]
fn a_text_comparison_is_exact_by_the_wire_text() {
    let path = AppPath::from_listed_row("/a/b").expect("a row");
    assert!(*path == *"/a/b");
    assert!(path.as_ref() == "/a/b");
    assert!("/a/b" == path.as_ref());
    assert!(*path != *"/a/b/");
    assert!(*path == Cow::Borrowed("/a/b"));
    let name = app_name!("a.txt").to_owned();
    assert!(name == "a.txt");
    assert!("a.txt" == name);
    let owned_text = String::from("a.txt");
    assert!(name == owned_text);
    assert!(owned_text == name);
    assert!(name != "A.txt");
}

/// A log line marks an app path or name exactly as it marked the `String` it replaced.
#[test]
fn a_log_marks_a_typed_value_as_it_marked_its_text() {
    for text in row_paths() {
        let row = AppPath::from_listed_row(&text).expect("a row");
        assert_eq!(
            format!("{:?}", LogPrivate::path(&*row)),
            format!("{:?}", LogPrivate::path(&text)),
            "{text:?}"
        );
    }
    for text in row_names() {
        let name = AppName::from_listed_text(&text).expect("a name");
        assert_eq!(
            format!("{}", LogPrivate::file_name(&*name)),
            format!("{}", LogPrivate::file_name(&text)),
            "{text:?}"
        );
    }
}

/// Any text a listed door accepts hands back the same bytes on the wire.
fn row_text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("/".to_string()),
        Just("\\".to_string()),
        Just(".".to_string()),
        Just(":".to_string()),
        Just("C:".to_string()),
        Just("sftp://u@h:22/".to_string()),
        "[a-z]{1,3}",
        (0x10_E800u32..=0x10_EFFF).prop_map(|c| escape_range(c).to_string()),
        (0x10_FE80u32..=0x10_FEFF).prop_map(|c| escape_range(c).to_string()),
        Just("\u{e9}".to_string()),
    ];
    prop::collection::vec(piece, 1..8).prop_map(|pieces| pieces.concat())
}

proptest! {
    #[test]
    fn any_listed_row_path_wires_its_own_text(text in row_text()) {
        if let Ok(row) = AppPath::from_listed_row(&text) {
            prop_assert_eq!(row.wire(), Cow::Borrowed(text.as_str()));
        }
    }

    #[test]
    fn any_listed_row_name_wires_its_own_text(text in row_text()) {
        if let Ok(name) = AppName::from_listed_text(&text) {
            prop_assert_eq!(name.wire(), Cow::Borrowed(text.as_str()));
        }
    }
}
