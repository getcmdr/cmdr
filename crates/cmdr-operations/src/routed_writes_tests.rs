//! Every entry point that acts on the drive itself refuses a path a route
//! serves (inside a `.zip`, or inside a repo's `.git/<category>/` trees), and
//! leaves the drive untouched (#463).

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::app_path::AppPathBuf;
#[cfg(target_os = "macos")]
use cmdr_fs::app_path::{AppName, PathArithmetic};
use cmdr_fs::testing::test_volume_id;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume, VolumeError};
use cmdr_operation_log::types::Initiator;

use crate::event_sinks::CollectorEventSink;
use crate::mutation_error::MutationError;
use crate::rename::{BulkRenameRow, RenameStartError};
use crate::testing::TestOperations;
use crate::types::{ReadOnlySide, VolumeCopyConfig, WriteOperationConfig, WriteOperationError};

const BRANCHES: &str = "/repo/.git/branches";
const ZIP: &str = "/repo/bundle.zip";

/// An engine over one in-memory drive holding a real `.git/branches/main/a.txt`
/// and `bundle.zip/in.txt`, both served by read-only routes, as the app's
/// portal and archive routes serve them.
async fn drive_with_routes(label: &str) -> (TestOperations, String, Arc<InMemoryVolume>) {
    let engine = TestOperations::new();
    let volume_id = format!("{label}-{}", std::process::id());
    let drive = Arc::new(InMemoryVolume::new(&volume_id));
    for dir in ["/repo", "/repo/.git", BRANCHES, "/repo/.git/branches/main", ZIP] {
        drive
            .create_directory(AppPath::from_normalized(dir).expect("a canonical path"))
            .await
            .unwrap();
    }
    drive
        .create_file(app_path!("/repo/.git/branches/main/a.txt"), b"a")
        .await
        .unwrap();
    drive
        .create_file(app_path!("/repo/bundle.zip/in.txt"), b"i")
        .await
        .unwrap();
    engine
        .volumes()
        .register(&test_volume_id(&volume_id), Arc::clone(&drive) as Arc<dyn Volume>);
    let portal: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("main"));
    engine.volumes().route(
        AppPath::from_normalized(BRANCHES).expect("canonical"),
        RoutedKind::GitPortal,
        portal,
    );
    let archive: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("bundle.zip"));
    engine.volumes().route(
        AppPath::from_normalized(ZIP).expect("canonical"),
        RoutedKind::Archive,
        archive,
    );
    (engine, volume_id, drive)
}

async fn row(drive: &InMemoryVolume, from: &str, to: &str) -> BulkRenameRow {
    BulkRenameRow {
        row_id: "1".to_string(),
        source: crate::testing::app_path_of(Path::new(from)),
        destination: crate::testing::app_path_of(Path::new(to)),
        expected_fingerprint: crate::SourceFingerprint::capture_remote(
            drive,
            &crate::testing::app_path_of(Path::new(from)),
        )
        .await
        .expect("a fingerprint"),
    }
}

