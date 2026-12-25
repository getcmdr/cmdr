//! The check that one volume serves a whole selection asks a folder's half of the route question
//! once per folder. Here its gate is held to the app's real routes: every path gets the answer it
//! gets by itself.
//!
//! ❗ A wrong "no route" would read every other item through the wrong volume.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor, reading_as};
use cmdr_operations::testing::possibly_routed;
use proptest::prelude::*;

use crate::file_system::git::wiring::set_virtual_portal_enabled;
use crate::volume_registry::app_path_routes_over_its_parent;

/// Paths as rows spell them, in any host's grammar, canonical or not.
fn rows<S: AsRef<str>>(texts: &[S]) -> Vec<AppPathBuf> {
    let row = |text: &str| AppPath::from_listed_row(text).map(|row| row.into_owned());
    texts
        .iter()
        .map(|text| row(text.as_ref()).unwrap_or_else(|why| panic!("{:?} is no row: {why}", text.as_ref())))
        .collect()
}

/// The answers by name, siblings next to each other so each is read off a folder already asked.
#[test]
fn siblings_get_their_own_answers() {
    let engine = super::test_engine();
    let texts = [
        ("/s/repo/config", false),
        ("/s/repo/Browse snapshots", true),
        ("/s/repo/browse snapshots", false),
        ("/s/repo/keys", false),
        ("/s/repo/Browse snapshots/latest", true),
        // The zip file is the drive's; what's inside, in any capitals, may not be.
        ("/s/mods.zip", false),
        ("/s/a.txt", false),
        ("/s/mods.zip/x", true),
        ("/s/mods.zip/", false),
        ("/s/./mods.zip//y", true),
        ("/s/MODS.ZIP/x", true),
        ("/s/mods.zipper/x", false),
        ("/s/r/.git", false),
        ("/s/r/.git/config", false),
        ("/s/r/.git/branches", true),
        ("/s/r/.git/HEAD", false),
        ("/s/r/.git/branches/main", true),
        ("Z:/a.zip", false),
        ("Z:/a.zip/b.txt", true),
        ("//testnas.local/share/a.txt", false),
        ("//testnas.local/share/Browse snapshots", true),
        ("sftp://box.zip/a.txt", false),
    ];
    let paths = rows(&texts.map(|(text, _)| text));
    set_virtual_portal_enabled(true);
    for host in [PathFlavor::Windows, PathFlavor::Posix] {
        let answers = reading_as(host, || possibly_routed(&engine, &paths));
        for ((text, expected), answer) in texts.iter().zip(answers) {
            assert_eq!(answer, *expected, "{text:?} as {host:?}");
        }
    }
}

const ROOTS: [&str; 10] = [
    "/",
    "/",
    "/",
    "C:/",
    "c:/",
    "//nas/share/",
    "sftp://nas/",
    "sftp://box.zip/",
    "//",
    "",
];
const NAMES: [&str; 22] = [
    "a",
    "a",
    "b.txt",
    "m.zip",
    "M.ZIP",
    "m.tar.gz",
    "s.exe",
    ".zip",
    ".git",
    ".git",
    "branches",
    "tags",
    "config",
    "Browse snapshots",
    "browse snapshots",
    "\u{e9}",
    "e\u{301}",
    ".",
    "",
    r"x\y",
    "\u{0}12",
    "\u{10FEE9}.zip",
];

/// A folder of a few names and one name in it, so a list has many runs in one folder.
fn list() -> impl Strategy<Value = Vec<String>> {
    let names = || prop::sample::select(NAMES.to_vec());
    let folder = (
        prop::sample::select(ROOTS.to_vec()),
        prop::collection::vec(names(), 0..4),
    );
    let run = (folder, prop::collection::vec(names(), 1..5));
    prop::collection::vec(run, 1..5).prop_map(|runs| {
        let mut texts = Vec::new();
        for ((root, folder), names) in runs {
            for name in names {
                let below: Vec<&str> = folder.iter().copied().chain([name]).collect();
                texts.push(format!("{root}{}", below.join("/")));
            }
        }
        texts.retain(|text| !text.is_empty());
        texts
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    /// Every path, in its place in a list, gets the answer it gets by itself.
    #[test]
    fn a_list_answers_as_each_path_by_itself(texts in list(), portal in any::<bool>()) {
        let engine = super::test_engine();
        let paths = rows(&texts);
        set_virtual_portal_enabled(portal);
        for host in [PathFlavor::Posix, PathFlavor::Windows] {
            let (batch, each) = reading_as(host, || {
                let each: Vec<bool> = paths.iter().map(|path| app_path_routes_over_its_parent(path)).collect();
                (possibly_routed(&engine, &paths), each)
            });
            prop_assert_eq!(batch, each, "{:?} as {:?}", &texts, host);
        }
    }
}
