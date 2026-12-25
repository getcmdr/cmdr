//! #2072: a write on a cloud drive set up while the app runs, which nothing registered yet. Every
//! start gives the host its chance to register the volume before it checks or refuses anything.

use std::sync::Arc;

use super::event_sinks::CollectorEventSink;
use super::testing::TestOperations;
use super::types::{ScanPreviewPurpose, VolumeCopyConfig, WriteOperationConfig};
use super::{OperationEventSink, RenameTarget};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::rollback::VolumeLookup as _;
use cmdr_operation_log::types::Initiator;

const DRIVE: &str = "cloud-onedrive";
const OTHER: &str = "vol-other";
#[cfg(windows)]
const ROOTS: (&str, &str) = ("C:/cloud", "D:");
#[cfg(not(windows))]
const ROOTS: (&str, &str) = ("/home/test/cloud", "/mnt/other");

fn at(text: String) -> AppPathBuf {
    AppPathBuf::from_wire(&text).expect("an app path")
}

fn on_drive(below: &str) -> AppPathBuf {
    at(format!("{}/{below}", ROOTS.0))
}

/// A volume at `root` holding `docs/a.txt`.
async fn volume_at(root: &str) -> Arc<dyn Volume> {
    let volume = InMemoryVolume::new("Drive").with_root(format!("{root}/"));
    volume
        .create_directory(&at(format!("{root}/docs")))
        .await
        .expect("docs");
    volume
        .create_file(&at(format!("{root}/docs/a.txt")), b"text")
        .await
        .expect("a.txt");
    Arc::new(volume)
}

/// An engine whose cloud drive nobody registered, beside a registered disk.
async fn engine() -> TestOperations {
    let engine = TestOperations::new();
    engine.volumes().appears_when_asked(DRIVE, volume_at(ROOTS.0).await);
    engine.volumes().register(OTHER, volume_at(ROOTS.1).await);
    assert!(engine.volumes().get(DRIVE).is_none(), "precondition");
    engine
}

fn sink() -> Arc<dyn OperationEventSink> {
    Arc::new(CollectorEventSink::new())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instant_write_reaches_a_drive_nobody_registered() {
    let drive = || DRIVE.to_string();
    let user = Initiator::User;
    let made = engine()
        .await
        .create_directory_managed(Some(drive()), on_drive("docs"), "new".into(), user)
        .await;
    assert!(made.is_ok(), "a new folder: {made:?}");
    let made = engine()
        .await
        .create_file_managed(Some(drive()), on_drive("docs"), "new.txt".into(), user)
        .await;
    assert!(made.is_ok(), "a new file: {made:?}");
    let renamed = engine()
        .await
        .rename_managed(
            on_drive("docs/a.txt"),
            RenameTarget::edited_name("b.txt"),
            false,
            drive(),
            user,
        )
        .await;
    assert!(renamed.is_ok(), "a rename: {renamed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_write_starts_on_a_drive_nobody_registered() {
    let (config, user) = (VolumeCopyConfig::default, Initiator::User);
    let other = |below: &str| at(format!("{}/{below}", ROOTS.1));

    let from_drive = engine().await;
    let copied = from_drive
        .start_volume_copy(
            sink(),
            DRIVE.into(),
            vec![on_drive("docs/a.txt")],
            OTHER.into(),
            other("copies").wire().into_owned(),
            config(),
            user,
            None,
        )
        .await;
    assert!(copied.is_ok(), "a copy from it: {copied:?}");

    let onto_drive = engine().await;
    let moved = onto_drive
        .start_volume_move(
            sink(),
            OTHER.into(),
            vec![other("docs/a.txt")],
            DRIVE.into(),
            on_drive("moved").wire().into_owned(),
            config(),
            user,
            None,
        )
        .await;
    assert!(moved.is_ok(), "a move onto it: {moved:?}");

    let deleting = engine().await;
    let deleted = deleting
        .delete_files_start(
            sink(),
            vec![on_drive("docs/a.txt")],
            WriteOperationConfig::default(),
            Some(DRIVE.into()),
            user,
            None,
        )
        .await;
    assert!(deleted.is_ok(), "a delete: {deleted:?}");
    // The delete's own refusal comes from its run, so the start alone wouldn't tell.
    assert!(deleting.volumes().get(DRIVE).is_some(), "registered before the run");
}

/// The dialogs ask before the write does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_preview_reads_a_drive_nobody_registered() {
    let engine = engine().await;
    let started = engine
        .start_scan_preview(
            Arc::new(super::event_sinks::CollectorScanPreviewSink::new()),
            "adopted-preview".into(),
            vec![on_drive("docs")],
            DRIVE.into(),
            50,
            ScanPreviewPurpose::Transfer,
            cmdr_fs::os_junk_files::OsJunkFiles::Include,
        )
        .await;
    assert!(started.is_ok(), "{started:?}");
}
