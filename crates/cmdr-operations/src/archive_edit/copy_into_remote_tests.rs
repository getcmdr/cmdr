//! Copy/move INTO a zip from a REMOTE source (MTP / SMB, modeled by a non-local
//! `InMemoryVolume`). The source has no local path to walk, so the driver streams
//! the source subtree into a scratch dir first, then runs the ordinary local
//! ingest against the pulled bytes. These pin: the bytes land, nested trees
//! survive, the metadata size is never trusted, a MOVE deletes the REMOTE
//! originals only after a durable commit, a pull fault surfaces typed and leaves
//! the zip intact, and a cancel before the pull leaves the zip untouched.

use super::test_support::*;
use cmdr_fs::app_path;
use cmdr_operation_log::types::{OperationId, SkipReason};

#[tokio::test]
async fn copy_into_from_a_remote_source_lands_the_file() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"keep")]);

    let (source_id, _source) = register_remote_source(&engine, &[("new.txt", b"fresh")]).await;
    let source_volume: Arc<dyn Volume> = engine.volumes().get(&source_id).expect("source volume");

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![PathBuf::from("new.txt")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            false,
            None,
            None,
        )
        .await
        .expect("start remote-source copy-into");

    wait_until_async(Duration::from_secs(5), "a terminal event (complete or error)", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        !events.complete.lock_ignore_poison().is_empty(),
        "remote-source copy-into should complete, errors: {:?}",
        events.errors.lock_ignore_poison()
    );
    assert_eq!(read_entry(&archive, "keep.txt").as_deref(), Some(b"keep".as_slice()));
    assert_eq!(
        read_entry(&archive, "new.txt").as_deref(),
        Some(b"fresh".as_slice()),
        "the file pulled from the remote source must land in the zip"
    );
}

#[tokio::test]
async fn copy_into_from_a_remote_source_lands_a_nested_tree() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("placeholder.txt", b"x")]);

    // A remote tree: d/{top.txt, sub/deep.txt}.
    let (source_id, _source) =
        register_remote_source(&engine, &[("d/top.txt", b"top"), ("d/sub/deep.txt", b"deep")]).await;
    let source_volume: Arc<dyn Volume> = engine.volumes().get(&source_id).expect("source volume");

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![PathBuf::from("d")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            false,
            None,
            None,
        )
        .await
        .expect("start remote-source tree copy-into");

    wait_until_async(Duration::from_secs(5), "a terminal event (complete or error)", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        !events.complete.lock_ignore_poison().is_empty(),
        "remote-source tree copy-into should complete, errors: {:?}",
        events.errors.lock_ignore_poison()
    );
    assert_eq!(read_entry(&archive, "d/top.txt").as_deref(), Some(b"top".as_slice()));
    assert_eq!(
        read_entry(&archive, "d/sub/deep.txt").as_deref(),
        Some(b"deep".as_slice()),
        "a nested remote subtree must land with its structure intact"
    );
}

#[tokio::test]
async fn copy_into_from_a_remote_source_uses_the_real_bytes_not_the_lying_size() {
    let engine = TestOperations::new();
    // The remote source's listed size disagrees with its real byte count. The
    // pull streams the REAL bytes and the changeset plans against them, so the
    // zip entry carries the true content — the metadata size is never trusted.
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("placeholder.txt", b"x")]);

    let real_bytes: &[u8] = b"the real, honest, full-length payload";
    let (source_id, source) = register_remote_source(&engine, &[("liar.txt", real_bytes)]).await;
    // Make the directory entry claim a laughably wrong size (5 bytes).
    source.set_reported_size(Path::new("/liar.txt"), 5);
    let source_volume: Arc<dyn Volume> = engine.volumes().get(&source_id).expect("source volume");

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![PathBuf::from("liar.txt")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            false,
            None,
            None,
        )
        .await
        .expect("start lying-size copy-into");

    wait_until_async(Duration::from_secs(5), "a terminal event (complete or error)", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        !events.complete.lock_ignore_poison().is_empty(),
        "lying-size copy-into should complete, errors: {:?}",
        events.errors.lock_ignore_poison()
    );
    assert_eq!(
        read_entry(&archive, "liar.txt").as_deref(),
        Some(real_bytes),
        "the zip entry must carry the REAL bytes, not a truncation to the lying size"
    );
}

