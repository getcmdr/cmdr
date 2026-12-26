//! "Move into the archive" for files on a mounted share (#2538): the compress and the delete that
//! names it. The moves between drives have cells of their own beside their engines.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_operation_log::types::Initiator;

use crate::event_sinks::CollectorEventSink;
use crate::mounted_dates::played::PlayedMount;
use crate::mounted_dates::{MountedDates, Settled};
use crate::testing::{TestOperations, app_path_of};
use crate::types::{VolumeCopyConfig, WriteCompleteEvent, WriteOperationConfig};

const VOLUME: &str = "root";

pub(super) async fn completed(events: &CollectorEventSink) -> WriteCompleteEvent {
    wait_until_async(Duration::from_secs(20), "a terminal event", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    let complete = events.complete.lock_ignore_poison();
    let errors = events.errors.lock_ignore_poison();
    complete
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("must complete: {errors:?}"))
}

/// Compresses `sources` into `archive`, remembering them, and deletes them by that record after
/// `in_between`: what the app runs for "Move into the archive".
pub(super) async fn move_into_a_new_archive(
    engine: &TestOperations,
    sources: &[AppPathBuf],
    archive: &Path,
    in_between: impl FnOnce(),
) -> WriteCompleteEvent {
    let events = Arc::new(CollectorEventSink::new());
    let packed_by = engine
        .start_volume_compress(
            events.clone(),
            VOLUME.to_string(),
            sources.to_vec(),
            VOLUME.to_string(),
            app_path_of(archive).wire().into_owned(),
            VolumeCopyConfig {
                remember_originals: true,
                ..VolumeCopyConfig::default()
            },
            None,
            Initiator::User,
        )
        .await
        .expect("start the compress")
        .operation_id;
    completed(&events).await;
    in_between();
    let events = Arc::new(CollectorEventSink::new());
    engine
        .delete_files_start(
            events.clone(),
            sources.to_vec(),
            WriteOperationConfig {
                packed_by: Some(packed_by),
                ..WriteOperationConfig::default()
            },
            Some(VOLUME.to_string()),
            Initiator::User,
            None,
        )
        .await
        .expect("start the delete");
    completed(&events).await
}

pub(super) fn engine() -> TestOperations {
    let engine = TestOperations::new();
    let boot = crate::local_disk::folder_volume(
        "Test root",
        cmdr_fs::mount_layout::boot_volume_root(),
        crate::host::testing::pane_order_host(),
    );
    engine.volumes().register(VOLUME, boot);
    engine
}

/// The packing opens each file, which used to change the date its original was held to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn untouched_files_on_a_mounted_share_all_go_into_the_archive() {
    let dir = TestDir::on_system_drive("mounted_dates_untouched");
    let docs = dir.join("docs");
    std::fs::create_dir(&docs).expect("mkdir");
    let mount = PlayedMount::at(&docs);
    let shown = SystemTime::now() - Duration::from_secs(60);
    for name in ["a.txt", "b.txt"] {
        mount.save(&docs.join(name), b"text", shown, shown + Duration::from_millis(40));
    }

    let done = move_into_a_new_archive(&engine(), &[app_path_of(&docs)], &dir.join("out.zip"), || {
        mount.open_all();
    })
    .await;

    assert!(done.appeared_during_move.is_none(), "{:?}", done.appeared_during_move);
    assert!(!docs.exists());
}

/// A save after the compress, of the same length, that the mount doesn't show yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_saved_on_a_mounted_share_after_its_compress_stays() {
    let dir = TestDir::on_system_drive("mounted_dates_saved");
    let docs = dir.join("docs");
    std::fs::create_dir(&docs).expect("mkdir");
    let mount = PlayedMount::at(&docs);
    let shown = SystemTime::now() - Duration::from_secs(60);
    let file = docs.join("a.txt");
    mount.save(&file, b"old!", shown, shown);

    let done = move_into_a_new_archive(&engine(), &[app_path_of(&docs)], &dir.join("out.zip"), || {
        mount.save(&file, b"new!", shown, shown + Duration::from_secs(9));
    })
    .await;

    assert_eq!(std::fs::read(&file).expect("it stays"), b"new!");
    assert_eq!(done.appeared_during_move.map(|left| left.changed_count), Some(1));
}

/// What can't be opened may hide a save. Whatever isn't a file is never opened: a pipe would wait
/// for its other end.
#[cfg(unix)]
#[test]
fn only_a_file_on_a_mount_is_opened() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = TestDir::new("mounted_dates_settle");
    let (own, share) = (dir.join("own"), dir.join("share"));
    for folder in [&own, &share] {
        std::fs::create_dir(folder).expect("mkdir");
        std::fs::write(folder.join("a.txt"), b"text").expect("seed");
    }
    let _mount = PlayedMount::at(&share);
    std::os::unix::fs::symlink("a.txt", share.join("link")).expect("link");
    let dates = MountedDates::default();

    assert_eq!(dates.settle(&own.join("a.txt")), Settled::AsShown);
    assert_eq!(dates.settle(&share.join("a.txt")), Settled::Opened);
    assert_eq!(dates.settle(&share.join("link")), Settled::AsShown);
    assert_eq!(dates.settle(&share.join("gone")), Settled::AsShown);
    assert_eq!(dates.settle(&share), Settled::AsShown);

    let locked = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(share.join("a.txt"), locked).expect("chmod");
    // Root opens it all the same.
    if std::fs::File::open(share.join("a.txt")).is_err() {
        assert_eq!(dates.settle(&share.join("a.txt")), Settled::Refused);
    }
}
