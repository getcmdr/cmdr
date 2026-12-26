//! What a finished archive edit or compress says of each item (#2528): the ones it left out count
//! among the ones it went through, each with its reason, and the history's header counts the same.

use cmdr_fs::testing::{skip_without_symlinks, symlink};
use cmdr_local::LocalVolume;
use cmdr_operation_log::store::{OperationRow, open_read_connection, read_operation};
use cmdr_operation_log::types::{Initiator, OperationId, SkipReason};

use super::test_support::*;
use crate::types::{LeftOutOfArchive, LeftOutReason};

struct Rig {
    log: TestOperationLog,
    engine: TestOperations,
    tmp: tempfile::TempDir,
}

impl Rig {
    /// A folder `src/d` holding `a.txt`, `new.txt`, and a link.
    fn new(label: &str) -> Self {
        let log = TestOperationLog::new(label);
        let engine = TestOperations::journaling_into(&log);
        let tmp = tempfile::tempdir().expect("tempdir");
        let folder = tmp.path().join("src/d");
        std::fs::create_dir_all(&folder).expect("mkdir");
        std::fs::write(folder.join("a.txt"), b"NEW").expect("write");
        std::fs::write(folder.join("new.txt"), b"fresh").expect("write");
        symlink("a.txt", folder.join("link")).expect("a link");
        Self { log, engine, tmp }
    }

    fn source(&self) -> Arc<dyn Volume> {
        let root = self.tmp.path().join("src");
        Arc::new(LocalVolume::local_folder(
            "src",
            root,
            crate::host::testing::pane_order_host(),
        ))
    }

    async fn completed(&self, events: &CollectorEventSink) -> WriteCompleteEvent {
        wait_until_async(Duration::from_secs(5), "the operation to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        let errors = events.errors.lock_ignore_poison();
        assert!(errors.is_empty(), "{errors:?}");
        events.complete.lock_ignore_poison()[0].clone()
    }

    fn row(&self, operation: &str) -> OperationRow {
        self.log.writer().flush_blocking().expect("the journal flushes");
        let conn = open_read_connection(self.log.db()).expect("read conn");
        read_operation(&conn, &OperationId::from_wire(operation))
            .expect("read")
            .expect("a row")
    }
}

#[tokio::test]
async fn a_copy_into_a_zip_counts_what_it_left_out_and_says_why() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("copy-into-endings");
    let archive = rig.tmp.path().join("a.zip");
    write_multi_zip(&archive, &[("d/a.txt", b"OLD")]);
    let events = Arc::new(CollectorEventSink::new());

    let started = rig
        .engine
        .route_archive_copy_into(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            rig.source(),
            vec![rig.tmp.path().join("src/d")],
            archive,
            unique_lane_id(),
            ConflictResolution::Skip,
            0,
            false,
            None,
            None,
        )
        .await
        .expect("it starts");
    let complete = rig.completed(&events).await;

    // `new.txt` landed, `a.txt` was there already, and a zip Cmdr writes holds no links.
    assert_eq!((complete.files_processed, complete.files_skipped), (3, 2));
    let reasons: Vec<_> = complete.skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
    assert_eq!(reasons, [(SkipReason::LinkNotHeld, 1)], "a clash has none");
    let row = rig.row(&started.operation_id);
    assert_eq!(
        (row.item_count, row.items_done),
        (1, 1),
        "what landed, as the message says"
    );
}

#[tokio::test]
async fn a_compress_counts_what_it_left_out_and_leaves_the_why_to_its_own_field() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("compress-endings");
    let events = Arc::new(CollectorEventSink::new());

    let started = rig
        .engine
        .compress_start(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            rig.source(),
            vec![rig.tmp.path().join("src/d")],
            rig.tmp.path().join("new.zip"),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            None,
            None,
            Initiator::User,
        )
        .await
        .expect("it starts");
    let complete = rig.completed(&events).await;

    // The folder and its two files are packed, and the link isn't.
    assert_eq!((complete.files_processed, complete.files_skipped), (4, 1));
    assert_eq!(
        complete.left_out,
        Some(LeftOutOfArchive {
            item_count: 1,
            names: vec!["link".into()],
            reason: LeftOutReason::Links,
        })
    );
    assert!(complete.skip_reasons.is_empty(), "`left_out` says it");
    let row = rig.row(&started.operation_id);
    assert_eq!((row.item_count, row.items_done), (3, 3), "what it packed");
}
