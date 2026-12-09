//! Tests for [`super::root_echo`], the warning-side twin of `root_anchored`.

use super::root_echo;
use crate::app_path::AppPath;
use std::borrow::Cow;

/// A volume root as its backend spells it (a scheme root may end in `/`).
fn root(text: &str) -> Cow<'_, AppPath> {
    AppPath::from_listed_row(text).expect("a root")
}

const SERVER_ROOT: &str = "sftp://test_user_1@nas:22/srv/data";

#[test]
fn a_path_repeating_the_server_folder_is_flagged_with_both_readings() {
    // The trap from #164: the user types the full server path they know, and
    // anchoring glues it onto the root. Anchoring stays; the echo names what
    // happens and offers the stripped reading.
    let echo = root_echo(&root(SERVER_ROOT), "/srv/data/photos").expect("an echo");
    assert_eq!(&*echo.root_folder, crate::app_path!("/srv/data"));
    assert_eq!(&*echo.resolved, crate::app_path!("/srv/data/srv/data/photos"));
    assert_eq!(&*echo.stripped, crate::app_path!("/photos"));
}

#[test]
fn the_bare_server_folder_strips_to_the_place_root() {
    let echo = root_echo(&root(SERVER_ROOT), "/srv/data").expect("an echo");
    assert_eq!(&*echo.resolved, crate::app_path!("/srv/data/srv/data"));
    assert_eq!(&*echo.stripped, crate::app_path!("/"));
}

#[test]
fn a_volume_relative_path_is_not_flagged() {
    assert!(root_echo(&root(SERVER_ROOT), "/photos").is_none());
    assert!(root_echo(&root(SERVER_ROOT), "photos/2026").is_none());
}

#[test]
fn a_sibling_folder_sharing_a_name_prefix_is_not_flagged() {
    // Whole components, the same rule `root_anchored` follows: `/srv/data-1` is
    // a legal folder name under the place, not a repeat of `/srv/data`.
    assert!(root_echo(&root(SERVER_ROOT), "/srv/data-1/x").is_none());
}

#[test]
fn every_spelling_of_the_root_and_a_full_app_path_are_not_flagged() {
    for root_ish in ["", ".", "/"] {
        assert!(root_echo(&root(SERVER_ROOT), root_ish).is_none(), "{root_ish:?}");
    }
    // A pane's own spelling passes through anchoring untouched, so it's unambiguous.
    assert!(root_echo(&root(SERVER_ROOT), "sftp://test_user_1@nas:22/srv/data/srv/data/x").is_none());
}

#[test]
fn a_place_rooted_at_the_server_root_never_echoes() {
    // Root `/` on the server: every path is volume-relative and server-absolute
    // at once, and both readings land in the same place.
    assert!(root_echo(&root("sftp://test_user_1@nas:22/"), "/srv/data").is_none());
    assert!(root_echo(&root("adb://R58M1"), "/sdcard").is_none());
}

#[test]
fn a_mounted_volume_never_echoes() {
    // A local or OS-mounted root has no separate server folder: a path starting
    // with the mount passes through anchoring untouched.
    assert!(root_echo(&root("/Volumes/testshare"), "/Volumes/testshare/photos").is_none());
    assert!(root_echo(&root("/"), "/Users/test_user_3").is_none());
}

#[test]
fn a_trailing_slash_on_the_root_still_matches() {
    let echo = root_echo(&root("webdav://test_user_1@nas:443/dav/files/"), "/dav/files/a").expect("an echo");
    assert_eq!(&*echo.root_folder, crate::app_path!("/dav/files"));
    assert_eq!(&*echo.stripped, crate::app_path!("/a"));
}

#[test]
fn a_canonical_root_echoes_as_its_trailing_slash_spelling_does() {
    let canonical = AppPath::from_normalized(SERVER_ROOT).expect("canonical");
    for typed in [
        "/srv/data/photos",
        "/srv/data",
        "/photos",
        "photos/2026",
        "",
        "/",
        "/srv/data-1/x",
    ] {
        assert_eq!(
            root_echo(canonical, typed),
            root_echo(&root(&format!("{SERVER_ROOT}/")), typed),
            "{typed:?}"
        );
    }
    let home = AppPath::from_normalized("/").expect("canonical");
    assert!(root_echo(home, "/Users/test_user_3").is_none());
}
