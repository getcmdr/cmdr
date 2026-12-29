//! A permanent delete of a folder that holds a mounted drive refuses up front,
//! on a synthetic APFS image mounted inside a test folder (macOS); and a trash
//! onto a drive whose trash folder takes no writes says so.
//!
//! `#[ignore]`d: each attaches a real disk image. Hand-run with
//! `cargo nextest run -p cmdr-operations --run-ignored only -E 'test(delete::real_image::)'`,
//! or through `pnpm check disk-images`. Serialized in the `disk-image` nextest
//! group, and machine-wide by the harness's session lock. The fixture:
//! `mount_boundary::test_support::NestedMount`.

use cmdr_fs::testing::test_volume_id;
use cmdr_operation_log::types::OperationId;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use cmdr_fs::volume::{Volume, root_volume_id};
use cmdr_local::LocalPosixVolume;

use super::volume_walker::delete_volume_files_with_progress_inner;
use super::walker::delete_files_with_progress_inner;
use crate::Operations;
use crate::event_sinks::{CollectorEventSink, CollectorScanPreviewSink, ScanPreviewEventSink};
use crate::mount_boundary::test_support::{NestedMount, PendingMount, assert_refused_at_the_mount};
use crate::scan_cache::ScanPreviewState;
use crate::scan_preview::run_scan_preview;
use crate::scan_watchdog::{ScanTarget, ScanWatchdog};
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::types::{ScanPreviewPurpose, WriteOperationConfig};
use cmdr_fs::testing::disk_images::{DiskImage, DiskImageSession, ImageSpec};

fn state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::from_millis(50)))
}

/// Runs the delete dialog's preview of `sources` to its end, caching what it found.
async fn run_delete_preview(engine: &TestOperations, sources: &[PathBuf], preview_id: &str) {
    let preview_state = Arc::new(ScanPreviewState {
        cancelled: AtomicBool::new(false),
        progress_interval: Duration::from_millis(50),
        leaves_out: cmdr_fs::volume::LeftOutFiles::default(),
    });
    let watchdog = ScanWatchdog::start(
        engine,
        preview_id.to_string(),
        ScanTarget::of(sources, &root_volume_id()),
        Duration::from_secs(600),
        Arc::clone(&preview_state),
        Arc::new(CollectorScanPreviewSink::new()) as Arc<dyn ScanPreviewEventSink>,
    );
    let (walker, walk_id, walk_sources) = (Operations::clone(engine), preview_id.to_string(), sources.to_vec());
    tokio::task::spawn_blocking(move || {
        run_scan_preview(
            &walker,
            Arc::new(CollectorScanPreviewSink::new()),
            walk_id,
            walk_sources,
            preview_state,
            ScanPreviewPurpose::Delete,
            watchdog,
        );
    })
    .await
    .expect("the walk thread joins");
}

#[test]
#[ignore = "attaches a real disk image; run via `pnpm check disk-images`"]
fn a_permanent_delete_of_a_folder_holding_a_mounted_drive_refuses_and_deletes_nothing() {
    let nested = NestedMount::mount();
    let engine = TestOperations::new();

    // allowed-std-join: a real disk image's native mount
    for source in [nested.folder(), nested.folder().join("mnt")] {
        let result = delete_files_with_progress_inner(
            &CollectorEventSink::new(),
            &OperationId::from_wire("op-delete-nested-mount"),
            &state(&engine),
            std::slice::from_ref(&source),
            &WriteOperationConfig::default(),
        );
        assert_refused_at_the_mount(result);
        nested.assert_untouched();
    }
}

/// The delete reuses its preview's file list wholesale, so the preview's walk
/// is a gate too: a list that crossed the mount would be deleted as is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches a real disk image; run via `pnpm check disk-images`"]
async fn a_delete_preview_of_a_folder_holding_a_mounted_drive_caches_nothing_to_delete() {
    let nested = NestedMount::mount();
    let engine = TestOperations::new();
    let sources = vec![nested.folder()];
    let preview_id = format!("nested-mount-{}", std::process::id());
    run_delete_preview(&engine, &sources, &preview_id).await;

    assert!(
        engine
            .stores()
            .previews()
            .take_cached_scan_result(&preview_id, &sources)
            .is_none(),
        "❗ a delete preview must not cache a file list that crosses the mount"
    );
    let result = delete_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-delete-nested-mount-preview"),
        &state(&engine),
        &sources,
        &WriteOperationConfig {
            preview_id: Some(preview_id),
            ..WriteOperationConfig::default()
        },
    );
    assert_refused_at_the_mount(result);
    nested.assert_untouched();
}

/// A drive mounted after the preview finished, before Delete was pressed: the
/// preview's list names `mnt/precious.txt`, which is now the DRIVE's file. The
/// delete phase re-asks the mount table before it removes anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches a real disk image; run via `pnpm check disk-images`"]
async fn a_delete_of_a_folder_a_drive_was_mounted_in_after_its_preview_refuses_and_deletes_nothing() {
    let session = DiskImageSession::acquire();
    let pending = PendingMount::new();
    let engine = TestOperations::new();
    let sources = vec![pending.folder()];
    let preview_id = format!("mounted-after-preview-{}", std::process::id());
    run_delete_preview(&engine, &sources, &preview_id).await;
    let nested = pending.mount_in(&session);

    let result = delete_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-delete-mounted-after-preview"),
        &state(&engine),
        &sources,
        &WriteOperationConfig {
            preview_id: Some(preview_id),
            ..WriteOperationConfig::default()
        },
    );

    assert_refused_at_the_mount(result);
    nested.assert_untouched();
}

