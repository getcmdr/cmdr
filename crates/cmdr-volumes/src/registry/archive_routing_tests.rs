//! The registry half: routing, reuse, the LRU, and the two predicates' wiring.
//! The confirm itself (folders named `foo.zip`, mislabeled files, the sniff's
//! refuse-typed routing, the local-or-remote fork) is `cmdr-archive`'s,
//! tested in its `boundary_on_parent_test.rs`. Paths are app paths over an
//! `AppTestDir`, so a Windows run hands the route `C:/…`, as a pane does.

use super::super::test_routes::{TestRoutes, test_registry};
use super::*;
use cmdr_fs::app_path;
use cmdr_fs::app_path::RelativeAppPath;
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::InMemoryVolume;
use cmdr_fs::volume::VolumeError;
use std::sync::atomic::Ordering;
use std::time::Duration;

const ZIP_MAGIC: &[u8] = b"PK\x03\x04not-a-real-archive-body";

/// `inner` (`/`-separated names) under `root`, by the app path's own join.
fn at(root: &AppPath, inner: &str) -> AppPathBuf {
    let relative = RelativeAppPath::new(inner).expect("a relative inner path");
    root.join_relative(relative).expect("joins under the root")
}

/// A scratch dir holding `name`, a file whose first bytes are a valid zip
/// start-of-file signature: enough for the magic check (routing only; these
/// tests never parse the archive). Answers the dir and the zip's app path.
fn dir_with_zip(name: &str) -> (AppTestDir, AppPathBuf) {
    let dir = AppTestDir::new("archive-routing");
    let zip = write_zip_magic(&dir, name);
    (dir, zip)
}

fn write_zip_magic(dir: &AppTestDir, name: &str) -> AppPathBuf {
    std::fs::write(dir.native().join(name), ZIP_MAGIC).expect("write zip magic");
    at(dir.app_path(), name)
}

/// A non-local `InMemoryVolume` holding zip magic at `zip_path`, so a resolve
/// against it takes the REMOTE confirm path (parent metadata + a four-byte
/// ranged read), the way a direct-SMB / MTP parent does.
async fn remote_parent_with_zip(zip_path: &AppPath) -> InMemoryVolume {
    let parent = InMemoryVolume::new("Remote");
    parent.create_file(zip_path, ZIP_MAGIC).await.expect("seed remote zip");
    parent
}

/// A connection that dropped under the question leaves it open: a read may ask again, and a
/// write refuses rather than land beside what may be an archive.
#[tokio::test]
async fn a_remote_zip_whose_connection_failed_resolves_undecided() {
    let zip = app_path!("/share/bundle.zip");
    let parent = remote_parent_with_zip(zip).await;
    parent.set_stat_answering(zip, VolumeError::DeviceDisconnected("the session dropped".into()));
    let manager = test_registry();
    manager.register(&test_volume_id("nas"), Arc::new(parent));

    let resolved = manager.resolve("nas", app_path!("/share/bundle.zip/docs")).await;

    assert!(!resolved.is_routed());
    assert_eq!(resolved.unconfirmed, Some(RoutedKind::Archive));
    assert_eq!(resolved.volume.expect("the drive").name(), "Remote");
}

#[tokio::test]
async fn resolve_passes_through_a_non_archive_path() {
    let manager = test_registry();
    manager.register(&test_volume_id("root"), Arc::new(InMemoryVolume::new("Root")));

    let resolved = manager.resolve("root", app_path!("/some/plain/dir")).await;
    assert!(!resolved.is_routed());
    assert_eq!(resolved.path, *app_path!("/some/plain/dir"));
    assert_eq!(resolved.volume.expect("volume").name(), "Root");
}

#[tokio::test]
async fn resolve_routes_an_archive_inner_path_to_an_archive_volume() {
    let (_dir, zip) = dir_with_zip("bundle.zip");

    let manager = test_registry();
    // A LOCAL parent (real temp file) takes the std::fs confirm path.
    manager.register(
        &test_volume_id("root"),
        Arc::new(InMemoryVolume::new("Root").with_local_fs_access()),
    );

    let inner = at(&zip, "docs/readme.txt");
    let resolved = manager.resolve("root", &inner).await;
    assert!(resolved.is_routed());
    // The path is handed back unchanged (the ArchiveVolume maps it itself).
    assert_eq!(resolved.path, inner);
    // The resolved volume is the archive: its root is the `.zip` path.
    assert_eq!(*resolved.volume.expect("archive volume").root(), *zip);
}

