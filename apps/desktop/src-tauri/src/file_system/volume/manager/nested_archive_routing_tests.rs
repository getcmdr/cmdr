//! Routing an archive inside an archive (getcmdr/cmdr#1549): each level below the
//! outermost routes as `RoutedKind::NestedArchive`, up to `MAX_ARCHIVE_NESTING`, and
//! an inner archive's own path stays a file unless a listing enters it. The unpack
//! itself is `cmdr-archive`'s (`volume_nested_test.rs`); these list through the app's
//! real scratch seam (the OS-temp fallback in a test binary).

use std::sync::Arc;

use cmdr_archive::test_fixtures::{build_zip, deflated, dir, stored};
use cmdr_fs::app_path::{AppPath, AppPathBuf, RelativeAppPath};
use cmdr_fs::archive_format::MAX_ARCHIVE_NESTING;
use cmdr_fs::testing::AppTestDir;

use super::VolumeManager;
use crate::file_system::volume::{InMemoryVolume, RoutedKind, Volume, VolumeError};

const LOG: &[u8] = b"test log line 1\n";

fn at(root: &AppPath, inner: &str) -> AppPathBuf {
    root.join_relative(RelativeAppPath::new(inner).expect("a relative inner path"))
        .expect("joins under the root")
}

/// `names` nested inside each other, outermost first, the innermost holding
/// `logs/a.log`, written to a test folder; answers it and the outermost's path.
fn stack(names: &[&str]) -> (AppTestDir, AppPathBuf) {
    let mut bytes = build_zip(&[deflated("logs/a.log", LOG), dir("folder.zip/")]);
    for name in names[1..].iter().rev() {
        bytes = build_zip(&[stored(*name, bytes)]);
    }
    let test_dir = AppTestDir::new("nested-routing");
    std::fs::write(test_dir.native().join(names[0]), bytes).expect("write the outer archive");
    let outer = at(test_dir.app_path(), names[0]);
    (test_dir, outer)
}

fn manager() -> VolumeManager {
    let manager = VolumeManager::new();
    manager.register(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(InMemoryVolume::new("Root").with_local_fs_access()),
    );
    manager
}

async fn read_all(volume: &dyn Volume, path: &AppPath) -> Vec<u8> {
    let mut stream = volume.open_read_stream(path).await.expect("opens");
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect("reads"));
    }
    out
}

#[tokio::test]
async fn a_listing_enters_an_archive_inside_an_archive() {
    let (_dir, outer) = stack(&["outer.zip", "inner.zip"]);
    let inner = at(&outer, "inner.zip");
    let manager = manager();

    let resolved = manager.resolve_to_list("root", &inner).await;

    assert_eq!(resolved.routed, Some(RoutedKind::NestedArchive));
    let volume = resolved.volume.expect("the inner archive");
    assert_eq!(*volume.root(), inner);
    let names: Vec<String> = volume
        .list_directory(&inner, None)
        .await
        .expect("lists")
        .iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect();
    assert!(names.contains(&"logs".to_string()), "{names:?}");
}

#[tokio::test]
async fn an_inner_archive_itself_stays_a_file_in_the_one_around_it() {
    let (_dir, outer) = stack(&["outer.zip", "inner.zip"]);
    let inner = at(&outer, "inner.zip");
    let manager = manager();

    let resolved = manager.resolve("root", &inner).await;

    assert_eq!(resolved.routed, Some(RoutedKind::Archive));
    assert_eq!(*resolved.volume.expect("the outer archive").root(), outer);
}

#[tokio::test]
async fn a_file_inside_an_inner_archive_reads_through_it() {
    let (_dir, outer) = stack(&["outer.zip", "middle.zip", "inner.zip"]);
    let file = at(&outer, "middle.zip/inner.zip/logs/a.log");
    let manager = manager();

    let resolved = manager.resolve("root", &file).await;

    assert_eq!(resolved.routed, Some(RoutedKind::NestedArchive));
    let volume = resolved.volume.expect("the innermost archive");
    assert_eq!(*volume.root(), at(&outer, "middle.zip/inner.zip"));
    assert_eq!(read_all(volume.as_ref(), &file).await, LOG);
}

#[tokio::test]
async fn a_folder_named_like_an_archive_stays_a_folder() {
    let (_dir, outer) = stack(&["outer.zip", "inner.zip"]);
    let folder = at(&outer, "inner.zip/folder.zip");
    let manager = manager();

    let resolved = manager.resolve_to_list("root", &folder).await;

    assert_eq!(
        *resolved.volume.expect("the inner archive").root(),
        at(&outer, "inner.zip")
    );
}

#[tokio::test]
async fn past_the_depth_cap_the_deepest_archive_answers_nested_archive() {
    let names = ["a.zip", "b.zip", "c.zip", "d.zip", "e.zip"];
    assert_eq!(names.len(), MAX_ARCHIVE_NESTING + 1, "one level past the cap");
    let (_dir, outer) = stack(&names);
    let too_deep = at(&outer, "b.zip/c.zip/d.zip/e.zip");
    let manager = manager();

    let resolved = manager.resolve_to_list("root", &too_deep).await;

    let volume = resolved.volume.expect("the deepest routed archive");
    assert_eq!(*volume.root(), at(&outer, "b.zip/c.zip/d.zip"));
    let err = volume.list_directory(&too_deep, None).await.expect_err("too deep");
    assert!(matches!(err, VolumeError::NestedArchive(_)), "{err:?}");
}

#[tokio::test]
async fn a_live_outer_reuses_its_inner_archive() {
    // One registration per (outer volume, path): browsing on inside the inner archive
    // keeps its unpacked copy instead of unpacking again.
    let (_dir, outer) = stack(&["outer.zip", "inner.zip"]);
    let inner = at(&outer, "inner.zip/logs");
    let manager = manager();

    let first = manager.resolve("root", &inner).await.volume.expect("first");
    let again = manager.resolve("root", &inner).await.volume.expect("again");

    assert!(Arc::ptr_eq(&first, &again));
}

#[tokio::test]
async fn a_write_inside_an_inner_archive_is_no_edit_of_the_outer_one() {
    // The archive-edit gates answer false, so the write meets the nested route,
    // which takes none; the inner archive's own file is still the outer one's to edit.
    let (_dir, outer) = stack(&["outer.zip", "inner.zip"]);
    let inner = at(&outer, "inner.zip");
    let manager = manager();

    assert!(!manager.path_is_inside_archive("root", &at(&inner, "logs/a.log")).await);
    assert!(manager.path_is_inside_archive("root", &inner).await);
    assert!(
        !manager.path_crosses_archive_boundary("root", &inner).await,
        "a new entry IN it"
    );
    assert!(manager.path_crosses_archive_boundary("root", &outer).await);

    let routed = manager.resolve("root", &at(&inner, "logs/a.log")).await.routed;
    assert!(routed.is_some_and(|kind| !kind.takes_writes() && !kind.can_give_up_files()));
}
