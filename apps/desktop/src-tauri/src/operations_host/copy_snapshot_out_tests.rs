//! Copying OUT of a repo's virtual `.git` trees, end to end through the write-op
//! routing and the transfer engine: `resolve_source_volume` picks the portal, the
//! cross-volume engine reads every byte through `open_read_stream`, and a folder
//! comes out as a folder.
//!
//! The zip twin is the engine's `transfer/volume/copy_extract_out_tests.rs`; the two run the same engine over
//! the two read-only routed volumes, so a change that breaks one usually breaks
//! the other.
//!
//! Each cell runs on an engine of its own over the APP's answers
//! (`operations_host::test_engine`): the portal's routing lives in the app's
//! volume registry, which a test's fake registry doesn't route through.

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::test_volume_id;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::file_system::git;
use crate::file_system::volume::manager::get_volume_manager;
use cmdr_operations::VolumeCopyConfig;
use cmdr_operations::testing::{CollectorEventSink, copy_volumes_with_progress, new_operation_state};

use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_git::test_fixtures::{EntryKind, Fixture, cleanup, temp_dir};
use cmdr_local::LocalVolume;

/// A repo whose `main` snapshot holds a top-level file, a two-file folder, and
/// an executable script (both alone at the top level and inside a folder),
/// registered as the plain local volume a pane would be browsing.
fn repo_registered_as_the_local_drive(name: &str) -> PathBuf {
    let dir = temp_dir("copy_snapshot_out", name);
    let mut fixture = Fixture::init(dir.clone());
    fixture.commit_files_with_modes(
        &[
            ("readme.txt", b"hello", EntryKind::Blob),
            ("docs/a.txt", b"aaa", EntryKind::Blob),
            ("docs/b.txt", b"bbb", EntryKind::Blob),
            ("run.sh", b"#!/bin/sh\n", EntryKind::BlobExecutable),
            ("scripts/run.sh", b"#!/bin/sh\n", EntryKind::BlobExecutable),
            ("scripts/notes.txt", b"nnn", EntryKind::Blob),
        ],
        "initial",
        1_700_000_000,
    );
    // (nextest isolates the process-global manager per test.)
    get_volume_manager().register(
        &test_volume_id("root"),
        Arc::new(LocalVolume::local_folder(
            "Root",
            dir.to_str().unwrap(),
            crate::volume_host::host(),
        )),
    );
    git::wiring::set_virtual_portal_enabled(true);
    dir
}

/// The permission bits `path` wears right now.
#[cfg(unix)] // POSIX modes
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .unwrap_or_else(|e| panic!("stat {}: {e}", path.display()))
        .permissions()
        .mode()
        & 0o777
}

async fn read_dest_file(dest: &Arc<dyn Volume>, path: &AppPath) -> Vec<u8> {
    let mut stream = dest
        .open_read_stream(path)
        .await
        .unwrap_or_else(|e| panic!("dest missing {path}: {e:?}", path = path.wire()));
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect("chunk"));
    }
    out
}

