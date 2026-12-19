//! The two shared readings of app text, on this host.

use super::{of_native, parse};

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