#[tokio::test]
async fn resolve_routes_a_remote_zip_via_the_parents_ranged_reads() {
    // No local file exists; the parent is non-local and serves the `.zip`
    // bytes from its in-memory store through `get_metadata` + `read_range`.
    let zip = app_path!("/device/bundle.zip");
    let manager = test_registry();
    manager.register(&test_volume_id("root"), Arc::new(remote_parent_with_zip(zip).await));

    let inner = at(zip, "docs/readme.txt");
    let resolved = manager.resolve("root", &inner).await;
    assert!(resolved.is_routed(), "a remote zip must route to an ArchiveVolume");
    assert_eq!(resolved.path, inner);
    assert_eq!(*resolved.volume.expect("archive volume").root(), *zip);
}

#[tokio::test]
async fn resolve_reuses_the_same_archive_volume_across_calls() {
    let (_dir, zip) = dir_with_zip("bundle.zip");

    let manager = test_registry();
    manager.register(
        &test_volume_id("root"),
        Arc::new(InMemoryVolume::new("Root").with_local_fs_access()),
    );

    let a = manager.resolve("root", &at(&zip, "a")).await.volume.expect("a");
    let b = manager.resolve("root", &at(&zip, "b")).await.volume.expect("b");
    // register_if_absent means the second resolve reuses the first volume.
    assert!(Arc::ptr_eq(&a, &b));
}

/// A server's share that dropped and was mounted again is a new instance under the same id. An
/// archive that was open meanwhile has to read through the new one: the old one stays
/// disconnected for good, so the archive said "Device disconnected" until Cmdr restarted.
#[tokio::test]
async fn an_archive_reads_through_the_volume_registered_now_after_its_share_came_back() {
    let zip = app_path!("/device/bundle.zip");
    let manager = test_registry();
    let id = test_volume_id("share");
    let share = || async { Arc::new(remote_parent_with_zip(zip).await) as Arc<dyn Volume> };
    let inner = at(zip, "docs/readme.txt");

    let before = share().await;
    manager.register(&id, Arc::clone(&before));
    let opened = manager.resolve("share", &inner).await.volume.expect("archive");
    assert!(archive(&opened).reads_through(&before));

    manager.unregister("share");
    let after = share().await;
    manager.register(&id, Arc::clone(&after));

    let reopened = manager.resolve("share", &inner).await.volume.expect("archive");
    assert!(archive(&reopened).reads_through(&after));
    let again = manager.resolve("share", &inner).await.volume.expect("archive");
    assert!(Arc::ptr_eq(&reopened, &again), "it's replaced once, then reused");
}

/// One file is reachable through two live volumes: a zip on a USB drive or in Dropbox through that
/// drive's own id, and through `root`, which a paste or a drop asks (`stat_paths_kinds`). Both share
/// the one archive, or each ask would drop the password the other one's pane was given.
#[tokio::test]
async fn an_archive_reached_through_two_live_volumes_keeps_its_password() {
    let (_dir, zip) = dir_with_zip("bundle.zip");
    let manager = test_registry();
    for id in ["root", "usb"] {
        let local = InMemoryVolume::new(id).with_local_fs_access();
        manager.register(&test_volume_id(id), Arc::new(local));
    }
    let inner = at(&zip, "docs/readme.txt");

    let in_the_pane = manager.resolve("usb", &inner).await.volume.expect("archive");
    let pasted = manager.resolve("root", &inner).await.volume.expect("archive");
    assert!(Arc::ptr_eq(&in_the_pane, &pasted));
    let back = manager.resolve("usb", &inner).await.volume.expect("archive");
    assert!(Arc::ptr_eq(&in_the_pane, &back));
}

