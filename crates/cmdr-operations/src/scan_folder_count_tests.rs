//! One rule for a scan's folder count, whichever backend scanned: a selected folder counts,
//! with every folder below it (`CopyScanResult::dir_count`). The dialog's "N folders" and the
//! S3 cost estimate read it without knowing the backend.

use std::sync::Arc;

use cmdr_archive::test_fixtures::{build_zip, dir, stored};
use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::{AppPath, AppPathBuf, RelativeAppPath};
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_local::LocalVolume;

/// What `volume` counts for each of the tree's items, as `(files, folders, bytes)`.
async fn counts(volume: &dyn Volume, top: &AppPath) -> Vec<(&'static str, (usize, usize, u64))> {
    let mut counted = Vec::new();
    for item in ["album", "album/inner", "album/empty", "loose.txt"] {
        let path: AppPathBuf = top
            .join_relative(RelativeAppPath::new(item).expect("a relative name"))
            .expect("a path in the tree");
        let one = volume.scan_for_copy(&path).await.expect("the item scans");
        let batch = volume.scan_for_copy_batch(&[path]).await.expect("the batch scans");
        assert_eq!(
            (one.file_count, one.dir_count, one.total_bytes),
            (
                batch.aggregate.file_count,
                batch.aggregate.dir_count,
                batch.aggregate.total_bytes
            ),
            "{item}: a batch counts as a single scan does"
        );
        counted.push((item, (one.file_count, one.dir_count, one.total_bytes)));
    }
    counted
}

/// `album/` holding a file, `inner/` with a file, and `empty/`, beside `loose.txt`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_and_a_local_folder_count_the_same_tree_alike() {
    let scratch = AppTestDir::new("scan_folder_count");
    let root = scratch.native();
    std::fs::create_dir_all(root.join("album/inner")).expect("the nested folder");
    std::fs::create_dir(root.join("album/empty")).expect("the empty folder");
    std::fs::write(root.join("album/one.txt"), b"one").expect("a file");
    std::fs::write(root.join("album/inner/two.txt"), b"two!").expect("a nested file");
    std::fs::write(root.join("loose.txt"), b"loose").expect("a file alone");
    let zip = build_zip(&[
        dir("album/"),
        stored("album/one.txt", b"one"),
        dir("album/inner/"),
        stored("album/inner/two.txt", b"two!"),
        dir("album/empty/"),
        stored("loose.txt", b"loose"),
    ]);
    std::fs::write(root.join("tree.zip"), zip).expect("the archive");

    let local: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder_at(
        "Local",
        scratch.app_path().to_owned(),
        VolumeHost::detached(),
    ));
    let archive_path = scratch
        .app_path()
        .join_relative(RelativeAppPath::new("tree.zip").expect("a relative name"))
        .expect("the archive's path");
    let archive = ArchiveVolume::new_at(
        Arc::clone(&local),
        archive_path.clone(),
        ArchiveFormat::Zip,
        VolumeHost::detached(),
    );
    let memory = InMemoryVolume::new("Memory");
    for folder in ["/album", "/album/inner", "/album/empty"] {
        memory
            .create_directory(AppPath::from_normalized(folder).expect("a canonical path"))
            .await
            .expect("a folder");
    }
    for (file, bytes) in [
        ("/album/one.txt", &b"one"[..]),
        ("/album/inner/two.txt", b"two!"),
        ("/loose.txt", b"loose"),
    ] {
        memory
            .create_file(AppPath::from_normalized(file).expect("a canonical path"), bytes)
            .await
            .expect("a file");
    }

    let expected = vec![
        ("album", (2, 3, 7)),
        ("album/inner", (1, 1, 4)),
        ("album/empty", (0, 1, 0)),
        ("loose.txt", (1, 0, 5)),
    ];
    assert_eq!(counts(&*local, scratch.app_path()).await, expected, "a local folder");
    assert_eq!(counts(&archive, &archive_path).await, expected, "an archive");
    let top = AppPath::from_normalized("/").expect("the root");
    assert_eq!(counts(&memory, top).await, expected, "the in-memory volume");
}