/// An item whose own folder is fine but whose drive's Trash takes no writes
/// refuses as `TrashNotWritable`, so the dialog can offer the permanent delete
/// that still works (cmdr-reports#104). The image's `.Trashes/<uid>` is made by a
/// first, successful trash, then closed to writes.
#[test]
#[ignore = "attaches a real disk image; run via `pnpm check disk-images`"]
fn an_item_whose_trash_takes_no_writes_refuses_as_trash_not_writable() {
    use std::os::unix::fs::PermissionsExt;

    use super::trash::{move_to_trash_sync, trash_dir_for_path};
    use crate::mutation_error::MutationError;
    use crate::types::TrashRefusalKind;

    let session = DiskImageSession::acquire();
    let image = DiskImage::attach(&session, ImageSpec::Apfs).expect("attach the image");
    let root = image.volumes()[0].mount_point.clone();
    // allowed-std-join: a real disk image's native mount
    let first = root.join("first.txt");
    std::fs::write(&first, b"first").expect("a file on the image");
    move_to_trash_sync(&first).expect("the first trash makes the drive's trash folder");
    let trash = trash_dir_for_path(&root).expect("the drive has a trash folder now");

    // allowed-std-join: a real disk image's native mount
    let file = root.join("report.txt");
    std::fs::write(&file, b"report").expect("a second file");
    std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o500)).expect("close the trash");
    let result = move_to_trash_sync(&file);
    std::fs::set_permissions(&trash, std::fs::Permissions::from_mode(0o700)).expect("reopen the trash");

    assert!(
        matches!(
            result,
            Err(MutationError::TrashRefused {
                reason: TrashRefusalKind::TrashNotWritable,
                ..
            })
        ),
        "expected a TrashNotWritable refusal, got {result:?}"
    );
    assert!(file.exists(), "a refused item stays where it was");
}

/// An item in the trash stays there and counts as refused, ❌ never as trashed again: macOS answers such
/// a move as done and moves nothing, so the batch reported success and the history got a row whose undo
/// had nowhere to go.
#[test]
#[ignore = "attaches a real disk image; run via `pnpm check disk-images`"]
fn an_item_already_in_the_drives_trash_is_refused_and_leaves_no_row() {
    use super::trash::{FinderFallback, move_to_trash_sync, trash_dir_for_path, trash_files_with_progress};
    use crate::types::{TrashRefusalKind, WriteOperationError};
    use cmdr_fs::ignore_poison::IgnorePoison as _;

    let session = DiskImageSession::acquire();
    let image = DiskImage::attach(&session, ImageSpec::Apfs).expect("attach the image");
    let root = image.volumes()[0].mount_point.clone();
    // allowed-std-join: a real disk image's native mount
    let file = root.join("report.txt");
    std::fs::write(&file, b"report").expect("a file on the image");
    let in_trash = move_to_trash_sync(&file)
        .expect("the first trash")
        .expect("macOS says where");
    let trash = trash_dir_for_path(&root).expect("the drive has a trash folder now");
    assert!(crate::TrashRoutingAnswer::is_in_trash_folder(&trash), "{trash:?}");
    assert!(!crate::TrashRoutingAnswer::is_in_trash_folder(&root));

    let engine = TestOperations::new();
    let events = CollectorEventSink::new();
    let result = trash_files_with_progress(
        &events,
        &OperationId::from_wire("op-trash-in-trash"),
        &state(&engine),
        std::slice::from_ref(&in_trash),
        None,
        FinderFallback::Off,
    );

    assert!(
        matches!(
            result,
            Err(WriteOperationError::TrashRefused {
                reason: TrashRefusalKind::AlreadyInTrash,
                item_count: 1,
                ..
            })
        ),
        "{result:?}"
    );
    assert!(events.complete.lock_ignore_poison().is_empty(), "no \"Trash complete\"");
    assert_eq!(std::fs::read(&in_trash).expect("still there"), b"report");
}

/// A folder opened as its own volume (`LocalPosixVolume`) reaches the mount
/// through the volume walker, which asks no device of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches a real disk image; run via `pnpm check disk-images`"]
async fn a_volume_delete_of_a_folder_holding_a_mounted_drive_refuses_and_deletes_nothing() {
    let nested = NestedMount::mount();
    let engine = TestOperations::new();
    let volume: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
        "V",
        nested.dir.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    engine
        .volumes()
        .register(&test_volume_id("vol-nested-mount"), Arc::clone(&volume));
    let folder = crate::testing::under_root(&*volume, "folder");

    let result = delete_volume_files_with_progress_inner(
        volume,
        &test_volume_id("vol-nested-mount"),
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-volume-delete-nested-mount"),
        &state(&engine),
        &[folder],
        &WriteOperationConfig::default(),
    )
    .await;

    assert_refused_at_the_mount(result);
    nested.assert_untouched();
}
