//! The in-flight ledger's record lines, byte for byte, and how a record states and
//! matches a path. A local or mount record keeps native `PathBuf`s (the local
//! engine's own bookkeeping) and a volume-space one the app path its producer
//! addressed the volume with, so these pin that nothing about the log's format
//! moves with either. #1225.

use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor};

use super::*;

/// A POSIX volume's path text as the app path a volume engine holds for it.
fn volume_path(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Posix).expect("a POSIX volume path")
}

/// `text` as the unnormalized value a caller's bridge made of it (a trailing `/`, a `//`,
/// a `.` or `..` kept), so the matching pins below ask exactly what they asked when
/// `names` took `std::path` values.
fn bridged(text: &str) -> std::borrow::Cow<'_, AppPath> {
    AppPath::legacy_unchecked(Path::new(text))
}

/// A record of `kind` at `path` in `home`, every path in the space that home keeps.
fn item(kind: ItemKind<PathBuf>, home: ItemHome, path: &str) -> Record {
    let in_home = |text: &str| match home {
        ItemHome::VolumeSpace { .. } => RecordPath::App(volume_path(text)),
        ItemHome::Local | ItemHome::Mount { .. } => RecordPath::Native(cmdr_fs::native_text::os_path_buf(text)),
    };
    Record::Tracked(TrackedItem {
        kind: kind.map_destination(|destination| in_home(destination.to_str().expect("text"))),
        path: in_home(path),
        home: home.clone(),
    })
}

/// Each home's line, exactly as the log writes it, decoding back to itself.
#[test]
fn a_record_line_is_byte_identical_and_decodes_to_itself() {
    let cases = [
        (
            item(
                ItemKind::Temp,
                ItemHome::Local,
                "/Users/test_user_1/a b/c.txt.cmdr-tmp-1",
            ),
            r#"{"kind":"temp","home":"local","path":"/Users/test_user_1/a b/c.txt.cmdr-tmp-1"}"#,
        ),
        (
            item(
                ItemKind::FileAside {
                    destination: PathBuf::from("photos/cafe\u{0301}.jpg"),
                    expected_size: 7,
                },
                ItemHome::Mount {
                    volume_id: "usb-1".to_string(),
                },
                "photos/.cafe\u{0301}.jpg.cmdr-aside-1",
            ),
            "{\"kind\":\"file_aside\",\"destination\":\"photos/cafe\u{0301}.jpg\",\"expected_size\":7,\
             \"home\":{\"mount\":{\"volume_id\":\"usb-1\"}},\"path\":\"photos/.cafe\u{0301}.jpg.cmdr-aside-1\"}",
        ),
        (
            item(
                ItemKind::Temp,
                ItemHome::VolumeSpace {
                    volume_id: "smb-testnas".to_string(),
                },
                "/srv/a\\b/c:d.cmdr-tmp-2",
            ),
            r#"{"kind":"temp","home":{"volume_space":{"volume_id":"smb-testnas"}},"path":"/srv/a\\b/c:d.cmdr-tmp-2"}"#,
        ),
        (
            Record::Legacy(RecordedTemp::Local(PathBuf::from("/tmp/x.cmdr-tmp-3"))),
            r#""/tmp/x.cmdr-tmp-3""#,
        ),
    ];
    for (record, line) in cases {
        assert_eq!(record.encode().as_deref(), Some(line));
        let decoded = match &record {
            Record::Tracked(_) => Record::Tracked(serde_json::from_str(line).expect("decodes")),
            Record::Legacy(_) => Record::Legacy(serde_json::from_str(line).expect("decodes")),
        };
        assert_eq!(decoded, record);
    }
}

/// A volume's own records, line for line: the `+`-era volume partial, a volume-space aside
/// with its destination, and a name holding an escape-range code point as literal text.
/// Each decodes to itself.
#[test]
fn a_volume_record_line_is_byte_identical_and_decodes_to_itself() {
    let cases = [
        (
            Record::Legacy(RecordedTemp::OnVolume(VolumeTemp {
                volume_id: "smb-testnas".to_string(),
                path: volume_path("/srv/x.cmdr-tmp-4"),
            })),
            r#"{"volume_id":"smb-testnas","path":"/srv/x.cmdr-tmp-4"}"#,
        ),
        (
            item(
                ItemKind::VolumeAside {
                    destination: PathBuf::from("/srv/a b/c\u{0301}.txt"),
                },
                ItemHome::VolumeSpace {
                    volume_id: "smb-testnas".to_string(),
                },
                "/srv/a b/.c\u{0301}.txt.cmdr-temp-5",
            ),
            "{\"kind\":\"volume_aside\",\"destination\":\"/srv/a b/c\u{0301}.txt\",\
             \"home\":{\"volume_space\":{\"volume_id\":\"smb-testnas\"}},\
             \"path\":\"/srv/a b/.c\u{0301}.txt.cmdr-temp-5\"}",
        ),
        (
            item(
                ItemKind::Landing {
                    destination: PathBuf::from("/srv/caf\u{10FEE9}.txt"),
                    expected_size: 9,
                },
                ItemHome::VolumeSpace {
                    volume_id: "sftp-testnas".to_string(),
                },
                "/srv/caf\u{10FEE9}.txt.cmdr-tmp-6",
            ),
            "{\"kind\":\"landing\",\"destination\":\"/srv/caf\u{10FEE9}.txt\",\"expected_size\":9,\
             \"home\":{\"volume_space\":{\"volume_id\":\"sftp-testnas\"}},\
             \"path\":\"/srv/caf\u{10FEE9}.txt.cmdr-tmp-6\"}",
        ),
    ];
    for (record, line) in cases {
        assert_eq!(record.encode().as_deref(), Some(line));
        let decoded = match &record {
            Record::Tracked(_) => Record::Tracked(serde_json::from_str(line).expect("decodes")),
            Record::Legacy(_) => Record::Legacy(serde_json::from_str(line).expect("decodes")),
        };
        assert_eq!(decoded, record);
    }
}

