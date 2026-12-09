//! A native path → its app path's text → the app path again names the same file, for any name
//! (#1524).

use std::path::PathBuf;

use super::super::*;

/// An absolute native path to `name`, on this host's disk.
fn native_with(name: &str) -> PathBuf {
    let folder = if PathFlavor::HOST == PathFlavor::Windows {
        "C:\\scratch"
    } else {
        "/scratch"
    };
    PathBuf::from(folder).join(name)
}

fn escape_range(c: u32) -> char {
    char::from_u32(c).expect("plane 16 private use is a scalar value")
}

/// Names a native API may hold as valid text: plain, non-ASCII, a literal code point of each
/// escape alphabet, and the four code points a literal U+10FEFF's app spelling is made of (the
/// name the escaped spelling would turn into if it were read back as literal text).
fn tricky_names() -> Vec<String> {
    vec![
        "plain.txt".to_string(),
        "caf\u{e9}.txt".to_string(),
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
fn a_native_name_round_trips_through_its_text() {
    for name in tricky_names() {
        let native = native_with(&name);
        let app = AppPathBuf::from_native(&native).expect("an absolute native path");

        let text = app.to_text().expect("every name has text");
        let back = AppPathBuf::from_text(&text).expect("its own text reads back");

        assert_eq!(back, app, "{name:?}");
        assert_eq!(back.to_native(), app.to_native(), "{name:?}");
    }
}

/// A name that isn't Unicode text has text too, its escape, which round-trips.
#[cfg(unix)]
#[test]
fn a_name_that_isnt_unicode_round_trips_through_its_text() {
    use std::os::unix::ffi::OsStrExt;
    let native = PathBuf::from(std::ffi::OsStr::from_bytes(b"/scratch/caf\xff.txt"));
    let app = AppPathBuf::from_native(&native).expect("an absolute native path");

    let text = app.to_text().expect("every name has text");
    assert_eq!(AppPathBuf::from_text(&text).expect("reads back"), app);
}

/// The wire is the text pair (#1524 follow-up): what `Serialize` writes is `to_text`, and it
/// reads back as the same path, so a row the frontend sends back names the file it came from.
#[test]
fn the_wire_writes_and_reads_the_text_pair() {
    for name in tricky_names() {
        let app = AppPathBuf::from_native(&native_with(&name)).expect("an absolute native path");
        let json = serde_json::to_string(&app).expect("serializes");
        let text = app.to_text().expect("every name has text");
        assert_eq!(json, serde_json::to_string(&*text).expect("serializes"), "{name:?}");
        let back: AppPathBuf = serde_json::from_str(&json).expect("its own text reads back");
        assert_eq!(back, app, "{name:?}");
        assert_eq!(
            AppPathBuf::from_text(&text).expect("the door reads it too"),
            back,
            "{name:?}"
        );
    }
}

/// A name that isn't Unicode text writes its own escaped spelling, ❌ never a U+FFFD
/// look-alike that could name another file.
#[cfg(unix)]
#[test]
fn a_name_that_isnt_unicode_crosses_the_wire_as_its_escaped_spelling() {
    use std::os::unix::ffi::OsStrExt;
    let native = PathBuf::from(std::ffi::OsStr::from_bytes(b"/scratch/caf\xff.txt"));
    let app = AppPathBuf::from_native(&native).expect("an absolute native path");
    let json = serde_json::to_string(&app).expect("serializes");
    assert_eq!(json, serde_json::to_string(app.as_str()).expect("serializes"));
    assert!(!json.contains('\u{FFFD}'), "{json}");
}

#[cfg(unix)]
mod any_bytes {
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    use proptest::prelude::*;

    use super::super::super::*;

    /// Bytes weighted toward what breaks a round trip: escape-range code points' UTF-8 (`F4 8F
    /// BA..BF xx`), lone high bytes, and plain ASCII.
    fn name_bytes() -> impl Strategy<Value = Vec<u8>> {
        let piece = prop_oneof![
            Just(vec![b'a']),
            Just(vec![0xF4, 0x8F, 0xBB, 0xBF]),
            Just(vec![0xF4, 0x8F, 0xBA, 0x80]),
            Just(vec![0xF4, 0x8E, 0xA0, 0x80]),
            Just(vec![0xC3, 0xA9]),
            (0x80u8..=0xFF).prop_map(|b| vec![b]),
        ];
        prop::collection::vec(piece, 1..6).prop_map(|pieces| pieces.concat())
    }

    proptest! {
        #[test]
        fn any_native_name_round_trips_through_its_text(name in name_bytes()) {
            let mut bytes = b"/scratch/".to_vec();
            bytes.extend_from_slice(&name);
            let native = PathBuf::from(std::ffi::OsStr::from_bytes(&bytes));
            let app = AppPathBuf::from_native(&native).expect("an absolute native path");

            let text = app.to_text().expect("every name has text");
            let back = AppPathBuf::from_text(&text).expect("its own text reads back");
            prop_assert_eq!(back.to_native().expect("local"), native);
        }
    }
}
