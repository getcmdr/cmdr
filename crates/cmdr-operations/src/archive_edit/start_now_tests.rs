//! "Start now" beside an operation that rewrites an archive: every road that rewrites the
//! same one waits, whatever a person says, and one that only reads it starts
//! (`crates/cmdr-operations/DETAILS.md` § "Starting one now").

use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, LaneKey, VolumeId};
use cmdr_operation_log::types::{Initiator, OperationId};
use tokio::sync::oneshot;

use super::routing::zip_lane;
use super::test_support::*;
use crate::manager::{Footprint, OperationDescriptor, StartNowOutcome, place_on};
use crate::save_back::SaveBack;
use crate::transfer::original_look::OriginalLook;
use crate::types::{LifecycleStatus, RollbackSupport, WriteOperationStartResult};
use crate::{Operations, VolumeCopyConfig};

/// A drive with two archives, and an edit of `/z/a.zip` that runs until this is dropped.
struct Scene {
    engine: TestOperations,
    drive_id: VolumeId,
    drive: Arc<InMemoryVolume>,
    /// Another drive, to move and copy to and from.
    other_id: VolumeId,
    other: Arc<InMemoryVolume>,
    _ends_with_this: oneshot::Sender<()>,
}

impl Scene {
    async fn new() -> Self {
        let engine = TestOperations::new();
        let (id, drive) = register_remote_zip(&engine, Path::new("/z/a.zip"), &[("x.txt", b"x")]).await;
        drive
            .create_file(&app("/z/b.zip"), &zip_bytes(&[("x.txt", b"x")]))
            .await
            .expect("seed the other archive");
        let (other_id, other) = register_remote_source(&engine, &[("new.txt", b"new")]).await;

        let running = OperationId::from_wire("running-edit");
        let (ends_with_this, ended) = oneshot::channel::<()>();
        let op = running.clone();
        engine.manager().spawn_managed(
            OperationDescriptor {
                footprint: Footprint::editing(place_on(&*drive, &app("/z/a.zip"))),
                operation_id: running.clone(),
                operation_type: WriteOperationType::ArchiveEdit,
                lanes: vec![LaneKey::new(id.clone()), zip_lane(&app("/z/a.zip"))],
                volume_ids: vec![test_volume_id(&id)],
                summary: OperationSummaryText::default(),
                rollback_support: RollbackSupport::ArchiveRewrite,
                preview_id: None,
                reverses: None,
            },
            engine.new_state(),
            Box::new(move |ops: Operations| {
                Box::pin(async move {
                    let _ = ended.await;
                    ops.manager().on_settled(&op);
                })
            }),
        );
        assert_eq!(
            engine.manager().lifecycle_status(&running),
            Some(LifecycleStatus::Running)
        );
        Self {
            engine,
            drive_id: test_volume_id(&id),
            drive,
            other_id: test_volume_id(&other_id),
            other,
            _ends_with_this: ends_with_this,
        }
    }

    fn insides_of(&self, archive: &str) -> Arc<dyn Volume> {
        Arc::new(ArchiveVolume::new_at(
            Arc::clone(&self.drive) as Arc<dyn Volume>,
            app(archive),
            ArchiveFormat::Zip,
            VolumeHost::detached(),
        ))
    }

    async fn delete_in(&self, archive: &str) -> OperationId {
        id_of(
            self.engine
                .route_archive_delete(
                    sink(),
                    &[app(&format!("{archive}/x.txt"))],
                    &self.drive_id,
                    0,
                    None,
                    None,
                    Initiator::User,
                )
                .await,
        )
    }

    async fn put_into(&self, archive: &str, is_move: bool) -> OperationId {
        id_of(
            self.engine
                .route_archive_copy_into(
                    sink(),
                    Arc::clone(&self.other) as Arc<dyn Volume>,
                    vec![PathBuf::from("/new.txt")],
                    PathBuf::from(archive),
                    self.drive_id.clone(),
                    ConflictResolution::Skip,
                    0,
                    is_move,
                    None,
                    None,
                )
                .await,
        )
    }

    async fn move_out_of(&self, archive: &str) -> OperationId {
        id_of(
            self.engine
                .route_archive_move_out(
                    sink(),
                    self.drive_id.clone(),
                    self.insides_of(archive),
                    vec![app(&format!("{archive}/x.txt"))],
                    self.other_id.clone(),
                    Arc::clone(&self.other) as Arc<dyn Volume>,
                    app("/"),
                    VolumeCopyConfig::default(),
                    Initiator::User,
                )
                .await,
        )
    }

    async fn copy_out_of(&self, archive: &str) -> OperationId {
        id_of(
            crate::testing::copy_between_volumes(
                &self.engine,
                sink(),
                self.drive_id.clone(),
                self.insides_of(archive),
                vec![app(&format!("{archive}/x.txt"))],
                self.other_id.clone(),
                Arc::clone(&self.other) as Arc<dyn Volume>,
                app("/"),
                VolumeCopyConfig::default(),
                Initiator::User,
                None,
            )
            .await,
        )
    }

