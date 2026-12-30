//! What a job left behind: on record with its ending, there after a restart, gone with its operation,
//! and never read as done by a version that doesn't know the status.

use std::path::{Path, PathBuf};

use cmdr_fs::testing::test_volume_id;

use super::*;
use crate::OperationLog;
use crate::store::{MIGRATIONS, open_read_connection, open_write_connection, operation_log_db_path, run_migrations};
use crate::types::{ExecutionStatus, Initiator, OpKind, RollbackState, test_op_id};
use crate::writer::{FinalizeOperation, OpenOperation, PruneRequest};

struct Rig {
    log: OperationLog,
    path: PathBuf,
    _dir: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = operation_log_db_path(dir.path());
        let log = OperationLog::detached();
        log.open(&path, &|_| None).expect("open");
        Rig { log, path, _dir: dir }
    }

    fn run_a_copy(&self, name: &str, status: ExecutionStatus, not_transferred: Option<LoggedNotTransferred>) {
        let writer = self.log.writer().expect("open");
        writer
            .open_operation(OpenOperation {
                op_id: test_op_id(name),
                kind: OpKind::Copy,
                archive_subkind: None,
                initiator: Initiator::User,
                source_volume_id: Some(test_volume_id("root")),
                dest_volume_id: Some(test_volume_id("root")),
                item_count: 4,
                started_at: 1,
                rolls_back_op_id: None,
                execution_status: ExecutionStatus::Running,
            })
            .expect("recorded");
        writer
            .finalize_operation(FinalizeOperation {
                op_id: test_op_id(name),
                execution_status: status,
                rollback_state: RollbackState::Rollbackable,
                not_rollbackable_reason: None,
                archive_subkind: None,
                ended_at: 2,
                item_count: None,
                items_done: 1,
                items_skipped: None,
                bytes_total: 0,
                dev_summary: None,
                search_coverage: crate::types::SearchCoverage::Full,
                search_coverage_reason: None,
                not_transferred,
            })
            .expect("ended");
        writer.flush_blocking().expect("on disk");
    }

    fn list_of(&self, name: &str) -> Option<LoggedNotTransferred> {
        let conn = open_read_connection(&self.path).expect("read");
        read_not_transferred(&conn, &test_op_id(name)).expect("read")
    }
}

/// Three files (one of them on its own, two in a folder) and one nobody can tell about.
fn three_files_and_a_doubt() -> LoggedNotTransferred {
    LoggedNotTransferred {
        files: 3,
        items: vec![
            LoggedNotTransferredItem {
                path: "/src/locked.txt".to_string(),
                is_folder: false,
                files: 1,
                holds_uncounted: false,
                reason: NotTransferredReason::Locked,
                original_stands: true,
            },
            LoggedNotTransferredItem {
                path: "/src/closed".to_string(),
                is_folder: true,
                files: 2,
                holds_uncounted: true,
                reason: NotTransferredReason::PermissionDenied,
                original_stands: false,
            },
        ],
        not_sure: vec![LoggedNotSureItem {
            path: "/src/maybe.txt".to_string(),
            is_folder: false,
            place: "/dst/maybe.txt".to_string(),
        }],
    }
}

/// What a version before this status can read: its ladder ends at v12, or at an edit's 13.
fn opens_in_an_older_version(path: &Path) -> Result<(), OperationLogStoreError> {
    let conn = cmdr_fs::sqlite_util::open(path).expect("opens");
    run_migrations(&conn, &MIGRATIONS[..12])
}

#[test]
fn a_partly_done_job_keeps_its_list_across_a_restart() {
    let rig = Rig::new();
    rig.run_a_copy("copied", ExecutionStatus::PartlyDone, Some(three_files_and_a_doubt()));
    let Rig { log, path, _dir } = rig;
    drop(log);

    let log = OperationLog::detached();
    log.open(&path, &|_| None).expect("the next launch opens it");
    let conn = open_read_connection(&path).expect("read");
    let detail = crate::query::get_operation(&conn, &test_op_id("copied"), 10, 0)
        .expect("read")
        .expect("there");
    assert_eq!(detail.operation.execution_status, ExecutionStatus::PartlyDone);
    assert_eq!(detail.not_transferred, Some(three_files_and_a_doubt()));
}

#[test]
fn a_job_that_left_nothing_behind_has_no_list() {
    let rig = Rig::new();
    rig.run_a_copy("copied", ExecutionStatus::Done, None);
    assert_eq!(rig.list_of("copied"), None);
    assert_eq!(rig.list_of("never-ran"), None);
}

/// ❗ An older version never reads such a job as done, and nobody who has none loses their history by
/// going back.
#[test]
fn an_older_version_opens_the_log_until_it_holds_a_partly_done_job() {
    let rig = Rig::new();
    rig.run_a_copy("copied", ExecutionStatus::Done, None);
    rig.run_a_copy("stopped", ExecutionStatus::Failed, Some(three_files_and_a_doubt()));
    assert_eq!(rig.list_of("stopped"), Some(three_files_and_a_doubt()));
    opens_in_an_older_version(&rig.path).expect("it knows both of these endings");

    rig.run_a_copy("partly", ExecutionStatus::PartlyDone, Some(three_files_and_a_doubt()));
    let refused = opens_in_an_older_version(&rig.path).expect_err("it holds an ending it can't read");
    assert!(
        matches!(
            refused,
            OperationLogStoreError::SchemaDowngrade {
                found: 14,
                expected: 12
            }
        ),
        "{refused:?}"
    );
}

/// The retention's delete, and an older version's, which never heard of the table.
#[test]
fn a_list_goes_with_its_operation() {
    let rig = Rig::new();
    rig.run_a_copy("copied", ExecutionStatus::PartlyDone, Some(three_files_and_a_doubt()));
    let writer = rig.log.writer().expect("open");
    writer
        .prune(PruneRequest {
            max_age_secs: Some(5),
            max_size_bytes: None,
            now_secs: 10_000,
            vacuum: false,
        })
        .expect("pruned");
    writer.flush_blocking().expect("on disk");

    let conn = open_read_connection(&rig.path).expect("read");
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM operation_not_transferred", [], |row| row.get(0))
        .expect("count");
    assert_eq!(left, 0);
}

#[test]
fn a_reason_only_a_newer_version_knows_still_says_that_the_item_stayed() {
    let rig = Rig::new();
    rig.run_a_copy("copied", ExecutionStatus::PartlyDone, Some(three_files_and_a_doubt()));
    open_write_connection(&rig.path)
        .expect("write")
        .execute(
            "UPDATE operation_not_transferred SET reason = 'eaten_by_a_newer_version' WHERE seq = 0",
            [],
        )
        .expect("a newer version's reason");
    let list = rig.list_of("copied").expect("there");
    assert_eq!(list.items[0].reason, NotTransferredReason::Other);
    assert_eq!(list.items.len(), 2);
}
