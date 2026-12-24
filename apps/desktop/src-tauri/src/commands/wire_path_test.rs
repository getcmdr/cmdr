//! The command edge's door: what a wire path becomes, and what it refuses.

use std::path::PathBuf;

use super::*;
use crate::wire_path::NoNativePath;
use cmdr_fs::app_path;
#[cfg(unix)]
use cmdr_fs::app_path::is_escape;
use cmdr_fs::app_path::{AppName, PathArithmetic};

/// The app path a volume call gets for `text`, as text.
fn typed(text: &str) -> String {
    on_volume(text).expect("an app path").wire().into_owned()
}

/// A path a listing row carries is canonical already, so it crosses byte for byte, NFD,
/// dots, spaces, and an archive's inner path alike: to a volume, and to an engine start.
#[test]
fn a_path_built_from_a_listing_row_is_unchanged() {
    for row in [
        "/",
        "/Users/test_user_1/Documents/a b.txt",
        "/x/.hidden",
        "/x/a.",
        "/x/cafe\u{301}.txt",
        "/x/archive.zip/inner/y.txt",
        "mtp://mtp-0-1/65537/DCIM/x.jpg",
        "sftp://u@testnas.local:22/srv/x",
        "s3://AKIA@host:443/b/a.txt",
    ] {
        assert_eq!(typed(row), row, "{row}");
        // An OS-only entry point gets the row's own bytes, or nothing where no file here has it.
        if let Some(native) = local(row).expect("no `..`") {
            assert_eq!(native, PathBuf::from(row), "{row}");
        }
    }
}

/// A trailing `/` goes, so `x/link/` names the link, ❌ never its target. A root keeps its
/// own `/`, which is no trailing one.
#[test]
fn a_trailing_slash_is_dropped() {
    assert_eq!(typed("/x/link/"), "/x/link");
    assert_eq!(typed("/x/link//"), "/x/link");
    assert_eq!(typed("/x/link/."), "/x/link");
    assert_eq!(typed("/"), "/");
    assert_eq!(typed("mtp://mtp-0-1/65537/DCIM/"), "mtp://mtp-0-1/65537/DCIM");
}

/// A `..` name is the volume's to answer: refused, wherever it sits, by every door.
#[test]
fn a_dot_dot_name_is_refused() {
    for text in [
        "/x/link/../y",
        "/Volumes/share/../etc",
        "/x/..",
        "x/../y",
        "../y",
        "sftp://h/srv/../etc",
    ] {
        let refusal = WirePathRefused {
            path: text.to_owned(),
            why: NotAnAppPath::DotName,
        };
        assert_eq!(local(text), Err(refusal.clone()), "{text}");
        assert_eq!(on_volume(text), Err(refusal), "{text}");
        assert_eq!(read_on_volume(text), Err(NotAnAppPath::DotName), "{text}");
    }
}

/// `..` only as a whole name: `..x` and `x..` are ordinary names.
#[test]
fn a_name_holding_dots_is_no_dot_dot() {
    assert_eq!(typed("/x/..y/z.."), "/x/..y/z..");
}

/// Text that's no app path (no root) names no file an OS-only entry point could act on, and
/// a volume call has no place to ask about, so it's refused.
#[test]
fn text_with_no_root_names_no_local_file_and_is_refused_for_a_volume() {
    assert_eq!(local("relative/dir/"), Ok(None));
    assert_eq!(local(""), Ok(None));
    assert!(matches!(
        on_volume("relative/dir"),
        Err(WirePathRefused {
            why: NotAnAppPath::Relative,
            ..
        })
    ));
}

