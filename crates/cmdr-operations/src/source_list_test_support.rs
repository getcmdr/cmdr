//! Lists of sources for the cells that hold a hashed lookup to the search it replaced (#2462),
//! and the growth check those lookups share.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use cmdr_fs::app_path::{AppName, PathFlavor};
use proptest::prelude::*;

/// Names a lookup may not confuse, and few of them, so lists repeat a source and nest one in
/// another: case, composed and decomposed Unicode, a longer sibling, and bytes no Unicode spells.
fn name() -> impl Strategy<Value = OsString> {
    prop_oneof![
        2 => Just(OsString::from("a")),
        1 => Just(OsString::from("A")),
        1 => Just(OsString::from("ab")),
        1 => Just(OsString::from("\u{e9}")),
        1 => Just(OsString::from("e\u{301}")),
        1 => Just(not_unicode()),
    ]
}

/// A native name no Unicode spells: a stray byte on POSIX, half a surrogate pair on Windows. Only
/// this host's own escape crosses.
fn not_unicode() -> OsString {
    ["a\u{10feff}", "a\u{10e800}"]
        .into_iter()
        .find_map(|name| AppName::from_app_spelling(name).ok()?.to_native().ok())
        .expect("one of the two is this host's")
}

/// A native path up to four names deep, one in three with a trailing separator. A Windows one is
/// spelled either way: both separators, and the drive's letter in both cases.
pub(crate) fn any_source() -> impl Strategy<Value = PathBuf> {
    (
        prop::collection::vec((name(), any::<bool>()), 1..=4),
        0..3u8,
        any::<bool>(),
    )
        .prop_map(|(names, ending, other_drive)| {
            let windows = PathFlavor::HOST == PathFlavor::Windows;
            let separator = |other: bool| if windows && other { "\\" } else { "/" };
            let mut path = OsString::from(match (windows, other_drive) {
                (false, _) => "",
                (true, false) => "C:",
                (true, true) => "c:",
            });
            for (name, other) in names {
                path.push(separator(other));
                path.push(name);
            }
            if ending == 0 {
                path.push(separator(other_drive));
            }
            // allowed-native-text: spelled for this host just above
            PathBuf::from(path)
        })
}

/// Up to a dozen of them, in any order.
pub(crate) fn any_sources() -> impl Strategy<Value = Vec<PathBuf>> {
    prop::collection::vec(any_source(), 1..12)
}

/// `count` files picked in one folder.
pub(crate) fn flat_sources(count: usize) -> Vec<PathBuf> {
    let folder = crate::testing::start_native_text("/src/big");
    // allowed-std-join: test paths
    (0..count).map(|i| folder.join(format!("file-{i:06}.txt"))).collect()
}

/// Asserts eight times the sources cost `timed` about eight times as long, ❌ never the 64 of a
/// search per source. Each size's best of five runs: a busy machine only ever adds.
pub(crate) fn assert_grows_with_the_list(what: &str, timed: impl Fn(&[PathBuf]) -> Duration) {
    let (few, many) = (flat_sources(500), flat_sources(4_000));
    let (mut small, mut large) = (Duration::MAX, Duration::MAX);
    for _ in 0..5 {
        small = small.min(timed(&few));
        large = large.min(timed(&many));
    }
    let growth = large.as_secs_f64() / small.as_secs_f64();
    assert!(
        growth < 24.0,
        "{what}: 8 times the sources took {growth:.0} times as long"
    );
}
