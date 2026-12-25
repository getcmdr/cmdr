//! Another app saves the zip while an operation edits it (#2437), end to end: the
//! newer zip stays, the operation fails with `ArchiveChangedMeanwhile` naming the
//! zip the person knows, and a move keeps every original. When in the edit the save
//! can come is `cmdr-archive`'s `mutator_changed_meanwhile_test.rs` for a local zip
//! and `remote_changed_meanwhile_tests.rs` for one on a server.

use super::test_support::*;
use crate::testing::{app_path_buf, app_path_of};
use crate::transfer::volume::failed_path_text;
use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::{AppName, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::listings::ListingHost;
use cmdr_fs::volume::{InMemoryVolume, VolumeError};
use std::pin::Pin;

const WAIT: Duration = Duration::from_secs(20);
const REMOTE_ZIP: &str = "/share/a.zip";
const ENTRIES: [(&str, &[u8]); 3] = [
    ("keep.txt", b"keep"),
    ("notes.txt", b"the first version"),
    ("box/old.txt", b"old"),
];

/// The other app's version, with a newer `notes.txt` in it and no `box`.
fn newer_zip() -> Vec<u8> {
    zip_bytes(&[("keep.txt", b"keep"), ("notes.txt", b"a newer, longer version")])
}

/// Where the zip sits.
#[derive(Clone, Copy, Debug)]
enum Drive {
    Local,
    Server,
}

const EVERY_DRIVE: [Drive; 2] = [Drive::Local, Drive::Server];

/// A zip on one of the two, and the other app that saves it.
struct Zip {
    path: PathBuf,
    parent_id: String,
    server: Option<Arc<InMemoryVolume>>,
    _tmp: tempfile::TempDir,
}

impl Zip {
    async fn on(drive: Drive, engine: &TestOperations) -> Arc<Self> {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (path, parent_id, server) = match drive {
            Drive::Local => {
                let path = tmp.path().join("a.zip");
                write_multi_zip(&path, &ENTRIES);
                (path, unique_lane_id(), None)
            }
            Drive::Server => {
                let path = PathBuf::from(REMOTE_ZIP);
                let (id, server) = register_remote_zip(engine, &path, &ENTRIES).await;
                (path, id, Some(server))
            }
        };
        Arc::new(Self {
            path,
            parent_id,
            server,
            _tmp: tmp,
        })
    }

    /// The other app saves [`newer_zip`]: in place on a server, renamed over the zip on a disk.
    fn save_a_newer_one(&self) {
        match &self.server {
            Some(server) => server.replace_file_from_outside(&app_path_buf(REMOTE_ZIP), newer_zip(), 1),
            None => {
                let finished = self.path.with_extension("part");
                std::fs::write(&finished, newer_zip()).expect("the other app's own file");
                std::fs::rename(&finished, &self.path).expect("the other app's save");
            }
        }
    }

    async fn bytes(&self) -> Vec<u8> {
        let Some(server) = &self.server else {
            return std::fs::read(&self.path).expect("the zip");
        };
        let mut stream = server
            .open_read_stream(&app_path_buf(REMOTE_ZIP))
            .await
            .expect("the zip opens");
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend(chunk.expect("a chunk"));
        }
        bytes
    }

    fn shown_path(&self) -> String {
        failed_path_text(&app_path_of(&self.path))
    }

    /// `notes.txt` in the zip, joined as an app path: `Path::join` puts a `\` into a
    /// server's path on Windows.
    fn notes(&self) -> AppPathBuf {
        app_path_of(&self.path)
            .join(AppName::from_app_spelling("notes.txt").expect("a plain name"))
            .expect("a path in the zip")
    }

    /// The zip as the folder a pane shows.
    fn as_a_folder(&self) -> Arc<dyn Volume> {
        let parent = match &self.server {
            Some(server) => Arc::clone(server) as Arc<dyn Volume>,
            None => Arc::new(
                InMemoryVolume::new("parent")
                    .with_local_fs_access()
                    .with_lane_key(unique_lane_id()),
            ),
        };
        Arc::new(ArchiveVolume::new_at(
            parent,
            app_path_of(&self.path),
            ArchiveFormat::Zip,
            VolumeHost::detached(),
        ))
    }
}

