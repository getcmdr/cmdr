//! An editing session's one entry: made whole by the first landed save, brought up to date by the
//! later ones, and never claiming an undo it can't do.

use std::path::PathBuf;

use cmdr_fs::testing::test_volume_id;

use super::*;
use crate::OperationLog;
use crate::store::{
    MIGRATIONS, OperationItemRow, OperationRow, open_read_connection, operation_log_db_path, read_operation,
    read_rollback_rows_page, run_migrations,
};
use crate::tree::summary::{aggregate_op, read_op_tree_context};
use crate::types::{SkipReason, test_op_id};
use crate::writer::ItemOutcomeUpdate;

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

    fn writer(&self) -> OperationLogWriter {
        self.log.writer().expect("open")
    }

    fn entry(&self) -> Option<OperationRow> {
        let conn = open_read_connection(&self.path).expect("read");
        read_operation(&conn, &test_op_id("edit")).expect("read")
    }

    fn rows(&self) -> Vec<OperationItemRow> {
        let conn = open_read_connection(&self.path).expect("read");
        conn.query_row("SELECT COUNT(*) FROM operation_items", [], |row| row.get::<_, i64>(0))
            .map(|count| assert_eq!(count, 1, "a session has one row, however many saves"))
            .expect("count");
        read_rollback_rows_page(&conn, &test_op_id("edit"), i64::MAX, 10).expect("rows")
    }

    /// The kept tree summary says what counting the rows afresh would.
    fn assert_the_summary_is_exact(&self) {
        let conn = open_read_connection(&self.path).expect("read");
        let context = read_op_tree_context(&conn, &test_op_id("edit"))
            .expect("read")
            .expect("there");
        assert!(context.built, "the summary was given up");
        let bytes: i64 = conn
            .query_row(
                "SELECT MAX(bytes) FROM operation_tree_dirs WHERE op_id = 'edit'",
                [],
                |row| row.get(0),
            )
            .expect("summary");
        let fresh = aggregate_op(&conn, &test_op_id("edit")).expect("aggregate");
        assert_eq!(Some(bytes), fresh.iter().map(|row| row.totals.bytes).max());
    }
}

fn save(size: i64, at: i64) -> EditSave {
    EditSave {
        op_id: test_op_id("edit"),
        initiator: Initiator::User,
        volume_id: test_volume_id("server"),
        dir: "/etc".to_string(),
        name: "site.conf".to_string(),
        size: Some(size),
        mtime: Some(at),
        saved_at: at,
        original: EditOriginal::Kept,
        puts_original_back: false,
    }
}

#[test]
fn the_first_save_makes_an_ended_undoable_entry() {
    let rig = Rig::new();
    assert_eq!(rig.log.record_edit_save(save(10, 100)), EditRecorded::Created);

    let entry = rig.entry().expect("there");
    assert_eq!(entry.kind, OpKind::Edit);
    assert_eq!(entry.execution_status, ExecutionStatus::Done);
    assert_eq!(entry.rollback_state, RollbackState::Rollbackable);
    assert_eq!(entry.not_rollbackable_reason, None);
    assert_eq!((entry.started_at, entry.ended_at), (100, Some(100)));
    assert_eq!((entry.item_count, entry.items_done), (1, 1));
    assert_eq!(entry.edited_file.as_deref(), Some("site.conf"), "so a list can name it");
    assert_eq!(entry.edited_in.as_deref(), Some("/etc"), "and say which one it is");
    let rows = rig.rows();
    assert_eq!((rows[0].size, rows[0].mtime), (Some(10), Some(100)));
    rig.assert_the_summary_is_exact();
}

#[test]
fn a_later_save_brings_the_one_entry_up_to_date() {
    let rig = Rig::new();
    rig.log.record_edit_save(save(10, 100));
    assert_eq!(rig.log.record_edit_save(save(25, 160)), EditRecorded::Refreshed);

    let entry = rig.entry().expect("there");
    assert_eq!((entry.started_at, entry.ended_at), (100, Some(160)));
    assert_eq!(entry.bytes_total, 25);
    assert_eq!(entry.rollback_state, RollbackState::Rollbackable);
    let rows = rig.rows();
    assert_eq!((rows[0].size, rows[0].mtime), (Some(25), Some(160)));
    rig.assert_the_summary_is_exact();
}

/// The next launch ends every operation a crash left running. An edit is never one of them.
#[test]
fn a_relaunch_finds_the_entry_as_the_last_save_left_it() {
    let rig = Rig::new();
    rig.log.record_edit_save(save(10, 100));
    rig.log.record_edit_save(save(25, 160));
    rig.writer().shutdown();

    let relaunched = OperationLog::detached();
    relaunched.open(&rig.path, &|_| None).expect("open");

    let entry = rig.entry().expect("there");
    assert_eq!(entry.execution_status, ExecutionStatus::Done);
    assert_eq!(entry.rollback_state, RollbackState::Rollbackable);
    assert_eq!(entry.ended_at, Some(160));
    // The session goes on in the new launch, under its old id.
    assert_eq!(relaunched.record_edit_save(save(30, 200)), EditRecorded::Refreshed);
    assert_eq!(rig.rows()[0].size, Some(30));
}