/// A share is reachable through its direct connection and, by its mount path, through `root`. The
/// archive goes over to the direct connection and stays there: the OS mount can hang.
#[tokio::test]
#[cfg(unix)] // Windows' canonical path starts with `\\?\`, so there the two routes' ids never meet.
async fn an_archive_on_a_share_settles_on_the_direct_connection() {
    let (_dir, zip) = dir_with_zip("bundle.zip");
    // The registry id is the file's canonical path for a local parent and the path's text for a
    // direct one, so they meet only on a canonical path.
    let canonical = std::fs::canonicalize(zip.to_native().expect("native")).expect("canonical");
    let zip = AppPathBuf::from_native_row(&canonical).expect("an app path");
    let manager = test_registry();
    manager.register(
        &test_volume_id("root"),
        Arc::new(InMemoryVolume::new("Root").with_local_fs_access()),
    );
    let direct: Arc<dyn Volume> = Arc::new(remote_parent_with_zip(&zip).await);
    manager.register(&test_volume_id("share"), Arc::clone(&direct));
    let inner = at(&zip, "docs/readme.txt");

    let through_the_mount = manager.resolve("root", &inner).await.volume.expect("archive");
    assert!(!archive(&through_the_mount).reads_through(&direct));
    let in_the_pane = manager.resolve("share", &inner).await.volume.expect("archive");
    assert!(archive(&in_the_pane).reads_through(&direct));
    let pasted = manager.resolve("root", &inner).await.volume.expect("archive");
    assert!(Arc::ptr_eq(&in_the_pane, &pasted));
}

/// A route that took its parent before the share was swapped can land after a newer one did. It
/// must not put the archive back on the volume that left.
#[tokio::test]
async fn a_late_route_over_the_old_volume_leaves_the_new_archive_alone() {
    let zip = app_path!("/device/bundle.zip");
    let manager = test_registry();
    let id = test_volume_id("share");
    let before: Arc<dyn Volume> = Arc::new(remote_parent_with_zip(zip).await);
    let after: Arc<dyn Volume> = Arc::new(remote_parent_with_zip(zip).await);
    manager.register(&id, Arc::clone(&after));
    let inner = at(zip, "docs/readme.txt");
    let current = manager.resolve("share", &inner).await.volume.expect("archive");

    let late = manager.register_archive(
        archive_volume_id_over(VolumeRoute::Archive, zip, |_| None),
        "share",
        before,
        ArchiveFile::plain(zip.to_owned(), ArchiveFormat::Zip),
        &inner,
        RoutedKind::Archive,
    );

    let late = late.expect("registers").volume.expect("archive");
    assert!(Arc::ptr_eq(&current, &late));
}

fn archive(volume: &Arc<dyn Volume>) -> &ArchiveVolume {
    volume.as_any().downcast_ref::<ArchiveVolume>().expect("an archive")
}

#[tokio::test]
async fn mount_id_for_path_skips_a_registered_archive_and_names_its_parent_mount() {
    // An `ArchiveVolume`'s root is the `.zip` itself, the longest prefix of every
    // path inside it. It is not a mount: a path inside the archive belongs to the
    // volume holding the `.zip` (what `inspect_file` and the index router route by).
    let (dir, zip) = dir_with_zip("bundle.zip");

    let manager = test_registry();
    manager.register(
        &test_volume_id("ext"),
        Arc::new(
            InMemoryVolume::new("Ext")
                .with_root(dir.native())
                .with_local_fs_access(),
        ),
    );
    let inner = at(&zip, "docs/readme.txt");
    assert!(manager.resolve("ext", &inner).await.is_routed());

    assert_eq!(manager.mount_id_for_path(&inner.wire()), Some(test_volume_id("ext")));
    assert_eq!(manager.mount_id_for_path(&zip.wire()), Some(test_volume_id("ext")));
}

