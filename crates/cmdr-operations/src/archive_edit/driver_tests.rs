//! Headless tests for the generic archive-edit driver (`archive_edit_start`) and
//! the in-archive delete route: they run the mutator as a managed op and emit the
//! right terminal events, with no Tauri runtime (a `CollectorEventSink` captures
//! events).

use super::test_support::*;
use super::*;
use cmdr_archive::mutator::{AddEntry, AddSource};
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{VolumeId, root_volume_id, root_volume_id_ref};
use cmdr_operation_log::types::{
    ArchiveSubkind, ExecutionStatus, Initiator, NotRollbackableReason, OpKind, OperationId, RollbackState,
};

#[tokio::test]
async fn a_successful_edit_rewrites_the_archive_and_emits_complete_then_settled() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("a.zip");
    write_simple_zip(&path, "keep.txt", b"keep");

    let events = Arc::new(CollectorEventSink::new());
    // A unique parent keeps this op off any shared operation-manager lane (see
    // `test_support::unique_lane_id`). The root-parent → `None`-settle special
    // case is pinned by `move_out_tests`, which can pass a `"root"` settle id
    // WITHOUT reserving the `"root"` lane (its lanes come from the volume objects).
    let parent = unique_lane_id();
    let request = ArchiveEditRequest {
        archive_path: crate::testing::app_path_of(&path),
        parent_volume_id: test_volume_id(&parent),
        changeset: Changeset {
            adds: vec![AddEntry {
                inner_path: "added.txt".to_string(),
                source: AddSource::Bytes(b"new bytes".to_vec()),
            }],
            ..Default::default()
        },
        summary: OperationSummaryText::default(),
        preview_id: None,
        packed_by: None,
        initiator: Initiator::User,
    };

    let start = engine
        .archive_edit_start(Arc::clone(&events) as Arc<dyn OperationEventSink>, request, 0)
        .await
        .expect("start archive edit");
    assert_eq!(start.operation_type, WriteOperationType::ArchiveEdit);

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;

    // The archive was actually rewritten.
    assert_eq!(read_entry(&path, "keep.txt").as_deref(), Some(b"keep".as_slice()));
    assert_eq!(read_entry(&path, "added.txt").as_deref(), Some(b"new bytes".as_slice()));

    {
        let complete = events.complete.lock_ignore_poison();
        assert_eq!(complete.len(), 1);
        assert_eq!(complete[0].operation_type, WriteOperationType::ArchiveEdit);
    }
    // No error, and settle fired for the same op.
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "no write-error on success"
    );
    wait_until_async(Duration::from_secs(5), "the write-settled event", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    // A NON-root parent carries its volume id in the settle event (the FE clears
    // that drive's eject guard on it). The `root` → `None` case is pinned by
    // `move_out_tests`.
    assert_eq!(
        events.settled.lock_ignore_poison()[0].volume_id,
        Some(VolumeId::from_wire(parent))
    );
}

#[tokio::test]
async fn route_archive_delete_removes_entries_and_completes() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("a.zip");
    {
        let file = std::fs::File::create(&path).expect("create zip");
        let mut writer = ZipWriter::new(file);
        for name in ["keep.txt", "drop.txt"] {
            writer.start_file(name, SimpleFileOptions::default()).expect("start");
            writer.write_all(name.as_bytes()).expect("write");
        }
        writer.finish().expect("finish");
    }

    let events = Arc::new(CollectorEventSink::new());
    // The FE sends full paths inside the archive.
    let sources = vec![path.join("drop.txt")];
    let parent = unique_lane_id();
    engine
        .route_archive_delete(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            &crate::testing::app_paths_of(&sources),
            &test_volume_id(&parent),
            0,
            None,
            None,
            Initiator::User,
        )
        .await
        .expect("start delete");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(read_entry(&path, "drop.txt").is_none(), "the entry was removed");
    assert_eq!(read_entry(&path, "keep.txt").as_deref(), Some(b"keep.txt".as_slice()));
}

