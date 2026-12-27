use super::*;
use cmdr_fs::app_path::{AppPathBuf, PathFlavor};

#[test]
fn a_root_of_plain_text_is_stored_as_its_own_text() {
    for root in ["/", "/Volumes/NAS share", "mtp://pixel-7a1b/65537", "adb://R58M1234/"] {
        let path = AppPathBuf::parse(root, PathFlavor::Posix).expect("a canonical root");
        assert_eq!(stored_text(&path), path.wire());
        assert!(
            matches!(stored_text(&path), Cow::Borrowed(_)),
            "the text of {root} is borrowed"
        );
    }
}

// A root that isn't Unicode text is stored as its escaped wire text, the key a pane sends,
// ❌ never a lossy look-alike.
#[test]
fn a_root_that_isnt_unicode_text_is_stored_as_its_escaped_wire_text() {
    let native = b"/Volumes/caf\xe9";
    let path = AppPathBuf::from_native_posix(native, PathFlavor::Posix).expect("an absolute path");
    assert_ne!(
        path.wire(),
        "/Volumes/caf\u{FFFD}",
        "the app path spells the byte losslessly"
    );
    assert_eq!(stored_text(&path), path.wire());
}

// A root literally named with an escape-range character is stored as its escaped spelling (four
// byte escapes), which names that literal name, ❌ never the character read as an escape.
#[test]
fn a_root_holding_a_literal_escape_range_character_is_stored_as_its_escaped_spelling() {
    let literal = "/Volumes/x\u{10FEE9}";
    let path = AppPathBuf::from_native_posix(literal.as_bytes(), PathFlavor::Posix).expect("an absolute path");
    assert_eq!(stored_text(&path), path.wire());
    assert_ne!(
        stored_text(&path),
        literal,
        "the literal character is escaped as literal"
    );
}

// Stored local text with no escape opens what it spells, byte for byte, a non-canonical shape
// included, and with no copy.
#[test]
fn stored_local_text_without_an_escape_is_its_own_native_path() {
    const { assert!(cmdr_fs::app_path::ESCAPES_LIVE, "this pin is the live half") };
    for text in ["/Users/x/caf\u{e9}", "/Users/x/", "C:/x\\y"] {
        let native = local_path(text).expect("every text without an escape has a native spelling");
        assert!(matches!(native, Cow::Borrowed(_)), "{text:?} crosses with no copy");
        assert_eq!(native.as_os_str(), text);
    }
}

// Stored text holding an escape crosses through `to_native`, so the OS gets the byte the walk
// met, ❌ never the escape's own UTF-8; text no OS path spells is `None`.
#[cfg(unix)]
#[test]
fn stored_local_text_holding_an_escape_opens_the_native_name_it_stands_for() {
    use std::os::unix::ffi::OsStrExt;
    let native = local_path("/Volumes/x\u{10FEE9}/y").expect("a canonical escaped path");
    assert_eq!(native.as_os_str().as_bytes(), b"/Volumes/x\xe9/y");
    assert_eq!(local_path("/Volumes/x\u{10FEE9}/y/"), None, "not canonical");
    assert_eq!(local_path("/Volumes/x\u{10E800}"), None, "the other OS's alphabet");
}

// `native_name` and `native_child` are each other's inverse, so a row's name leads back to the
// file it was read from (#2037).
#[cfg(any(unix, windows))]
#[test]
fn a_rows_name_leads_back_to_the_child_it_was_read_from() {
    #[cfg(unix)]
    let odd = {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(b"caf\xe9.txt".to_vec())
    };
    #[cfg(windows)]
    let odd = {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[0x61, 0xD800, 0x62])
    };
    let cwd = std::env::current_dir().expect("cwd");
    let folder = cwd.join(&odd);
    // The last is a literal escape-range character, which is a name of its own.
    for name in [odd.clone(), "caf\u{e9}.txt".into(), "x\u{10FEE9}".into()] {
        for folder in [&cwd, &folder] {
            // Compared as the index keys them: Windows has two forms for one path.
            let child = native_child(folder, &native_name(&name));
            assert_eq!(native_text(&child), native_text(&folder.join(&name)));
            assert_eq!(child.file_name(), Some(name.as_os_str()));
        }
    }
}

#[cfg(unix)]
#[test]
fn a_local_root_crosses_to_its_native_bytes_and_a_device_root_to_none() {
    use std::os::unix::ffi::OsStrExt;
    let native = b"/Volumes/caf\xe9";
    let path = AppPathBuf::from_native_posix(native, PathFlavor::Posix).expect("an absolute path");
    assert_eq!(native_root(&path).expect("a local root").as_os_str().as_bytes(), native);
    let phone = AppPathBuf::parse("mtp://pixel-7a1b/65537", PathFlavor::Posix).expect("a canonical root");
    assert_eq!(native_root(&phone), None);
}

#[test]
fn a_windows_root_holding_an_unpaired_surrogate_is_stored_as_its_escaped_spelling_too() {
    let units: Vec<u16> = "C:\\x".encode_utf16().chain([0xD800]).collect();
    let path = AppPathBuf::from_native_windows(&units, PathFlavor::Windows).expect("a drive path");
    assert_eq!(stored_text(&path), path.wire());
    assert!(!stored_text(&path).contains('\u{FFFD}'));
}

