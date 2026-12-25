//! Comparing a server's attributes with what an archive got of them, value by value.

use cmdr_archive::mutator::sidecar_holds;
use cmdr_archive::test_fixtures::apple_double_sidecar;
use cmdr_fs::app_path::PathFlavor;
use cmdr_fs::volume::InMemoryVolume;

use super::*;

const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";
const COMMENT: &str = "com.apple.metadata:kMDItemFinderComment";

/// What a file wears, what the zip got of it, and whether the file may go.
type Case = (
    &'static str,
    &'static [(&'static str, &'static [u8])],
    &'static [(&'static str, &'static [u8])],
    bool,
);

const CASES: [Case; 12] = [
    ("plain", &[], &[], true),
    (
        "all in the zip",
        &[(TAGS, b"red"), (COMMENT, b"hi")],
        &[(COMMENT, b"hi"), (TAGS, b"red")],
        true,
    ),
    ("none in the zip", &[(TAGS, b"red")], &[], false),
    ("another value", &[(TAGS, b"red")], &[(TAGS, b"blue")], false),
    (
        "one missing",
        &[(TAGS, b"red"), (COMMENT, b"hi")],
        &[(TAGS, b"red")],
        false,
    ),
    // Taken off since: nothing of the original is lost.
    ("untagged since", &[], &[(TAGS, b"red")], true),
    (
        "a fork",
        &[(RESOURCE_FORK_XATTR, b"font")],
        &[(RESOURCE_FORK_XATTR, b"font")],
        true,
    ),
    (
        "a fork cut short",
        &[(RESOURCE_FORK_XATTR, b"font")],
        &[(RESOURCE_FORK_XATTR, b"fo")],
        false,
    ),
    ("an empty Finder Info", &[(FINDER_INFO_XATTR, &[0; 32])], &[], true),
    (
        "Edge's own mark on a download",
        &[("SmartScreen", b"Anaheim")],
        &[],
        true,
    ),
    ("Explorer's on its thumbnail cache", &[("encryptable", b"")], &[], true),
    (
        "only a download mark",
        &[("com.apple.quarantine", b"0083"), ("Zone.Identifier", b"3")],
        &[],
        true,
    ),
];

#[tokio::test]
async fn a_servers_item_goes_only_when_the_zip_got_the_same_values() {
    let server = InMemoryVolume::new("Testnas");
    let path_of = |name: &str| AppPathBuf::parse(&format!("/{name}"), PathFlavor::Posix).expect("a plain path");
    let mut paths = Vec::new();
    for (name, wears, _, _) in CASES {
        let path = path_of(name);
        server.create_file(&path, b"same").await.expect("seed");
        for (xattr, value) in wears {
            server
                .write_xattr(&path, xattr, value)
                .await
                .expect("set the attribute");
        }
        paths.push(path);
    }
    let held_of = |path: &AppPath| {
        let (_, _, got, _) = CASES.iter().find(|(name, ..)| &*path_of(name) == path)?;
        sidecar_holds(&apple_double_sidecar(got))
    };

    let held = are_held(&server, &paths, &held_of).await.expect("the server answers");

    for ((name, _, _, goes), held) in CASES.iter().zip(held) {
        assert_eq!(held, *goes, "{name}");
    }
}