/// A `.cbz` is a zip its owner assembled from comic pages, so an edit inside one
/// rewrites it like any zip (the `.cbr` / `.cb7` / `.cbt` siblings stay read-only
/// by format).
#[tokio::test]
async fn an_edit_inside_a_cbz_rewrites_it_like_a_zip() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("issue_1.cbz");
    {
        let file = std::fs::File::create(&path).expect("create cbz");
        let mut writer = ZipWriter::new(file);
        for name in ["page_01.png", "page_02.png"] {
            writer.start_file(name, SimpleFileOptions::default()).expect("start");
            writer.write_all(name.as_bytes()).expect("write");
        }
        writer.finish().expect("finish");
    }

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_delete(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            &crate::testing::app_paths_of([path.join("page_02.png")]),
            &test_volume_id(&unique_lane_id()),
            0,
            None,
            None,
            Initiator::User,
        )
        .await
        .expect("start delete");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(events.errors.lock_ignore_poison().is_empty(), "no write-error");
    assert!(read_entry(&path, "page_02.png").is_none(), "the page was removed");
    assert_eq!(
        read_entry(&path, "page_01.png").as_deref(),
        Some(b"page_01.png".as_slice())
    );
}

#[tokio::test]
async fn deleting_inside_a_remote_archive_reports_its_upload() {
    let engine = TestOperations::new();
    let archive_path = PathBuf::from("/device/bundle.zip");
    let (parent_id, parent) =
        register_remote_zip(&engine, &archive_path, &[("keep.txt", b"keep"), ("drop.txt", b"drop")]).await;

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_delete(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            &[cmdr_fs::app_path!("/device/bundle.zip/drop.txt").to_owned()],
            &test_volume_id(&parent_id),
            0,
            None,
            None,
            Initiator::User,
        )
        .await
        .expect("start delete");
    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;

    assert!(
        read_remote_entry(parent.as_ref(), &archive_path, "drop.txt")
            .await
            .is_none()
    );
    assert_upload_reported_honestly(&events, parent.as_ref(), &archive_path).await;
}

