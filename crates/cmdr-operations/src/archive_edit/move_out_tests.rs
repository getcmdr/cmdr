//! Headless tests for the out-of-zip MOVE compound op (`route_archive_move_out`):
//! extract through the copy engine, then a batch archive delete only on a fully
//! clean extract. The data-safety core: a dest failure, a skipped collision, or a
//! cancel must delete NOTHING from the archive.
#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume`, POSIX modes, or errnos (windows-port plan, tasks 35 and 36).

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::testing::test_volume_id;
use cmdr_operation_log::types::OperationId;
use std::future::Future;
use std::pin::Pin;

use super::test_support::*;
use cmdr_fs::volume::{
    DirectoryCreation, StreamLength, StreamWriteProgress, StreamWritten, VolumeError, WriteMode, root_volume_id,
};

/// A destination volume whose streaming write ALWAYS fails: it delegates reads,
/// metadata, and space to an inner `InMemoryVolume` but never implements
/// `write_from_stream`, so the trait default (`NotSupported`) turns every
/// extracted-file write into a destination-side failure. Used to prove that a
/// dest-side failure during move-out deletes NOTHING from the archive.
struct FailingWriteVolume {
    inner: Arc<cmdr_fs::volume::InMemoryVolume>,
}

impl Volume for FailingWriteVolume {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn root(&self) -> &AppPath {
        self.inner.root()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(cmdr_fs::volume::ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<cmdr_fs::entry::FileEntry>, VolumeError>> + Send + 'a>> {
        self.inner.list_directory(path, on_progress)
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::entry::FileEntry, VolumeError>> + Send + 'a>> {
        self.inner.get_metadata(path)
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        self.inner.exists(path)
    }
    fn is_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        self.inner.is_directory(path)
    }
    fn get_space_info<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::SpaceInfo, VolumeError>> + Send + 'a>> {
        self.inner.get_space_info()
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_export(&self) -> bool {
        true
    }
    fn lane_key(&self) -> cmdr_fs::volume::LaneKey {
        // Delegate to the inner volume so the injected unique lane key (below)
        // wins over the trait default (root `/`, shared across instances).
        self.inner.lane_key()
    }
    // `write_from_stream` deliberately NOT implemented — the trait default
    // returns `NotSupported`, which is the dest-side failure this double injects.
}

/// Builds a local-backed `ArchiveVolume` over `archive_path` for move-out tests.
///
/// The parent carries a UNIQUE lane key (via `with_lane_key`) so each test's
/// move-out gets its own operation-manager lane. The move-out reserves
/// `source_volume.lane_key()` (the archive's parent), and an `InMemoryVolume`
/// otherwise defaults its lane to its root `/` — shared across every instance,
/// serializing the whole move-out suite onto one lane (see
/// `test_support::unique_lane_id` for the isolation rationale).
fn archive_source_volume(archive_path: &Path) -> Arc<dyn Volume> {
    use cmdr_archive::{ArchiveFormat, ArchiveVolume};
    use cmdr_fs::volume::InMemoryVolume;
    use cmdr_fs::volume::host::VolumeHost;
    let parent: Arc<dyn Volume> = Arc::new(
        InMemoryVolume::new("parent")
            .with_local_fs_access()
            .with_lane_key(unique_lane_id()),
    );
    Arc::new(ArchiveVolume::new_at(
        parent,
        crate::testing::app_path_of(archive_path),
        ArchiveFormat::Zip,
        VolumeHost::detached(),
    ))
}

fn move_out_config() -> crate::VolumeCopyConfig {
    crate::VolumeCopyConfig {
        progress_interval_ms: 0,
        ..Default::default()
    }
}

