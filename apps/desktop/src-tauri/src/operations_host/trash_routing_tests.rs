//! Trash refuses a path a route serves, once, in the engine's `trash_files_start`
//! (the window's command carries no copy of the check). Each cell runs the app's own
//! answers (`operations_host::test_engine`): the zip, `.git` portal, and restic routes
//! live in the app's registry, which a test's fake registry doesn't route through.
//! Every cell names a path that is NOT on the disk, so a check that let one through
//! would answer something other than a read-only refusal and still trash nothing.

use std::path::Path;
use std::sync::Arc;

use crate::file_system::volume::manager::get_volume_manager;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_local::LocalVolume;
use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::{CollectorEventSink, app_path_of};
use cmdr_operations::{ReadOnlySide, WriteOperationConfig, WriteOperationError};

/// The boot disk, registered as the pane's `"root"` (nextest isolates the process-global
/// manager per test), so the routes can confirm what a path is served by.
fn register_boot_disk() {
    get_volume_manager().register(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(LocalVolume::local_folder("Root", "/", crate::volume_host::host())),
    );
}

/// The engine's answer to trashing `paths`, as the window's command asks it.
async fn trash(paths: Vec<AppPathBuf>) -> Result<cmdr_operations::WriteOperationStartResult, WriteOperationError> {
    register_boot_disk();
    super::test_engine()
        .trash_files_start(
            Arc::new(CollectorEventSink::new()),
            paths,
            None,
            WriteOperationConfig::default(),
            Initiator::User,
            None,
        )
        .await
}

fn read_only_source(answer: &Result<cmdr_operations::WriteOperationStartResult, WriteOperationError>) -> bool {
    matches!(
        answer,
        Err(WriteOperationError::ReadOnlyDevice {
            side: ReadOnlySide::Source,
            ..
        })
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trashing_inside_a_zip_refuses_as_read_only_on_the_source_side() {
    let dir = tempfile::tempdir().expect("tempdir");
    let zip = dir.path().join("bundle.zip");
    // A zip start-of-file signature is enough for the boundary magic check.
    std::fs::write(&zip, b"PK\x03\x04rest").expect("write zip magic");

    let inside = trash(vec![app_path_of(&zip.join("inner.txt"))]).await;
    assert!(read_only_source(&inside), "{inside:?}");

    // The `.zip` FILE ITSELF is a normal file: not refused as read-only (it isn't trashed
    // here either: the answer is whatever the OS gives for a start, never a route refusal).
    let itself = trash(vec![app_path_of(&dir.path().join("missing.zip"))]).await;
    assert!(!read_only_source(&itself), "{itself:?}");
    assert!(zip.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trashing_a_snapshot_path_refuses_only_while_the_portal_is_on() {
    use crate::file_system::git;
    use cmdr_git::test_fixtures::{Fixture, cleanup, temp_dir};

    let dir = temp_dir("trash_routing", "snapshot");
    let mut fixture = Fixture::init(dir.clone());
    fixture.commit_file("README.md", b"hello\n", "initial");
    let snapshot = dir.join(".git/branches/main/README.md");

    git::wiring::set_virtual_portal_enabled(true);
    let refused = trash(vec![app_path_of(&snapshot)]).await;
    assert!(read_only_source(&refused), "{refused:?}");
    // A batch refuses when any one path is routed, wherever it sits.
    let batch = trash(vec![app_path_of(&dir.join("absent.txt")), app_path_of(&snapshot)]).await;
    assert!(read_only_source(&batch), "{batch:?}");

    git::wiring::set_virtual_portal_enabled(false);
    let off = trash(vec![app_path_of(&snapshot)]).await;
    assert!(
        !read_only_source(&off),
        "with the portal off there is no route to protect: {off:?}"
    );
    git::wiring::set_virtual_portal_enabled(true);

    cleanup(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trashing_inside_a_restic_view_refuses_but_a_lookalike_folder_does_not() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path().join("test-restic");
    for folder in ["data", "index", "keys", "snapshots"] {
        std::fs::create_dir_all(repo.join(folder)).expect("repo folder");
    }
    std::fs::write(repo.join("config"), b"encrypted").expect("config");

    let in_view = trash(vec![app_path_of(&repo.join("Browse snapshots/latest/Users/me/a.txt"))]).await;
    assert!(read_only_source(&in_view), "{in_view:?}");

    // The `Browse snapshots` row itself is the view's root: refused too.
    let row = trash(vec![app_path_of(&repo.join("Browse snapshots"))]).await;
    assert!(read_only_source(&row), "{row:?}");

    let lookalike: &Path = &dir.path().join("photos/Browse snapshots/absent.txt");
    let ordinary = trash(vec![app_path_of(lookalike)]).await;
    assert!(!read_only_source(&ordinary), "{ordinary:?}");
}

/// A path with no native spelling on this host (a scheme path) can't be asked whether
/// a route serves it, and the local trash has no file to act on for it either: refused,
/// never skipped, whichever check is first to say so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trashing_a_path_with_no_native_spelling_is_refused_never_skipped() {
    let scheme = AppPathBuf::from_wire("smb://testnas.local/share/a.zip/inner.txt").expect("a scheme path");
    let refused = trash(vec![scheme]).await;
    assert!(
        matches!(refused, Err(WriteOperationError::IoError { .. })),
        "{refused:?}"
    );
}
