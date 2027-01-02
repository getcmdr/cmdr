//! A delete removes the `._` files of its folders as items it listed itself, and never one it didn't:
//! macOS's `rmdir` would sweep those along. On a drive that keeps tags in `._name`, the kernel takes that
//! file when `name` goes, before or after its own turn; such a drive is played (`PlayedSidecarDrive`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::super::event_sinks::{CollectorEventSink, OperationEventSink};
use super::super::state::{CachedScanResult, FileInfo, OperationIntent};
use super::super::testing::TestOperations;
use super::super::transfer::move_op::test_support::OnAnnounce;
use super::super::types::{ScanPreviewPurpose, WriteOperationConfig, WriteOperationError};
use super::walker::delete_files_with_progress_inner;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{PlayedSidecarDrive, TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::CopyScanResult;
use cmdr_operation_log::types::{Initiator, OperationId};

const WAIT: Duration = Duration::from_secs(10);

/// `folder/` with two files and a subfolder, each with its `._name`, and a `._alone` of nobody's.
fn tagged_folder(root: &Path) -> PathBuf {
    let folder = root.join("folder");
    fs::create_dir_all(folder.join("sub")).expect("folders");
    for name in ["x", "._x", "-x", "._-x", "._sub", "._alone", "sub/in", "sub/._in"] {
        fs::write(folder.join(name), name).expect("a file");
    }
    folder
}

fn delete(
    engine: &TestOperations,
    folder: &Path,
    config: &WriteOperationConfig,
) -> (CollectorEventSink, Result<(), WriteOperationError>) {
    let sink = CollectorEventSink::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let ended = delete_files_with_progress_inner(
        &sink,
        &OperationId::from_wire("op-dotted"),
        &state,
        &[folder.to_path_buf()],
        config,
    );
    (sink, ended)
}

/// The scan names every `._` file, on a drive that keeps them for the kernel too: one left out would
/// keep its folder once its `name` is gone without it.
#[test]
fn a_delete_lists_each_dotted_file_itself() {
    for keeps_sidecars in [false, true] {
        let root = TestDir::new("delete-dotted-listed");
        let _drive = keeps_sidecars.then(|| PlayedSidecarDrive::at(&root));
        let folder = tagged_folder(&root);

        let (sink, ended) = delete(&TestOperations::new(), &folder, &WriteOperationConfig::default());

        ended.unwrap_or_else(|e| panic!("keeps sidecars {keeps_sidecars}: {e:?}"));
        assert!(!folder.exists());
        assert_eq!(
            sink.complete.lock_ignore_poison()[0].files_processed,
            8,
            "{keeps_sidecars}"
        );
    }
}

/// `name` gone by somebody else's hand leaves its `._name` behind, which the delete listed.
#[test]
fn a_sidecar_whose_item_vanished_goes_by_its_own_listing() {
    let root = TestDir::new("delete-dotted-orphaned");
    let _drive = PlayedSidecarDrive::at(&root);
    let folder = root.join("folder");
    fs::create_dir(&folder).expect("folder");
    for name in ["a", "x", "._x"] {
        fs::write(folder.join(name), name).expect("a file");
    }
    let hook = OnAnnounce::new();
    let vanishes = folder.join("x");
    hook.set(move |_| drop(fs::remove_file(&vanishes)));

    let engine = TestOperations::with(|b| b.own_writes(hook.clone()));
    let (_, ended) = delete(&engine, &folder, &WriteOperationConfig::default());

    ended.expect("everything goes");
    assert!(!folder.exists());
}

/// The kernel took `._name` with `name` ahead of its turn, or it went first by itself: done either way.
#[test]
fn a_pair_goes_in_whichever_order_it_was_listed() {
    for order in [["x", "._x"], ["._x", "x"]] {
        let root = TestDir::new("delete-dotted-order");
        let _drive = PlayedSidecarDrive::at(&root);
        let folder = root.join("folder");
        fs::create_dir(&folder).expect("folder");
        let files = order.map(|name| {
            let path = folder.join(name);
            fs::write(&path, name).expect("a file");
            let metadata = fs::symlink_metadata(&path).expect("stat");
            FileInfo::new(path, root.to_path_buf(), &metadata)
        });
        let bytes = files.iter().map(|file| file.progress_bytes).sum();
        let scan = CachedScanResult::from_local_walk(
            ScanPreviewPurpose::Delete,
            vec![folder.clone()],
            files.into(),
            vec![folder.clone()],
            bytes,
            bytes,
            vec![(
                folder.clone(),
                CopyScanResult {
                    file_count: 2,
                    dir_count: 0,
                    total_bytes: bytes,
                    dedup_bytes: bytes,
                    top_level_is_directory: true,
                    top_level_modified_at: None,
                    top_level_created_at: None,
                },
            )],
        );
        let engine = TestOperations::new();
        engine.stores().previews().insert_scan_result("order".into(), scan);
        let config = WriteOperationConfig {
            preview_id: Some("order".into()),
            ..WriteOperationConfig::default()
        };

        let (sink, ended) = delete(&engine, &folder, &config);

        ended.unwrap_or_else(|e| panic!("{order:?}: {e:?}"));
        assert!(!folder.exists(), "{order:?}");
        assert_eq!(sink.complete.lock_ignore_poison()[0].files_processed, 2, "{order:?}");
    }
}

/// Nobody asked to delete it, so it stays, and the person hears that its folder did.
#[test]
fn a_dotted_file_that_arrives_meanwhile_keeps_its_folder() {
    let root = TestDir::new("delete-dotted-late");
    let folder = tagged_folder(&root);
    let hook = OnAnnounce::new();
    let (at, late) = (folder.join("sub"), folder.join("sub/._late"));
    hook.set({
        let late = late.clone();
        move |path| {
            if path == at {
                fs::write(&late, "the only copy").expect("it arrives");
            }
        }
    });

    let engine = TestOperations::with(|b| b.own_writes(hook.clone()));
    let (sink, ended) = delete(&engine, &folder, &WriteOperationConfig::default());

    let Err(WriteOperationError::FolderStayed { path, holds_items, .. }) = &ended else {
        panic!("it names the folder: {ended:?}");
    };
    assert_eq!(*path, crate::wire_paths::engine_text(&folder.join("sub")));
    assert!(holds_items);
    assert!(sink.complete.lock_ignore_poison().is_empty(), "never done over it");
    assert_eq!(fs::read_to_string(&late).expect("still there"), "the only copy");
}

/// Cancelled after any number of items, whichever half of a pair was out by then: the next delete
/// finishes the folder.
#[test]
fn a_delete_cancelled_anywhere_is_finished_by_the_next() {
    for stop_at in 1..=8 {
        let root = TestDir::new("delete-dotted-cancel");
        let _drive = PlayedSidecarDrive::at(&root);
        let folder = tagged_folder(&root);
        let hook = OnAnnounce::new();
        let engine = TestOperations::with(|b| b.own_writes(hook.clone()));
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        let (intent, seen) = (Arc::clone(&state), AtomicUsize::new(0));
        hook.set(move |_| {
            if seen.fetch_add(1, Ordering::Relaxed) + 1 == stop_at {
                intent.intent().set_for_test(OperationIntent::Stopped);
            }
        });

        let ended = delete_files_with_progress_inner(
            &CollectorEventSink::new(),
            &OperationId::from_wire("op-dotted"),
            &state,
            std::slice::from_ref(&folder),
            &WriteOperationConfig::default(),
        );

        assert!(
            matches!(ended, Err(WriteOperationError::Cancelled { .. })),
            "{stop_at}: {ended:?}"
        );
        assert!(folder.exists(), "{stop_at}");
        let (_, again) = delete(&TestOperations::new(), &folder, &WriteOperationConfig::default());
        again.unwrap_or_else(|e| panic!("{stop_at}: {e:?}"));
        assert!(!folder.exists(), "{stop_at}");
    }
}

/// An empty folder nobody may list never got as far as its removal: the scan refuses it, with
/// everything still there.
#[cfg(unix)]
#[test]
fn a_folder_nobody_may_list_refuses_the_delete_before_anything_goes() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = TestDir::new("delete-dotted-unlistable");
    let folder = tagged_folder(&root);
    let closed = folder.join("closed");
    fs::create_dir(&closed).expect("folder");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o300)).expect("chmod");

    let (_, ended) = delete(&TestOperations::new(), &folder, &WriteOperationConfig::default());

    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).expect("chmod");
    assert!(matches!(ended, Err(WriteOperationError::IoError { .. })), "{ended:?}");
    assert!(folder.join("x").exists() && folder.join("sub/._in").exists());
}

/// The volume walker over such a drive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_delete_takes_each_pair_whole() {
    let root = TestDir::new("delete-dotted-volume");
    let _drive = PlayedSidecarDrive::at(&root);
    let folder = tagged_folder(&root);
    let engine = TestOperations::new();
    let volume = crate::local_disk::folder_volume("USB", root.to_path_buf(), crate::host::testing::pane_order_host());
    engine.volumes().register(&test_volume_id("dotted"), volume);
    let events = Arc::new(CollectorEventSink::new());

    engine
        .delete_files_start(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            vec![crate::testing::app_path_of(&folder)],
            WriteOperationConfig::default(),
            Some(test_volume_id("dotted")),
            Initiator::User,
            None,
        )
        .await
        .expect("start");
    wait_until_async(WAIT, "the delete to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;

    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "{:?}",
        events.errors.lock_ignore_poison()
    );
    assert!(!folder.exists());
    assert_eq!(events.complete.lock_ignore_poison()[0].files_processed, 8);
}
