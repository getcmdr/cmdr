//! Cancelling a same-volume rename-merge mid-flight: what's already moved stays
//! moved, and what hasn't stays at the source.
//!
//! The cancel is wired to the merge's own progress rather than a wall clock: a
//! `LocalVolume` wrapper fires `cancel_write_operation` the instant the
//! first child rename lands, so `rename_merge_directory`'s per-child recheck
//! bails on the next iteration with the rest of the tree untouched. The merge
//! semantics these tests assume are in `rename_merge_tests.rs`.

use super::move_same::move_within_same_volume_with_progress;
use super::rename_merge_test_support::{exists, make_state, mkdir, write_file};
use crate::Operations;
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::journal;
use crate::testing::{TestOperationLog, TestOperations};
use cmdr_fs::app_path::AppPath;
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{Initiator, NotRollbackableReason, OpKind, OperationId, RollbackState};

use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationError};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_local::LocalVolume;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::TempDir;

/// A `LocalVolume` wrapper that fires `cancel_write_operation` the instant
/// the FIRST child rename lands, so the cancel is deterministically wired to the
/// operation's own progress instead of a wall clock. The first child still moves
/// (we cancel AFTER its rename returns `Ok`), and `rename_merge_directory`'s
/// per-child `is_cancelled` recheck at the top of the next loop iteration then
/// bails with `Cancelled` while the remaining 39 children are still at the
/// source. This kills the old 1 ms-sleep flake (a fast run finished the whole
/// merge before the sleep elapsed, so the op returned `Ok` and the test failed).
struct CancelOnFirstRenameVolume {
    inner: Arc<LocalVolume>,
    engine: Operations,
    operation_id: OperationId,
    renames: AtomicUsize,
}

impl Volume for CancelOnFirstRenameVolume {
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
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.inner.list_directory(path, on_progress)
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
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
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        self.inner.delete(path)
    }
    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let result = self.inner.rename(from, to, force).await;
            // The instant the first child rename lands, cancel the op. The next
            // loop iteration's `is_cancelled` recheck bails with `Cancelled`
            // while children remain — no wall clock, no race.
            if result.is_ok() && self.renames.fetch_add(1, Ordering::SeqCst) == 0 {
                self.engine.cancel_write_operation(&self.operation_id, false);
            }
            result
        })
    }
    fn scan_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::CopyScanResult, VolumeError>> + Send + 'a>> {
        self.inner.scan_for_copy(path)
    }
}

/// Merges `src/album` of `root` into `dst/album`, journaled under `op_id`, with a cancel right after
/// the first child's rename (see `CancelOnFirstRenameVolume`).
async fn merge_cancelled_after_one_child(
    engine: &TestOperations,
    op_id: &str,
    root: &Path,
) -> Result<(), WriteOperationError> {
    let op = engine.register_state(op_id, make_state(engine));
    let volume: Arc<dyn Volume> = Arc::new(CancelOnFirstRenameVolume {
        engine: Operations::clone(engine),
        inner: Arc::new(LocalVolume::local_folder(
            "V",
            root.to_path_buf(),
            crate::host::testing::pane_order_host(),
        )),
        operation_id: op.id().clone(),
        renames: AtomicUsize::new(0),
    });
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Stop,
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    };
    let events = Arc::new(CollectorEventSink::new());
    let scope = op.state().scope();
    journal::open_volume_op(scope, op.id(), OpKind::Move, Initiator::User, "v", Some("v"), 1);
    let result = move_within_same_volume_with_progress(
        Arc::clone(&events) as Arc<dyn OperationEventSink>,
        op.id().as_str(),
        op.state(),
        volume,
        &crate::testing::app_paths_of(&[root.join("src/album")]),
        &crate::testing::app_path_of(&root.join("dst")),
        &config,
    )
    .await;
    let status = journal::execution_status_from_error(result.as_ref().err());
    journal::finalize_op_recorded(scope, OpKind::Move, status, &op.state().endings);
    let cancelled = events.cancelled.lock_ignore_poison();
    assert_eq!(cancelled.len(), 1, "one ending");
    assert_eq!(
        cancelled[0].files_processed, 1,
        "the message counts the child that moved"
    );
    drop(cancelled);
    result
}

/// Cancel mid-merge keeps already-renamed children at the destination and does
/// NOT delete a source dir that still holds unmoved children. The cancel is
/// deterministically tied to the first child rename (see
/// `CancelOnFirstRenameVolume`), so exactly one child moves and the rest stay at
/// the source — robust regardless of how fast the merge runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rename_merge_cancel_keeps_moved_children_and_preserves_source() {
    let engine = TestOperations::new();
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    // Many fresh children so the walk is mid-flight when cancel fires.
    for i in 0..40 {
        write_file(root, &format!("src/album/f{:02}.txt", i), b"SRC");
    }
    mkdir(root, "dst/album");

    let result = merge_cancelled_after_one_child(&engine, "rename-merge-cancel", root).await;

    assert!(
        matches!(result, Err(WriteOperationError::Cancelled { .. })),
        "cancel mid-merge surfaces as Cancelled, got {:?}",
        result
    );

    // The cancel fires right after the first child rename lands, so exactly one
    // child moved and the other 39 stay at the source. The source dir survives
    // because it still holds unmoved children (never deleted while content
    // remains).
    let moved = (0..40)
        .filter(|i| exists(root, &format!("dst/album/f{:02}.txt", i)))
        .count();
    let remaining = (0..40)
        .filter(|i| exists(root, &format!("src/album/f{:02}.txt", i)))
        .count();
    assert_eq!(moved + remaining, 40, "no child is lost on cancel");
    assert_eq!(moved, 1, "exactly the first child moved before the cancel landed");
    assert_eq!(remaining, 39, "the cancel stops the walk while children remain");
    assert!(
        exists(root, "src/album"),
        "source dir holding unmoved children is never deleted on cancel"
    );
}

/// The child that moved has no row of its own, so the history can't bring it back and has to say so.
/// It read as undoable, and the undo did nothing and said nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_cancelled_after_its_first_child_says_it_cannot_be_undone() {
    let log = TestOperationLog::new("rename-merge-cancel");
    let engine = TestOperations::journaling_into(&log);
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_file(root, "src/album/a.txt", b"SRC");
    write_file(root, "src/album/b.txt", b"SRC");
    mkdir(root, "dst/album");

    let result = merge_cancelled_after_one_child(&engine, "rename-merge-cancel-history", root).await;

    assert!(
        matches!(result, Err(WriteOperationError::Cancelled { .. })),
        "{result:?}"
    );
    let conn = open_read_connection(log.db()).expect("read conn");
    let row = read_operation(&conn, &OperationId::from_wire("rename-merge-cancel-history"))
        .expect("read op")
        .expect("op row");
    assert_eq!(row.items_done, 1, "the history counts it too");
    assert_eq!(
        (row.rollback_state, row.not_rollbackable_reason),
        (
            RollbackState::NotRollbackable,
            Some(NotRollbackableReason::DirectoryMerge)
        )
    );
}