/// A save that can't be written whole writes nothing.
#[test]
fn an_entry_that_fails_halfway_leaves_nothing() {
    let rig = Rig::new();
    let conn = crate::store::open_write_connection(&rig.path).expect("open");
    conn.execute_batch(
        "CREATE TRIGGER refuse BEFORE INSERT ON operation_items BEGIN SELECT RAISE(ABORT, 'full'); END;",
    )
    .expect("trigger");
    assert_eq!(rig.log.record_edit_save(save(10, 100)), EditRecorded::NotRecorded);
    assert!(
        rig.entry().is_none(),
        "a header with no row would claim an edit nobody can undo"
    );
}

#[test]
fn with_recording_off_no_entry_appears_and_one_that_is_there_stays_true() {
    let rig = Rig::new();
    rig.log.set_recording(false);
    assert_eq!(rig.log.record_edit_save(save(10, 100)), EditRecorded::NotRecorded);
    assert!(rig.entry().is_none());

    rig.log.set_recording(true);
    assert_eq!(rig.log.record_edit_save(save(10, 100)), EditRecorded::Created);
    rig.log.set_recording(false);
    assert_eq!(rig.log.record_edit_save(save(25, 160)), EditRecorded::Refreshed);
    assert_eq!(rig.rows()[0].size, Some(25), "its undo compares the file with this");
}

#[test]
fn an_edit_with_nothing_kept_says_why_it_cant_be_undone() {
    for (original, reason) in [
        (EditOriginal::TooBig, NotRollbackableReason::OriginalTooBig),
        (EditOriginal::Off, NotRollbackableReason::OriginalsOff),
        (EditOriginal::NoLongerKept, NotRollbackableReason::OriginalNoLongerKept),
    ] {
        let rig = Rig::new();
        rig.log.record_edit_save(EditSave {
            original,
            ..save(10, 100)
        });
        rig.log.record_edit_save(EditSave {
            original,
            ..save(12, 110)
        });
        let entry = rig.entry().expect("there");
        assert_eq!(entry.rollback_state, RollbackState::NotRollbackable, "{original:?}");
        assert_eq!(entry.not_rollbackable_reason, Some(reason), "{original:?}");
    }
}

#[test]
fn an_expired_original_ends_the_offer_to_undo() {
    let rig = Rig::new();
    assert!(
        !rig.log.note_edit_original_gone(&test_op_id("edit")),
        "nothing there yet"
    );
    rig.log.record_edit_save(save(10, 100));
    assert!(rig.log.note_edit_original_gone(&test_op_id("edit")));
    assert!(!rig.log.note_edit_original_gone(&test_op_id("edit")), "said already");

    let entry = rig.entry().expect("there");
    assert_eq!(entry.rollback_state, RollbackState::NotRollbackable);
    assert_eq!(
        entry.not_rollbackable_reason,
        Some(NotRollbackableReason::OriginalNoLongerKept)
    );
    // A save after that doesn't bring the original back.
    rig.log.record_edit_save(save(12, 110));
    assert_eq!(
        rig.entry().expect("there").rollback_state,
        RollbackState::NotRollbackable
    );
}

/// Undone, or on its way to be, an entry keeps its own story.
#[test]
fn an_expired_original_leaves_an_undone_entry_alone() {
    for state in [RollbackState::RolledBack, RollbackState::RollingBack] {
        let rig = Rig::new();
        rig.log.record_edit_save(save(10, 100));
        rig.writer()
            .set_rollback_state(&test_op_id("edit"), state, None)
            .expect("set");
        assert!(!rig.log.note_edit_original_gone(&test_op_id("edit")));
        assert_eq!(rig.entry().expect("there").rollback_state, state);
    }
}

/// "Put back the original" while the file is still being edited is the session's own save of it.
#[test]
fn a_session_that_puts_its_original_back_rolls_its_entry_back() {
    let put_back = || EditSave {
        puts_original_back: true,
        ..save(7, 200)
    };
    let rig = Rig::new();
    assert_eq!(rig.log.record_edit_save(put_back()), EditRecorded::NotRecorded);
    assert!(rig.entry().is_none(), "there was no edit to undo");

    rig.log.record_edit_save(save(10, 100));
    assert_eq!(rig.log.record_edit_save(put_back()), EditRecorded::RolledBack);

    let entry = rig.entry().expect("there");
    assert_eq!(entry.rollback_state, RollbackState::RolledBack);
    assert!(!entry.nothing_rolled_back);
    assert_eq!(entry.ended_at, Some(100), "when it was edited");
    assert!(rig.rows().is_empty(), "nothing is left to roll back");
    rig.assert_the_summary_is_exact();
    assert_eq!(rig.log.record_edit_save(save(12, 300)), EditRecorded::AlreadyRolledBack);
}

