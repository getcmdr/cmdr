//! Rows recorded before their items are written: in the history before the first write, invisible
//! there until something is known of them, and settled into what happened.

use std::sync::Arc;

use super::*;
use crate::handle::OpJournal;
use crate::query::{self, NameFilter, NameMatch, OperationSearchFilters};
use crate::store::{open_read_connection, operation_log_db_path, read_operation, read_operation_items};
use crate::types::{EntryType, Initiator, ItemOutcome, test_op_id};
use crate::writer::offer::held::{HeldWriter, Queued};
use cmdr_fs::entry::TagsChange;

fn tagged(name: &str, after: &[u8]) -> JournalItem {
    JournalItem {
        seq: 0,
        entry_type: EntryType::File,
        row_role: RowRole::RollbackUnit,
        source_volume_id: "root".into(),
        source_dir: "/work".into(),
        source_name: name.into(),
        dest_volume_id: None,
        dest_dir: None,
        dest_name: None,
        size: None,
        mtime: None,
        outcome: ItemOutcome::Done,
        overwrote: false,
        dest_identity: None,
        tags: Some(TagsChange {
            before: b"before".to_vec(),
            after: after.to_vec(),
        }),
        attributes: None,
        source_mtime: None,
    }
}

fn header(op_id: &str) -> OpenOperation {
    OpenOperation {
        op_id: OperationId::from_wire(op_id),
        kind: OpKind::Tag,
        archive_subkind: None,
        initiator: Initiator::User,
        source_volume_id: Some("root".into()),
        dest_volume_id: None,
        item_count: 0,
        started_at: 1,
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    }
}

fn ended() -> FinalizeInputs {
    FinalizeInputs {
        execution_status: ExecutionStatus::Done,
        kind: OpKind::Tag,
        archive_subkind: None,
        net_new: false,
        ended_at: 2,
        item_count: None,
        items_done: 0,
        items_skipped: None,
        landed: 0,
        bytes_total: 0,
        dev_summary: None,
    }
}

/// A log over a real database, and what a person would find in it.
struct OnDisk {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    log: crate::OperationLog,
}

impl OnDisk {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = operation_log_db_path(dir.path());
        let log = crate::OperationLog::detached();
        log.open(&path, &|_| None).expect("open the log");
        Self { _dir: dir, path, log }
    }

    fn start(&self) -> OpJournal {
        self.log.journal_open(header("op"))
    }

    /// Every row the database holds, as `(seq, name, outcome, after)`.
    fn held(&self) -> Vec<(i64, String, ItemOutcome, Vec<u8>)> {
        let conn = open_read_connection(&self.path).expect("read conn");
        let rows = read_operation_items(&conn, &test_op_id("op"), 10_000).expect("rows");
        rows.into_iter()
            .map(|row| (row.seq, row.source_name, row.outcome, row.tags.expect("tags").after))
            .collect()
    }

    /// The names the history shows, and its count of them.
    fn shown(&self) -> (Vec<String>, u32) {
        let conn = open_read_connection(&self.path).expect("read conn");
        let detail = query::get_operation(&conn, &test_op_id("op"), 10_000, 0)
            .expect("read")
            .expect("the operation");
        let names = detail
            .items
            .iter()
            .map(|item| item.source_path.trim_start_matches("/work/").to_string())
            .collect();
        (names, detail.total_items)
    }

    fn found_by_name(&self, name: &str, match_kind: NameMatch) -> usize {
        let conn = open_read_connection(&self.path).expect("read conn");
        let filters = OperationSearchFilters {
            name: Some(NameFilter {
                text: name.into(),
                match_kind,
            }),
            ..OperationSearchFilters::default()
        };
        query::search_operations(&conn, &filters, 10, 0).expect("search").len()
    }

    fn written(&self) {
        self.log.writer().expect("a writer").flush_blocking().expect("flush");
    }

    fn state(&self) -> (RollbackState, Option<NotRollbackableReason>) {
        let conn = open_read_connection(&self.path).expect("read conn");
        let op = read_operation(&conn, &test_op_id("op"))
            .expect("read")
            .expect("the operation");
        (op.rollback_state, op.not_rollbackable_reason)
    }
}