#[tokio::test]
async fn move_out_lands_files_at_dest_deletes_entries_and_keeps_the_remainder() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"keep"), ("move_me.txt", b"payload")]);

    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(&dest_dir).expect("mkdir dest");

    let source_volume = archive_source_volume(&archive);
    let dest_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "dest",
        dest_dir.clone(),
        crate::host::testing::pane_order_host(),
    ));

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            source_volume,
            crate::testing::app_paths_of([archive.join("move_me.txt")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_of(&dest_dir),
            move_out_config(),
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // The file landed at the destination.
    assert_eq!(
        std::fs::read(dest_dir.join("move_me.txt")).ok().as_deref(),
        Some(b"payload".as_slice()),
        "the moved file must land at the destination"
    );
    // Its archive entry is gone, and the untouched sibling survives.
    assert!(
        read_entry(&archive, "move_me.txt").is_none(),
        "the moved entry must be deleted from the archive"
    );
    assert_eq!(
        read_entry(&archive, "keep.txt").as_deref(),
        Some(b"keep".as_slice()),
        "the untouched sibling must remain in the archive"
    );
    {
        let complete = events.complete.lock_ignore_poison();
        assert_eq!(complete[0].operation_type, WriteOperationType::Move);
    }
    // A `root`-parent op carries no settle volume id (it's `None`, not `"root"`).
    wait_until_async(Duration::from_secs(5), "the write-settled event", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(
        events.settled.lock_ignore_poison()[0].volume_id,
        None,
        "a root-parent move-out settles with no volume id"
    );
}

#[tokio::test]
async fn move_out_dest_failure_deletes_nothing_and_leaves_the_archive_readable() {
    use cmdr_fs::volume::InMemoryVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"keep"), ("move_me.txt", b"payload")]);

    let source_volume = archive_source_volume(&archive);
    let dest_volume: Arc<dyn Volume> = Arc::new(FailingWriteVolume {
        inner: Arc::new(InMemoryVolume::new("dest").with_lane_key(unique_lane_id())),
    });

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            source_volume,
            crate::testing::app_paths_of([archive.join("move_me.txt")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_buf("/out"),
            move_out_config(),
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");

    wait_until_async(Duration::from_secs(5), "the write-error event", || {
        !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    // CRITICAL: nothing was deleted — the archive is byte-for-byte intact.
    assert_eq!(
        read_entry(&archive, "move_me.txt").as_deref(),
        Some(b"payload".as_slice()),
        "a dest failure must NOT delete the archive entry (no data loss)"
    );
    assert_eq!(read_entry(&archive, "keep.txt").as_deref(), Some(b"keep".as_slice()));
    assert!(
        events.complete.lock_ignore_poison().is_empty(),
        "no write-complete on a failed move-out"
    );
}

#[tokio::test]
async fn move_out_a_lone_skipped_source_stays_in_the_archive() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"keep"), ("move_me.txt", b"payload")]);

    // The destination already holds `move_me.txt`, so a Skip-policy extract skips
    // the only source. Nothing extracted cleanly, so nothing is deleted from the
    // archive (the lone skipped source survives).
    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(&dest_dir).expect("mkdir dest");
    std::fs::write(dest_dir.join("move_me.txt"), b"EXISTING").expect("pre-existing dest");

    let source_volume = archive_source_volume(&archive);
    let dest_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "dest",
        dest_dir.clone(),
        crate::host::testing::pane_order_host(),
    ));

    let events = Arc::new(CollectorEventSink::new());
    let config = crate::VolumeCopyConfig {
        progress_interval_ms: 0,
        conflict_resolution: ConflictResolution::Skip,
        ..Default::default()
    };
    engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            source_volume,
            crate::testing::app_paths_of([archive.join("move_me.txt")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_of(&dest_dir),
            config,
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // All-or-nothing on a skip: the archive entry survives, and the pre-existing
    // destination file is untouched.
    assert_eq!(
        read_entry(&archive, "move_me.txt").as_deref(),
        Some(b"payload".as_slice()),
        "a skipped collision must NOT delete the archive entry"
    );
    assert_eq!(read_entry(&archive, "keep.txt").as_deref(), Some(b"keep".as_slice()));
    assert_eq!(
        std::fs::read(dest_dir.join("move_me.txt")).ok().as_deref(),
        Some(b"EXISTING".as_slice()),
        "Skip keeps the pre-existing destination file"
    );
}

#[tokio::test]
async fn move_out_cancel_leaves_the_archive_untouched() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"keep"), ("move_me.txt", b"payload")]);

    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(&dest_dir).expect("mkdir dest");

    let source_volume = archive_source_volume(&archive);
    let dest_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "dest",
        dest_dir.clone(),
        crate::host::testing::pane_order_host(),
    ));

    let events = Arc::new(CollectorEventSink::new());
    let start = engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            source_volume,
            crate::testing::app_paths_of([archive.join("move_me.txt")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_of(&dest_dir),
            move_out_config(),
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");

    // Cancel synchronously before yielding, so the extract observes Stopped at
    // its first cancellation check (the deferred can't run until this task
    // awaits). `false` = keep already-copied files, no rollback.
    engine.cancel_write_operation(&OperationId::from_wire(start.operation_id.as_str()), false);

    wait_until_async(
        Duration::from_secs(5),
        "a terminal event (cancelled or complete)",
        || !events.cancelled.lock_ignore_poison().is_empty() || !events.complete.lock_ignore_poison().is_empty(),
    )
    .await;
    // The archive is untouched: nothing was deleted on cancel.
    assert_eq!(
        read_entry(&archive, "move_me.txt").as_deref(),
        Some(b"payload".as_slice()),
        "cancel must NOT delete the archive entry"
    );
    assert_eq!(read_entry(&archive, "keep.txt").as_deref(), Some(b"keep".as_slice()));
    assert!(
        events.cancelled.lock_ignore_poison().len() == 1 || events.complete.lock_ignore_poison().len() == 1,
        "exactly one terminal event"
    );
}

#[tokio::test]
async fn move_out_dir_with_a_deep_skipped_child_keeps_that_child_in_the_archive() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    // A directory source with two children; one will collide at the destination.
    write_multi_zip(
        &archive,
        &[("dir/keep_me.txt", b"payload"), ("dir/collides.txt", b"archived")],
    );

    // The destination already holds `dir/collides.txt`, so a Skip-policy extract
    // skips it DEEP inside the directory subtree while `dir/keep_me.txt` lands.
    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(dest_dir.join("dir")).expect("mkdir dest/dir");
    std::fs::write(dest_dir.join("dir/collides.txt"), b"EXISTING").expect("pre-existing dest child");

    let source_volume = archive_source_volume(&archive);
    let dest_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "dest",
        dest_dir.clone(),
        crate::host::testing::pane_order_host(),
    ));

    let events = Arc::new(CollectorEventSink::new());
    let config = crate::VolumeCopyConfig {
        progress_interval_ms: 0,
        conflict_resolution: ConflictResolution::Skip,
        ..Default::default()
    };
    engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            source_volume,
            crate::testing::app_paths_of([archive.join("dir")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_of(&dest_dir),
            config,
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // CRITICAL (data safety): the deep-skipped child never landed at the dest, so
    // its archive entry MUST survive — deleting the whole `dir/` subtree would
    // lose it.
    assert_eq!(
        read_entry(&archive, "dir/collides.txt").as_deref(),
        Some(b"archived".as_slice()),
        "a deep-skipped child must NOT be deleted from the archive (no data loss)"
    );
    // The pre-existing destination copy is untouched by Skip.
    assert_eq!(
        std::fs::read(dest_dir.join("dir/collides.txt")).ok().as_deref(),
        Some(b"EXISTING".as_slice()),
        "Skip keeps the pre-existing destination file"
    );
}

/// A destination volume that delegates everything to an inner `InMemoryVolume`
/// but FAILS `write_from_stream` for one target filename. Used to make exactly
/// one source of a move-out error while its predecessors land durably, proving
/// the archive delete drops ONLY the durable prefix.
struct FailOnNameVolume {
    inner: Arc<cmdr_fs::volume::InMemoryVolume>,
    fail_name: String,
}

impl Volume for FailOnNameVolume {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn root(&self) -> &AppPath {
        self.inner.root()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn lane_key(&self) -> cmdr_fs::volume::LaneKey {
        self.inner.lane_key()
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(cmdr_fs::volume::ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<cmdr_fs::entry::FileEntry>, VolumeError>> + Send + 'a>> {
        self.inner.list_directory(path, on_progress)
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::entry::FileEntry, VolumeError>> + Send + 'a>> {
        self.inner.get_metadata(path)
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        self.inner.exists(path)
    }
    fn is_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        self.inner.is_directory(path)
    }
    fn get_space_info<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::SpaceInfo, VolumeError>> + Send + 'a>> {
        self.inner.get_space_info()
    }
    fn supports_streaming(&self) -> bool {
        true
    }
    fn supports_export(&self) -> bool {
        true
    }
    fn create_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        self.inner.create_directory(path)
    }
    fn create_directory_all<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<DirectoryCreation, VolumeError>> + Send + 'a>> {
        self.inner.create_directory_all(path)
    }
    fn write_from_stream<'a>(
        &'a self,
        dest: &'a AppPath,
        mode: WriteMode,
        length: StreamLength,
        stream: Box<dyn cmdr_fs::volume::VolumeReadStream>,
        on_progress: &'a (dyn Fn(StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<StreamWritten, VolumeError>> + Send + 'a>> {
        let fails = dest.file_name().is_some_and(|name| *name == self.fail_name);
        if fails {
            return Box::pin(async {
                Err(VolumeError::IoError {
                    message: "injected write failure".into(),
                    raw_os_error: None,
                })
            });
        }
        self.inner.write_from_stream(dest, mode, length, stream, on_progress)
    }
}

