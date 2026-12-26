//! What a move out of a zip that stopped or failed says it moved: only what left the zip, ❌ never what had
//! landed and still stands in it. A child of `move_out_tests.rs`, whose volumes it uses.

use super::*;

/// Cancels once a source is out of the zip.
struct CancelsAfterOne {
    inner: Arc<CollectorEventSink>,
    engine: crate::Operations,
}

impl crate::event_sinks::SinkDecorator for CancelsAfterOne {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        if event.outcome == crate::types::SourceItemOutcome::Done {
            self.engine
                .cancel_write_operation(&OperationId::from_wire(event.operation_id.as_str()), false);
        }
        self.inner.emit_source_item_done(event);
    }
}

/// A canceled move out takes nothing out of the zip, so its message and its history both say no file moved,
/// and the message says that what it had put at the destination is in the zip too.
#[tokio::test]
async fn move_out_canceled_partway_counts_no_file_as_moved() {
    let log = TestOperationLog::new("move-out-canceled");
    let engine = TestOperations::journaling_into(&log);
    let tmp = tempfile::tempdir().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("clash.txt", b"new"), ("one.txt", b"1"), ("two.txt", b"2")]);
    let dest_dir = tmp.path().join("out");
    std::fs::create_dir_all(&dest_dir).expect("mkdir dest");
    std::fs::write(dest_dir.join("clash.txt"), b"old").expect("a clash");
    let events = Arc::new(CollectorEventSink::new());
    let sink = CancelsAfterOne {
        inner: Arc::clone(&events),
        engine: crate::Operations::clone(&engine),
    };

    let started = engine
        .route_archive_move_out(
            Arc::new(sink),
            root_volume_id(),
            archive_source_volume(&archive),
            crate::testing::app_paths_of(["clash.txt", "one.txt", "two.txt"].map(|name| archive.join(name))),
            test_volume_id("dest"),
            Arc::new(cmdr_local::LocalPosixVolume::local_folder(
                "dest",
                dest_dir.clone(),
                crate::host::testing::pane_order_host(),
            )),
            crate::testing::app_path_of(&dest_dir),
            crate::VolumeCopyConfig {
                conflict_resolution: ConflictResolution::Skip,
                ..move_out_config()
            },
            cmdr_operation_log::types::Initiator::User,
        )
        .await
        .expect("start move-out");
    wait_until_async(Duration::from_secs(5), "the move to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;

    let out = ["one.txt", "two.txt"].map(|name| dest_dir.join(name).exists());
    let out = out.into_iter().filter(|there| *there).count();
    assert!(out > 0, "the first one is out");
    let canceled = events.cancelled.lock_ignore_poison()[0].clone();
    assert_eq!(canceled.files_processed, 0, "nothing left the zip");
    assert!(read_entry(&archive, "one.txt").is_some(), "the zip keeps everything");
    assert_eq!(
        canceled.rollback.originals_still_in_place.map(|kept| kept.count),
        Some(3),
        "so the message has to say that what is out is in the zip too"
    );
    let conn = cmdr_operation_log::store::open_read_connection(log.db()).expect("read conn");
    let row = cmdr_operation_log::store::read_operation(&conn, &OperationId::from_wire(&started.operation_id))
        .expect("read op");
    assert_eq!(row.expect("a row").items_done, 0, "and so does the history");
}

/// A move out that fails partway through a folder leaves that folder in the zip, whatever of it had
/// landed. The history (and so an agent's `filesDone`) counts what left the zip, as the cancel does.
#[tokio::test]
async fn move_out_failing_inside_a_folder_counts_only_what_left_the_zip() {
    use cmdr_fs::volume::InMemoryVolume;

    for (picked, left_the_zip) in [(vec!["d"], 0), (vec!["c", "d"], 1)] {
        let log = TestOperationLog::new("move-out-failed");
        let engine = TestOperations::journaling_into(&log);
        let tmp = tempfile::tempdir().expect("tempdir");
        let archive = tmp.path().join("a.zip");
        write_multi_zip(
            &archive,
            &[("c/fine.txt", b"A"), ("d/one.txt", b"1"), ("d/two.txt", b"2")],
        );
        let inner = Arc::new(
            InMemoryVolume::new("dest")
                .with_lane_key(unique_lane_id())
                .with_space_info(1 << 30, 1 << 30),
        );
        inner.create_directory(app_path!("/out")).await.expect("seed dest dir");
        let dest_volume: Arc<dyn Volume> = Arc::new(FailOnNameVolume {
            inner: Arc::clone(&inner),
            fail_name: "two.txt".to_string(),
        });
        let events = Arc::new(CollectorEventSink::new());
        let started = engine
            .route_archive_move_out(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                root_volume_id(),
                archive_source_volume(&archive),
                crate::testing::app_paths_of(picked.iter().map(|name| archive.join(name))),
                test_volume_id("dest"),
                dest_volume,
                crate::testing::app_path_buf("/out"),
                move_out_config(),
                cmdr_operation_log::types::Initiator::User,
            )
            .await
            .expect("start move-out");
        let row = journaled_move_out_row(&log, &started.operation_id)
            .await
            .expect("a row");

        assert!(
            inner.exists(app_path!("/out/d/one.txt")).await,
            "{picked:?}: part of it landed"
        );
        assert!(
            read_entry(&archive, "d/one.txt").is_some(),
            "{picked:?}: and is in the zip too"
        );
        assert_eq!(
            read_entry(&archive, "c/fine.txt").is_none(),
            left_the_zip == 1,
            "{picked:?}: {:?}",
            events.errors.lock_ignore_poison()
        );
        assert_eq!(row.items_done, left_the_zip, "{picked:?}");
    }
}