#[test]
fn a_save_after_the_undo_belongs_to_another_entry() {
    let rig = Rig::new();
    rig.log.record_edit_save(save(10, 100));
    rig.writer()
        .set_rollback_state(&test_op_id("edit"), RollbackState::RolledBack, None)
        .expect("set");
    assert_eq!(rig.log.record_edit_save(save(25, 160)), EditRecorded::AlreadyRolledBack);
    assert_eq!(rig.rows()[0].size, Some(10));
}

/// An undo that left a changed file alone holds the row back. The session's next save makes the
/// file its own again.
#[test]
fn a_save_after_a_held_back_undo_can_be_undone_like_the_first() {
    let rig = Rig::new();
    rig.log.record_edit_save(save(10, 100));
    let writer = rig.writer();
    writer
        .set_item_outcomes(
            &test_op_id("edit"),
            vec![ItemOutcomeUpdate {
                seq: THE_FILE,
                outcome: ItemOutcome::Skipped,
                skip_reason: Some(SkipReason::Drift),
                came_home: None,
            }],
        )
        .expect("held back");
    writer
        .set_rollback_state(&test_op_id("edit"), RollbackState::PartiallyRolledBack, None)
        .expect("set");

    assert_eq!(rig.log.record_edit_save(save(25, 160)), EditRecorded::Refreshed);
    assert_eq!(rig.entry().expect("there").rollback_state, RollbackState::Rollbackable);
    let rows = rig.rows();
    assert_eq!(
        (rows[0].outcome, rows[0].rollback_skip_reason),
        (ItemOutcome::Done, None)
    );
    rig.assert_the_summary_is_exact();
}

/// What 0.66.0 can read: its ladder ends at v12, and it refuses anything newer.
fn opens_in_0_66(path: &std::path::Path) -> Result<(), OperationLogStoreError> {
    let conn = cmdr_fs::sqlite_util::open(path).expect("opens");
    run_migrations(&conn, &MIGRATIONS[..12])
}

fn move_one_file(rig: &Rig) {
    let writer = rig.writer();
    writer
        .open_operation(OpenOperation {
            op_id: test_op_id("moved"),
            kind: OpKind::Move,
            archive_subkind: None,
            initiator: Initiator::User,
            source_volume_id: Some(test_volume_id("root")),
            dest_volume_id: Some(test_volume_id("root")),
            item_count: 1,
            started_at: 1,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        })
        .expect("recorded");
    writer.flush_blocking().expect("on disk");
}

/// ❗ Going back a version costs nobody their history who never edited a server's file, and an older
/// build never meets an operation it can't read (#2577).
#[test]
fn an_older_build_opens_the_log_until_it_holds_an_edit() {
    let rig = Rig::new();
    move_one_file(&rig);
    opens_in_0_66(&rig.path).expect("no edit yet, so 0.66.0 opens it");

    assert_eq!(rig.log.record_edit_save(save(10, 100)), EditRecorded::Created);
    let refused = opens_in_0_66(&rig.path).expect_err("it holds an edit");
    assert!(
        matches!(
            refused,
            OperationLogStoreError::SchemaDowngrade {
                found: 13,
                expected: 12
            }
        ),
        "{refused:?}"
    );

    // And this build opens both.
    let log = OperationLog::detached();
    log.open(&rig.path, &|_| None).expect("opens again");
    assert_eq!(rig.log.record_edit_save(save(11, 101)), EditRecorded::Refreshed);
}

/// The number and the entry it speaks of are one transaction.
#[test]
fn a_crash_around_the_first_edit_leaves_the_log_with_both_or_neither() {
    let rig = Rig::new();
    move_one_file(&rig);
    let as_a_crash_leaves_it = |name: &str| {
        let crashed = rig.path.with_file_name(name);
        for suffix in ["", "-wal"] {
            let beside = |path: &std::path::Path| PathBuf::from(format!("{}{suffix}", path.display()));
            std::fs::copy(beside(&rig.path), beside(&crashed)).expect("copy the crash's files");
        }
        crashed
    };
    let conn = crate::store::open_write_connection(&rig.path).expect("opens");

    let tx = conn.unchecked_transaction().expect("begins");
    create(&tx, &save(10, 100)).expect("written");
    let before = as_a_crash_leaves_it("before.db");
    tx.commit().expect("commits");
    let after = as_a_crash_leaves_it("after.db");

    let entry_in = |path: &std::path::Path| {
        let conn = crate::store::open_write_connection(path).expect("the next launch opens it");
        read_operation(&conn, &test_op_id("edit")).expect("reads")
    };
    opens_in_0_66(&before).expect("0.66.0 opens the one without the edit");
    assert!(entry_in(&before).is_none());
    opens_in_0_66(&after).expect_err("and not the one with it");
    assert!(entry_in(&after).is_some_and(|entry| entry.execution_status == ExecutionStatus::Done));
}