/// The one failure the operation ended with.
async fn failure(events: &CollectorEventSink) -> WriteOperationError {
    wait_until_async(WAIT, "the operation to end", || {
        !events.errors.lock_ignore_poison().is_empty() || !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    let errors = events.errors.lock_ignore_poison();
    let completed = events.complete.lock_ignore_poison();
    assert!(completed.is_empty(), "nothing completed: {completed:?}");
    errors.first().expect("it failed").error.clone()
}

/// A move into the zip deletes its originals only when the edit landed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_into_a_zip_saved_meanwhile_keeps_every_original() {
    for drive in EVERY_DRIVE {
        let engine = TestOperations::new();
        let zip = Zip::on(drive, &engine).await;
        let (source_id, source) =
            register_remote_source(&engine, &[("d/one.txt", b"one"), ("d/two.txt", b"two")]).await;
        // Holds the edit while it writes, as a Pause does.
        let events = PhaseGateSink::new(WriteOperationPhase::Copying);

        engine
            .route_archive_copy_into(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                engine.volumes().get(&source_id).expect("the source"),
                vec![PathBuf::from("d")],
                zip.path.clone(),
                zip.parent_id.clone(),
                ConflictResolution::Overwrite,
                0,
                true,
                None,
                None,
            )
            .await
            .expect("the move starts");
        wait_until_async(WAIT, "the edit to write", || events.entered()).await;
        zip.save_a_newer_one();
        events.release();

        let error = failure(&events.inner).await;
        assert!(
            matches!(&error, WriteOperationError::ArchiveChangedMeanwhile { path } if *path == zip.shown_path()),
            "{drive:?}: {error:?}"
        );
        assert_eq!(zip.bytes().await, newer_zip(), "{drive:?}: the newer zip stays");
        for original in ["/d/one.txt", "/d/two.txt"] {
            assert!(
                source.exists(&app_path_buf(original)).await,
                "{drive:?}: the original at {original}"
            );
        }
    }
}

/// The question a clash asks can wait for hours: a zip saved while it does is as
/// newer as one saved while Cmdr writes, and its entry isn't the one the answer was for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zip_saved_while_the_edit_is_planned_stays() {
    for drive in EVERY_DRIVE {
        let engine = TestOperations::new();
        let zip = Zip::on(drive, &engine).await;
        let (source_id, _source) = register_remote_source(&engine, &[("notes.txt", b"mine")]).await;
        let events = PhaseGateSink::new(WriteOperationPhase::Scanning);

        engine
            .route_archive_copy_into(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                engine.volumes().get(&source_id).expect("the source"),
                vec![PathBuf::from("notes.txt")],
                zip.path.clone(),
                zip.parent_id.clone(),
                ConflictResolution::Overwrite,
                0,
                false,
                None,
                None,
            )
            .await
            .expect("the copy starts");
        wait_until_async(WAIT, "the plan to walk", || events.entered()).await;
        zip.save_a_newer_one();
        events.release();

        let error = failure(&events.inner).await;
        assert!(
            matches!(error, WriteOperationError::ArchiveChangedMeanwhile { .. }),
            "{drive:?}: {error:?}"
        );
        assert_eq!(zip.bytes().await, newer_zip(), "{drive:?}: the newer zip stays");
    }
}

/// A destination whose closing flush, the last step of a move out's extract, is
/// when the other app saves the zip.
struct SavedAtTheFlush {
    inner: Arc<InMemoryVolume>,
    zip: Arc<Zip>,
}

crate::forward_volume_methods! {
    impl Volume for SavedAtTheFlush, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn flush_writes(&self) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + '_>> {
            self.zip.save_a_newer_one();
            Box::pin(async { Ok(()) })
        }
    }
}

/// A move out drops the entries it extracted. The newer zip's entries of those
/// names never landed anywhere, so they stay, and the copies that did are named.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_out_of_a_zip_saved_meanwhile_keeps_its_entries() {
    for drive in EVERY_DRIVE {
        let engine = TestOperations::new();
        let zip = Zip::on(drive, &engine).await;
        let dest = Arc::new(InMemoryVolume::new("dest").with_lane_key(unique_lane_id()));
        let events = Arc::new(CollectorEventSink::new());

        engine
            .route_archive_move_out(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                zip.parent_id.clone(),
                zip.as_a_folder(),
                vec![zip.notes()],
                "dest".to_string(),
                Arc::new(SavedAtTheFlush {
                    inner: Arc::clone(&dest),
                    zip: Arc::clone(&zip),
                }),
                app_path_buf("/"),
                crate::VolumeCopyConfig {
                    progress_interval_ms: 0,
                    ..Default::default()
                },
                cmdr_operation_log::types::Initiator::User,
            )
            .await
            .expect("the move starts");

        let error = failure(&events).await;
        assert!(
            matches!(
                &error,
                WriteOperationError::SourceNotRemoved { cause, .. }
                    if matches!(&**cause, WriteOperationError::ArchiveChangedMeanwhile { path } if *path == zip.shown_path())
            ),
            "{drive:?}: {error:?}"
        );
        assert_eq!(zip.bytes().await, newer_zip(), "{drive:?}: the newer zip stays");
        assert!(
            dest.exists(&app_path_buf("/notes.txt")).await,
            "{drive:?}: what was extracted arrived"
        );
    }
}

