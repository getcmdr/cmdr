//! [`ListedFolder::child_name`] against the arithmetic it stands in for: `is_canonical`, `parent`,
//! and `file_name`, over every spelling a row door lets through.

use proptest::prelude::*;

use super::super::{AppPath, PathArithmetic, PathFlavor, reading_as};
use super::ListedFolder;

fn name_in(folder: &str, path: &str) -> Option<String> {
    ListedFolder::new(AppPath::new_unchecked(folder))
        .child_name(AppPath::new_unchecked(path))
        .map(|name| name.spelling().to_owned())
}

#[test]
fn a_path_right_in_the_folder_answers_its_name() {
    assert_eq!(name_in("/a/b", "/a/b/x.txt").as_deref(), Some("x.txt"));
    assert_eq!(name_in("/", "/x").as_deref(), Some("x"));
    assert_eq!(name_in("C:/", "C:/x").as_deref(), Some("x"));
    assert_eq!(name_in("sftp://nas/", "sftp://nas/x").as_deref(), Some("x"));
    // A folder spelled as a row reads as the place it names.
    assert_eq!(name_in("/a//b/", "/a/b/x").as_deref(), Some("x"));
}

#[test]
fn everything_else_is_not_told() {
    for path in [
        "/a/b", "/a/b/", "/a/bc", "/a/b/c/d", "/a/b//x", "/a/b/x/", "/a/b/.", "/a/b/..", "/A/b/x", "/a/x",
    ] {
        assert_eq!(name_in("/a/b", path), None, "{path:?}");
    }
    assert_eq!(
        name_in("C:/a", r"C:/a/x\y"),
        None,
        "a `\\` is no name character on a drive"
    );
    assert_eq!(name_in("/a", r"/a/x\y").as_deref(), Some(r"x\y"));
    assert_eq!(name_in("rel", "rel/x"), None, "a folder with no canonical twin");
}

fn spelling() -> impl Strategy<Value = String> {
    let root = prop::sample::select(vec!["/", "C:/", "c:/", "//nas/share/", "sftp://nas/", "", "//"]);
    let names = vec![
        "a",
        "b",
        "",
        ".",
        "..",
        r"x\y",
        "\0",
        "\u{0}12",
        "\u{10FEE9}",
        "\u{10FEE9}\u{10D800}",
        "é",
    ];
    let names = prop::collection::vec(prop::sample::select(names), 0..4);
    (root, names).prop_map(|(root, names)| format!("{root}{}", names.join("/")))
}

proptest! {
    /// A path's own folder tells its name exactly when the path is canonical, and what any other
    /// folder tells is what that path's own arithmetic says.
    #[test]
    fn a_told_name_is_the_paths_own(folder in spelling(), path in spelling()) {
        for host in [PathFlavor::Posix, PathFlavor::Windows] {
            reading_as(host, || {
                let at = AppPath::new_unchecked(&path);
                if let Some(parent) = at.parent() {
                    let told = ListedFolder::new(parent).child_name(at).map(|name| name.spelling().to_owned());
                    let own = at.is_canonical().then(|| at.file_name().map(|name| name.spelling().to_owned()));
                    prop_assert_eq!(told, own.flatten());
                }
                let listed = ListedFolder::new(AppPath::new_unchecked(&folder));
                if let Some(name) = listed.child_name(at) {
                    prop_assert!(at.is_canonical());
                    prop_assert_eq!(Some(name.spelling()), at.file_name().map(|name| name.spelling()));
                    let twin: Option<String> = AppPath::new_unchecked(&folder).to_canonical().map(|twin| twin.spelling().to_owned()).ok();
                    prop_assert_eq!(twin.as_deref(), at.parent().map(|parent| parent.spelling()));
                }
                Ok(())
            })?;
        }
    }
}