#[tokio::test]
async fn move_into_from_a_remote_source_deletes_the_remote_originals_after_commit() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("placeholder.txt", b"x")]);

    let (source_id, source) =
        register_remote_source(&engine, &[("d/top.txt", b"top"), ("d/sub/deep.txt", b"deep")]).await;
    let source_volume: Arc<dyn Volume> = engine.volumes().get(&source_id).expect("source volume");

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![PathBuf::from("d")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            true, // is_move
            None,
            None,
        )
        .await
        .expect("start remote-source move-into");

    wait_until_async(Duration::from_secs(5), "a terminal event (complete or error)", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        !events.complete.lock_ignore_poison().is_empty(),
        "remote-source move-into should complete, errors: {:?}",
        events.errors.lock_ignore_poison()
    );
    // The bytes landed in the zip...
    assert_eq!(read_entry(&archive, "d/top.txt").as_deref(), Some(b"top".as_slice()));
    assert_eq!(
        read_entry(&archive, "d/sub/deep.txt").as_deref(),
        Some(b"deep".as_slice())
    );
    // ...and the REMOTE originals were deleted (a clean move), not the scratch copies.
    assert!(
        !source.exists(app_path!("/d")).await,
        "a clean move-into must delete the remote source tree after a durable commit"
    );
}

#[tokio::test]
async fn move_into_from_a_remote_source_keeps_originals_when_a_collision_is_skipped() {
    let engine = TestOperations::new();
    // The move invariant carries to remote sources: a Skipped collision must NOT
    // delete the remote source (its bytes didn't fully land).
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("d/a.txt", b"OLD")]);

    let (source_id, source) = register_remote_source(
        &engine,
        &[
            ("d/a.txt", b"NEW"), // collides → Skip
            ("d/b.txt", b"bbb"), // lands
        ],
    )
    .await;
    let source_volume: Arc<dyn Volume> = engine.volumes().get(&source_id).expect("source volume");

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![PathBuf::from("d")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Skip,
            0,
            true, // is_move
            None,
            None,
        )
        .await
        .expect("start remote-source move-into with a skip");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(read_entry(&archive, "d/b.txt").as_deref(), Some(b"bbb".as_slice()));
    assert_eq!(read_entry(&archive, "d/a.txt").as_deref(), Some(b"OLD".as_slice()));
    assert!(
        source.exists(app_path!("/d/a.txt")).await && source.exists(app_path!("/d/b.txt")).await,
        "a partial (skipped) remote move must NOT delete the remote source"
    );
}