    async fn pack_over(&self, archive: &str) -> OperationId {
        id_of(
            self.engine
                .compress_start(
                    sink(),
                    Arc::clone(&self.other) as Arc<dyn Volume>,
                    vec![PathBuf::from("/new.txt")],
                    PathBuf::from(archive),
                    self.drive_id.clone(),
                    ConflictResolution::Overwrite,
                    0,
                    None,
                    None,
                    Initiator::User,
                )
                .await,
        )
    }

    /// A file in it that was edited in the person's own app, saved back.
    async fn save_into(&self, archive: &str) -> OperationId {
        let look = self.drive.get_metadata(&app(archive)).await.expect("the archive");
        let save = SaveBack {
            volume_id: self.drive_id.clone(),
            path: app(&format!("{archive}/x.txt")),
            snapshot: PathBuf::from("/never-read"),
            over: OriginalLook::of(&look),
            place: None,
            entry: None,
        };
        self.engine.save_back(save, Arc::new(|_| {})).operation_id
    }

    /// "Start now" with a person's yes.
    fn confirm(&self, waiting: &OperationId) -> StartNowOutcome {
        assert_eq!(
            self.engine.manager().lifecycle_status(waiting),
            Some(LifecycleStatus::Queued),
            "the running edit holds its drive"
        );
        self.engine.start_queued_operation_now(waiting, true)
    }
}

fn app(path: &str) -> AppPathBuf {
    crate::testing::app_path_buf(path)
}

fn sink() -> Arc<dyn OperationEventSink> {
    Arc::new(CollectorEventSink::new())
}

fn id_of(started: Result<WriteOperationStartResult, WriteOperationError>) -> OperationId {
    OperationId::from_wire(started.expect("it joins the line").operation_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whatever_rewrites_the_archive_of_a_running_edit_waits_even_on_a_yes() {
    let scene = Scene::new().await;
    for (what, waiting) in [
        ("a delete in it", scene.delete_in("/z/a.zip").await),
        ("a copy into it", scene.put_into("/z/a.zip", false).await),
        ("a move into it", scene.put_into("/z/a.zip", true).await),
        ("a move out of it", scene.move_out_of("/z/a.zip").await),
        ("a compress over it", scene.pack_over("/z/a.zip").await),
        ("a save of a file in it", scene.save_into("/z/a.zip").await),
    ] {
        assert_eq!(scene.confirm(&waiting), StartNowOutcome::RewritesSameFile, "{what}");
        assert_eq!(
            scene.engine.manager().lifecycle_status(&waiting),
            Some(LifecycleStatus::Queued),
            "{what}"
        );
        scene.engine.cancel_operation(&waiting);
    }
}

/// It only reads the archive, so it asks about the order, and a yes starts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_out_beside_a_running_edit_starts_on_a_yes() {
    let scene = Scene::new().await;
    let waiting = scene.copy_out_of("/z/a.zip").await;
    assert_eq!(
        scene.engine.start_queued_operation_now(&waiting, false),
        StartNowOutcome::SharesFiles
    );
    assert_eq!(scene.confirm(&waiting), StartNowOutcome::Started);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edits_of_two_archives_in_one_folder_run_side_by_side_unasked() {
    let scene = Scene::new().await;
    let waiting = scene.delete_in("/z/b.zip").await;
    assert_eq!(
        scene.engine.start_queued_operation_now(&waiting, false),
        StartNowOutcome::Started
    );
}

/// The queue row says what an edit of a zip does, to which entry, and in which zip: "Deleting x.txt in
/// a.zip". An archive edit's own type says only that a zip changes. Its rename and creates: `driver_tests.rs`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_edit_says_what_it_does_to_what_in_which_zip() {
    let scene = Scene::new().await;
    let (zip, out) = (Some("Remote/z/a.zip"), Some("RemoteSource"));
    let deleting = scene.delete_in("/z/a.zip").await;
    let copying = scene.put_into("/z/a.zip", false).await;
    let moving = scene.put_into("/z/a.zip", true).await;

    let rows = scene.engine.list_operations();
    for (id, edit, name, from, to) in [
        (deleting, WriteOperationType::Delete, "x.txt", zip, None),
        (copying, WriteOperationType::Copy, "new.txt", out, zip),
        (moving, WriteOperationType::Move, "new.txt", out, zip),
    ] {
        let row = rows.iter().find(|row| row.operation_id == id.as_str());
        let items = row.and_then(|row| row.items.clone()).expect("a row with items");
        assert_eq!(items.zip_edit, Some(edit));
        assert_eq!(
            (items.count, items.names.as_slice()),
            (1, [name.to_string()].as_slice())
        );
        assert_eq!((items.from.as_deref(), items.to.as_deref()), (from, to), "{edit:?}");
    }
}
