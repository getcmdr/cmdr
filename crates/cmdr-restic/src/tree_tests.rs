use super::{child, entry_of, permissions_of};
use crate::test_fixtures::app;
use cmdr_fs::app_path::AppPathBuf;
use rustic_core::jiff::Timestamp;
use rustic_core::repofile::{Metadata, Node, NodeType, Tree};
use std::ffi::OsStr;
#[cfg(unix)] // Only the non-UTF-8 name cells build a raw byte name.
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Go's `os.ModeDir` and `os.ModeSetuid`: what restic stores in a node's mode
/// next to the permission bits.
const GO_MODE_DIR: u32 = 1 << 31;
const GO_MODE_SETUID: u32 = 1 << 23;

fn node(name: &OsStr, node_type: NodeType, meta: Metadata) -> Node {
    Node::new_node(name, node_type, meta)
}

fn file(name: &str, size: u64) -> Node {
    node(
        // allowed-native-text: `rustic_core` takes a node's name as an `OsStr` (its API), not an app path
        OsStr::new(name),
        NodeType::File,
        Metadata {
            size,
            mode: Some(0o644),
            ..Metadata::default()
        },
    )
}

fn tree(nodes: Vec<Node>) -> Tree {
    Tree { nodes }
}

const DIR: &str = "/r/Browse snapshots/latest/Users";

fn dir() -> AppPathBuf {
    app(DIR)
}

#[test]
fn a_file_lists_with_its_size_date_mode_and_owner() {
    let mut n = file("notes.txt", 1_234);
    n.meta.mtime = Some("2026-10-12T19:00:03.5Z".parse::<Timestamp>().expect("time"));
    n.meta.user = Some("test_user_3".to_string());
    n.meta.group = Some("staff".to_string());

    let entry = entry_of(&n, &dir()).expect("a plain row");
    assert_eq!(entry.name, "notes.txt");
    assert_eq!(entry.path, format!("{DIR}/notes.txt"));
    assert!(!entry.is_directory && !entry.is_symlink);
    assert_eq!(entry.size, Some(1_234));
    assert_eq!(
        entry.modified_at,
        Some(1_791_831_603),
        "whole seconds, like every backend"
    );
    assert_eq!(entry.permissions, 0o644);
    assert_eq!((entry.owner.as_str(), entry.group.as_str()), ("test_user_3", "staff"));
}

#[test]
fn a_directory_lists_as_one_without_a_size() {
    let n = node(
        OsStr::new("Users"),
        NodeType::Dir,
        Metadata {
            size: 0,
            mode: Some(GO_MODE_DIR | 0o755),
            ..Metadata::default()
        },
    );
    let entry = entry_of(&n, &dir()).expect("a plain row");
    assert!(entry.is_directory);
    assert_eq!(entry.size, None);
}

/// ❗ Restic stores Go `os.FileMode` bits, and only the low nine are POSIX
/// permissions. Reporting the raw value would put garbage on every copied file,
/// and the setuid bit is dropped on purpose: a restore shouldn't recreate a
/// setuid binary.
#[test]
fn the_mode_is_the_permission_bits_alone() {
    assert_eq!(permissions_of(Some(GO_MODE_DIR | 0o755)), 0o755);
    assert_eq!(permissions_of(Some(GO_MODE_SETUID | 0o755)), 0o755);
    assert_eq!(permissions_of(Some(0o600)), 0o600);
    // No mode recorded: the "no permission concept" sentinel, ❌ never a
    // plausible made-up default.
    assert_eq!(permissions_of(None), 0);
}

#[test]
fn a_symlink_is_a_row_of_its_own_and_never_followed() {
    let n = node(
        OsStr::new("current"),
        NodeType::from_link(Path::new("/Users/test_user_3")),
        Metadata {
            size: 12,
            ..Metadata::default()
        },
    );
    let entry = entry_of(&n, &dir()).expect("a plain row");
    assert!(entry.is_symlink);
    assert!(!entry.is_directory, "a link to a folder is still not a folder here");
}

#[test]
fn devices_fifos_and_sockets_are_plain_rows_with_no_bytes() {
    for node_type in [
        NodeType::Dev { device: 1 },
        NodeType::Chardev { device: 2 },
        NodeType::Fifo,
        NodeType::Socket,
    ] {
        let n = node(
            OsStr::new("special"),
            node_type,
            Metadata {
                size: 99,
                ..Metadata::default()
            },
        );
        let entry = entry_of(&n, &dir()).expect("a plain row");
        assert!(!entry.is_directory && !entry.is_symlink);
        assert_eq!(entry.size, Some(0));
    }
}