#[tokio::test]
async fn copy_into_from_a_remote_source_surfaces_a_pull_failure_and_leaves_the_zip_untouched() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"keep")]);
    let before = std::fs::read(&archive).expect("read archive before");

    // The remote source has NO such file, so the pull's stat/stream faults.
    let (source_id, _source) = register_remote_source(&engine, &[("present.txt", b"here")]).await;
    let source_volume: Arc<dyn Volume> = engine.volumes().get(&source_id).expect("source volume");

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![PathBuf::from("missing.txt")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            false,
            None,
            None,
        )
        .await
        .expect("start (the fault surfaces on the terminal event, not the start)");

    wait_until_async(Duration::from_secs(5), "the write-error event", || {
        !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    // No entry was added and the archive bytes are unchanged: the pull faulted
    // before the rewrite ever opened the zip.
    assert!(read_entry(&archive, "missing.txt").is_none());
    assert_eq!(
        std::fs::read(&archive).expect("read archive after"),
        before,
        "a pull fault must leave the zip byte-for-byte intact"
    );
}

#[tokio::test]
async fn copy_into_from_a_remote_source_cancelled_before_the_pull_leaves_the_zip_untouched() {
    let engine = TestOperations::new();
    // On the current-thread test runtime the spawned op doesn't run until we
    // await, so cancelling right after `route` returns lands the cancel at the
    // pull's first checkpoint — before the zip is ever opened.
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"keep")]);
    let before = std::fs::read(&archive).expect("read archive before");

    let (source_id, _source) = register_remote_source(&engine, &[("new.txt", b"fresh")]).await;
    let source_volume: Arc<dyn Volume> = engine.volumes().get(&source_id).expect("source volume");

    let events = Arc::new(CollectorEventSink::new());
    let start = engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![PathBuf::from("new.txt")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            false,
            None,
            None,
        )
        .await
        .expect("start remote-source copy-into");

    // Cancel before yielding to the spawned op.
    engine.cancel_write_operation(&OperationId::from_wire(start.operation_id.as_str()), false);

    wait_until_async(
        Duration::from_secs(5),
        "a terminal event (cancelled, complete, or error)",
        || {
            !events.cancelled.lock_ignore_poison().is_empty()
                || !events.complete.lock_ignore_poison().is_empty()
                || !events.errors.lock_ignore_poison().is_empty()
        },
    )
    .await;
    assert!(
        !events.cancelled.lock_ignore_poison().is_empty(),
        "a cancel before the pull must emit write-cancelled, complete: {:?}, errors: {:?}",
        events.complete.lock_ignore_poison(),
        events.errors.lock_ignore_poison()
    );
    assert!(read_entry(&archive, "new.txt").is_none());
    assert_eq!(
        std::fs::read(&archive).expect("read archive after"),
        before,
        "a cancel during the pull must leave the zip byte-for-byte intact"
    );
}

/// A move into a zip whose source refuses the delete after the edit committed
/// is reported the way a plain cross-volume move reports one: `SourceNotRemoved`
/// naming the original that stayed and where its copy landed, ❌ never a
/// `write-complete` that says everything moved (#1695: the sweep's refusal was
/// only logged, so the person was told the move finished while the original
/// stayed).
#[tokio::test]
async fn move_into_whose_source_refuses_the_delete_reports_the_source_not_removed() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"keep")]);

    let source = cmdr_fs::volume::InMemoryVolume::new("RemoteSource").with_delete_failing();
    source
        .create_file(app_path!("/new.txt"), b"fresh")
        .await
        .expect("seed remote source file");
    let source = Arc::new(source);
    let source_volume: Arc<dyn Volume> = Arc::clone(&source) as Arc<dyn Volume>;

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            vec![PathBuf::from("new.txt")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            true, // is_move
            None,
            None,
        )
        .await
        .expect("start remote-source move-into");

    wait_until_async(Duration::from_secs(5), "a terminal event (complete or error)", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        events.complete.lock_ignore_poison().is_empty(),
        "a move that left its source must not say it completed: {:?}",
        events.complete.lock_ignore_poison()
    );
    let errors = events.errors.lock_ignore_poison().clone();
    assert!(
        matches!(
            errors.first().map(|event| &event.error),
            Some(WriteOperationError::SourceNotRemoved { path, landed_at, .. })
                if path == "new.txt" && *landed_at == crate::transfer::volume::failed_path_text(&crate::testing::app_path_of(&archive))
        ),
        "the refusal names the original that stayed and the zip its copy landed in: {errors:?}"
    );
    assert_eq!(read_entry(&archive, "new.txt").as_deref(), Some(b"fresh".as_slice()));
    assert!(source.exists(app_path!("/new.txt")).await, "the original stays");
}