#[tokio::test]
async fn move_out_partial_skip_converges_deletes_landed_keeps_skipped() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("a.txt", b"AAA"), ("b.txt", b"BBB")]);

    // The destination already holds `b.txt`, so a Skip-policy extract skips it and
    // lands `a.txt`. Convergence: `a.txt` is deleted from the archive, `b.txt` stays.
    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(&dest_dir).expect("mkdir dest");
    std::fs::write(dest_dir.join("b.txt"), b"EXISTING").expect("pre-existing dest");

    let source_volume = archive_source_volume(&archive);
    let dest_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "dest",
        dest_dir.clone(),
        crate::host::testing::pane_order_host(),
    ));

    let events = Arc::new(CollectorEventSink::new());
    let config = crate::VolumeCopyConfig {
        progress_interval_ms: 0,
        conflict_resolution: ConflictResolution::Skip,
        ..Default::default()
    };
    engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            source_volume,
            crate::testing::app_paths_of([archive.join("a.txt"), archive.join("b.txt")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_of(&dest_dir),
            config,
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    // The landed source is gone from the archive; the skipped one survives.
    assert!(
        read_entry(&archive, "a.txt").is_none(),
        "the fully-extracted source must be deleted from the archive"
    );
    assert_eq!(
        read_entry(&archive, "b.txt").as_deref(),
        Some(b"BBB".as_slice()),
        "the skipped source must stay in the archive"
    );
    // The landed file is at the destination; the pre-existing one is untouched.
    assert_eq!(
        std::fs::read(dest_dir.join("a.txt")).ok().as_deref(),
        Some(b"AAA".as_slice())
    );
    assert_eq!(
        std::fs::read(dest_dir.join("b.txt")).ok().as_deref(),
        Some(b"EXISTING".as_slice())
    );
}

#[tokio::test]
async fn move_out_error_mid_tree_deletes_only_the_durable_prefix() {
    use cmdr_fs::volume::InMemoryVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("a.txt", b"AAA"), ("b.txt", b"BBB")]);

    // Two sources, serial order [a, b]. `a.txt` lands durably; `b.txt` fails on the
    // dest side. The archive delete drops ONLY the durable prefix (`a.txt`).
    let inner = Arc::new(
        InMemoryVolume::new("dest")
            .with_lane_key(unique_lane_id())
            .with_space_info(1 << 30, 1 << 30),
    );
    inner.create_directory(app_path!("/out")).await.expect("seed dest dir");
    let dest_volume: Arc<dyn Volume> = Arc::new(FailOnNameVolume {
        inner: Arc::clone(&inner),
        fail_name: "b.txt".to_string(),
    });
    let source_volume = archive_source_volume(&archive);

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            source_volume,
            crate::testing::app_paths_of([archive.join("a.txt"), archive.join("b.txt")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_buf("/out"),
            move_out_config(),
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");

    wait_until_async(Duration::from_secs(5), "the write-error event", || {
        !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    // Convergence on error: the durable prefix `a.txt` is deleted, the failed
    // `b.txt` stays (no data loss — its bytes never landed).
    assert!(
        read_entry(&archive, "a.txt").is_none(),
        "the durable prefix must be deleted from the archive so a retry converges"
    );
    assert_eq!(
        read_entry(&archive, "b.txt").as_deref(),
        Some(b"BBB".as_slice()),
        "the failed source must NOT be deleted from the archive"
    );
    assert!(
        events.complete.lock_ignore_poison().is_empty(),
        "no write-complete on a failed move-out"
    );
}

#[tokio::test]
async fn move_out_rollback_deletes_nothing_from_the_archive() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"keep"), ("move_me.txt", b"payload")]);

    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(&dest_dir).expect("mkdir dest");

    let source_volume = archive_source_volume(&archive);
    let dest_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "dest",
        dest_dir.clone(),
        crate::host::testing::pane_order_host(),
    ));

    let events = Arc::new(CollectorEventSink::new());
    let start = engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            source_volume,
            crate::testing::app_paths_of([archive.join("move_me.txt")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_of(&dest_dir),
            move_out_config(),
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");

    // `true` = rollback (delete already-copied files). The archive must stay intact
    // regardless: a rolled-back extraction leaves nothing durable to move out.
    engine.cancel_write_operation(&OperationId::from_wire(start.operation_id.as_str()), true);

    wait_until_async(
        Duration::from_secs(5),
        "a terminal event (cancelled or complete)",
        || !events.cancelled.lock_ignore_poison().is_empty() || !events.complete.lock_ignore_poison().is_empty(),
    )
    .await;
    assert_eq!(
        read_entry(&archive, "move_me.txt").as_deref(),
        Some(b"payload".as_slice()),
        "rollback must NOT delete the archive entry"
    );
    assert_eq!(read_entry(&archive, "keep.txt").as_deref(), Some(b"keep".as_slice()));
}

/// Moving tagged items out of a Finder-made zip lands them with their tags, and
/// the archive's `{ delete }` rewrite takes their `__MACOSX` sidecars too, so the
/// zip keeps no orphan: only what stayed, and its own sidecar.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn move_out_lands_tags_and_leaves_no_orphan_sidecar() {
    use cmdr_fs::testing::metadata_fixture::TAGS_XATTR;
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("tagged.zip");
    std::fs::write(&archive, cmdr_archive::test_fixtures::APPLE_DOUBLE_DITTO_ZIP).expect("write the zip");
    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(&dest_dir).expect("mkdir dest");
    let dest_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "dest",
        dest_dir.clone(),
        crate::host::testing::pane_order_host(),
    ));

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            archive_source_volume(&archive),
            crate::testing::app_paths_of([archive.join("tagged.txt"), archive.join("tagged-dir")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_of(&dest_dir),
            move_out_config(),
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;

    for moved in ["tagged.txt", "tagged-dir"] {
        assert!(
            xattr::get(dest_dir.join(moved), TAGS_XATTR).expect("read").is_some(),
            "tags on {moved}"
        );
    }
    let file = std::fs::File::open(&archive).expect("open the zip");
    let mut names: Vec<String> = ZipArchive::new(file)
        .expect("the zip parses")
        .file_names()
        .map(|name| name.expect("a decodable name").into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["__MACOSX/", "__MACOSX/._plain.txt", "plain.txt"]);
}

/// The reader hides some raw entries (a `..` component, a file under a file),
/// so moving their folder out never extracts them. The archive delete takes
/// only what the reader showed, so the hidden ones stay for a tool that can
/// read them, where a raw-name prefix match took them too (#525).
#[tokio::test]
async fn move_out_of_a_folder_keeps_the_entries_the_reader_hid_under_it() {
    use cmdr_local::LocalPosixVolume;

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(
        &archive,
        &[
            ("dir/a.txt", b"shown"),
            ("dir/../x.txt", b"climbs out"),
            ("dir/f", b"a file"),
            ("dir/f/g", b"under a file"),
            ("keep.txt", b"keep"),
        ],
    );
    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(&dest_dir).expect("mkdir dest");
    let dest_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "dest",
        dest_dir.clone(),
        crate::host::testing::pane_order_host(),
    ));

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            archive_source_volume(&archive),
            crate::testing::app_paths_of([archive.join("dir")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_of(&dest_dir),
            move_out_config(),
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;

    assert_eq!(
        std::fs::read(dest_dir.join("dir/a.txt")).ok().as_deref(),
        Some(b"shown".as_slice())
    );
    assert_eq!(
        std::fs::read(dest_dir.join("dir/f")).ok().as_deref(),
        Some(b"a file".as_slice())
    );
    assert!(
        read_entry(&archive, "dir/a.txt").is_none(),
        "an extracted entry leaves the archive"
    );
    assert!(
        read_entry(&archive, "dir/f").is_none(),
        "an extracted entry leaves the archive"
    );
    assert_eq!(
        read_entry(&archive, "dir/../x.txt").as_deref(),
        Some(b"climbs out".as_slice())
    );
    assert_eq!(
        read_entry(&archive, "dir/f/g").as_deref(),
        Some(b"under a file".as_slice())
    );
    assert_eq!(read_entry(&archive, "keep.txt").as_deref(), Some(b"keep".as_slice()));
}

/// ❗ The extract's sink WRAPS the real one, so it forwards everything but the
/// copy's terminals, the sources-gone prompt included: swallowed, the person is
/// never asked and the operation waits forever (`OperationEventSink`'s doc).
#[test]
fn the_extract_sink_forwards_the_sources_gone_prompt() {
    use crate::types::{SourcesGoneNext, WriteSourcesGoneEvent};

    let inner = Arc::new(CollectorEventSink::new());
    let sink = super::move_out::SuppressTerminalsSink::over(Arc::clone(&inner) as Arc<dyn OperationEventSink>);
    let event = WriteSourcesGoneEvent {
        operation_id: "move-out-sources-gone".to_string(),
        operation_type: WriteOperationType::Move,
        total_count: 2,
        gone_count: 1,
        gone_sample: vec!["/a.zip/gone.txt".to_string()],
        next: SourcesGoneNext::AwaitingAnswer,
    };

    sink.emit_sources_gone(event.clone());

    assert_eq!(*inner.sources_gone.lock_ignore_poison(), vec![event]);
}

/// Its twin for the Locked-items question, for the same reason.
#[test]
fn the_extract_sink_forwards_the_locked_items_prompt() {
    use crate::types::WriteLockedSourcesEvent;

    let inner = Arc::new(CollectorEventSink::new());
    let sink = super::move_out::SuppressTerminalsSink::over(Arc::clone(&inner) as Arc<dyn OperationEventSink>);
    let event = WriteLockedSourcesEvent {
        operation_id: "move-out-locked".to_string(),
        operation_type: WriteOperationType::Move,
        locked_count: 1,
        locked_sample: vec!["/a.zip/locked.txt".to_string()],
    };

    sink.emit_locked_sources(event.clone());

    assert_eq!(*inner.locked_sources.lock_ignore_poison(), vec![event]);
}

/// The extract landed but the archive can't be rewritten (its folder is
/// read-only, so the rewrite's temp has nowhere to go): the entries stay in
/// the zip and the copies at the destination, which is a move whose sources
/// couldn't be removed. It's reported as `SourceNotRemoved`, the way a plain
/// cross-volume move reports one, ❌ never the rewrite's bare refusal, which
/// reads as "nothing moved" and sends a retry into the copies that did (#1695).
#[tokio::test]
async fn move_out_whose_rewrite_is_refused_reports_the_sources_not_removed() {
    use cmdr_local::LocalPosixVolume;
    use std::os::unix::fs::PermissionsExt;
    if cmdr_fs::testing::is_root() {
        return; // Root ignores the read-only folder, so the rewrite would land.
    }

    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let zip_dir = tmp.path().join("zips");
    std::fs::create_dir_all(&zip_dir).expect("mkdir zips");
    let archive = zip_dir.join("a.zip");
    write_multi_zip(&archive, &[("keep.txt", b"keep"), ("move_me.txt", b"payload")]);
    let before = std::fs::read(&archive).expect("read archive before");
    std::fs::set_permissions(&zip_dir, std::fs::Permissions::from_mode(0o555)).expect("close the zip's folder");

    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(&dest_dir).expect("mkdir dest");
    let dest_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "dest",
        dest_dir.clone(),
        crate::host::testing::pane_order_host(),
    ));

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            archive_source_volume(&archive),
            crate::testing::app_paths_of([archive.join("move_me.txt")]),
            test_volume_id("dest"),
            dest_volume,
            crate::testing::app_path_of(&dest_dir),
            move_out_config(),
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");

    wait_until_async(Duration::from_secs(5), "a terminal event (complete or error)", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    std::fs::set_permissions(&zip_dir, std::fs::Permissions::from_mode(0o755)).expect("reopen the zip's folder");

    let errors = events.errors.lock_ignore_poison();
    assert!(
        matches!(
            errors.first().map(|event| &event.error),
            Some(WriteOperationError::SourceNotRemoved { path, landed_at, .. })
                if path == &archive.join("move_me.txt").display().to_string()
                    && landed_at == &dest_dir.display().to_string()
        ),
        "the move names the entry that stayed and where its copy landed: {errors:?}"
    );
    assert_eq!(
        std::fs::read(dest_dir.join("move_me.txt")).ok().as_deref(),
        Some(b"payload".as_slice())
    );
    assert_eq!(std::fs::read(&archive).expect("read archive after"), before);
}