/// With escapes live, an escape in wire text is the address a row spelled: the path crosses
/// to the native byte it stands for (here `E9`), ❌ never the escape's own UTF-8.
#[cfg(unix)] // The native crossing of a POSIX path.
#[test]
fn an_escape_crosses_to_the_native_byte_it_stands_for() {
    use std::os::unix::ffi::OsStrExt;
    let text = "/x/caf\u{10FEE9}.txt";
    assert!(is_escape('\u{10FEE9}'));
    let native = on_volume(text).expect("an app path").to_native().expect("a local path");
    assert_eq!(native.as_os_str().as_bytes(), b"/x/caf\xe9.txt");
    assert_eq!(local(text), Ok(Some(native.clone())));
    // The write starts take the same value (`cmdr-operations`' `wire_paths.rs` pins its bytes).
    assert_eq!(start_path(text), on_volume(text));
}

/// A refusal of the whole set: one `..` refuses every source, so nothing starts.
#[test]
fn a_set_with_one_dot_dot_is_refused_whole() {
    assert!(start_paths(["/a/b", "/a/../c"]).is_err());
    assert_eq!(
        start_paths(["/a/b/", "/a/c"]),
        Ok(vec![app_path!("/a/b").to_owned(), app_path!("/a/c").to_owned()]),
        "a trailing `/` goes, so the path names what its last name says"
    );
}

/// A write start's path names a place: relative or empty text, which no row or pane sends,
/// is refused with the `..`, ❌ never handed to the engine to anchor somewhere.
#[test]
fn a_start_path_that_names_no_place_is_refused() {
    assert!(start_path("a/b").is_err());
    assert!(start_path("").is_err());
}

fn posix_root(text: &str) -> &AppPath {
    AppPath::from_normalized_as(text, PathFlavor::Posix).expect("a canonical root")
}

/// The transfer dialog's box on macOS and Linux: the boot volume's `/` holds every
/// absolute path as is, and a share's root takes a volume-relative `/photos` under it.
#[test]
fn a_destination_anchors_on_its_volume_root() {
    let on = |root: &str, text: &str| anchored_text(posix_root(root), text);
    assert_eq!(on("/", "/Users/test_user_1/dst"), "/Users/test_user_1/dst");
    assert_eq!(on("/", "/Users/test_user_1/dst/"), "/Users/test_user_1/dst");
    assert_eq!(on("/Volumes/share", "/photos"), "/Volumes/share/photos");
    assert_eq!(on("/Volumes/share", "/Volumes/share/photos"), "/Volumes/share/photos");
    assert_eq!(on("/Volumes/share", ""), "/Volumes/share");
}

/// A person typed the box, so a `..` there is no sender bug: it has no typed anchor (the
/// probe can't tell) until the typed-path resolver answers it. Nor has another volume's path.
#[test]
fn a_typed_dot_dot_in_a_destination_has_no_typed_anchor() {
    assert_eq!(anchored(posix_root("/"), "/x/link/../dst"), None);
    assert_eq!(anchored(posix_root("/Volumes/share"), "/a/../b"), None);
    assert_eq!(anchored(posix_root("/Volumes/share"), "sftp://h/srv/x"), None);
}

/// The same-drive move on Windows: the Move dialog hands a volume-relative `/Users/…`, and
/// the boot volume's root is `C:/`, so the destination lands on that drive. Windows rules,
/// run on every host (the anchor is pure).
#[test]
fn a_volume_relative_destination_lands_on_a_drive_root() {
    let root = AppPath::from_normalized_as("C:/", PathFlavor::Windows).expect("a canonical drive root");
    assert_eq!(anchored_text(root, "/Users/Admin/w35/dst"), "C:/Users/Admin/w35/dst");
    // A drive path parses as one only under the Windows flavor, which is the host's there.
    #[cfg(windows)]
    assert_eq!(anchored_text(root, "C:/Users/Admin/w35/dst/"), "C:/Users/Admin/w35/dst");
}

fn anchored_text(root: &AppPath, text: &str) -> String {
    anchored(root, text).expect("anchors").wire().into_owned()
}