#[tokio::test]
async fn resolve_evicts_the_least_recently_used_archive_past_the_cap() {
    let dir = AppTestDir::new("archive-routing");
    let manager = test_registry();
    manager.register(
        &test_volume_id("root"),
        Arc::new(InMemoryVolume::new("Root").with_local_fs_access()),
    );

    // Resolve one more archive than the cap allows.
    let mut zips = Vec::new();
    for i in 0..=ARCHIVE_LRU_CAP {
        let zip = write_zip_magic(&dir, &format!("z{i}.zip"));
        manager.resolve("root", &at(&zip, "inner")).await;
        zips.push(zip);
    }

    // The registry holds the parent + exactly `ARCHIVE_LRU_CAP` archives:
    // the oldest was evicted.
    assert_eq!(manager.count(), 1 + ARCHIVE_LRU_CAP);

    // The first (oldest) archive is gone from the registry...
    let oldest_id = archive_volume_id_over(VolumeRoute::Archive, &zips[0], |native| {
        std::fs::canonicalize(native).ok()
    });
    assert!(manager.get(&oldest_id).is_none());
    // ...but re-resolving it re-registers lazily (eviction is harmless).
    let re = manager.resolve("root", &at(&zips[0], "inner")).await;
    assert!(re.is_routed());
    assert!(manager.get(&oldest_id).is_some());
}