/// A move out of a zip on a share, whose rewrite's upload the share drops, and
/// a Cancel while the edit waits for it: the partial upload's delete can't
/// reach a share that's out, so the temp stays listed. The move's
/// `write-cancelled` names it and hands it to the background cleanup, as every
/// other archive edit's terminal does (`engine.rs::EditLeftovers`), ❌ never a
/// bare cancel that leaves it to the next launch (#1696's "other paths": the
/// move-out was the one route that skipped the leftovers).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn move_out_whose_rewrite_stops_names_the_temp_it_left() {
    use crate::transfer::outage_volume_test_support::OutageVolume;
    use crate::types::StagedLeftoverFate;
    use cmdr_archive::{ArchiveFormat, ArchiveVolume};
    use cmdr_fs::volume::InMemoryVolume;
    use cmdr_fs::volume::host::VolumeHost;

    const NAS_ID: &str = "move-out-temp-left-nas";
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let staged = tmp.path().join("a.zip");
    write_multi_zip(&staged, &[("keep.txt", b"keep"), ("move_me.txt", b"payload")]);
    let inner = Arc::new(InMemoryVolume::new("Testnas"));
    inner.create_directory(app_path!("/share")).await.unwrap();
    inner
        .create_file(
            app_path!("/share/a.zip"),
            &std::fs::read(&staged).expect("the zip's bytes"),
        )
        .await
        .unwrap();
    let nas = OutageVolume::forwarding(Arc::clone(&inner), NAS_ID);
    engine
        .volumes()
        .register(&test_volume_id(NAS_ID), Arc::clone(&nas) as Arc<dyn Volume>);
    // The share's first write is the rewrite's upload: the extract writes to `dest`.
    nas.drop_at_write(0);
    let archive = PathBuf::from("/share/a.zip");
    let source_volume: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
        Arc::clone(&nas) as Arc<dyn Volume>,
        app_path!("/share/a.zip").to_owned(),
        ArchiveFormat::Zip,
        VolumeHost::detached(),
    ));
    let dest = InMemoryVolume::new("dest").with_lane_key(unique_lane_id());
    dest.create_directory(app_path!("/out")).await.unwrap();
    let dest: Arc<dyn Volume> = Arc::new(dest);

    let events = Arc::new(CollectorEventSink::new());
    let start = engine
        .route_archive_move_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            test_volume_id(NAS_ID),
            source_volume,
            crate::testing::app_paths_of([archive.join("move_me.txt")]),
            test_volume_id("dest"),
            dest,
            crate::testing::app_path_buf("/out"),
            move_out_config(),
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");
    wait_until_async(Duration::from_secs(5), "the rewrite to wait for the share", || {
        nas.reconnect_attempts() > 0
    })
    .await;
    engine.cancel_write_operation(&OperationId::from_wire(start.operation_id.as_str()), false);
    wait_until_async(Duration::from_secs(5), "a terminal event", || {
        !events.cancelled.lock_ignore_poison().is_empty()
            || !events.complete.lock_ignore_poison().is_empty()
            || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;

    let cancelled = events.cancelled.lock_ignore_poison().clone();
    let [cancelled] = cancelled.as_slice() else {
        panic!(
            "one `write-cancelled`, got {cancelled:?} (errors {:?})",
            events.errors.lock_ignore_poison()
        );
    };
    assert!(
        matches!(
            cancelled.rollback.staged_leftovers.as_slice(),
            [group] if group.fate == StagedLeftoverFate::RemovedWhenBack
                && group.count == 1
                && group.example_name.starts_with("a.zip.cmdr-tmp-")
        ),
        "the temp the share couldn't take is named: {:?}",
        cancelled.rollback.staged_leftovers
    );
    nas.become_reachable();
    assert!(
        inner.exists(app_path!("/share/a.zip")).await,
        "the archive stays at its name"
    );
}

/// Reads the move-out's journal row once its extract and rewrite settled.
async fn journaled_move_out_row(
    log: &TestOperationLog,
    op_id: &str,
) -> Option<cmdr_operation_log::store::OperationRow> {
    use cmdr_operation_log::store::{open_read_connection, read_operation};
    let jdb = log.db().to_path_buf();
    let id = op_id.to_string();
    wait_until_async(Duration::from_secs(5), "the move-out's journal row to finish", || {
        open_read_connection(&jdb)
            .ok()
            .and_then(|c| read_operation(&c, &OperationId::from_wire(&id)).ok().flatten())
            .is_some_and(|r| r.execution_status != cmdr_operation_log::types::ExecutionStatus::Running)
    })
    .await;
    let conn = open_read_connection(log.db()).expect("read conn");
    read_operation(&conn, &OperationId::from_wire(op_id)).expect("read")
}

/// A move out of a zip journals one archive-edit row under the initiator of whoever
/// started it (TC4a). Before, the move-out opened no row at all, so an agent's move
/// out of a zip left no credit anywhere.
#[tokio::test]
async fn move_out_journals_its_row_under_the_initiator_of_whoever_started_it() {
    use cmdr_local::LocalPosixVolume;
    use cmdr_operation_log::types::{ArchiveSubkind, Initiator, OpKind, RollbackState};

    for initiator in [Initiator::User, Initiator::AiClient, Initiator::Agent] {
        let log = TestOperationLog::new("move_out_journals_initiator");
        let engine = TestOperations::journaling_into(&log);
        let tmp = tempfile::tempdir().expect("tempdir");
        let archive = tmp.path().join("a.zip");
        write_multi_zip(&archive, &[("keep.txt", b"keep"), ("move_me.txt", b"payload")]);
        let dest_dir = tmp.path().join("out");
        std::fs::create_dir_all(&dest_dir).expect("mkdir dest");
        let dest_volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
            "dest",
            dest_dir.clone(),
            crate::host::testing::pane_order_host(),
        ));

        let events = Arc::new(CollectorEventSink::new());
        let start = engine
            .route_archive_move_out(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                root_volume_id(),
                archive_source_volume(&archive),
                crate::testing::app_paths_of([archive.join("move_me.txt")]),
                test_volume_id("dest"),
                dest_volume,
                crate::testing::app_path_of(&dest_dir),
                move_out_config(),
                initiator,
            )
            .await
            .expect("start move-out");

        let row = journaled_move_out_row(&log, &start.operation_id)
            .await
            .expect("a move out of a zip journals a row");
        assert_eq!(row.initiator, initiator, "the row credits whoever started the move");
        assert_eq!(row.kind, OpKind::ArchiveEdit);
        assert_eq!(row.archive_subkind, Some(ArchiveSubkind::Edit));
        assert_eq!(
            (row.items_done, row.bytes_total),
            (1, 7),
            "the header says what the extract moved, ❌ not zero done"
        );
        assert_eq!(
            row.rollback_state,
            RollbackState::NotRollbackable,
            "an archive rewrite can't be reversed"
        );
    }
}