/// The rows are in the database when `intend` returns, before anything is written, and neither the
/// history nor a search by name shows an item whose write may never happen.
#[test]
fn intended_rows_are_in_the_database_first_and_nobody_sees_them() {
    let disk = OnDisk::new();
    let journal = disk.start();

    let chunk = journal.intend(vec![tagged("a", b"red"), tagged("b", b"red")]);

    assert_eq!(
        disk.held(),
        [
            (0, "a".into(), ItemOutcome::Pending, b"red".to_vec()),
            (1, "b".into(), ItemOutcome::Pending, b"red".to_vec()),
        ],
        "with no flush, no timer, and no batch to fill"
    );
    assert_eq!(disk.shown(), (vec![], 0));
    assert_eq!(disk.found_by_name("a", NameMatch::Exact), 0);
    assert_eq!(disk.found_by_name("a", NameMatch::Prefix), 0);
    drop(chunk);
}

/// Each row becomes what happened: as intended, with another result, or never. One in doubt stays
/// as it is, unseen, and the operation can still be undone.
#[test]
fn settling_says_what_became_of_each_row() {
    let disk = OnDisk::new();
    let journal = disk.start();
    let names = ["as-meant", "otherwise", "refused", "in-doubt", "cancelled"];
    let mut chunk = journal.intend(names.iter().map(|name| tagged(name, b"red")).collect());

    chunk.wrote(0, tagged("as-meant", b"red"));
    chunk.wrote(1, tagged("otherwise", b"blue"));
    chunk.in_doubt(3);
    chunk.settle();
    disk.written();

    assert_eq!(
        disk.held(),
        [
            (0, "as-meant".into(), ItemOutcome::Done, b"red".to_vec()),
            (1, "otherwise".into(), ItemOutcome::Done, b"blue".to_vec()),
            (3, "in-doubt".into(), ItemOutcome::Pending, b"red".to_vec()),
        ]
    );
    assert_eq!(disk.shown(), (vec!["as-meant".into(), "otherwise".into()], 2));
    assert_eq!(disk.found_by_name("otherwise", NameMatch::Exact), 1);
    assert_eq!(disk.found_by_name("refused", NameMatch::Exact), 0);
    let _ = journal.finalize(ended());
    assert_eq!(disk.state(), (RollbackState::Rollbackable, None));
}

/// `seq` is the order of writing across chunks, whatever each row came to.
#[test]
fn the_next_chunk_goes_on_from_the_last_one() {
    let disk = OnDisk::new();
    let journal = disk.start();
    for names in [["a", "b"], ["c", "d"]] {
        let mut chunk = journal.intend(names.iter().map(|name| tagged(name, b"red")).collect());
        chunk.wrote(1, tagged(names[1], b"red"));
        chunk.settle();
    }
    disk.written();

    let seqs: Vec<_> = disk.held().into_iter().map(|(seq, name, ..)| (seq, name)).collect();
    assert_eq!(seqs, [(1, "b".into()), (3, "d".into())]);
}

/// The next launch ends the operation, and its undo still finds the rows nobody settled.
#[test]
fn a_crash_leaves_the_rows_for_the_undo() {
    let disk = OnDisk::new();
    let journal = disk.start();
    let mut chunk = journal.intend(vec![tagged("a", b"red"), tagged("b", b"red")]);
    chunk.wrote(0, tagged("a", b"red"));
    drop(chunk);
    drop(journal);
    disk.log.writer().expect("a writer").shutdown();

    crate::OperationLog::detached()
        .open(&disk.path, &|_| None)
        .expect("the next launch opens the log");

    assert_eq!(disk.state(), (RollbackState::Rollbackable, None));
    assert_eq!(disk.shown(), (vec![], 0));
    let conn = open_read_connection(&disk.path).expect("read conn");
    let units = crate::store::read_typed_rollback_units(&conn, &test_op_id("op"), i64::MAX, 10).expect("units");
    let names: Vec<_> = units.iter().map(|unit| (unit.seq, unit.outcome)).collect();
    assert_eq!(names, [(1, ItemOutcome::Pending), (0, ItemOutcome::Pending)]);
}

/// A history file that takes no row: the writes go on, each recorded after it as any row is, and
/// the operation ends as one that can't be undone. It asks the database once, not once a chunk.
#[test]
fn a_history_that_takes_no_rows_ends_the_operation_without_an_undo() {
    let disk = OnDisk::new();
    cmdr_fs::sqlite_util::open(&disk.path)
        .expect("another connection")
        .execute_batch("CREATE TRIGGER no_rows BEFORE INSERT ON operation_items BEGIN SELECT RAISE(ABORT, 'no'); END;")
        .expect("the file refuses rows");
    let journal = disk.start();
    for name in ["a", "b"] {
        let mut chunk = journal.intend(vec![tagged(name, b"red")]);
        chunk.wrote(0, tagged(name, b"red"));
        chunk.settle();
    }
    let _ = journal.finalize(ended());

    assert_eq!(disk.held(), []);
    assert_eq!(
        disk.state(),
        (
            RollbackState::NotRollbackable,
            Some(NotRollbackableReason::JournalIncomplete)
        )
    );
}