/// A link whose target is gone has nothing to pack (#2287): the rest lands, the link is counted,
/// and a move keeps every original, since the zip doesn't hold all of them.
#[cfg(unix)]
#[tokio::test]
async fn a_broken_link_on_a_remote_source_is_counted_and_keeps_a_moves_originals() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("placeholder.txt", b"x")]);
    let shared = tmp.path().join("shared");
    std::fs::create_dir_all(shared.join("d/sub")).expect("mkdir");
    std::fs::write(shared.join("d/sub/deep.txt"), b"deep").expect("a file");
    cmdr_fs::testing::symlink("no/such/target", shared.join("d/sub/gone")).expect("a broken link");
    cmdr_fs::testing::symlink("no/such/target", shared.join("alone")).expect("a broken link");
    let server: Arc<dyn Volume> = Arc::new(server_with_links::ServerWithLinks {
        inner: Arc::new(cmdr_local::LocalVolume::local_folder(
            "Server",
            shared.clone(),
            crate::host::testing::pane_order_host(),
        )),
    });
    let source_id = unique_lane_id();
    engine.volumes().register(&source_id, Arc::clone(&server));

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            server,
            vec![PathBuf::from("/d"), PathBuf::from("/alone")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            true, // is_move
            None,
            None,
        )
        .await
        .expect("start remote-source move-into");

    wait_until_async(Duration::from_secs(5), "a terminal event (complete or error)", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "errors: {:?}", events.errors.lock_ignore_poison());
    assert_eq!(complete[0].files_skipped, 2, "each link is counted once");
    let reasons: Vec<_> = complete[0].skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
    assert_eq!(
        reasons,
        [(SkipReason::BrokenLink, 2)],
        "inside a folder or picked itself"
    );
    assert_eq!(
        read_entry(&archive, "d/sub/deep.txt").as_deref(),
        Some(b"deep".as_slice())
    );
    assert_eq!(read_entry(&archive, "d/sub/gone"), None);
    for rel in ["d/sub/deep.txt", "d/sub/gone", "alone"] {
        assert!(
            std::fs::symlink_metadata(shared.join(rel)).is_ok(),
            "{rel} must stay at the source"
        );
    }
}

/// What the pull leaves out keeps its own reason: a link back up its own path isn't one with no
/// contents, and it's counted once, though the pull runs on the operation's own state.
#[cfg(unix)]
#[tokio::test]
async fn a_link_back_up_its_path_on_a_remote_source_names_its_reason_once() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("placeholder.txt", b"x")]);
    let shared = tmp.path().join("shared");
    std::fs::create_dir_all(shared.join("d")).expect("mkdir");
    std::fs::write(shared.join("d/a.txt"), b"data").expect("a file");
    cmdr_fs::testing::symlink("..", shared.join("d/up")).expect("a link");
    let server: Arc<dyn Volume> = Arc::new(server_with_links::ServerWithLinks {
        inner: Arc::new(cmdr_local::LocalVolume::local_folder(
            "Server",
            shared.clone(),
            crate::host::testing::pane_order_host(),
        )),
    });
    engine.volumes().register(&unique_lane_id(), Arc::clone(&server));

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            server,
            vec![PathBuf::from("/d")],
            archive.clone(),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            false, // is_move
            None,
            None,
        )
        .await
        .expect("start remote-source copy-into");

    wait_until_async(Duration::from_secs(5), "a terminal event (complete or error)", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "errors: {:?}", events.errors.lock_ignore_poison());
    assert_eq!(complete[0].files_skipped, 1);
    let reasons: Vec<_> = complete[0].skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
    assert_eq!(reasons, [(SkipReason::LinkLoop, 1)]);
    assert_eq!(read_entry(&archive, "d/a.txt").as_deref(), Some(b"data".as_slice()));
}

/// A folder of real links behind a volume with no local path, as a server is.
#[cfg(unix)]
mod server_with_links {
    use super::*;
    use cmdr_fs::app_path::AppPathBuf;

    pub(super) struct ServerWithLinks {
        pub(super) inner: Arc<cmdr_local::LocalVolume>,
    }

    crate::forward_volume_methods!(impl Volume for ServerWithLinks, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn local_path(&self) -> Option<AppPathBuf> {
            None
        }
    });
}