/// A volume record whose name isn't Unicode text gets a line holding its escaped spelling
/// (escapes live), and the ledger reads that line back to the same app path, so the sweep
/// finds the very file: lossless, ❌ never a missing record or a lossy look-alike.
#[test]
#[cfg(unix)]
fn a_volume_record_whose_name_is_not_text_round_trips_as_its_escaped_spelling() {
    let path = AppPathBuf::from_native_posix(b"/srv/caf\xE9.cmdr-tmp-7", PathFlavor::Posix).expect("a POSIX path");
    let tracked = Record::Tracked(TrackedItem {
        kind: ItemKind::Temp,
        home: ItemHome::VolumeSpace {
            volume_id: "smb-testnas".to_string(),
        },
        path: RecordPath::App(path.clone()),
    });
    let line = tracked.encode().expect("a line");
    assert!(!line.contains('\u{FFFD}'), "{line}");
    assert_eq!(
        Record::Tracked(serde_json::from_str(&line).expect("decodes")),
        tracked,
        "the ledger reads the line back to the same app path"
    );
    let legacy = Record::Legacy(RecordedTemp::OnVolume(VolumeTemp {
        volume_id: "smb-testnas".to_string(),
        path,
    }));
    let line = legacy.encode().expect("a line");
    assert_eq!(Record::Legacy(serde_json::from_str(&line).expect("decodes")), legacy);
}

/// A mount-homed record states its path relative to the mount root through
/// `Path::strip_prefix`, which matches by components, so a trailing `/` (or a `.`)
/// on the absolute path vanishes from the record, and `names` matches either
/// spelling. A path off the root is kept whole. Today's answers; the typed path
/// normalizes the same way, so the record stays the same. #1225.
#[test]
fn a_mount_record_states_its_path_by_components() {
    let home = RecordHome::mount("usb-1", Path::new("/Volumes/USB"));
    assert_eq!(home.record_path(Path::new("/Volumes/USB/a/b")), PathBuf::from("a/b"));
    assert_eq!(home.record_path(Path::new("/Volumes/USB/a/b/")), PathBuf::from("a/b"));
    assert_eq!(home.record_path(Path::new("/Volumes/USB/./a/b")), PathBuf::from("a/b"));
    assert_eq!(
        home.record_path(Path::new("/Volumes/USB-1/a")),
        PathBuf::from("/Volumes/USB-1/a")
    );

    let record = item(
        ItemKind::Temp,
        ItemHome::Mount {
            volume_id: "usb-1".to_string(),
        },
        "a/b",
    );
    let root = &bridged("/Volumes/USB");
    assert!(record.names("usb-1", root, &bridged("/Volumes/USB/a/b")));
    assert!(record.names("usb-1", root, &bridged("/Volumes/USB/a/b/")));
    assert!(!record.names("usb-1", root, &bridged("/Volumes/USB/a/b/c")));
    assert!(!record.names("usb-2", root, &bridged("/Volumes/USB/a/b")));
}

/// A volume-space record keeps the path as given, and matches by the app path's
/// component equality (`PathBuf`'s, on this host), so `/a/b/` names the `/a/b` record. #1225.
#[test]
fn a_volume_space_record_matches_by_components() {
    let record = item(
        ItemKind::Temp,
        ItemHome::VolumeSpace {
            volume_id: "smb-testnas".to_string(),
        },
        "/srv/a/b",
    );
    let unused_root = &bridged("/");
    assert!(record.names("smb-testnas", unused_root, &bridged("/srv/a/b")));
    assert!(record.names("smb-testnas", unused_root, &bridged("/srv/a/b/")));
    assert!(record.names("smb-testnas", unused_root, &bridged("/srv//a/./b")));
    assert!(!record.names("smb-testnas", unused_root, &bridged("/srv/a/../a/b")));
}