/// One row that won't go in takes its chunk along, so nobody writes on half a promise. Once the
/// history takes rows again, the writes are all there.
#[test]
fn a_chunk_goes_in_whole_or_not_at_all() {
    let disk = OnDisk::new();
    let other = cmdr_fs::sqlite_util::open(&disk.path).expect("another connection");
    other
        .execute_batch(
            "CREATE TRIGGER no_b BEFORE INSERT ON operation_items WHEN NEW.source_name = 'b' \
             BEGIN SELECT RAISE(ABORT, 'no'); END;",
        )
        .expect("the file refuses one row");
    let journal = disk.start();
    let mut chunk = journal.intend(vec![tagged("a", b"red"), tagged("b", b"red"), tagged("c", b"red")]);
    assert_eq!(disk.held(), []);

    other.execute_batch("DROP TRIGGER no_b;").expect("and takes it again");
    chunk.wrote(0, tagged("a", b"red"));
    chunk.wrote(1, tagged("b", b"red"));
    chunk.settle();
    let _ = journal.finalize(ended());

    let kept: Vec<_> = disk
        .held()
        .into_iter()
        .map(|(_, name, outcome, _)| (name, outcome))
        .collect();
    assert_eq!(kept, [("a".into(), ItemOutcome::Done), ("b".into(), ItemOutcome::Done)]);
    assert_eq!(disk.state(), (RollbackState::Rollbackable, None));
}

/// The history won't say what became of a chunk just then (another program holds the file for longer
/// than the writer waits). The operation's end says it again, so nothing is left in doubt.
#[test]
fn what_became_of_a_chunk_is_said_again_at_the_end_when_the_history_refused_it() {
    let disk = OnDisk::new();
    let other = cmdr_fs::sqlite_util::open(&disk.path).expect("another connection");
    let journal = disk.start();
    let mut chunk = journal.intend(vec![tagged("written", b"red"), tagged("refused", b"red")]);
    other
        .execute_batch(
            "CREATE TRIGGER no_change BEFORE UPDATE OF outcome ON operation_items \
             BEGIN SELECT RAISE(ABORT, 'no'); END;",
        )
        .expect("the file takes no change");
    chunk.wrote(0, tagged("written", b"red"));
    chunk.settle();
    disk.written();
    let outcomes: Vec<_> = disk.held().into_iter().map(|(_, _, outcome, _)| outcome).collect();
    assert_eq!(
        outcomes,
        [ItemOutcome::Pending; 2],
        "nothing said yet, and nothing said wrong"
    );

    other
        .execute_batch("DROP TRIGGER no_change;")
        .expect("and takes it again");
    let _ = journal.finalize(ended());

    assert_eq!(disk.held(), [(0, "written".into(), ItemOutcome::Done, b"red".to_vec())]);
    assert_eq!(disk.shown(), (vec!["written".into()], 1));
    assert_eq!(disk.state(), (RollbackState::Rollbackable, None));
}

/// While one operation waits for its rows, the journal's lock is free: another records, and the
/// timer runs. A lock held across that wait would hang this cell.
#[test]
fn nobody_waits_for_an_operation_that_waits_for_the_database() {
    let (writer, held) = HeldWriter::new();
    let journal = Arc::new(WriterJournal::stepped(writer));
    let (waiting, other) = (OperationId::from_wire("op"), OperationId::from_wire("other"));
    journal.open(header("op"));
    journal.open(header("other"));
    std::thread::scope(|threads| {
        let intending = threads.spawn(|| journal.intend_items(&waiting, vec![tagged("a", b"red")]));
        let answer = loop {
            match held.next().expect("the journal still has a writer") {
                Queued::Intended(items, answer) => {
                    assert_eq!(items.len(), 1);
                    break answer;
                }
                Queued::Other => {}
                Queued::Rows(_) | Queued::CaughtUp(_) | Queued::End => panic!("only the intended row was due"),
            }
        };

        journal.record_items(&other, vec![tagged("x", b"red")]);
        journal.flush_by_timer();
        assert!(matches!(held.already_queued(), Some(Queued::Rows(rows)) if rows.len() == 1));

        answer.send(Ok(())).expect("the operation still waits");
        assert_eq!(intending.join().expect("its thread"), Some(0));
    });
}
