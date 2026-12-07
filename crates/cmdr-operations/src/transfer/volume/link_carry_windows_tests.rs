//! Windows without Developer Mode refuses every symlink with `ERROR_PRIVILEGE_NOT_HELD`, which
//! `LocalWindowsVolume::create_symlink` answers as `PermissionDenied` carrying that code (#1376).
//! The drive holds links, so a copy carrying one reports `LinksNeedDeveloperMode`, ❌ never
//! "this drive can't hold links", and ❌ never quietly copies what the link points at.
//!
//! The refusal is armed on a `FaultyVolume`, since the hosted runner is elevated and makes
//! links fine. Windows only: the code means nothing elsewhere.

use cmdr_fs::app_path;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::super::copy::copy_volumes_with_progress;
use super::super::faulty_volume::{FaultyOp, FaultyVolume};
use super::super::transfer_error::{PathRole, map_volume_error};
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::{VolumeCopyConfig, WriteOperationError};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};

/// `ERROR_PRIVILEGE_NOT_HELD`, as `LocalWindowsVolume::create_symlink` hands it on.
fn no_privilege() -> VolumeError {
    VolumeError::PermissionDenied {
        path: "C:/dst/tree/link".to_string(),
        raw_os_error: Some(1314),
    }
}

/// `/tree/keep.txt` plus `/tree/link` → `keep.txt`, on a volume with no links of its own.
async fn source_with_link() -> Arc<InMemoryVolume> {
    let source = Arc::new(InMemoryVolume::new("Source").with_space_info(10_000_000, 10_000_000));
    source.create_directory(app_path!("/tree")).await.expect("make /tree");
    source
        .create_file(app_path!("/tree/keep.txt"), b"kept")
        .await
        .expect("write keep.txt");
    source.plant_symlink(Path::new("/tree/link"), Path::new("keep.txt"));
    source
}

/// A destination that holds links, its `nth` `create_symlink` refused for want of the privilege.
fn refusing_the_nth_link(nth: usize) -> (Arc<InMemoryVolume>, Arc<FaultyVolume<InMemoryVolume>>) {
    let inner = Arc::new(
        InMemoryVolume::new("Windows drive")
            .with_space_info(10_000_000, 10_000_000)
            .with_links(),
    );
    let faulty = FaultyVolume::wrapping(Arc::clone(&inner))
        .failing_call(FaultyOp::CreateSymlink, nth, no_privilege())
        .arc();
    (inner, faulty)
}

async fn copy_tree(
    engine: &TestOperations,
    source: Arc<dyn Volume>,
    dest: Arc<dyn Volume>,
) -> Result<(), super::super::transfer_error::WriteFailure> {
    copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "op-link-privilege",
        &Arc::new(engine.new_operation_state(Duration::from_millis(50))),
        source,
        &crate::testing::app_paths_of(&[PathBuf::from("/tree")]),
        dest,
        &crate::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig {
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        },
    )
    .await
}

#[test]
fn a_volume_refusing_a_link_for_want_of_the_privilege_reads_as_links_need_developer_mode() {
    let err = map_volume_error("C:/dst/tree/link", PathRole::Destination, no_privilege());
    assert!(
        matches!(&err, WriteOperationError::LinksNeedDeveloperMode { path } if path == "C:/dst/tree/link"),
        "got {err:?}"
    );
    let access_denied = VolumeError::PermissionDenied {
        path: "C:/dst/x".to_string(),
        raw_os_error: Some(5),
    };
    assert!(
        !matches!(
            map_volume_error("C:/dst/x", PathRole::Destination, access_denied),
            WriteOperationError::LinksNeedDeveloperMode { .. }
        ),
        "an access refusal stays a permission refusal"
    );
}

/// The link write itself refused: the copy stops on `LinksNeedDeveloperMode`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_refused_for_want_of_the_privilege_fails_as_links_need_developer_mode() {
    let engine = TestOperations::new();
    let (_inner, dest) = refusing_the_nth_link(2);
    let source = source_with_link().await;

    let result = copy_tree(&engine, source, dest.clone()).await;

    assert!(
        dest.fault_fired(FaultyOp::CreateSymlink),
        "the link's own write met the refusal"
    );
    let err = result.expect_err("a refused link fails its item").error;
    assert!(
        matches!(err, WriteOperationError::LinksNeedDeveloperMode { .. }),
        "got {err:?}"
    );
}

/// The destination's one-time proof meeting the refusal still counts the drive as holding
/// links, so the link lands as the link, ❌ never as a copy of what it points at.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proof_refused_for_want_of_the_privilege_still_carries_the_link() {
    let engine = TestOperations::new();
    let (inner, dest) = refusing_the_nth_link(1);
    let source = source_with_link().await;

    let result = copy_tree(&engine, source, dest.clone()).await;

    assert!(dest.fault_fired(FaultyOp::CreateSymlink), "the proof met the refusal");
    assert!(result.is_ok(), "{:?}", result.err().map(|f| f.error));
    let target = inner
        .read_link_target(app_path!("/tree/link"))
        .await
        .expect("the link reads");
    assert_eq!(
        target.as_deref(),
        Some(Path::new("keep.txt")),
        "the link lands as the link"
    );
}
