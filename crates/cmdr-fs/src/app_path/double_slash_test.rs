//! A `//`-led path reads as its host's OS reads it (#1309): on macOS and Linux a leading `//`
//! is the `/` root, so `//Users/x/Documents` is `/Users/x/Documents`, the same file; on
//! Windows `//server/share/x` is a UNC share. Both readings run on every OS through
//! `reading_as`.

use std::borrow::Cow;
use std::path::Path;

use super::*;

fn posix(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Posix).unwrap_or_else(|e| panic!("{text}: {e}"))
}

fn bridge(text: &str) -> Cow<'_, AppPath> {
    AppPath::legacy_unchecked(Path::new(text))
}

/// The guard a copy or move asks before it starts: would the destination land at or under a
/// source folder? A wrong `false` recurses into itself until the disk is full.
fn inside(destination: &AppPath, source: &AppPath) -> bool {
    destination == source || destination.starts_with(source)
}

#[test]
fn a_leading_double_slash_is_the_posix_root_on_a_posix_host() {
    reading_as(PathFlavor::Posix, || {
        let sloppy = bridge("//a/b/c");
        assert!(!sloppy.is_canonical());
        assert_eq!(sloppy.kind(), PathKind::Posix);
        assert_eq!(sloppy.root().as_str(), "/");
        assert!(!sloppy.is_root());
        assert_eq!(sloppy.names().collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(sloppy.file_name().map(AppName::as_str), Some("c"));
        let parent = sloppy.parent().expect("a parent");
        assert_eq!(parent.to_canonical().as_deref(), Ok(posix("/a/b").as_app_path()));
        assert_eq!(sloppy.to_canonical().as_deref(), Ok(posix("/a/b/c").as_app_path()));
        assert!(sloppy.starts_with(&posix("/")));
        assert!(sloppy.starts_with(&posix("/a")));
        assert!(sloppy.starts_with(&posix("/a/b")));
        assert!(!sloppy.starts_with(&posix("/b")));
        assert_eq!(
            sloppy
                .strip_prefix(&posix("/a"))
                .as_deref()
                .map(RelativeAppPath::as_str),
            Some("b/c")
        );
        assert_eq!(sloppy.rebase(&posix("/a"), &posix("/new")), Some(posix("/new/b/c")));
        assert!(sloppy.same_root(&posix("/x")));
        assert!(sloppy.is_on_volume(&posix("/a")));
        // A `//` root with one or two names reads the same way it always did.
        assert_eq!(bridge("//Users/x").root().as_str(), "/");
        assert!(bridge("//Users/x").starts_with(&posix("/Users")));
    });
}

#[test]
fn a_destination_under_a_double_slash_spelling_is_inside_the_source_on_a_posix_host() {
    reading_as(PathFlavor::Posix, || {
        let source = posix("/Users/x/Documents");
        assert!(inside(&bridge("//Users/x/Documents/sub"), &source));
        assert!(inside(&bridge("//Users/x/Documents"), &source));
        assert!(inside(&posix("/Users/x/Documents/sub"), &bridge("//Users/x/Documents")));
        assert!(!inside(&bridge("//Users/x/Desktop/sub"), &source));
    });
}

/// The OS's own reading, with no `reading_as`: `Eq` agrees with the arithmetic here.
#[cfg(unix)]
#[test]
fn this_posix_host_reads_a_leading_double_slash_as_its_os_does() {
    let sloppy = bridge("//Users/x/Documents");
    assert_eq!(sloppy.root().as_str(), "/");
    assert!(sloppy.starts_with(&posix("/Users")));
    assert_eq!(*sloppy, *posix("/Users/x/Documents"));
    assert!(inside(&bridge("//Users/x/Documents/sub"), &posix("/Users/x")));
}

#[test]
fn the_same_text_is_a_unc_share_on_a_windows_host() {
    reading_as(PathFlavor::Windows, || {
        let unc = bridge("//a/b/c");
        assert!(unc.is_canonical());
        assert_eq!(unc.kind(), PathKind::Unc);
        assert_eq!(unc.root().as_str(), "//a/b/");
        assert_eq!(unc.parent().map(AppPath::as_str), Some("//a/b/"));
        assert_eq!(unc.names().collect::<Vec<_>>(), ["c"]);
        assert!(!unc.starts_with(&posix("/a")));
        assert!(!inside(&unc, &posix("/a")));
    });
}

#[test]
fn a_windows_unc_path_still_parses_and_crosses_as_unc() {
    let unc = AppPathBuf::parse(r"//srv/share/x", PathFlavor::Windows).expect("a UNC path");
    assert_eq!(unc.as_str(), "//srv/share/x");
    assert_eq!(
        AppPath::from_normalized_as("//srv/share/x", PathFlavor::Windows),
        Ok(unc.as_app_path())
    );
    assert_eq!(
        AppPath::from_normalized_as("//srv/share/x", PathFlavor::Posix),
        Err(NotAnAppPath::WrongFlavor)
    );
    // The native crossings name their own flavor, whatever this host reads.
    let verbatim: Vec<u16> = r"\\?\UNC\srv\share\x".encode_utf16().collect();
    assert_eq!(unc.to_native_windows(), Ok(verbatim));
    assert_eq!(unc.to_native_posix(), Err(NativeRefusal::WrongFlavor));
    reading_as(PathFlavor::Windows, || {
        assert_eq!(unc.kind(), PathKind::Unc);
        assert_eq!(unc.root().as_str(), "//srv/share/");
        assert_eq!(unc.parent().map(AppPath::as_str), Some("//srv/share/"));
        let volume = AppPathBuf::parse("//SRV/Share/", PathFlavor::Windows).expect("a UNC root");
        assert!(unc.is_on_volume(&volume));
    });
    // Read as a POSIX host reads the text: `/srv/share/x` (a UNC value exists there only in
    // tests).
    reading_as(PathFlavor::Posix, || {
        assert_eq!(unc.kind(), PathKind::Posix);
        assert!(unc.starts_with(&posix("/srv")));
    });
}

#[test]
fn reading_as_restores_the_hosts_reading_after_a_panic() {
    let before = reading::host();
    let other = match before {
        PathFlavor::Posix => PathFlavor::Windows,
        PathFlavor::Windows => PathFlavor::Posix,
    };
    let caught = std::panic::catch_unwind(|| reading_as(other, || panic!("inside")));
    assert!(caught.is_err());
    assert_eq!(reading::host(), before);
    assert_eq!(before, PathFlavor::HOST);
}
