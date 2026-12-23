//! A copy INTO a zip that ends up changing nothing (every item skipped) leaves the zip alone:
//! no rewrite, no temp, no upload (#2251). It still completes and reports its skips, and a move
//! still deletes no source. A copy that adds only an empty folder changes something, so it lands.

use std::time::SystemTime;

use cmdr_local::LocalVolume;

use super::test_support::*;
use crate::transfer::volume::{FaultyOp, FaultyVolume};

/// A local source folder `d/` holding `a.txt`, whose name the zips below already have.
fn source_folder(root: &Path) -> Arc<dyn Volume> {
    std::fs::create_dir_all(root.join("d")).expect("mkdir");
    std::fs::write(root.join("d/a.txt"), b"NEW").expect("write");
    Arc::new(LocalVolume::local_folder(
        "src",
        root.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ))
}

/// Copies (or moves) `d` into the root of `archive` with everything taken skipped, to its end.
async fn copy_skipping(
    engine: &TestOperations,
    src_root: &Path,
    archive: &Path,
    parent_id: String,
    is_move: bool,
) -> WriteCompleteEvent {
    let source = source_folder(src_root);
    copy_folder(
        engine,
        source,
        src_root,
        archive,
        parent_id,
        ConflictResolution::Skip,
        is_move,
    )
    .await
}

/// Copies (or moves) `d` of `source` into the root of `archive` under `conflict`, to its end.
async fn copy_folder(
    engine: &TestOperations,
    source: Arc<dyn Volume>,
    src_root: &Path,
    archive: &Path,
    parent_id: String,
    conflict: ConflictResolution,
    is_move: bool,
) -> WriteCompleteEvent {
    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source,
            vec![src_root.join("d")],
            archive.to_path_buf(),
            parent_id,
            conflict,
            0,
            is_move,
            None,
            None,
        )
        .await
        .expect("it starts");
    wait_until_async(Duration::from_secs(5), "the operation to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "{:?}",
        events.errors.lock_ignore_poison()
    );
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "it completes");
    complete[0].clone()
}

#[tokio::test]
async fn a_copy_that_skips_everything_leaves_a_local_zip_untouched() {
    for is_move in [false, true] {
        let engine = TestOperations::new();
        let tmp = tempfile::tempdir().expect("tempdir");
        let archive = tmp.path().join("a.zip");
        write_multi_zip(&archive, &[("d/a.txt", b"OLD"), ("keep.txt", b"keep")]);
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(&archive)
            .and_then(|file| file.set_modified(long_ago))
            .expect("date the zip");
        let before = std::fs::read(&archive).expect("read");
        let src_root = tmp.path().join("src");

        let complete = copy_skipping(&engine, &src_root, &archive, unique_lane_id(), is_move).await;

        assert_eq!(
            (complete.files_processed, complete.files_skipped),
            (0, 1),
            "is_move={is_move}: it reports the skip"
        );
        assert_eq!(std::fs::read(&archive).expect("read"), before, "is_move={is_move}");
        let modified = std::fs::metadata(&archive)
            .and_then(|meta| meta.modified())
            .expect("stat");
        assert_eq!(modified, long_ago, "is_move={is_move}: it keeps its date");
        assert_eq!(
            engine.own_writes().announced_under(tmp.path()),
            vec![],
            "is_move={is_move}: no temp was made"
        );
        assert!(src_root.join("d/a.txt").exists(), "is_move={is_move}: the source stays");
    }
}