/// The OS integrations' door: a row's app path crosses to the native file it names (the
/// trailing `/` gone, so `x/link/` names the link), and text naming no local file is refused
/// typed, so no shell, framework, or clipboard ever gets it.
#[test]
fn a_row_crosses_to_its_native_file_and_text_with_none_is_refused() {
    let dir = crate::test_support::AppTestDir::new("wire_native");
    let row = dir
        .app_path()
        .join(AppName::from_app_spelling("a b.txt").expect("a name"))
        .expect("joins");
    let file = row.to_native().expect("a scratch file has a native path");
    assert_eq!(native(&row.wire()), Ok(file.clone()));
    assert_eq!(native(&format!("{}/", row.wire())), Ok(file));
    assert_eq!(native(&format!("{}/../y", row.wire())), Err(NoNativePath::Refused));
    assert_eq!(native("relative/x"), Err(NoNativePath::NotAnAppPath));
    assert_eq!(native(""), Err(NoNativePath::NotAnAppPath));
    assert_eq!(native("sftp://test.local:22/x"), Err(NoNativePath::NotLocal));
}

/// The route gate over wire text: an archive's inner path routes, the `.zip` itself and text
/// that's no app path don't.
#[test]
fn only_an_app_path_a_route_serves_routes_over_its_parent() {
    let dir = crate::test_support::AppTestDir::new("wire_routes");
    let zip = dir
        .app_path()
        .join(AppName::from_app_spelling("a.zip").expect("a name"))
        .expect("joins");
    assert!(routes_over_its_parent(&format!("{}/inner.txt", zip.wire())));
    assert!(!routes_over_its_parent(&zip.wire()));
    assert!(!routes_over_its_parent("relative/a.zip/inner.txt"));
}

/// The production door whole, on this host's flavor: a write start's text through
/// `start_path`, then the engine's crossing into its bodies (`start_native`): a name's Unicode
/// form reaches the body byte for byte, and a trailing `/` goes, so `x/link/` names the link.
/// On Windows the body holds a local path at its plain native spelling (`C:\x\link`), what a
/// walk, a watcher, and the mount table report.
/// (An escape decodes to the byte it stands for: `an_escape_crosses_to_the_native_byte_it_stands_for`.)
#[test]
fn a_start_paths_text_reaches_the_engine_byte_for_byte() {
    let (root, native_root, sep) = if cfg!(windows) {
        ("C:/", "C:\\", "\\")
    } else {
        ("/", "/", "/")
    };
    for (sent, body) in [
        (
            format!("{root}x/cafe\u{301}/"),
            format!("{native_root}x{sep}cafe\u{301}"),
        ),
        (format!("{root}x/link/"), format!("{native_root}x{sep}link")),
    ] {
        let typed = start_path(&sent).expect("a start's path");
        assert_eq!(
            cmdr_operations::testing::start_native_of(&typed)
                .as_os_str()
                .as_encoded_bytes(),
            body.as_bytes(),
            "{sent}"
        );
    }
}

/// A typed `..` resolves to the long names Windows lists, though the box spelled an 8.3 short one
/// (#1337): the hosted runner's `TEMP` is `C:\Users\RUNNER~1\…`. Where `TEMP` has no short name,
/// the two spellings are one.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_typed_dot_dot_after_a_short_name_lands_on_the_listed_spelling() {
    let dir = crate::test_support::AppTestDir::new("dest_short_name");
    std::fs::create_dir(dir.native().join("dst")).expect("create dst");
    let rest = dir
        .native()
        .strip_prefix(cmdr_fs::testing::scratch_root())
        .expect("a scratch folder");
    // allowed-fixed-temp-dir: no fixture here, only the OS's own spelling of the scratch root
    let typed = std::env::temp_dir().join(rest);
    let listed = dir.app_path().wire().into_owned();
    let drive = AppPathBuf::parse(&listed[..3], PathFlavor::Windows).expect("a drive");
    let volume: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder_at(
        "Test",
        drive,
        cmdr_fs::volume::host::VolumeHost::detached(),
    ));

    let landed = destination(&volume, &format!(r"{}\gone\..\dst", typed.display()))
        .await
        .expect("resolves");

    assert_eq!(landed.wire(), format!("{listed}/dst"));
}