#[test]
fn a_date_before_1970_is_left_out() {
    let mut n = file("old.txt", 1);
    n.meta.mtime = Some("1969-07-20T20:17:00Z".parse::<Timestamp>().expect("time"));
    assert_eq!(entry_of(&n, &dir()).expect("a plain row").modified_at, None);
}

#[test]
fn odd_names_pass_through_as_stored() {
    let long = "x".repeat(255);
    for name in ["Cafe\u{301}.txt", "with  two spaces", " leading", long.as_str()] {
        let entry = entry_of(&file(name, 1), &dir()).expect("a plain row");
        assert_eq!(entry.name, name);
        assert_eq!(entry.path, format!("{DIR}/{name}"));
        let listing = tree(vec![file(name, 1)]);
        let found = child(&listing, name);
        assert!(found.is_some(), "{name:?} is found by its stored name");
    }
}

/// A Linux machine's backup can hold a name that isn't UTF-8 (#1898). It lists by its byte
/// escapes, as `LocalPosixVolume` lists one, and that row name finds its own node, so two
/// names that differ only in their invalid bytes list and open apart, ❌ never as one U+FFFD
/// look-alike.
#[cfg(unix)] // A raw byte name is a POSIX `OsStr`; Windows names are UTF-16.
#[test]
fn a_non_utf8_name_lists_by_its_escapes_and_opens_its_own_node() {
    let e9 = node(OsStr::from_bytes(b"caf\xe9.txt"), NodeType::File, Metadata::default());
    let e8 = file_bytes(b"caf\xe8.txt", 2);
    let row_e9 = entry_of(&e9, &dir()).expect("a plain row");
    let row_e8 = entry_of(&e8, &dir()).expect("a plain row");
    assert_eq!(
        row_e9.name,
        cmdr_fs::app_path::AppNameBuf::from_native_bytes(b"caf\xe9.txt").expect("a name")
    );
    assert_ne!(row_e9.name, row_e8.name);
    assert!(!row_e9.name.wire().contains('\u{FFFD}'));

    let listing = tree(vec![e9, e8, file("caf\u{FFFD}.txt", 3)]);
    let found = child(&listing, &row_e8.name.wire());
    assert_eq!(found.map(|n| n.meta.size), Some(2), "the row's own node");
    let lossy = child(&listing, "caf\u{FFFD}.txt");
    assert_eq!(
        lossy.map(|n| n.meta.size),
        Some(3),
        "the real U+FFFD sibling, unambiguous"
    );
}

/// A name holding a literal escape-range code point (valid UTF-8) lists escaped as literal,
/// and that row name finds it.
#[test]
fn a_literal_escape_range_name_lists_and_opens_as_itself() {
    let name = "caf\u{10FEE9}.txt";
    let row = entry_of(&file(name, 4), &dir()).expect("a plain row");
    // allowed-native-text: a test name, crossing the way the backend's own name does
    let expected = cmdr_fs::app_path::AppNameBuf::from_native_os(OsStr::new(name)).expect("a name");
    assert_eq!(row.name, expected);
    let listing = tree(vec![file(name, 4)]);
    let found = child(&listing, &row.name.wire());
    assert_eq!(found.map(|n| n.meta.size), Some(4));
}

#[cfg(unix)]
fn file_bytes(name: &[u8], size: u64) -> Node {
    node(
        OsStr::from_bytes(name),
        NodeType::File,
        Metadata {
            size,
            ..Metadata::default()
        },
    )
}

/// A name a Linux backup stores with `\` or `:` lists as one name, under its
/// folder by `/`, on every OS (`Path::join` put a `\` before it on Windows).
#[test]
fn a_name_holding_a_backslash_or_a_colon_lists_as_one_name() {
    for name in ["a\\b.txt", "12:00 notes"] {
        let entry = entry_of(&file(name, 1), &dir()).expect("a plain row");
        assert_eq!(entry.name, name);
        assert_eq!(entry.path, format!("{DIR}/{name}"));
    }
}

/// A name a hostile repo stores that isn't one plain name (`a/b`) is refused at the row:
/// re-pinned where the row is built, since a typed `FileEntry` can't hold it. A listing
/// skips and counts it (`listed_entry_of`), ❌ never failing the folder (loud rule 2).
#[test]
fn a_name_that_isnt_one_plain_name_is_refused_at_the_row() {
    let refused = entry_of(&file("a/b", 1), &dir());
    assert!(matches!(refused, Err(cmdr_fs::entry::NotARow::Name(_))), "{refused:?}");
    assert!(super::listed_entry_of(&file("a/b", 1), &dir()).is_none());
}