#[tokio::test]
async fn route_archive_delete_reports_the_deleted_count_not_the_retained_count() {
    let engine = TestOperations::new();
    // Deleting ONE entry from a 3-entry zip must report `files_processed == 1`
    // (the number DELETED), not the retained-entry count (2). Pins the archive
    // edit's `files_processed` semantics against the "Delete complete: 2 files" bug.
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("a.zip");
    write_multi_zip(
        &path,
        &[("drop.txt", b"drop"), ("keep1.txt", b"one"), ("keep2.txt", b"two")],
    );

    let events = Arc::new(CollectorEventSink::new());
    let parent = unique_lane_id();
    engine
        .route_archive_delete(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            &crate::testing::app_paths_of([path.join("drop.txt")]),
            &test_volume_id(&parent),
            0,
            None,
            None,
            Initiator::User,
        )
        .await
        .expect("start delete");

    wait_until_async(Duration::from_secs(5), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(read_entry(&path, "drop.txt").is_none(), "the entry was removed");
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(
        complete[0].files_processed, 1,
        "a one-file delete must report 1 processed file, not the retained-entry count"
    );
}

#[tokio::test]
async fn a_missing_archive_emits_a_write_error_not_a_panic() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("ghost.zip"); // never created

    let events = Arc::new(CollectorEventSink::new());
    let request = ArchiveEditRequest {
        archive_path: crate::testing::app_path_of(&path),
        parent_volume_id: test_volume_id(&unique_lane_id()),
        changeset: Changeset {
            mkdirs: vec!["dir".to_string()],
            ..Default::default()
        },
        summary: OperationSummaryText::default(),
        preview_id: None,
        packed_by: None,
        initiator: Initiator::User,
    };

    engine
        .archive_edit_start(Arc::clone(&events) as Arc<dyn OperationEventSink>, request, 0)
        .await
        .expect("start archive edit");

    wait_until_async(Duration::from_secs(5), "the write-error event", || {
        !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        events.complete.lock_ignore_poison().is_empty(),
        "no write-complete on failure"
    );
    // Settle still fires (torn-down cleanly, no hang).
    wait_until_async(Duration::from_secs(5), "the write-settled event", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

/// A fresh history and a registered local zip, so the tests exercise the same
/// routing and initiator handoff as a managed write.
struct EditHistory {
    engine: TestOperations,
    log: TestOperationLog,
    events: Arc<CollectorEventSink>,
    path: PathBuf,
    dir: tempfile::TempDir,
}

impl EditHistory {
    fn new() -> Self {
        use cmdr_archive::{ArchiveFormat, ArchiveVolume};
        use cmdr_fs::volume::RoutedKind;
        use cmdr_fs::volume::host::VolumeHost;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.zip");
        write_multi_zip(&path, &[("keep.txt", b"keep"), ("old.txt", b"old")]);
        let log = TestOperationLog::new("zip-edit");
        let events = Arc::new(CollectorEventSink::new());
        let sink = events.clone();
        let host = VolumeHost::builder().runtime(tokio::runtime::Handle::current()).build();
        let engine = TestOperations::with(|builder| {
            builder
                .operation_log(log.log().clone())
                .volume_host(host.clone())
                .operation_sinks(Box::new(move || sink.clone()))
        });
        engine.register_local_root();
        let root = crate::testing::app_path_of(&path);
        let archive = ArchiveVolume::new_at(
            crate::host::testing::scratch_disk_root(),
            root.clone(),
            ArchiveFormat::Zip,
            host,
        );
        engine.volumes().route(&root, RoutedKind::Archive, Arc::new(archive));
        Self {
            engine,
            log,
            events,
            path,
            dir,
        }
    }

    async fn delete(&self, config: crate::types::WriteOperationConfig, initiator: Initiator) -> String {
        self.engine
            .delete_files_start(
                self.events.clone(),
                vec![crate::testing::app_path_of(&self.path.join("old.txt"))],
                config,
                None,
                initiator,
                None,
            )
            .await
            .expect("start delete")
            .operation_id
    }

    async fn settled(&self, count: usize) -> String {
        wait_until_async(Duration::from_secs(5), "the archive edit to settle", || {
            !self.events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        let settled = self.events.settled.lock_ignore_poison();
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].operation_type, WriteOperationType::ArchiveEdit);
        self.log.writer().flush_blocking().expect("flush journal");
        let conn = cmdr_operation_log::store::open_read_connection(self.log.db()).expect("read conn");
        let rows: usize = conn
            .query_row("SELECT COUNT(*) FROM operations", [], |row| row.get(0))
            .expect("count operations");
        assert_eq!(rows, count);
        settled[0].operation_id.clone()
    }

    async fn assert_edit(&self, status: ExecutionStatus, initiator: Initiator) -> String {
        use cmdr_operation_log::store::{open_read_connection, read_operation};
        let id = self.settled(1).await;
        let conn = open_read_connection(self.log.db()).expect("read conn");
        let row = read_operation(&conn, &OperationId::from_wire(&id))
            .expect("read")
            .expect("one edit");
        assert_eq!(row.kind, OpKind::ArchiveEdit);
        assert_eq!(row.archive_subkind, Some(ArchiveSubkind::Edit));
        assert_eq!(row.execution_status, status);
        assert_eq!(row.initiator, initiator);
        assert_eq!(
            row.not_rollbackable_reason,
            Some(NotRollbackableReason::ZipEditUnsupported)
        );
        id
    }

    async fn waiting_delete(&self) -> (String, OperationId) {
        use cmdr_operation_log::store::{open_read_connection, read_operation};
        let preview = uuid::Uuid::new_v4().to_string();
        crate::scan_bridge_tests::register_in_flight(&self.engine, &preview);
        let id = self
            .delete(
                crate::types::WriteOperationConfig {
                    preview_id: Some(preview.clone()),
                    ..Default::default()
                },
                Initiator::Agent,
            )
            .await;
        let op = OperationId::from_wire(&id);
        // Registration alone also covers queued work. On this single-thread
        // runtime the deferred task yields back to us at the pending preview.
        let conn = open_read_connection(self.log.db()).expect("read conn");
        wait_until_async(Duration::from_secs(5), "the admitted delete to open its row", || {
            self.log.writer().flush_blocking().expect("flush journal");
            read_operation(&conn, &OperationId::from_wire(&id))
                .expect("read")
                .is_some_and(|row| row.execution_status == ExecutionStatus::Running)
        })
        .await;
        assert!(self.engine.manager().is_in_scan_wait(&op));
        assert_eq!(
            self.engine.stores().previews().claimed_operation(&preview),
            Some(op.clone())
        );
        (preview, op)
    }
}

#[tokio::test]
async fn a_delete_in_a_zip_is_journaled_as_an_edit() {
    let edit = EditHistory::new();
    let id = edit.delete(Default::default(), Initiator::Agent).await;
    assert_eq!(edit.assert_edit(ExecutionStatus::Done, Initiator::Agent).await, id);
    assert!(read_entry(&edit.path, "old.txt").is_none());
}

#[tokio::test]
async fn a_rename_in_a_zip_is_journaled_as_an_edit() {
    let edit = EditHistory::new();
    let credited = cmdr_operation_log::new_operation_id();
    edit.engine
        .rename_managed_as(
            credited.clone(),
            crate::testing::app_path_of(&edit.path.join("old.txt")),
            crate::testing::rename_target(&crate::testing::app_path_of(&edit.path.join("new.txt"))),
            false,
            root_volume_id(),
            Initiator::Agent,
        )
        .await
        .expect("start rename");
    assert_eq!(
        edit.assert_edit(ExecutionStatus::Done, Initiator::Agent).await,
        credited.as_str()
    );
    assert_eq!(read_entry(&edit.path, "new.txt").as_deref(), Some(b"old".as_slice()));
}

/// "Renaming old.txt in a.zip", "Creating folder docs in a.zip": the queue row's words. On this
/// single-thread runtime the edit only starts once the test waits, so its row is still there.
#[tokio::test]
async fn a_rename_and_a_create_in_a_zip_name_the_entry_and_the_zip() {
    for expected in [
        WriteOperationType::Rename,
        WriteOperationType::CreateFolder,
        WriteOperationType::CreateFile,
    ] {
        let edit = EditHistory::new();
        let zip = crate::testing::app_path_of(&edit.path);
        let at = |name: &str| crate::testing::app_path_of(&edit.path.join(name));
        let (engine, user) = (&edit.engine, Initiator::User);
        match expected {
            WriteOperationType::Rename => engine
                .rename_managed(
                    at("old.txt"),
                    crate::testing::rename_target(&at("new.txt")),
                    false,
                    root_volume_id(),
                    user,
                )
                .await
                .expect("start rename"),
            WriteOperationType::CreateFolder => drop(
                engine
                    .create_directory_managed(None, zip.clone(), "made".into(), user)
                    .await
                    .expect("start mkdir"),
            ),
            _ => drop(
                engine
                    .create_file_managed(None, zip.clone(), "made".into(), user)
                    .await
                    .expect("start mkfile"),
            ),
        }

        let rows = engine.list_operations();
        let items = rows[0].items.clone().expect("a row with items");
        let name = if expected == WriteOperationType::Rename {
            "old.txt"
        } else {
            "made"
        };
        assert_eq!(items.zip_edit, Some(expected));
        assert_eq!(items.names, [name]);
        let zip = crate::summary::local_location(&edit.path);
        assert_eq!((items.from, items.to), (Some(zip), None));
        edit.settled(1).await;
    }
}

#[tokio::test]
async fn a_same_name_rename_in_a_zip_leaves_no_journal_row() {
    let edit = EditHistory::new();
    let old = crate::testing::app_path_of(&edit.path.join("old.txt"));
    edit.engine
        .rename_managed(
            old.clone(),
            crate::testing::rename_target(&old),
            false,
            root_volume_id(),
            Initiator::Agent,
        )
        .await
        .expect("start rename");
    edit.settled(0).await;
    assert_eq!(edit.events.complete.lock_ignore_poison().len(), 1);
    assert!(edit.engine.own_writes().announced_under(edit.dir.path()).is_empty());
}

#[tokio::test]
async fn a_new_file_and_folder_in_a_zip_are_journaled() {
    for folder in [false, true] {
        let edit = EditHistory::new();
        let parent = crate::testing::app_path_of(&edit.path);
        let id = if folder {
            edit.engine
                .create_directory_managed(None, parent, "newdir".into(), Initiator::Agent)
                .await
        } else {
            edit.engine
                .create_file_managed(None, parent, "new.txt".into(), Initiator::Agent)
                .await
        }
        .expect("start create");
        assert_eq!(edit.assert_edit(ExecutionStatus::Done, Initiator::Agent).await, id);
        assert!(read_entry(&edit.path, if folder { "newdir/" } else { "new.txt" }).is_some());
    }
}

#[tokio::test]
async fn a_failing_edit_in_a_zip_is_journaled_as_failed() {
    // A packed delete can fail before it learns whether any originals may go.
    for packed_by in [None, Some("test-missing-compress".into())] {
        let edit = EditHistory::new();
        std::fs::remove_file(&edit.path).expect("remove zip before the mutator opens it");
        let config = crate::types::WriteOperationConfig {
            packed_by,
            ..Default::default()
        };
        let id = edit.delete(config, Initiator::Agent).await;
        assert_eq!(edit.assert_edit(ExecutionStatus::Failed, Initiator::Agent).await, id);
        assert_eq!(edit.events.errors.lock_ignore_poison().len(), 1);
    }
}

#[tokio::test]
async fn keeping_unconfirmed_originals_completes_without_a_journal_row() {
    let edit = EditHistory::new();
    // With no record of this compress the mutator stops, but the driver
    // completes with the originals kept.
    let config = crate::types::WriteOperationConfig {
        packed_by: Some("test-missing-compress".into()),
        ..Default::default()
    };
    let id = edit.delete(config, Initiator::User).await;
    assert_eq!(edit.settled(0).await, id);
    assert!(
        edit.events.complete.lock_ignore_poison()[0]
            .appeared_during_move
            .is_some()
    );
    assert!(read_entry(&edit.path, "old.txt").is_some());
}

#[tokio::test]
async fn a_canceled_while_waiting_edit_in_a_zip_is_journaled_as_canceled() {
    let edit = EditHistory::new();
    let (_, op) = edit.waiting_delete().await;
    edit.engine.cancel_operation(&op);
    assert_eq!(
        edit.assert_edit(ExecutionStatus::Canceled, Initiator::Agent).await,
        op.as_str()
    );
    assert_eq!(edit.events.cancelled.lock_ignore_poison().len(), 1);
    assert!(read_entry(&edit.path, "old.txt").is_some());
}

#[tokio::test]
async fn a_preview_error_in_a_zip_is_journaled_as_failed() {
    let edit = EditHistory::new();
    let (preview, op) = edit.waiting_delete().await;
    edit.engine.stores().previews().settle_preview(
        &preview,
        crate::scan_cache::ScanOutcome::Error(WriteOperationError::IoError {
            path: "old.txt".into(),
            message: "test scan fault".into(),
        }),
        None,
    );
    assert_eq!(
        edit.assert_edit(ExecutionStatus::Failed, Initiator::Agent).await,
        op.as_str()
    );
    assert_eq!(edit.events.errors.lock_ignore_poison().len(), 1);
    assert!(read_entry(&edit.path, "old.txt").is_some());
}

#[tokio::test]
async fn an_empty_changeset_in_a_zip_leaves_no_journal_row() {
    let edit = EditHistory::new();
    let request = ArchiveEditRequest {
        archive_path: crate::testing::app_path_of(&edit.path),
        parent_volume_id: root_volume_id(),
        changeset: Changeset::default(),
        summary: OperationSummaryText::default(),
        preview_id: None,
        packed_by: None,
        initiator: Initiator::User,
    };
    let start = edit
        .engine
        .archive_edit_start(edit.events.clone(), request, 0)
        .await
        .expect("start");
    assert_eq!(edit.settled(0).await, start.operation_id);
    assert_eq!(edit.events.complete.lock_ignore_poison().len(), 1);
    assert!(edit.engine.own_writes().announced_under(edit.dir.path()).is_empty());
}

/// The one journal row of an engine that ran one in-zip edit to its end.
fn only_row(log: &TestOperationLog) -> cmdr_operation_log::store::OperationRow {
    log.writer().flush_blocking().expect("flush journal");
    let conn = cmdr_operation_log::store::open_read_connection(log.db()).expect("read conn");
    let ids: Vec<String> = conn
        .prepare("SELECT op_id FROM operations")
        .expect("prepare")
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("read ids");
    assert_eq!(ids.len(), 1, "one edit, one row: {ids:?}");
    cmdr_operation_log::store::read_operation(&conn, &OperationId::from_wire(&ids[0]))
        .expect("read")
        .expect("the row")
}

/// Only the letters' case, or only the accents' form, changes: another entry name, since a zip
/// compares names byte by byte, whatever the disk under it does. So it goes through and is recorded.
#[tokio::test]
async fn a_rename_of_only_capitals_or_accent_form_in_a_zip_goes_through() {
    for (from, to) in [
        ("notes.txt", "Notes.TXT"),
        ("caf\u{e9}.txt", "cafe\u{301}.txt"),
        ("cafe\u{301}.txt", "caf\u{e9}.txt"),
    ] {
        let edit = EditHistory::new();
        write_multi_zip(&edit.path, &[("keep.txt", b"keep"), (from, b"mine")]);
        edit.engine
            .rename_managed(
                crate::testing::app_path_of(&edit.path.join(from)),
                crate::RenameTarget::edited_name(to),
                false,
                root_volume_id(),
                Initiator::User,
            )
            .await
            .expect("start rename");
        edit.assert_edit(ExecutionStatus::Done, Initiator::User).await;
        assert_eq!(
            read_entry(&edit.path, to).as_deref(),
            Some(b"mine".as_slice()),
            "{to:?}"
        );
        assert!(read_entry(&edit.path, from).is_none(), "{from:?} is still there");
    }
}

/// Canceled with the rewrite under way, by a plain Cancel and by a Rollback: the zip keeps
/// everything, and the row says it was canceled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_canceled_while_it_writes_is_journaled_as_canceled() {
    for rollback in [false, true] {
        let edit = EditHistory::new();
        let gate = PhaseGateSink::new(WriteOperationPhase::Copying);
        let started = edit
            .engine
            .route_archive_delete(
                gate.clone(),
                &[crate::testing::app_path_of(&edit.path.join("old.txt"))],
                &root_volume_id(),
                0,
                None,
                None,
                Initiator::Agent,
            )
            .await
            .expect("start delete");
        wait_until_async(Duration::from_secs(5), "the rewrite to begin", || gate.entered()).await;
        edit.engine
            .cancel_write_operation(&OperationId::from_wire(&started.operation_id), rollback);
        gate.release();
        wait_until_async(Duration::from_secs(5), "the edit to settle", || {
            !gate.inner.settled.lock_ignore_poison().is_empty()
        })
        .await;
        assert_eq!(gate.inner.cancelled.lock_ignore_poison().len(), 1);
        let row = only_row(&edit.log);
        assert_eq!(row.op_id, started.operation_id);
        assert_eq!(row.execution_status, ExecutionStatus::Canceled);
        assert_eq!(row.rollback_state, RollbackState::NotRollbackable);
        assert!(row.ended_at.is_some());
        assert_eq!(read_entry(&edit.path, "old.txt").as_deref(), Some(b"old".as_slice()));
    }
}

/// Canceled before its turn came, an edit did nothing, so like every other operation it leaves
/// no row. The one ahead of it keeps its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_canceled_in_the_queue_leaves_no_journal_row() {
    let edit = EditHistory::new();
    let gate = PhaseGateSink::new(WriteOperationPhase::Copying);
    let delete = |events: Arc<dyn OperationEventSink>, name: &str| {
        let picked = [crate::testing::app_path_of(&edit.path.join(name))];
        let engine = &edit.engine;
        async move {
            let started =
                engine.route_archive_delete(events, &picked, root_volume_id_ref(), 0, None, None, Initiator::User);
            OperationId::from_wire(started.await.expect("start delete").operation_id)
        }
    };
    let ahead = delete(gate.clone(), "old.txt").await;
    wait_until_async(Duration::from_secs(5), "the first edit to write", || gate.entered()).await;
    let queued = delete(edit.events.clone(), "keep.txt").await;
    edit.engine.cancel_operation(&queued);
    gate.release();
    wait_until_async(Duration::from_secs(5), "the first edit to settle", || {
        !gate.inner.settled.lock_ignore_poison().is_empty()
    })
    .await;
    let row = only_row(&edit.log);
    assert_eq!(row.op_id, ahead.as_str());
    assert_eq!(row.execution_status, ExecutionStatus::Done);
    assert!(read_entry(&edit.path, "keep.txt").is_some());
}

/// The edit was made in the pulled copy, and the server refused the upload: nothing changed, and
/// the row says it didn't finish.
#[tokio::test]
async fn a_remote_edit_whose_upload_is_refused_is_journaled_as_failed() {
    use crate::transfer::volume::{FaultyOp, FaultyVolume};
    let log = TestOperationLog::new("remote-zip-edit");
    let engine = TestOperations::journaling_into(&log);
    let archive_path = PathBuf::from("/device/bundle.zip");
    let (id, parent) = remote_zip(&archive_path, &[("keep.txt", b"keep"), ("old.txt", b"old")]).await;
    let refusal = cmdr_fs::volume::VolumeError::NotSupported;
    let faulty = FaultyVolume::wrapping(parent.clone())
        .failing_call(FaultyOp::WriteFromStream, 1, refusal)
        .arc();
    engine
        .volumes()
        .register(&test_volume_id(&id), faulty.clone() as Arc<dyn Volume>);

    let events = Arc::new(CollectorEventSink::new());
    engine
        .route_archive_delete(
            events.clone(),
            &[cmdr_fs::app_path!("/device/bundle.zip/old.txt").to_owned()],
            &test_volume_id(&id),
            0,
            None,
            None,
            Initiator::User,
        )
        .await
        .expect("start delete");
    wait_until_async(Duration::from_secs(5), "the edit to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(faulty.fault_fired(FaultyOp::WriteFromStream));
    assert_eq!(events.errors.lock_ignore_poison().len(), 1);
    let row = only_row(&log);
    assert_eq!(row.execution_status, ExecutionStatus::Failed);
    assert_eq!(row.dest_volume_id.as_ref(), Some(&test_volume_id(&id)));
    assert!(
        read_remote_entry(parent.as_ref(), &archive_path, "old.txt")
            .await
            .is_some()
    );
}