#[tokio::test]
async fn resolve_lists_a_real_zip_end_to_end() {
    use std::io::Write;

    let dir = AppTestDir::new("archive-routing");
    {
        let file = std::fs::File::create(dir.native().join("bundle.zip")).expect("create zip");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("readme.txt", options).expect("start file");
        writer.write_all(b"hello").expect("write");
        writer.add_directory("docs/", options).expect("add dir");
        writer.finish().expect("finish zip");
    }
    let zip_path = at(dir.app_path(), "bundle.zip");

    let manager = test_registry();
    // The parent stands in for a local drive holding the `.zip`, so it must
    // report local FS access (else the archive takes its remote read path and
    // can't reach the real temp file).
    manager.register(
        &test_volume_id("root"),
        Arc::new(InMemoryVolume::new("Root").with_local_fs_access()),
    );

    // Resolving the `.zip` path lists the archive root through the ArchiveVolume.
    let resolved = manager.resolve("root", &zip_path).await;
    assert!(resolved.is_routed());
    let volume = resolved.volume.expect("archive volume");
    let entries = volume
        .list_directory(&resolved.path, None)
        .await
        .expect("list archive root");
    let names: Vec<String> = entries.iter().map(|e| e.name.wire().into_owned()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    assert!(names.contains(&"readme.txt"), "got: {names:?}");
    assert!(names.contains(&"docs"), "got: {names:?}");
}

#[tokio::test]
async fn resolve_without_a_registered_parent_yields_no_volume() {
    let (_dir, zip) = dir_with_zip("orphan.zip");

    let manager = test_registry();
    // No parent registered under "root".
    let resolved = manager.resolve("root", &at(&zip, "inner")).await;
    assert!(!resolved.is_routed());
    assert!(resolved.volume.is_none());
}

#[tokio::test]
async fn path_is_inside_archive_confirms_a_local_inner_path_but_not_the_zip_itself() {
    let (dir, zip) = dir_with_zip("bundle.zip");

    let manager = test_registry();
    manager.register(
        &test_volume_id("root"),
        Arc::new(InMemoryVolume::new("Root").with_local_fs_access()),
    );

    // A genuinely-inner path is inside the archive; the `.zip` file itself is a
    // plain file (write-routing must treat deleting/renaming it as a normal op).
    assert!(manager.path_is_inside_archive("root", &at(&zip, "inner.txt")).await);
    assert!(!manager.path_is_inside_archive("root", &zip).await);
    // `crosses` includes the `.zip` file itself (create-at-archive-root).
    assert!(manager.path_crosses_archive_boundary("root", &zip).await);
    assert!(
        manager
            .path_crosses_archive_boundary("root", &at(&zip, "inner.txt"))
            .await
    );
    // A plain path is neither.
    assert!(!manager.path_is_inside_archive("root", dir.app_path()).await);
    assert!(!manager.path_crosses_archive_boundary("root", dir.app_path()).await);
}

#[tokio::test]
async fn path_is_inside_archive_confirms_a_remote_inner_path_through_the_parent() {
    // The bug this pins: the sync `archive::path_is_inside_archive` is
    // `std::fs`-only, so it silently returns false for an `smb://` / `mtp://`
    // zip and the remote archive-inner write falls through to the parent volume.
    // The async parent-aware method confirms through the parent's own I/O.
    let zip = app_path!("/device/bundle.zip");
    let manager = test_registry();
    manager.register(&test_volume_id("root"), Arc::new(remote_parent_with_zip(zip).await));

    assert!(
        manager
            .path_is_inside_archive("root", &at(zip, "docs/readme.txt"))
            .await,
        "a remote archive-inner path must be detected so the write reaches the edit driver"
    );
    // The remote `.zip` file itself is still a plain file.
    assert!(!manager.path_is_inside_archive("root", zip).await);
    assert!(manager.path_crosses_archive_boundary("root", zip).await);
}

#[tokio::test]
async fn the_boundary_predicates_answer_false_for_an_unregistered_volume() {
    let (_dir, zip) = dir_with_zip("bundle.zip");
    let manager = test_registry();

    assert!(!manager.path_crosses_archive_boundary("nobody", &zip).await);
    assert!(!manager.path_is_inside_archive("nobody", &at(&zip, "inner")).await);
}

/// An archive inside a snapshot is the first archive-named folder BELOW the
/// view's root: one at or above the root is outside the snapshot.
#[test]
fn the_archive_below_a_view_skips_archive_names_at_and_above_its_root() {
    let view_root = app_path!("/r/old.zip/Browse snapshots");
    let (archive, inner) = archive_below(
        &ArchiveExtensions::BUILT_IN,
        view_root,
        app_path!("/r/old.zip/Browse snapshots/latest/a.zip/d/f.txt"),
    )
    .expect("one below");
    assert_eq!(archive, *app_path!("/r/old.zip/Browse snapshots/latest/a.zip"));
    assert_eq!(inner.wire(), "d/f.txt");

    let (archive, inner) = archive_below(
        &ArchiveExtensions::BUILT_IN,
        view_root,
        app_path!("/r/old.zip/Browse snapshots/latest/a.zip"),
    )
    .expect("the archive itself");
    assert_eq!(archive, *app_path!("/r/old.zip/Browse snapshots/latest/a.zip"));
    assert!(inner.is_empty());

    assert_eq!(
        archive_below(
            &ArchiveExtensions::BUILT_IN,
            view_root,
            app_path!("/r/old.zip/Browse snapshots/latest/x")
        ),
        None
    );
}

/// The watch starts on the volume host's runtime, so a route asked from a plain thread (a scan
/// walker, or launch) arms it too, and it goes with the archive. A test build's watch is scripted:
/// no OS stream.
#[test]
fn a_content_watch_starts_from_a_thread_with_no_runtime_and_goes_with_its_archive() {
    let (_dir, zip) = dir_with_zip("bundle.zip");
    let routes = TestRoutes::new();
    routes.panes_can_refresh.store(true, Ordering::Relaxed);
    let manager = VolumeManager::new(routes);
    manager.register(
        &test_volume_id("root"),
        Arc::new(InMemoryVolume::new("Root").with_local_fs_access()),
    );
    assert!(
        tokio::runtime::Handle::try_current().is_err(),
        "nothing async runs here"
    );

    let inner = at(&zip, "docs");
    let archive = manager
        .resolve_local_only("root", &inner)
        .volume
        .expect("the archive's volume");
    cmdr_fs::testing::wait_until(Duration::from_secs(10), "the content watch to arm", || {
        archive.listing_watch_coverage(&inner) != WatchCoverage::None
    });

    let archive_id = archive_volume_id_over(VolumeRoute::Archive, &zip, |native| std::fs::canonicalize(native).ok());
    let left = Arc::downgrade(&archive);
    drop(archive);
    manager.unregister(&archive_id);
    // The arming task holds the volume until it returns.
    cmdr_fs::testing::wait_until(Duration::from_secs(10), "the archive and its watch to go", || {
        left.upgrade().is_none()
    });
}