/// The one thing the routed shape exists for. Left on the parent drive, these
/// paths take the local-to-local fast path against files with no inode, and the
/// transfer dialog sits on "Verifying before copy" until the user gives up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_out_of_a_snapshot_carries_a_file_and_a_folder_byte_for_byte() {
    let engine = super::test_engine();
    let dir = repo_registered_as_the_local_drive("file_and_folder");

    // What a pane sends: full paths inside the branch snapshot.
    let sources = vec![
        dir.join(".git/branches/main/readme.txt"),
        dir.join(".git/branches/main/docs"),
    ];
    let (source, route) = engine
        .resolve_source_volume("root", Some(&cmdr_operations::testing::app_path_of(&sources[0])))
        .await
        .expect("the source volume");
    assert_eq!(
        route,
        Some(cmdr_fs::volume::RoutedKind::GitPortal),
        "the snapshot is the portal's"
    );

    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Dest").with_space_info(10_000_000, 10_000_000));
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    };

    let result = copy_volumes_with_progress(
        events.clone(),
        "snapshot-copy-out-op",
        &Arc::new(new_operation_state(&engine, Duration::from_millis(50))),
        Arc::clone(&source),
        &cmdr_operations::testing::app_paths_of(&sources),
        Arc::clone(&dest),
        &cmdr_operations::testing::app_path_of(Path::new("/")),
        &config,
    )
    .await;
    assert!(result.is_ok(), "a copy out of a snapshot should succeed: {result:?}");

    assert_eq!(read_dest_file(&dest, app_path!("/readme.txt")).await, b"hello");
    assert_eq!(read_dest_file(&dest, app_path!("/docs/a.txt")).await, b"aaa");
    assert_eq!(read_dest_file(&dest, app_path!("/docs/b.txt")).await, b"bbb");

    let complete = events.complete.lock().unwrap();
    assert_eq!(complete.len(), 1, "one completion event");
    // `files_processed` counts FILES (the top-level one + the folder's two);
    // `bytes_processed` is the full-transfer measure.
    assert_eq!(complete[0].files_processed, 3, "every file the copy landed");
    assert_eq!(complete[0].bytes_processed, 5 + 3 + 3, "every inner file's bytes");
    drop(complete);

    cleanup(&dir);
}

/// A script pulled out of a snapshot has to still RUN. The tree records the
/// executable bit and the portal reports it; the copy engine is the layer that
/// has to put it on what lands, or every `run.sh` a user copies out of a branch
/// arrives at `0o644` and they have to `chmod` it themselves.
///
/// Both shapes, because they take different routes through the engine: the file
/// selected ALONE goes through the top-level dispatch (which has no listing in
/// hand and asks the source), the one inside a folder through the merge walker
/// (which has the entry already).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(unix)] // the executable bit is a POSIX mode
async fn the_executable_bit_survives_a_copy_out_of_a_snapshot() {
    let engine = super::test_engine();
    let dir = repo_registered_as_the_local_drive("executable_bit");
    let dest_dir = temp_dir("copy_snapshot_out", "executable_bit_dest");
    std::fs::create_dir_all(&dest_dir).expect("dest dir");

    let sources = vec![
        dir.join(".git/branches/main/run.sh"),
        dir.join(".git/branches/main/scripts"),
    ];
    let (source, _route) = engine
        .resolve_source_volume("root", Some(&cmdr_operations::testing::app_path_of(&sources[0])))
        .await
        .expect("the source volume");
    let dest: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "Dest",
        dest_dir.to_str().unwrap(),
        crate::volume_host::host(),
    ));

    let result = copy_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "snapshot-exec-bit-op",
        &Arc::new(new_operation_state(&engine, Duration::from_millis(50))),
        Arc::clone(&source),
        &cmdr_operations::testing::app_paths_of(&sources),
        Arc::clone(&dest),
        &cmdr_operations::testing::app_path_of(Path::new("/")),
        &VolumeCopyConfig {
            progress_interval_ms: 0,
            ..VolumeCopyConfig::default()
        },
    )
    .await;
    assert!(result.is_ok(), "a copy out of a snapshot should succeed: {result:?}");

    assert_eq!(
        mode_of(&dest_dir.join("run.sh")) & 0o111,
        0o111,
        "a script selected on its own has to land executable"
    );
    assert_eq!(
        mode_of(&dest_dir.join("scripts/run.sh")) & 0o111,
        0o111,
        "and so does one the merge walker found inside a folder"
    );
    assert_eq!(
        mode_of(&dest_dir.join("scripts/notes.txt")) & 0o111,
        0,
        "a plain blob stays non-executable: the mode is carried, ❌ never widened"
    );

    cleanup(&dir);
    cleanup(&dest_dir);
}