fn is_read_only(error: &WriteOperationError, side: ReadOnlySide) -> bool {
    matches!(error, WriteOperationError::ReadOnlyDevice { side: s, .. } if *s == side)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bulk_rename_under_dot_git_refuses() {
    let (engine, volume_id, drive) = drive_with_routes("bulk-git").await;
    let from = "/repo/.git/branches/main/a.txt";
    let rows = vec![row(&drive, from, "/repo/.git/branches/main/b.txt").await];

    let result = engine
        .start_renames(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&volume_id),
            rows,
            Initiator::Agent,
            None,
        )
        .await;

    assert!(
        matches!(&result, Err(RenameStartError::Engine { error }) if is_read_only(error, ReadOnlySide::Source)),
        "{result:?}"
    );
    assert!(
        drive
            .exists(AppPath::from_normalized(from).expect("a canonical path"))
            .await
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bulk_rename_inside_an_archive_refuses() {
    let (engine, volume_id, drive) = drive_with_routes("bulk-zip").await;
    let rows = vec![row(&drive, "/repo/bundle.zip/in.txt", "/repo/bundle.zip/out.txt").await];

    let result = engine
        .start_renames(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&volume_id),
            rows,
            Initiator::Agent,
            None,
        )
        .await;

    assert!(matches!(&result, Err(RenameStartError::Engine { .. })), "{result:?}");
    assert!(drive.exists(app_path!("/repo/bundle.zip/in.txt")).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_as_move_out_of_dot_git_refuses() {
    let (engine, volume_id, drive) = drive_with_routes("by-move-git").await;
    let from = PathBuf::from("/repo/.git/branches/main/a.txt");

    let result = engine
        .start_rename_by_move(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&volume_id),
            vec![(crate::testing::app_path_of(&from), "b.txt".to_string())],
            "/repo/.git/branches/main".to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
        )
        .await;

    assert!(
        matches!(&result, Err(error) if is_read_only(error, ReadOnlySide::Source)),
        "{result:?}"
    );
    assert!(drive.exists(&app(&from)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_as_move_into_an_archive_refuses() {
    let (engine, volume_id, drive) = drive_with_routes("by-move-zip").await;
    drive.create_file(app_path!("/repo/top.txt"), b"t").await.unwrap();

    let result = engine
        .start_rename_by_move(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&volume_id),
            vec![(app_path!("/repo/top.txt").to_owned(), "top.txt".to_string())],
            ZIP.to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
        )
        .await;

    assert!(
        matches!(&result, Err(error) if is_read_only(error, ReadOnlySide::Destination)),
        "{result:?}"
    );
    assert!(drive.exists(app_path!("/repo/top.txt")).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_instant_rename_under_dot_git_refuses() {
    let (engine, volume_id, drive) = drive_with_routes("instant-git").await;
    let from = PathBuf::from("/repo/.git/branches/main/a.txt");

    let result = engine
        .rename_managed(
            crate::testing::app_path_of(&from),
            crate::testing::rename_target(app_path!("/repo/.git/branches/main/b.txt")),
            false,
            test_volume_id(&volume_id),
            Initiator::User,
        )
        .await;

    assert!(
        matches!(
            &result,
            Err(MutationError::Volume {
                error: VolumeError::ReadOnly(_)
            })
        ),
        "{result:?}"
    );
    assert!(drive.exists(&app(&from)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_folder_under_dot_git_refuses() {
    let (engine, volume_id, drive) = drive_with_routes("mkdir-git").await;

    let result = engine
        .create_directory_managed(
            Some(test_volume_id(&volume_id)),
            crate::testing::app_path_of(Path::new(&"/repo/.git/branches/main".to_string())),
            "new".to_string(),
            Initiator::User,
        )
        .await;

    assert!(
        matches!(
            &result,
            Err(MutationError::Volume {
                error: VolumeError::ReadOnly(_)
            })
        ),
        "{result:?}"
    );
    assert!(!drive.exists(app_path!("/repo/.git/branches/main/new")).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_file_under_dot_git_refuses() {
    let (engine, volume_id, drive) = drive_with_routes("mkfile-git").await;

    let result = engine
        .create_file_managed(
            Some(test_volume_id(&volume_id)),
            crate::testing::app_path_of(Path::new(&"/repo/.git/branches/main".to_string())),
            "new.txt".to_string(),
            Initiator::User,
        )
        .await;

    assert!(
        matches!(
            &result,
            Err(MutationError::Volume {
                error: VolumeError::ReadOnly(_)
            })
        ),
        "{result:?}"
    );
    assert!(!drive.exists(app_path!("/repo/.git/branches/main/new.txt")).await);
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_numbered_create_inside_an_archive_or_dot_git_refuses() {
    let (engine, volume_id, drive) = drive_with_routes("numbered").await;

    for dir in [ZIP, "/repo/.git/branches/main"] {
        let result = engine
            .create_numbered_file(
                Some(test_volume_id(&volume_id)),
                AppPath::from_normalized(dir).unwrap(),
                "pasted",
                "txt",
                b"x",
                Initiator::User,
            )
            .await;

        assert!(
            matches!(
                &result,
                Err(MutationError::Volume {
                    error: VolumeError::ReadOnly(_)
                })
            ),
            "{dir}: {result:?}"
        );
        assert!(
            !drive
                .exists(
                    &AppPath::from_normalized(dir)
                        .expect("a canonical path")
                        .join(AppName::from_app_spelling("pasted.txt").expect("one name"))
                        .expect("joins")
                )
                .await,
            "{dir}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_under_dot_git_refuses() {
    let (engine, volume_id, drive) = drive_with_routes("delete-git").await;
    let doomed = PathBuf::from("/repo/.git/branches/main/a.txt");

    let result = engine
        .delete_files_start(
            Arc::new(CollectorEventSink::new()),
            vec![crate::testing::app_path_of(&doomed)],
            WriteOperationConfig::default(),
            Some(test_volume_id(&volume_id)),
            Initiator::Agent,
            None,
        )
        .await;

    assert!(
        matches!(&result, Err(error) if is_read_only(error, ReadOnlySide::Source)),
        "{result:?}"
    );
    assert!(drive.exists(&app(&doomed)).await);
}

/// An archive whose server didn't answer the question whether it is one: nothing is written, and
/// the refusal names the connection. It called the whole server read-only, though nothing was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_inside_an_unanswered_archive_refuses_for_the_connection() {
    let (engine, volume_id, drive) = drive_with_routes("unanswered-zip").await;
    let archive = app_path!("/repo/silent.zip");
    let inside = app_path!("/repo/silent.zip/in.txt");
    drive.create_directory(archive).await.unwrap();
    drive.create_file(inside, b"i").await.unwrap();
    engine.volumes().undecided_route(archive, RoutedKind::Archive);
    let is_unanswered = |result: &Result<(), MutationError>| {
        matches!(
            result,
            Err(MutationError::Volume {
                error: VolumeError::ConnectionTimeout(_)
            })
        )
    };

    let deleted = engine
        .delete_files_start(
            Arc::new(CollectorEventSink::new()),
            vec![inside.to_owned()],
            WriteOperationConfig::default(),
            Some(test_volume_id(&volume_id)),
            Initiator::User,
            None,
        )
        .await;
    assert!(
        matches!(&deleted, Err(WriteOperationError::ConnectionInterrupted { path }) if path == "/repo/silent.zip/in.txt"),
        "{deleted:?}"
    );

    let renamed = engine
        .rename_managed(
            inside.to_owned(),
            crate::testing::rename_target(app_path!("/repo/silent.zip/out.txt")),
            false,
            test_volume_id(&volume_id),
            Initiator::User,
        )
        .await
        .map(|_| ());
    assert!(is_unanswered(&renamed), "{renamed:?}");

    let created = engine
        .create_directory_managed(
            Some(test_volume_id(&volume_id)),
            archive.to_owned(),
            "new".to_string(),
            Initiator::User,
        )
        .await
        .map(|_| ());
    assert!(is_unanswered(&created), "{created:?}");

    assert!(drive.exists(inside).await);
    assert!(!drive.exists(app_path!("/repo/silent.zip/new")).await);
}

/// A fixture's `std::path` value (a scratch dir, a path the engine's `PathBuf` starts
/// take) as the app path it names, for the volume calls: the file's one crossing.
fn app(path: &Path) -> AppPathBuf {
    crate::testing::app_path_of(path)
}