/// A volume's root is the row-spelled text of the path its registration got
/// (`LocalPosixVolume::on_mount`), so a mount reported as `/Volumes/X/` must still open
/// where the OS opens it: the local walker ran there before the root was typed.
#[cfg(unix)]
#[test]
fn a_row_spelled_root_the_os_reads_as_one_place_crosses_to_that_place() {
    use cmdr_fs::volume::{InMemoryVolume, Volume as _};
    use std::path::Path;
    // `with_root` keeps its text as spelled, the way `LocalPosixVolume::on_mount` does.
    let root_of = |text: &str| InMemoryVolume::new("Drive").with_root(text);
    for (text, native) in [
        ("/Volumes/X/", "/Volumes/X"),
        ("/Volumes/./X", "/Volumes/X"),
        ("/", "/"),
    ] {
        assert_eq!(
            native_root(root_of(text).root()).as_deref(),
            Some(Path::new(native)),
            "{text}"
        );
    }
    // A `..` is a volume's question, never the text's: no root holds one (the row door, which
    // `with_root` reads a fixture's text at, refuses it before a volume exists).
    assert!(cmdr_fs::app_path::AppPathBuf::from_native_row(Path::new("/Volumes/X/../Y")).is_err());
}

#[test]
fn stored_text_reads_back_as_its_own_place_or_none_never_a_look_alike() {
    assert_eq!(app_path_of("/Volumes/s/a").expect("canonical").wire(), "/Volumes/s/a");
    assert_eq!(
        app_path_of("adb://R58").expect("a bare scheme root").wire(),
        "adb://R58/"
    );
    // The wire reads text in the host's flavor, where `/Volumes/…` is no place on Windows.
    let (unfolded, folded) = if PathFlavor::HOST == PathFlavor::Windows {
        ("D:/s//a/", "D:/s/a")
    } else {
        ("/Volumes/s//a/", "/Volumes/s/a")
    };
    assert_eq!(app_path_of(unfolded).expect("folded").wire(), folded);
    // A canonical escape stays the row's own text.
    let lone = "/Volumes/s/x\u{10FEFF}";
    assert_eq!(app_path_of(lone).expect("canonical").wire(), lone);
    // Non-canonical escapes would respell to `/Volumes/s/xé`, another folder.
    assert!(app_path_of("/Volumes/s/x\u{10FEC3}\u{10FEA9}").is_none());
    assert!(app_path_of("/Volumes/s/../x").is_none());
}

#[cfg(unix)]
#[test]
fn a_native_unicode_path_is_its_own_text_borrowed_in_both_unicode_forms() {
    // `é` precomposed (NFC) and decomposed (NFD): APFS keeps whichever the name was made
    // with, and the index stores those bytes untouched.
    for text in [
        "/Users/test_user_1/caf\u{e9}.txt",
        "/Users/test_user_1/cafe\u{301}.txt",
        "/",
        "/Volumes/NAS share/a b",
        // Shapes the OS opens but an app path folds: kept as spelled, as always stored.
        "/Volumes/X/",
        "/a//b",
        "relative/x",
    ] {
        let got = native_text(Path::new(text));
        assert_eq!(got, text);
        assert!(matches!(got, Cow::Borrowed(_)), "{text} is borrowed");
    }
    let name = native_name(OsStr::new("cafe\u{301}"));
    assert_eq!(name, "cafe\u{301}");
    assert!(matches!(name, Cow::Borrowed(_)));
}

// A native name that isn't Unicode text, or holds a literal escape-range code point, is stored
// by its lossless app spelling (the escaped text a pane sends), ❌ never a lossy look-alike, and a
// path under it too, its shape kept; `local_path` opens the native bytes again.
#[cfg(unix)]
#[test]
fn a_native_name_the_app_path_spells_with_an_escape_is_stored_losslessly() {
    use std::os::unix::ffi::OsStrExt;
    let bytes = OsStr::from_bytes(b"/Volumes/caf\xe9");
    assert_eq!(native_text(Path::new(bytes)), "/Volumes/caf\u{10FEE9}");
    assert_eq!(native_name(OsStr::from_bytes(b"caf\xe9")), "caf\u{10FEE9}");
    assert_eq!(
        local_path("/Volumes/caf\u{10FEE9}").map(|p| p.as_os_str().as_bytes().to_vec()),
        Some(bytes.as_bytes().to_vec()),
        "the stored text opens the native name again"
    );
    // A literal escape-range code point is escaped as literal (its UTF-8 bytes, one escape each).
    let literal = "/Volumes/x\u{10FEE9}";
    let spelled = native_text(Path::new(literal));
    assert_ne!(spelled, literal);
    assert_eq!(local_path(&spelled).as_deref(), Some(Path::new(literal)));
    let name = native_name(OsStr::new("x\u{10FEE9}"));
    assert_eq!(
        local_path(&format!("/{name}")).as_deref(),
        Some(Path::new("/x\u{10FEE9}"))
    );
}

#[cfg(windows)]
#[test]
fn a_native_windows_path_is_stored_in_the_app_spelling() {
    for (native, text) in [
        (r"D:\src\cmdr\x", "D:/src/cmdr/x"),
        (r"D:\src/cmdr\x", "D:/src/cmdr/x"),
        (r"\\?\D:\src\x", "D:/src/x"),
        (r"C:\", "C:/"),
        (r"\\testnas.local\share\x", "//testnas.local/share/x"),
    ] {
        assert_eq!(native_text(Path::new(native)), text, "{native}");
    }
    // A root crosses in its PLAIN form, which the host's mount answers compare against.
    for (root, native) in [("D:/src", r"D:\src"), ("//testnas.local/s", r"\\testnas.local\s\")] {
        let root = AppPathBuf::parse(root, PathFlavor::Windows).expect("a canonical root");
        assert_eq!(native_root(&root).expect("a local root").as_os_str(), native);
    }
    let already = native_text(Path::new("D:/src/x"));
    assert!(matches!(already, Cow::Borrowed("D:/src/x")), "app spelling is borrowed");
}
