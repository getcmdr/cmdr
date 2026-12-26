//! An archive inside a restic snapshot, end to end (#631): a real repo on a real
//! drive whose snapshot holds a real zip, reached through the app's route, the
//! listing seam, and the write engine.
//!
//! The zip FILE is the backup's (it copies out as bytes), its insides are an
//! archive read through the view (they list and copy out), and nothing writes
//! into it or moves out of it: a snapshot can't be rewritten.

#![cfg(unix)] // Builds on `restic::test_repo`, which is POSIX (modes, symlinks, a FIFO)

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_operation_log::types::OperationId;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use crate::file_system::restic::test_repo::{BackedUpDrive, SourceFile, backed_up_drive};
use crate::file_system::volume::unlock;
use crate::test_support::{isolate_secrets, native_app_path};
use crate::volume_registry::get_volume_manager;
use cmdr_archive::test_fixtures::{build_encrypted_7z, build_zip, deflated, dir, stored};
use cmdr_fs::volume::{LockedContainer, RoutedKind, UnlockOutcome, Volume, VolumeError};
use cmdr_listing::host::ListingVolumes;
use cmdr_local::LocalVolume;
use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::{CollectorEventSink, copy_volumes_with_progress, new_operation_state};
use cmdr_operations::{
    ExtractLanding, MutationError, ReadOnlySide, VolumeCopyConfig, WriteOperationConfig, WriteOperationError,
};

const README: &[u8] = b"hello from the backup\n";
const NOTES: &[u8] = b"notes inside a zip inside a snapshot\n";

/// The zip the backed-up folder holds: a file at its root and one in a folder.
static ZIP: LazyLock<Vec<u8>> = LazyLock::new(|| {
    build_zip(&[
        stored("readme.txt", README.to_vec()),
        dir("docs/"),
        deflated("docs/notes.txt", NOTES.to_vec()),
    ])
});

/// A drive whose repo's `latest` snapshot holds `bundle.zip`, unlocked.
async fn drive_with_a_zip(tag: &str) -> (BackedUpDrive, PathBuf) {
    let zip = SourceFile {
        path: "bundle.zip",
        bytes: ZIP.as_slice(),
        mode: 0o644,
        modified: 1_600_000_000,
    };
    let drive = backed_up_drive(tag, &[zip], &[]).await;
    drive.unlock().await;
    let zip = drive.backed_up.join("bundle.zip");
    (drive, zip)
}

/// A fresh local folder registered as a drive, for a copy to land on.
fn dest_drive(tag: &str) -> (tempfile::TempDir, PathBuf, String, Arc<dyn Volume>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical tempdir");
    let volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder("Dest", &root, crate::volume_host::host()));
    let id = cmdr_fs::testing::unique_test_id(tag);
    get_volume_manager().register(&test_volume_id(&id), Arc::clone(&volume));
    (dir, root, id, volume)
}

/// Copies `sources` off `drive` onto `dest_root` the way a pane's F5 does, after
/// checking which route the engine resolved the source to.
async fn copy_out(
    drive: &BackedUpDrive,
    sources: Vec<PathBuf>,
    dest: Arc<dyn Volume>,
    dest_root: &Path,
    route: RoutedKind,
) {
    let engine = super::test_engine();
    let (source, resolved) = engine
        .resolve_source_volume(
            &test_volume_id(&drive.volume_id),
            Some(&cmdr_operations::testing::app_path_of(&sources[0])),
        )
        .await
        .expect("the source volume");
    assert_eq!(resolved, Some(route));
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    };
    let result = copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        &OperationId::from_wire("restic-archive-copy-out"),
        &Arc::new(new_operation_state(&engine, Duration::from_millis(50))),
        source,
        &cmdr_operations::testing::app_paths_of(&sources),
        dest,
        &cmdr_operations::testing::app_path_of(dest_root),
        &config,
    )
    .await;
    assert!(result.is_ok(), "the copy out succeeds: {result:?}");
}

fn refused_as<T>(result: &Result<T, WriteOperationError>, side: ReadOnlySide) -> bool {
    matches!(result, Err(WriteOperationError::ReadOnlyDevice { side: s, .. }) if *s == side)
}

fn read_only<T>(result: &Result<T, MutationError>) -> bool {
    matches!(
        result,
        Err(MutationError::Volume {
            error: VolumeError::ReadOnly(_)
        })
    )
}

