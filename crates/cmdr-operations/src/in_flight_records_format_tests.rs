//! The in-flight ledger's record lines, byte for byte, and how a record states and
//! matches a path. A local or mount record keeps native `PathBuf`s (the local
//! engine's own bookkeeping) and a volume-space one the app path its producer
//! addressed the volume with, so these pin that nothing about the log's format
//! moves with either.

use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor};

use super::*;

/// A POSIX volume's path text as the app path a volume engine holds for it.
fn volume_path(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Posix).expect("a POSIX volume path")
}

/// `text` as the unnormalized value a row door keeps (a trailing `/`, a `//`, a `.`), so
/// the matching pins below ask exactly what they asked when `names` took `std::path` values.
fn row_spelled(text: &str) -> std::borrow::Cow<'_, AppPath> {
    AppPath::from_listed_row(text).expect("a spelling the row door keeps")
}

/// A record of `kind` at `path` in `home`, every path in the space that home keeps.
fn item(kind: ItemKind<PathBuf>, home: ItemHome, path: &str) -> Record {
    let in_home = |text: &str| match home {
        ItemHome::VolumeSpace { .. } => RecordPath::App(volume_path(text)),
        ItemHome::Local | ItemHome::Mount { .. } => RecordPath::Native(cmdr_fs::native_text::os_path_buf(text)),
    };
    Record::Tracked(TrackedItem {
        hidden_link: false,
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
        hidden_link: false,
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

/// Every line this build writes carries the live tag after its op byte (`A2{…}`), and reads
/// back live: a byte escape stays the byte it stands for.
#[test]
#[cfg(unix)]
fn a_line_this_build_writes_is_tagged_and_reads_its_escapes_live() {
    let path = AppPathBuf::from_native_posix(b"/srv/caf\xE9.cmdr-tmp-8", PathFlavor::Posix).expect("a POSIX path");
    let record = Record::Tracked(TrackedItem {
        hidden_link: false,
        kind: ItemKind::Temp,
        home: ItemHome::VolumeSpace {
            volume_id: "sftp-testnas".to_string(),
        },
        path: RecordPath::App(path),
    });
    let line = encode_line(b'A', &record).expect("a line");
    let json = record.encode().expect("json");
    assert_eq!(line, format!("A2{json}\n").into_bytes());

    let dir = cmdr_fs::testing::TestDir::new("tagged_line");
    let log = dir.join(STORE_FILENAME);
    std::fs::write(&log, &line).expect("the ledger");
    assert_eq!(read_recorded(&log), vec![record]);
}

/// ❗ An untagged line (an earlier build's) holding an escape-range code point keeps it as
/// LITERAL text until its volume's namer reads it, goes back untagged on a re-record, and
/// over-protects meanwhile: it names the literal reading in either alphabet, so a by-name
/// reap spares it, and never the live reading's different file.
#[test]
fn an_untagged_line_keeps_an_escape_range_code_point_literal() {
    use cmdr_fs::app_path::Namer;
    const TEXT: &str = "/srv/caf\u{10FEE9}.txt.cmdr-aside-9";
    let json = format!(
        "{{\"kind\":\"volume_aside\",\"destination\":\"/srv/caf\u{10FEE9}.txt\",\
         \"home\":{{\"volume_space\":{{\"volume_id\":\"sftp-testnas\"}}}},\"path\":\"{TEXT}\"}}"
    );
    let dir = cmdr_fs::testing::TestDir::new("untagged_line");
    let log = dir.join(STORE_FILENAME);
    std::fs::write(&log, format!("A{json}\n")).expect("the ledger");
    let records = read_recorded(&log);
    let [record @ Record::Tracked(item)] = records.as_slice() else {
        panic!("one tracked record: {records:?}");
    };
    assert_eq!(item.path, RecordPath::PreFlip(TEXT.to_string()));

    for namer in [Namer::Bytes, Namer::Units] {
        let literal = AppPathBuf::from_native_text(TEXT, namer, PathFlavor::Posix).expect("literal");
        assert_eq!(item.path.in_volume(namer).as_deref(), Some(&*literal), "{namer:?}");
        assert!(record.names("sftp-testnas", &row_spelled("/"), &literal), "{namer:?}");
    }
    let live = volume_path(TEXT);
    assert!(
        !record.names("sftp-testnas", &row_spelled("/"), &live),
        "❌ never the live reading"
    );
    assert!(record.sits_in("sftp-testnas", &row_spelled("/"), &volume_path("/srv")));

    assert!(!record.is_tagged_live());
    assert_eq!(
        encode_line(b'A', record).expect("a line"),
        format!("A{json}\n").into_bytes(),
        "a re-record writes the old line back untagged"
    );
}

/// A mount-homed record states its path relative to the mount root through
/// `Path::strip_prefix`, which matches by components, so a trailing `/` (or a `.`)
/// on the absolute path vanishes from the record, and `names` matches either
/// spelling. A path off the root is kept whole. Today's answers; the typed path
/// normalizes the same way, so the record stays the same.
#[test]
fn a_mount_record_states_its_path_by_components() {
    // A stick's mount root as this host spells one: a folder on a drive on Windows, where
    // `/Volumes/USB` names nothing.
    let mount = if cfg!(windows) {
        "C:/Volumes/USB"
    } else {
        "/Volumes/USB"
    };
    let at = |rest: &str| format!("{mount}{rest}");
    let home = RecordHome::mount("usb-1", Path::new(mount));
    assert_eq!(home.record_path(Path::new(&at("/a/b"))), PathBuf::from("a/b"));
    assert_eq!(home.record_path(Path::new(&at("/a/b/"))), PathBuf::from("a/b"));
    assert_eq!(home.record_path(Path::new(&at("/./a/b"))), PathBuf::from("a/b"));
    assert_eq!(home.record_path(Path::new(&at("-1/a"))), PathBuf::from(at("-1/a")));

    let record = item(
        ItemKind::Temp,
        ItemHome::Mount {
            volume_id: "usb-1".to_string(),
        },
        "a/b",
    );
    let root = &row_spelled(mount);
    assert!(record.names("usb-1", root, &row_spelled(&at("/a/b"))));
    assert!(record.names("usb-1", root, &row_spelled(&at("/a/b/"))));
    assert!(!record.names("usb-1", root, &row_spelled(&at("/a/b/c"))));
    assert!(!record.names("usb-2", root, &row_spelled(&at("/a/b"))));
}

/// A volume-space record keeps the path as given, and matches by the app path's
/// component equality (`PathBuf`'s, on this host), so `/a/b/` names the `/a/b` record.
#[test]
fn a_volume_space_record_matches_by_components() {
    let record = item(
        ItemKind::Temp,
        ItemHome::VolumeSpace {
            volume_id: "smb-testnas".to_string(),
        },
        "/srv/a/b",
    );
    let unused_root = &row_spelled("/");
    assert!(record.names("smb-testnas", unused_root, &row_spelled("/srv/a/b")));
    assert!(record.names("smb-testnas", unused_root, &row_spelled("/srv/a/b/")));
    assert!(record.names("smb-testnas", unused_root, &row_spelled("/srv//a/./b")));
    // A climb names nothing a record can match: no app path holds one (the row door refuses it).
    assert!(AppPath::from_listed_row("/srv/a/../a/b").is_err());
}

/// ❗ A link its volume's listings hide says so in its line, and only that one does: every other
/// line stays as it was, and one without the word is no such link.
#[test]
fn a_line_says_when_its_item_may_be_a_hidden_link() {
    let home = VolumeHome::new("smb-testnas");
    let record = |home: &VolumeHome| {
        let destination = volume_path("/photos/link");
        volume_record(
            home,
            ItemKind::VolumeAside { destination },
            &volume_path("/photos/x.cmdr-temp-1"),
        )
    };
    let plain = record(&home).encode().expect("a line");
    assert!(!plain.contains("hidden_link"), "{plain}");
    let hidden = record(&home.of_a_hidden_link(true));
    let line = hidden.encode().expect("a line");
    let expected = plain
        .strip_suffix('}')
        .map(|open| format!("{open},\"hidden_link\":true}}"));
    assert_eq!(Some(line.clone()), expected);
    assert_eq!(Record::Tracked(serde_json::from_str(&line).expect("decodes")), hidden);
}
