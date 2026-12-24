//! The destination box's rule over the resolver's made-up host (`typed_path_test.rs`), so it runs
//! on every OS. The hosts' own cells: the desktop's `commands/wire_path_destination_test.rs` and
//! the demo's `operations_host/typed_destination_test.rs`.

use super::*;
use crate::typed_path::tests::Fake;
use crate::volume::VolumeError;

fn root(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Posix).expect("a test root")
}

/// Where `text` lands on the volume at `volume_root`, and what the host was asked.
async fn lands(volume_root: &str, text: &str) -> (Result<String, TypedDestinationRefusal>, Vec<String>) {
    let host = Fake::posix();
    let landed = resolve_destination(&root(volume_root), text, &host).await;
    (landed.map(AppPathBuf::into_string), host.asked())
}

#[tokio::test]
async fn text_with_no_dot_dot_hangs_off_the_root_and_asks_nothing() {
    for (volume_root, text, landed) in [
        ("/", "/photos/", "/photos"),
        ("/", "photos/x..", "/photos/x.."),
        ("/", "~/photos", "/~/photos"),
        ("/share", "/photos", "/share/photos"),
        ("/share", "/share/photos", "/share/photos"),
        ("/share", "", "/share"),
    ] {
        let (answer, asked) = lands(volume_root, text).await;
        assert_eq!(answer.expect("anchors"), landed, "{text:?} on {volume_root}");
        assert!(asked.is_empty(), "{text:?} asked {asked:?}");
    }
}

#[tokio::test]
async fn a_dot_dot_is_the_volumes_to_answer() {
    for (volume_root, text, landed) in [
        ("/", "/a/b/..", "/a"),
        ("/", "/a/b/../../c/", "/c"),
        // `/x/link/..` is the link target's parent, ❌ not `/x`.
        ("/", "/x/link/../dst", "/real/dst"),
        // Relative text hangs off the root first, a leading `..` too.
        ("/", "x/link/../dst", "/real/dst"),
        ("/", "../a", "/a"),
        ("/", "./../a", "/a"),
        // Above `/` stays there.
        ("/", "/a/../../..", "/"),
        ("/share", "/a/../b", "/share/b"),
        ("/share", "/share/a/../b", "/share/b"),
        // Spelled as the host lists it, a Windows short name long.
        ("/", "/a/../LONGNA~1", "/long name"),
    ] {
        let (answer, _) = lands(volume_root, text).await;
        assert_eq!(answer.expect("resolves"), landed, "{text:?} on {volume_root}");
    }
    let (_, asked) = lands("/", "/x/link/../dst").await;
    assert_eq!(asked, ["/x/link"]);
}

#[tokio::test]
async fn a_dot_dot_that_leads_off_the_volume_is_refused() {
    // Above the share's root, and through a link to another place.
    for (volume_root, text) in [("/share", "/.."), ("/share", "../a"), ("/x", "link/../y")] {
        let (answer, _) = lands(volume_root, text).await;
        assert!(
            matches!(answer, Err(TypedDestinationRefusal::OffVolume)),
            "{text:?} on {volume_root}: {answer:?}"
        );
    }
}

#[tokio::test]
async fn text_on_another_volume_has_no_anchor() {
    for text in ["sftp://h:22/a", "sftp://h:22/a/../b"] {
        let (answer, asked) = lands("/", text).await;
        assert!(
            matches!(answer, Err(TypedDestinationRefusal::NoAnchor)),
            "{text:?}: {answer:?}"
        );
        assert!(asked.is_empty(), "{text:?} asked {asked:?}");
    }
}

#[tokio::test]
async fn a_volume_that_cant_answer_refuses_never_guesses() {
    let (answer, _) = lands("/", "/hung/a/../b").await;
    assert!(
        matches!(
            answer,
            Err(TypedDestinationRefusal::Unresolved(TypedPathRefusal::Unanswered(
                VolumeError::ConnectionTimeout(_)
            )))
        ),
        "{answer:?}"
    );
}

/// On Linux and macOS a `\` is part of a name, so it neither separates nor makes a `..`.
#[cfg(not(windows))]
#[tokio::test]
async fn a_backslash_is_a_names_own_off_windows() {
    for (text, landed) in [
        (r"/a\..\b", r"/a\..\b"),
        (r"/x\y/../b", "/b"),
        (r"/a/../x\y", r"/x\y"),
        (r"C:\a\..\b", r"/C:\a\..\b"),
        (r"\\srv\share\..\b", r"/\\srv\share\..\b"),
    ] {
        let (answer, _) = lands("/", text).await;
        assert_eq!(answer.expect("resolves"), landed, "{text:?}");
    }
}

/// A drive root's `\` separates, and a POSIX spelling hangs off it. Windows only: the anchor
/// reads a drive path where the host does.
#[cfg(windows)]
#[tokio::test]
async fn a_drive_reads_backslashes_and_the_dialogs_posix_spelling() {
    let drive = AppPathBuf::parse("C:/", PathFlavor::Windows).expect("a drive");
    for (text, landed) in [
        (r"C:\a\b\..\c", "C:/a/c"),
        (r"\a\b\..\c", "C:/a/c"),
        ("/a/b/../c", "C:/a/c"),
        (r"C:\a\..\..", "C:/"),
    ] {
        let answer = resolve_destination(&drive, text, &Fake::new(PathFlavor::Windows)).await;
        assert_eq!(answer.expect("resolves").into_string(), landed, "{text:?}");
    }
}

/// A `..` stops at a UNC share's own root, and another share or drive is another volume's.
#[cfg(windows)]
#[tokio::test]
async fn a_unc_share_is_a_volume_of_its_own() {
    let share = AppPathBuf::parse("//srv/share", PathFlavor::Windows).expect("a share");
    let host = Fake::new(PathFlavor::Windows);
    for (text, landed) in [
        (r"\\srv\share\a\..\b", "//srv/share/b"),
        ("//srv/share/a/../b", "//srv/share/b"),
        ("/a/../b", "//srv/share/b"),
        (r"\\srv\share\a\..\..\..", "//srv/share/"),
    ] {
        let answer = resolve_destination(&share, text, &host).await;
        assert_eq!(answer.expect("resolves").into_string(), landed, "{text:?}");
    }
    for text in [r"\\srv\other\a\..\b", r"D:\a\..\b"] {
        let answer = resolve_destination(&share, text, &host).await;
        assert!(
            matches!(answer, Err(TypedDestinationRefusal::NoAnchor)),
            "{text:?}: {answer:?}"
        );
    }
}