/// A pane entering the zip lists the archive; the view would have no folder there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_enters_the_zip_and_lists_its_insides() {
    let _secrets = isolate_secrets();
    let (drive, zip) = drive_with_a_zip("restic-archive-list").await;

    let seam = crate::host_wiring::listing::volumes::AppVolumes;
    let entered = seam
        .resolve(&test_volume_id(&drive.volume_id), &native_app_path(&zip))
        .await;
    assert_eq!(entered.routed, Some(RoutedKind::ArchiveInSnapshot));
    let archive = entered.volume.expect("the archive");
    let mut names: Vec<String> = archive
        .list_directory(&cmdr_operations::testing::app_path_of(&zip), None)
        .await
        .expect("the archive's root lists")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["docs", "readme.txt"]);

    let inside = seam
        .resolve(&test_volume_id(&drive.volume_id), &native_app_path(zip.join("docs")))
        .await;
    let docs = inside
        .volume
        .expect("the archive")
        .list_directory(&cmdr_operations::testing::app_path_of(&zip.join("docs")), None)
        .await
        .expect("a folder inside lists");
    assert_eq!(docs.iter().map(|e| e.name.wire()).collect::<Vec<_>>(), ["notes.txt"]);
}

/// A header-encrypted 7z in an unlocked repo asks for the ARCHIVE's password:
/// its path runs through `Browse snapshots`, so only the typed `container` can
/// tell the prompt it's an archive and not the backup that's locked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_locked_7z_in_a_snapshot_asks_for_the_archive_password() {
    let _secrets = isolate_secrets();
    static LOCKED: LazyLock<Vec<u8>> =
        LazyLock::new(|| build_encrypted_7z(&[("secret.txt", b"backed-up secret")], "hunter2", true));
    let sevenz = SourceFile {
        path: "locked.7z",
        bytes: LOCKED.as_slice(),
        mode: 0o644,
        modified: 1_600_000_000,
    };
    let drive = backed_up_drive("restic-archive-locked-7z", &[sevenz], &[]).await;
    drive.unlock().await;
    let sevenz = drive.backed_up.join("locked.7z");

    let entered = crate::host_wiring::listing::volumes::AppVolumes
        .resolve(&test_volume_id(&drive.volume_id), &native_app_path(&sevenz))
        .await;
    assert_eq!(entered.routed, Some(RoutedKind::ArchiveInSnapshot));
    let listed = entered
        .volume
        .expect("the archive")
        .list_directory(&cmdr_operations::testing::app_path_of(&sevenz), None)
        .await;
    assert!(
        matches!(
            listed,
            Err(VolumeError::NeedsPassword {
                container: LockedContainer::Archive,
                wrong_attempt: false
            })
        ),
        "{listed:?}"
    );
}

/// The password for an archive in a snapshot goes to the ARCHIVE at its own path, which an
/// extract's prompt names, ❌ never to the backup around it: that one refused it as wrong for
/// good, and a Cancel locked the whole repo.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_locked_archive_in_a_snapshot_unlocks_and_extracts() {
    let _secrets = isolate_secrets();
    // One whose names are locked too, and one that only asks for its files.
    static LOCKED: LazyLock<[(bool, Vec<u8>); 2]> = LazyLock::new(|| {
        [true, false].map(|header_too| {
            let files: &[(&str, &[u8])] = &[("secret.txt", b"backed-up secret")];
            (header_too, build_encrypted_7z(files, "test-password", header_too))
        })
    });
    for (header_too, bytes) in LOCKED.iter() {
        let sevenz = SourceFile {
            path: "locked.7z",
            bytes: bytes.as_slice(),
            mode: 0o644,
            modified: 1_600_000_000,
        };
        let tag = format!("restic-archive-unlock-{header_too}");
        let drive = backed_up_drive(&tag, &[sevenz], &[]).await;
        drive.unlock().await;
        let sevenz = drive.backed_up.join("locked.7z");
        let path = sevenz.display().to_string();
        let (_dest_dir, dest_root, dest_id, _dest) = dest_drive(&format!("{tag}-dest"));

        // A prompt cancelled first leaves the backup open.
        let asked = unlock::resolve(&drive.volume_id, &path).await.expect("a volume");
        asked.as_password_locked().expect("a lock").forget_password();
        let unlocked = unlock::unlock_within(
            &drive.volume_id,
            &path,
            "test-password".to_string(),
            false,
            &CancellationToken::new(),
            Duration::from_secs(20),
        )
        .await;
        assert!(
            matches!(unlocked, Ok(UnlockOutcome::Stored)),
            "{header_too}: {unlocked:?}"
        );

        let events = Arc::new(CollectorEventSink::new());
        let started = super::test_engine()
            .start_extract(
                Arc::clone(&events) as _,
                test_volume_id(&drive.volume_id),
                native_app_path(&sevenz),
                test_volume_id(&dest_id),
                dest_root.display().to_string(),
                ExtractLanding::OwnFolder,
                VolumeCopyConfig::default(),
                Initiator::User,
            )
            .await;
        started.expect("the extract starts");
        wait_until_async(Duration::from_secs(20), "the extract settles", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        assert_eq!(
            std::fs::read(dest_root.join("locked/secret.txt")).ok().as_deref(),
            Some(&b"backed-up secret"[..]),
            "{header_too}: {:?}",
            events.errors.lock_ignore_poison()
        );
    }
}