/// A snapshot can be copied out of, never moved out of: there is no file to
/// remove once the copy lands. The refusal comes BEFORE anything is written, so
/// the destination stays untouched rather than holding half a move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_out_of_a_snapshot_is_refused_before_a_byte_is_written() {
    use cmdr_operation_log::types::Initiator;
    use cmdr_operations::{ReadOnlySide, WriteOperationError};

    let engine = super::test_engine();

    let dir = repo_registered_as_the_local_drive("move_refused");
    let dest_dir = temp_dir("copy_snapshot_out", "move_refused_dest");
    std::fs::create_dir_all(&dest_dir).expect("dest dir");
    get_volume_manager().register(
        &test_volume_id("dest"),
        Arc::new(LocalVolume::local_folder(
            "Dest",
            dest_dir.to_str().unwrap(),
            crate::volume_host::host(),
        )),
    );

    let err = engine
        .start_volume_move(
            Arc::new(CollectorEventSink::new()),
            "root".to_string(),
            vec![cmdr_operations::testing::app_path_of(
                &dir.join(".git/branches/main/readme.txt"),
            )],
            "dest".to_string(),
            dest_dir.to_string_lossy().into_owned(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect_err("a move out of a snapshot must be refused");

    // The SIDE is the whole point of the refusal's wording: the destination was
    // fine, and pointing this user at it would send them to fix the wrong half.
    assert!(
        matches!(
            err,
            WriteOperationError::ReadOnlyDevice {
                side: ReadOnlySide::Source,
                ..
            }
        ),
        "the typed read-only refusal naming the SOURCE, ❌ never a started-then-broken transfer: {err:?}"
    );
    assert!(
        cmdr_fs::dir_read::read_dir(&dest_dir)
            .expect("read dest")
            .next()
            .is_none(),
        "nothing was written"
    );

    cleanup(&dir);
    cleanup(&dest_dir);
}

/// A drag-drop INTO a snapshot has nowhere to land: every mutation on the portal
/// volume answers `NotSupported`, so the copy is refused up front instead of
/// starting and dying on its first write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_into_a_snapshot_is_refused_up_front() {
    use cmdr_operation_log::types::Initiator;
    use cmdr_operations::{ReadOnlySide, WriteOperationError};

    let engine = super::test_engine();

    let dir = repo_registered_as_the_local_drive("drop_refused");
    std::fs::write(dir.join("dropped.txt"), b"dropped").expect("write the dragged file");

    let err = engine
        .start_volume_copy(
            Arc::new(CollectorEventSink::new()),
            "root".to_string(),
            vec![cmdr_operations::testing::app_path_of(&dir.join("dropped.txt"))],
            "root".to_string(),
            dir.join(".git/branches/main/docs").to_string_lossy().into_owned(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect_err("a drop into a snapshot must be refused");

    assert!(
        matches!(
            err,
            WriteOperationError::ReadOnlyDevice {
                side: ReadOnlySide::Destination,
                ..
            }
        ),
        "the typed read-only refusal naming the DESTINATION: {err:?}"
    );

    cleanup(&dir);
}

/// A `.git` category folder picked beside the repository's own `.git` files
/// spans two volumes (the portal, the drive): refused whole, before anything is
/// read, naming the first item the other volume serves. The same rule as a
/// restic repo's `Browse snapshots` row beside its real files.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_mixing_a_snapshot_with_real_git_files_refuses_whole() {
    let engine = super::test_engine();
    let dir = repo_registered_as_the_local_drive("span");
    let dest_id = cmdr_fs::testing::unique_test_id("copy-snapshot-span-dest");
    get_volume_manager().register(&test_volume_id(&dest_id), Arc::new(InMemoryVolume::new("Dest")));
    let real = dir.join(".git/HEAD");
    let snapshot = dir.join(".git/branches/main/readme.txt");

    let answer = engine
        .start_volume_copy(
            Arc::new(CollectorEventSink::new()),
            "root".to_string(),
            vec![
                cmdr_operations::testing::app_path_of(&real),
                cmdr_operations::testing::app_path_of(&snapshot),
            ],
            dest_id,
            "/".to_string(),
            VolumeCopyConfig::default(),
            cmdr_operation_log::types::Initiator::User,
            None,
        )
        .await;

    assert!(
        matches!(&answer, Err(cmdr_operations::WriteOperationError::SourcesSpanVolumes { path }) if crate::native_text::os_path(path) == snapshot),
        "{answer:?}"
    );
    cleanup(&dir);
}
