//! The two shared readings of app text, on this host.

use super::{last_name, of_native, parse, parse_on_volume};

#[test]
fn text_reads_as_the_app_path_it_spells_normalized() {
    let root = if cfg!(windows) { "C:/" } else { "/" };
    let text = format!("{root}test_dir/a/./");
    let path = parse(&text).expect("an absolute app path");
    assert_eq!(path.wire(), format!("{root}test_dir/a"));
    assert!(parse("relative/x").is_err());
    assert!(parse("").is_err());
    assert!(
        parse(&format!("{root}a/../b")).is_err(),
        "a `..` is the typed-path door's to answer"
    );
}

/// A native path the OS reported reads back as the app text [`parse`] takes, so a resolved
/// place compares with the rows and roots spelled in app text (#1430).
#[test]
fn a_native_answer_reads_back_as_app_text_parse_takes() {
    let dir = crate::testing::TestDir::new("app-text-of-native");
    let text = of_native(&dir).expect("the temp folder has an app spelling");
    assert!(!text.starts_with(r"\\?\"), "{text}");
    assert_eq!(parse(&text).expect("reads back").wire(), text);
    assert_eq!(of_native(std::path::Path::new("relative/x")), None);
}

#[test]
fn a_phones_or_shares_posix_path_reads_on_any_host() {
    let path = parse_on_volume("/DCIM/Camera/a.jpg").expect("a POSIX path on any volume");
    assert_eq!(path.wire(), "/DCIM/Camera/a.jpg");
    assert_eq!(last_name("/DCIM/Camera/a.jpg").as_deref(), Some("a.jpg"));
}

#[test]
fn a_scheme_path_reads_and_names_its_last_name() {
    assert_eq!(last_name("mtp://dev-1/1/DCIM/a.jpg").as_deref(), Some("a.jpg"));
}

#[test]
fn text_that_names_no_place_reads_as_nothing() {
    assert!(parse_on_volume("relative/x").is_err());
    assert!(
        parse_on_volume("/a/../b").is_err(),
        "a `..` is the typed-path door's to answer"
    );
    assert_eq!(last_name("/"), None);
}

/// Regression (#1430): Windows' `realpath` (`std::fs::canonicalize`) answers the verbatim
/// `\\?\C:\…`, and its lossy text reached the index as a scope no row matched, so a search of
/// the current folder found nothing. The crossing [`super::of_native`] takes reads a native
/// answer back as the app path it names: pinned here in either flavor, on every host.
#[test]
fn a_native_answer_reads_back_as_its_app_path_in_either_flavor() {
    use crate::app_path::{AppPathBuf, PathFlavor};
    use std::path::Path;

    let of_native_as = |native: &Path, flavor| {
        AppPathBuf::from_native_as(native, flavor)
            .ok()
            .map(|app| app.wire().into_owned())
    };

    let windows = [
        (r"\\?\C:\Users\test_user_1\src", "C:/Users/test_user_1/src"),
        (r"C:\Users\test_user_1\src", "C:/Users/test_user_1/src"),
        (r"\\?\UNC\testnas.local\share\x", "//testnas.local/share/x"),
        (r"\\?\C:\", "C:/"),
    ];
    for (native, app) in windows {
        assert_eq!(
            of_native_as(Path::new(native), PathFlavor::Windows).as_deref(),
            Some(app),
            "{native}"
        );
    }
    assert_eq!(
        of_native_as(Path::new("/private/tmp/x"), PathFlavor::Posix).as_deref(),
        Some("/private/tmp/x")
    );
    // A device path names no app path: the caller keeps what it had.
    assert_eq!(
        of_native_as(Path::new(r"\\?\Volume{1234}\x"), PathFlavor::Windows),
        None
    );
}

/// [`super::realpath`] resolves a real folder to app text this host's [`super::parse`] reads.
#[test]
fn a_real_folders_realpath_is_app_text() {
    let dir = crate::testing::AppTestDir::new("app-text-realpath");
    let real = super::realpath(&dir.app_path().wire()).expect("an existing folder resolves");
    assert!(super::parse(&real).is_ok(), "{real} reads as an app path");
    assert!(!real.starts_with(r"\\?\"), "{real}");
}