/// Copying the zip ITSELF out restores the file the backup holds, byte for byte:
/// a copy acts on the file, it doesn't enter it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_zip_itself_copies_out_as_the_backed_up_file() {
    let _secrets = isolate_secrets();
    let (drive, zip) = drive_with_a_zip("restic-archive-file").await;
    let (_dest_dir, dest_root, _dest_id, dest) = dest_drive("restic-archive-file-dest");

    copy_out(&drive, vec![zip], dest, &dest_root, RoutedKind::Restic).await;

    let landed = dest_root.join("bundle.zip");
    assert!(landed.is_file(), "a file landed, not a folder of its insides");
    assert_eq!(std::fs::read(&landed).expect("landed"), *ZIP);
}

/// Files inside the zip copy out: decompressed through the archive, its bytes
/// read through the snapshot's view.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_inside_the_zip_copy_out() {
    let _secrets = isolate_secrets();
    let (drive, zip) = drive_with_a_zip("restic-archive-inside").await;
    let (_dest_dir, dest_root, _dest_id, dest) = dest_drive("restic-archive-inside-dest");

    copy_out(
        &drive,
        vec![zip.join("readme.txt"), zip.join("docs")],
        dest,
        &dest_root,
        RoutedKind::ArchiveInSnapshot,
    )
    .await;

    assert_eq!(std::fs::read(dest_root.join("readme.txt")).expect("landed"), README);
    assert_eq!(std::fs::read(dest_root.join("docs/notes.txt")).expect("landed"), NOTES);
}

/// Nothing writes into a zip in a snapshot, and nothing moves out of one: every
/// seam refuses typed, before a byte moves, where a zip on a drive would start
/// an archive edit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writes_into_the_zip_and_a_move_out_refuse_before_anything_moves() {
    let _secrets = isolate_secrets();
    let engine = super::test_engine();
    let (drive, zip) = drive_with_a_zip("restic-archive-writes").await;
    let (_dest_dir, dest_root, dest_id, _dest) = dest_drive("restic-archive-writes-dest");
    std::fs::write(dest_root.join("new.txt"), b"new").expect("a file to copy in");

    let copy_in = engine
        .start_volume_copy(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&dest_id),
            vec![cmdr_operations::testing::app_path_of(&dest_root.join("new.txt"))],
            test_volume_id(&drive.volume_id),
            zip.join("docs").to_string_lossy().into_owned(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await;
    assert!(refused_as(&copy_in, ReadOnlySide::Destination), "{copy_in:?}");

    let move_out = engine
        .start_volume_move(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&drive.volume_id),
            vec![cmdr_operations::testing::app_path_of(&zip.join("readme.txt"))],
            test_volume_id(&dest_id),
            dest_root.to_string_lossy().into_owned(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await;
    assert!(refused_as(&move_out, ReadOnlySide::Source), "{move_out:?}");
    assert!(!dest_root.join("readme.txt").exists(), "the move copied nothing out");

    let delete = engine
        .delete_files_start(
            Arc::new(CollectorEventSink::new()),
            vec![cmdr_operations::testing::app_path_of(&zip.join("readme.txt"))],
            WriteOperationConfig::default(),
            Some(test_volume_id(&drive.volume_id)),
            Initiator::User,
            None,
        )
        .await;
    assert!(refused_as(&delete, ReadOnlySide::Source), "{delete:?}");

    let renamed = engine
        .rename_managed(
            cmdr_operations::testing::app_path_of(&zip.join("readme.txt")),
            cmdr_operations::testing::rename_target(&cmdr_operations::testing::app_path_of(&zip.join("renamed.txt"))),
            false,
            test_volume_id(&drive.volume_id),
            Initiator::User,
        )
        .await;
    assert!(read_only(&renamed), "{renamed:?}");

    let folder = engine
        .create_directory_managed(
            Some(test_volume_id(&drive.volume_id)),
            cmdr_operations::testing::app_path_of(&zip.join("docs")),
            "new".to_string(),
            Initiator::User,
        )
        .await;
    assert!(read_only(&folder), "{folder:?}");

    // The snapshot still holds the zip it held.
    let archive = get_volume_manager()
        .resolve_to_list(&drive.volume_id, &native_app_path(&zip))
        .await
        .volume
        .expect("the archive");
    let names: Vec<String> = archive
        .list_directory(&cmdr_operations::testing::app_path_of(&zip), None)
        .await
        .expect("lists")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect();
    assert!(names.contains(&"readme.txt".to_string()), "{names:?}");
}