/// A delete inside the zip, whose changeset is known before the edit starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_in_a_zip_saved_meanwhile_takes_nothing() {
    for drive in EVERY_DRIVE {
        let engine = TestOperations::new();
        let zip = Zip::on(drive, &engine).await;
        let events = PhaseGateSink::new(WriteOperationPhase::Copying);

        engine
            .route_archive_delete(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                &[zip.notes()],
                &zip.parent_id,
                0,
                None,
                None,
                cmdr_operation_log::types::Initiator::User,
            )
            .await
            .expect("the delete starts");
        wait_until_async(WAIT, "the edit to write", || events.entered()).await;
        zip.save_a_newer_one();
        events.release();

        let error = failure(&events.inner).await;
        assert!(
            matches!(error, WriteOperationError::ArchiveChangedMeanwhile { .. }),
            "{drive:?}: {error:?}"
        );
        assert_eq!(zip.bytes().await, newer_zip(), "{drive:?}: the newer zip stays");
    }
}

/// An empty folder the zip already has needs no rewrite, so nothing takes the zip's name
/// and nothing looks at it there. The folder itself still goes because the zip has one, so
/// a zip that has none anymore keeps it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_needs_no_rewrite_keeps_its_folder_when_the_zip_changed() {
    for (drive, saved) in [
        (Drive::Local, true),
        (Drive::Server, true),
        (Drive::Local, false),
        (Drive::Server, false),
    ] {
        let engine = TestOperations::new();
        let zip = Zip::on(drive, &engine).await;
        let (source_id, source) = register_remote_source(&engine, &[]).await;
        source
            .create_directory(&app_path_buf("/box"))
            .await
            .expect("the empty folder");
        let events = PhaseGateSink::new(WriteOperationPhase::Scanning);

        engine
            .route_archive_copy_into(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                engine.volumes().get(&source_id).expect("the source"),
                vec![PathBuf::from("box")],
                zip.path.clone(),
                zip.parent_id.clone(),
                ConflictResolution::Overwrite,
                0,
                true,
                None,
                None,
            )
            .await
            .expect("the move starts");
        wait_until_async(WAIT, "the plan to walk", || events.entered()).await;
        if saved {
            zip.save_a_newer_one();
        }
        events.release();

        if saved {
            let error = failure(&events.inner).await;
            assert!(
                matches!(&error, WriteOperationError::ArchiveChangedMeanwhile { path } if *path == zip.shown_path()),
                "{drive:?}: {error:?}"
            );
        } else {
            wait_until_async(WAIT, "the move to complete", || {
                !events.inner.complete.lock_ignore_poison().is_empty()
            })
            .await;
        }
        assert_eq!(
            source.exists(&app_path_buf("/box")).await,
            saved,
            "{drive:?}: the folder stays only when the zip changed"
        );
    }
}

/// The person is told to look at what's in the zip now, so a pane that shows the zip has
/// to show that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_edit_has_the_panes_read_the_zip_again() {
    for drive in EVERY_DRIVE {
        let panes = Arc::new(CountsArchiveRefreshes::default());
        let host = VolumeHost::builder()
            .listings(Arc::clone(&panes) as Arc<dyn ListingHost>)
            .build();
        let engine = TestOperations::with(|builder| builder.volume_host(host));
        let zip = Zip::on(drive, &engine).await;
        let events = PhaseGateSink::new(WriteOperationPhase::Copying);

        engine
            .route_archive_delete(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                &[zip.notes()],
                &zip.parent_id,
                0,
                None,
                None,
                cmdr_operation_log::types::Initiator::User,
            )
            .await
            .expect("the delete starts");
        wait_until_async(WAIT, "the edit to write", || events.entered()).await;
        zip.save_a_newer_one();
        events.release();

        let error = failure(&events.inner).await;
        assert!(
            matches!(error, WriteOperationError::ArchiveChangedMeanwhile { .. }),
            "{drive:?}: {error:?}"
        );
        assert_eq!(panes.count(), 1, "{drive:?}");
    }
}