#[tokio::test]
async fn a_copy_that_skips_everything_writes_nothing_to_the_server() {
    for is_move in [false, true] {
        let engine = TestOperations::new();
        let archive = PathBuf::from("/device/bundle.zip");
        let (parent_id, inner) = remote_zip(&archive, &[("d/a.txt", b"OLD"), ("keep.txt", b"keep")]).await;
        let parent = FaultyVolume::wrapping(inner).arc();
        engine
            .volumes()
            .register(&parent_id, Arc::clone(&parent) as Arc<dyn Volume>);
        let tmp = tempfile::tempdir().expect("tempdir");

        let complete = copy_skipping(&engine, tmp.path(), &archive, parent_id, is_move).await;

        assert_eq!(complete.files_skipped, 1, "is_move={is_move}: it reports the skip");
        for op in [
            FaultyOp::WriteFromStream,
            FaultyOp::CreateFile,
            FaultyOp::CreateDirectory,
            FaultyOp::Rename,
            FaultyOp::Delete,
        ] {
            assert_eq!(parent.calls_to(op), 0, "is_move={is_move}: {op:?} on the server");
        }
        assert_eq!(
            read_remote_entry(parent.as_ref(), &archive, "d/a.txt").await.as_deref(),
            Some(b"OLD".as_slice())
        );
        assert!(
            tmp.path().join("d/a.txt").exists(),
            "is_move={is_move}: the source stays"
        );
    }
}

/// An empty folder is a change like any other, even with everything else skipped.
#[tokio::test]
async fn a_copy_that_only_adds_an_empty_folder_still_lands_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(tmp.path().join("src/d/empty")).expect("mkdir");
    let local = tmp.path().join("a.zip");
    write_multi_zip(&local, &[("d/a.txt", b"OLD")]);
    let engine = TestOperations::new();

    copy_skipping(&engine, &tmp.path().join("src"), &local, unique_lane_id(), false).await;

    assert!(read_entry(&local, "d/empty/").is_some(), "the local zip has the folder");

    let remote = PathBuf::from("/device/bundle.zip");
    let (parent_id, parent) = register_remote_zip(&engine, &remote, &[("d/a.txt", b"OLD")]).await;

    copy_skipping(&engine, &tmp.path().join("src"), &remote, parent_id, false).await;

    assert!(
        read_remote_entry(parent.as_ref(), &remote, "d/empty/").await.is_some(),
        "the zip on the server has the folder"
    );
}

/// ❗ The same name and the same size is still an edit: only the bytes differ, and they land.
#[tokio::test]
async fn an_overwrite_of_the_same_size_is_a_change() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    let local = tmp.path().join("a.zip");
    write_multi_zip(&local, &[("d/a.txt", b"OLD")]);
    let engine = TestOperations::new();
    let remote = PathBuf::from("/device/bundle.zip");
    let (parent_id, parent) = register_remote_zip(&engine, &remote, &[("d/a.txt", b"OLD")]).await;

    for (archive, parent_id) in [(&local, unique_lane_id()), (&remote, parent_id)] {
        let source = source_folder(&src_root);
        let overwrite = ConflictResolution::Overwrite;
        let complete = copy_folder(&engine, source, &src_root, archive, parent_id, overwrite, false).await;
        assert_eq!(complete.files_skipped, 0);
    }

    assert_eq!(read_entry(&local, "d/a.txt").as_deref(), Some(b"NEW".as_slice()));
    assert_eq!(
        read_remote_entry(parent.as_ref(), &remote, "d/a.txt").await.as_deref(),
        Some(b"NEW".as_slice())
    );
}

/// Moving a folder the zip already has, with nothing in it but folders the zip has too, changes
/// nothing in the zip and still finishes the move: the source goes, and nothing was skipped.
#[tokio::test]
async fn a_move_of_folders_the_zip_already_has_leaves_the_zip_and_takes_the_source() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    let local = tmp.path().join("a.zip");
    write_multi_zip(&local, &[("d/", b""), ("d/empty/", b""), ("d/a.txt", b"OLD")]);
    let before = std::fs::read(&local).expect("read");
    let source = source_folder(&src_root);
    std::fs::remove_file(src_root.join("d/a.txt")).expect("only folders");
    std::fs::create_dir(src_root.join("d/empty")).expect("mkdir");
    let engine = TestOperations::new();

    let skip = ConflictResolution::Skip;
    let complete = copy_folder(&engine, source, &src_root, &local, unique_lane_id(), skip, true).await;

    assert_eq!(complete.files_skipped, 0);
    assert_eq!(std::fs::read(&local).expect("read"), before);
    assert!(!src_root.join("d").exists(), "the move took its source");
}