/// Cancels once a source is out of the zip.
struct CancelsAfterOne {
    inner: Arc<CollectorEventSink>,
    engine: crate::Operations,
}

impl crate::event_sinks::SinkDecorator for CancelsAfterOne {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        if event.outcome == crate::types::SourceItemOutcome::Done {
            self.engine
                .cancel_write_operation(&OperationId::from_wire(event.operation_id.as_str()), false);
        }
        self.inner.emit_source_item_done(event);
    }
}

/// A canceled move out keeps what it had taken out, so its message and its history both count those, and
/// not the one it skipped. The message said "Nothing was moved" beside the files it had just put there.
#[tokio::test]
async fn move_out_canceled_partway_counts_what_is_out() {
    let log = TestOperationLog::new("move-out-canceled");
    let engine = TestOperations::journaling_into(&log);
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("clash.txt", b"new"), ("one.txt", b"1"), ("two.txt", b"2")]);
    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(&dest_dir).expect("mkdir dest");
    std::fs::write(dest_dir.join("clash.txt"), b"old").expect("a clash");
    let events = Arc::new(CollectorEventSink::new());
    let sink = CancelsAfterOne {
        inner: Arc::clone(&events),
        engine: crate::Operations::clone(&engine),
    };

    let started = engine
        .route_archive_move_out(
            Arc::new(sink),
            root_volume_id(),
            archive_source_volume(&archive),
            crate::testing::app_paths_of(["clash.txt", "one.txt", "two.txt"].map(|name| archive.join(name))),
            test_volume_id("dest"),
            Arc::new(cmdr_local::LocalPosixVolume::local_folder(
                "dest",
                dest_dir.clone(),
                crate::host::testing::pane_order_host(),
            )),
            crate::testing::app_path_of(&dest_dir),
            crate::VolumeCopyConfig {
                conflict_resolution: ConflictResolution::Skip,
                ..move_out_config()
            },
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");
    wait_until_async(Duration::from_secs(5), "the move to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;

    let out = ["one.txt", "two.txt"].map(|name| dest_dir.join(name).exists());
    let out = out.into_iter().filter(|there| *there).count();
    assert!(out > 0, "the first one is out");
    let canceled = events.cancelled.lock_ignore_poison()[0].clone();
    assert_eq!(canceled.files_processed, 0, "nothing left the zip");
    assert!(read_entry(&archive, "one.txt").is_some(), "the zip keeps everything");
    assert_eq!(
        canceled.rollback.originals_still_in_place.map(|kept| kept.count),
        Some(3),
        "so the message has to say that what is out is in the zip too"
    );
    let conn = cmdr_operation_log::store::open_read_connection(log.db()).expect("read conn");
    let row = cmdr_operation_log::store::read_operation(&conn, &OperationId::from_wire(&started.operation_id))
        .expect("read op");
    assert_eq!(row.expect("a row").items_done, 0, "and so does the history");
}
