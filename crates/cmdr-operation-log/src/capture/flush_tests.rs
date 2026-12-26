//! The flush timer: rows reach the writer after [`FLUSH_INTERVAL`] whatever the operation is
//! doing, once each and in order, and never for an operation that ended or for rows taken back.
//!
//! No cell waits on real time: a stepped journal's clock moves only when a cell moves it.

use std::path::Path;
use std::time::Duration;

use super::open_ops::{FLUSH_INTERVAL, HELD_BATCH, RECORD_BATCH};
use super::*;
use crate::store::{open_read_connection, operation_log_db_path, read_operation};
use crate::types::{EntryType, Initiator, ItemOutcome};
use crate::writer::offer::held::{HeldWriter, Queued};
use cmdr_fs::testing::wait_until;

fn header(op_id: &OperationId, kind: OpKind) -> OpenOperation {
    OpenOperation {
        op_id: op_id.clone(),
        kind,
        archive_subkind: None,
        initiator: Initiator::User,
        source_volume_id: Some("root".into()),
        dest_volume_id: Some("root".into()),
        item_count: 0,
        started_at: 1,
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    }
}

fn row(name: &str) -> JournalItem {
    JournalItem {
        seq: 0,
        entry_type: EntryType::File,
        row_role: RowRole::RollbackUnit,
        source_volume_id: "root".into(),
        source_dir: "/src".into(),
        source_name: name.into(),
        dest_volume_id: Some("root".into()),
        dest_dir: Some("/dst".into()),
        dest_name: Some(name.into()),
        size: Some(10),
        mtime: Some(100),
        outcome: ItemOutcome::Done,
        overwrote: false,
        dest_identity: None,
        tags: None,
        attributes: None,
        source_mtime: None,
    }
}

fn rows(names: std::ops::Range<usize>) -> Vec<JournalItem> {
    names.map(|i| row(&format!("f{i}"))).collect()
}

fn ended(kind: OpKind) -> FinalizeInputs {
    FinalizeInputs {
        execution_status: ExecutionStatus::Done,
        kind,
        archive_subkind: None,
        net_new: false,
        ended_at: 2,
        item_count: None,
        items_done: 0,
        landed: 0,
        bytes_total: 0,
        dev_summary: None,
    }
}

/// A journal over a real database, its clock stepped by hand.
struct OnDisk {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    writer: OperationLogWriter,
    journal: WriterJournal,
}

impl OnDisk {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = operation_log_db_path(dir.path());
        let writer = OperationLogWriter::spawn(&path).expect("spawn writer");
        let journal = WriterJournal::stepped(writer.clone());
        Self {
            _dir: dir,
            path,
            writer,
            journal,
        }
    }

    fn start(&self, op_id: &str, kind: OpKind) -> OperationId {
        let op = OperationId::from_wire(op_id);
        self.journal.open(header(&op, kind));
        op
    }

    /// The names of the rows the database holds for `op`, in the order they were written, each
    /// checked to carry the `seq` that order gives it.
    fn written(&self, op: &OperationId) -> Vec<String> {
        self.writer.flush_blocking().expect("flush");
        written_in_order(&self.path, op)
    }
}

fn written_in_order(path: &Path, op: &OperationId) -> Vec<String> {
    let conn = open_read_connection(path).expect("read conn");
    let mut stmt = conn
        .prepare("SELECT seq, source_name FROM operation_items WHERE op_id = ?1 ORDER BY item_id")
        .expect("prepare");
    let found: Vec<(i64, String)> = stmt
        .query_map([op.as_str()], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .map(|row| row.expect("row"))
        .collect();
    let seqs: Vec<i64> = found.iter().map(|(seq, _)| *seq).collect();
    assert_eq!(
        seqs,
        (0..found.len() as i64).collect::<Vec<_>>(),
        "`seq` is the order of writing, with no row twice and none missing"
    );
    found.into_iter().map(|(_, name)| name).collect()
}

const ALMOST: Duration = FLUSH_INTERVAL.saturating_sub(Duration::from_millis(1));

#[test]
fn a_crash_after_the_timer_fired_keeps_the_rows_of_an_operation_standing_still() {
    let disk = OnDisk::new();
    let copy = disk.start("op-copy", OpKind::Copy);
    let moved = disk.start("op-move", OpKind::Move);
    disk.journal.record_items(&copy, rows(0..3));
    disk.journal.record_items(&moved, rows(0..3));
    // Nothing more is recorded: the next file is a big one, or a clash waits for an answer.
    disk.journal.flush_by_timer();
    // One more file lands, and the crash comes before its time is up.
    disk.journal.record_items(&copy, vec![row("last")]);

    let OnDisk {
        _dir,
        path,
        writer,
        journal,
    } = disk;
    drop(journal);
    writer.shutdown();
    let relaunched = crate::OperationLog::detached();
    relaunched
        .open(&path, &|_| None)
        .expect("the next launch opens the log");

    assert_eq!(written_in_order(&path, &copy), ["f0", "f1", "f2"]);
    assert_eq!(written_in_order(&path, &moved), ["f0", "f1", "f2"]);
    let conn = open_read_connection(&path).expect("read conn");
    let state = |op: &OperationId| {
        let row = read_operation(&conn, op.as_str()).expect("read").expect("row");
        (row.rollback_state, row.not_rollbackable_reason)
    };
    assert_eq!(state(&copy), (RollbackState::Rollbackable, None));
    assert_eq!(
        state(&moved),
        (
            RollbackState::NotRollbackable,
            Some(NotRollbackableReason::JournalIncomplete)
        ),
        "a move that was cut off can't vouch for what it never wrote, however many rows it kept"
    );
}

#[test]
fn a_row_waits_its_time_counted_from_the_first_one_waiting() {
    let disk = OnDisk::new();
    let op = disk.start("op", OpKind::Copy);
    disk.journal.record_items(&op, vec![row("first")]);
    disk.journal.step_clock(ALMOST);
    disk.journal.fire_timer();
    assert!(
        disk.written(&op).is_empty(),
        "not yet: batching is what keeps this cheap"
    );

    // A steady trickle can't push the moment back.
    disk.journal.record_items(&op, vec![row("second")]);
    disk.journal.step_clock(Duration::from_millis(1));
    disk.journal.fire_timer();
    assert_eq!(disk.written(&op), ["first", "second"]);
}

#[test]
fn a_full_batch_starts_the_wait_over() {
    let disk = OnDisk::new();
    let op = disk.start("op", OpKind::Copy);
    disk.journal.record_items(&op, rows(0..1));
    disk.journal.step_clock(ALMOST);
    disk.journal.record_items(&op, rows(1..RECORD_BATCH));
    assert_eq!(disk.written(&op).len(), RECORD_BATCH, "full, so it went on its own");

    disk.journal.record_items(&op, vec![row("after")]);
    disk.journal.step_clock(ALMOST);
    disk.journal.fire_timer();
    assert_eq!(disk.written(&op).len(), RECORD_BATCH, "`after` has its own time");
    disk.journal.step_clock(Duration::from_millis(1));
    disk.journal.fire_timer();
    assert_eq!(disk.written(&op).len(), RECORD_BATCH + 1);
}

#[test]
fn every_kind_of_operation_gets_its_rows_flushed() {
    let disk = OnDisk::new();
    let kinds = [
        OpKind::Copy,
        OpKind::Move,
        OpKind::Trash,
        OpKind::Delete,
        OpKind::Rename,
        OpKind::CreateFolder,
        OpKind::CreateFile,
        OpKind::ArchiveEdit,
        OpKind::Tag,
        OpKind::Attributes,
    ];
    let ops = kinds.map(|kind| {
        let op = disk.start(kind.as_token(), kind);
        disk.journal.record_items(&op, vec![row("a")]);
        op
    });
    disk.journal.flush_by_timer();
    for op in &ops {
        assert_eq!(disk.written(op), ["a"], "{op}");
    }
}

#[test]
fn an_operation_that_ended_gets_nothing_more_written() {
    let disk = OnDisk::new();
    let op = disk.start("op", OpKind::Copy);
    disk.journal.record_items(&op, rows(0..2));
    let outcome = disk.journal.finalize(&op, ended(OpKind::Copy));
    assert_eq!(outcome.rollback_unit_rows, 2);
    // Its time is up now, and a straggler reports in late.
    disk.journal.flush_by_timer();
    disk.journal.record_items(&op, vec![row("late")]);
    disk.journal
        .note_not_rollbackable(&op, NotRollbackableReason::Overwrote);
    disk.journal.record_items(&op, vec![row("later")]);
    disk.journal.flush_by_timer();

    assert_eq!(disk.written(&op), ["f0", "f1"]);
}

#[test]
fn rows_taken_back_are_never_flushed_and_their_neighbors_are() {
    let disk = OnDisk::new();
    let op = disk.start("op", OpKind::Move);
    disk.journal.record_items(&op, vec![row("skipped"), row("kept")]);
    let skipped = vec![("/src".to_string(), "skipped".to_string())];
    assert_eq!(disk.journal.retract_sources(&op, "root", skipped), Some(vec![1]));
    disk.journal.flush_by_timer();
    disk.writer.flush_blocking().expect("flush");
    let conn = open_read_connection(&disk.path).expect("read conn");
    let names: Vec<String> = crate::store::read_operation_items(&conn, op.as_str(), 10)
        .expect("items")
        .into_iter()
        .map(|item| item.source_name)
        .collect();
    assert_eq!(names, ["kept"]);

    let outcome = disk.journal.finalize(&op, ended(OpKind::Move));
    assert_eq!(outcome.rollback_unit_rows, 1);
    let state = read_operation(&conn, op.as_str()).expect("read").expect("row");
    assert_eq!(state.rollback_state, RollbackState::Rollbackable);
}

/// A staged move's rows name where its files will be. A crash before they get there must leave a
/// history that doesn't claim they did, so neither the timer nor a full batch writes them.
#[test]
fn rows_held_for_files_still_on_their_way_are_written_once_released() {
    let disk = OnDisk::new();
    let op = disk.start("op", OpKind::Move);
    disk.journal.hold_rows(&op);
    disk.journal.record_items(&op, rows(0..RECORD_BATCH + 1));
    disk.journal.flush_by_timer();
    assert!(disk.written(&op).is_empty(), "none of these files is there yet");

    disk.journal.release_rows(&op);
    assert_eq!(disk.written(&op).len(), RECORD_BATCH + 1);
    // And the timer is back for what comes after.
    disk.journal.record_items(&op, vec![row("after")]);
    disk.journal.flush_by_timer();
    assert_eq!(disk.written(&op).last().map(String::as_str), Some("after"));
}

/// A stop takes the held rows back, or keeps those of what did land, and the end writes the rest.
#[test]
fn rows_still_held_when_their_operation_ends_are_written_unless_taken_back() {
    let disk = OnDisk::new();
    let op = disk.start("op", OpKind::Move);
    disk.journal.hold_rows(&op);
    disk.journal.record_items(&op, vec![row("landed"), row("never")]);
    let never = vec![("/src".to_string(), "never".to_string())];
    assert_eq!(disk.journal.retract_sources(&op, "root", never), Some(vec![1]));
    let outcome = disk.journal.finalize(&op, ended(OpKind::Move));
    assert_eq!(outcome.rollback_unit_rows, 1);
    assert_eq!(disk.written(&op), ["landed"]);
}

/// Holding has a bound, so a move of millions of files doesn't keep a row in memory for each.
#[test]
fn an_operation_holds_only_so_many_rows() {
    let (writer, held) = HeldWriter::new();
    let journal = WriterJournal::stepped(writer);
    let op = OperationId::from_wire("op");
    journal.open(header(&op, OpKind::Move));
    journal.hold_rows(&op);
    journal.record_items(&op, rows(0..HELD_BATCH - 1));
    assert!(matches!(held.already_queued(), Some(Queued::Other)), "the header");
    assert!(held.already_queued().is_none());
    journal.record_items(&op, vec![row("one more")]);
    let batches = HELD_BATCH / RECORD_BATCH;
    assert_eq!((0..batches).map(|_| next_batch(&held).len()).sum::<usize>(), HELD_BATCH);
}

/// Held rows go over in batches of the usual size, in order: as one transaction, a crash while the
/// originals already go would cost the history every one of them.
#[test]
fn released_rows_go_over_batch_by_batch() {
    let (writer, held) = HeldWriter::new();
    let journal = WriterJournal::stepped(writer);
    let op = OperationId::from_wire("op");
    journal.open(header(&op, OpKind::Move));
    journal.hold_rows(&op);
    journal.record_items(&op, rows(0..2 * RECORD_BATCH + 1));
    journal.release_rows(&op);

    let batches = [next_batch(&held), next_batch(&held), next_batch(&held)];
    assert_eq!(batches.each_ref().map(Vec::len), [RECORD_BATCH, RECORD_BATCH, 1]);
    let seqs: Vec<i64> = batches.iter().flatten().map(|(seq, _)| *seq).collect();
    assert_eq!(seqs, (0..=2 * RECORD_BATCH as i64).collect::<Vec<_>>());
}

/// The names in the next batch the writer is handed.
fn next_batch(held: &HeldWriter) -> Vec<(i64, String)> {
    loop {
        match held.next().expect("the journal still has a writer") {
            Queued::Rows(items) => return items.into_iter().map(|item| (item.seq, item.source_name)).collect(),
            Queued::Other => {}
            Queued::Intended(..) | Queued::CaughtUp(_) | Queued::End => panic!("rows were due first"),
        }
    }
}

/// What the timer's own thread waits for after handing rows over.
fn next_catch_up(held: &HeldWriter) -> std::sync::mpsc::Sender<()> {
    match held.next() {
        Some(Queued::CaughtUp(done)) => done,
        _ => panic!("the timer waits for the writer before it hands it more"),
    }
}

fn named(rows: &[(i64, &str)]) -> Vec<(i64, String)> {
    rows.iter().map(|(seq, name)| (*seq, (*name).to_string())).collect()
}

#[test]
fn the_timer_wakes_on_its_own_with_no_further_row() {
    let (writer, held) = HeldWriter::new();
    let journal = WriterJournal::stepped_with_timer(writer);
    let op = OperationId::from_wire("op");
    journal.open(header(&op, OpKind::Copy));
    for (seq, name) in ["a", "b"].into_iter().enumerate() {
        journal.record_items(&op, vec![row(name)]);
        journal.step_clock(FLUSH_INTERVAL);
        assert_eq!(next_batch(&held), named(&[(seq as i64, name)]));
        drop(next_catch_up(&held));
    }
}

/// With nothing waiting the timer sleeps with no timeout, so the first row has to wake it, or that
/// row waits for its whole batch. Counted in sleeps: moving the clock would wake the timer itself.
#[test]
fn the_first_row_after_a_quiet_time_wakes_the_timer() {
    let (writer, _held) = HeldWriter::new();
    let journal = WriterJournal::stepped_with_timer(writer);
    let op = OperationId::from_wire("op");
    journal.open(header(&op, OpKind::Copy));
    let patience = Duration::from_secs(6);
    wait_until(patience, "the timer to fall asleep", || journal.timer_sleeps() == 1);
    journal.record_items(&op, vec![row("a")]);
    wait_until(
        patience,
        "the timer to wake for the row and sleep until it's due",
        || journal.timer_sleeps() == 2,
    );
}

/// A writer that stands still (a long prune, an index build) gets one batch from the timer, ❌ never
/// one per tick: a queue the timer filled would make the operations wait on the database.
#[test]
fn a_writer_that_falls_behind_is_handed_one_batch_and_the_rest_waits_in_order() {
    let (writer, held) = HeldWriter::new();
    let journal = WriterJournal::stepped_with_timer(writer);
    let op = OperationId::from_wire("op");
    journal.open(header(&op, OpKind::Copy));
    journal.record_items(&op, vec![row("a")]);
    journal.step_clock(FLUSH_INTERVAL);
    assert_eq!(next_batch(&held), named(&[(0, "a")]));
    let behind = next_catch_up(&held);

    for name in ["b", "c", "d"] {
        journal.record_items(&op, vec![row(name)]);
        journal.step_clock(FLUSH_INTERVAL);
    }
    assert!(held.already_queued().is_none(), "the timer waits for the writer");
    drop(behind);
    assert_eq!(next_batch(&held), named(&[(1, "b"), (2, "c"), (3, "d")]));
}

/// With no room in the queue the timer leaves the rows where they are, and neither it nor an
/// operation recording meanwhile waits: a send that blocked would hang this cell.
#[test]
fn a_full_queue_keeps_the_rows_and_blocks_nobody() {
    let (writer, held) = HeldWriter::new();
    let journal = WriterJournal::stepped(writer.clone());
    let op = OperationId::from_wire("op");
    journal.open(header(&op, OpKind::Copy));
    let mut filler = rows(0..1);
    while writer.offer_items(&op, &mut filler) {
        filler = rows(0..1);
    }
    assert_eq!(filler.len(), 1, "a refused batch comes back whole");

    journal.record_items(&op, vec![row("a")]);
    journal.flush_by_timer();
    journal.record_items(&op, vec![row("b")]);
    while held.already_queued().is_some() {}

    journal.fire_timer();
    assert_eq!(next_batch(&held), named(&[(0, "a"), (1, "b")]));
}

#[test]
fn a_dropped_journal_takes_its_timer_along_and_writes_nothing_more() {
    let (writer, held) = HeldWriter::new();
    let journal = WriterJournal::stepped_with_timer(writer);
    let op = OperationId::from_wire("op");
    journal.open(header(&op, OpKind::Copy));
    journal.record_items(&op, vec![row("a")]);
    drop(journal);

    assert!(matches!(held.next(), Some(Queued::Other)), "the operation's header");
    assert!(held.next().is_none(), "the timer's thread let go of the writer, too");
}

/// An operation's end races the timer over and over: its rows are all queued ahead of its end, each
/// once and in order, and none comes after. The writer only queues, so the rounds cost no disk.
#[test]
fn no_row_is_queued_after_its_operations_end_however_the_timer_races_it() {
    const ROUNDS: usize = 2_000;
    let (writer, held) = HeldWriter::new();
    let journal = WriterJournal::stepped(writer);
    let racing = std::sync::atomic::AtomicBool::new(true);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            while racing.load(std::sync::atomic::Ordering::SeqCst) {
                journal.flush_by_timer();
            }
        });
        let ends = threads.spawn(move || {
            for round in 0..ROUNDS {
                let mut seqs = Vec::new();
                loop {
                    match held.next().expect("the journal outlives the rounds") {
                        Queued::Other => assert!(seqs.is_empty(), "round {round}: rows before the header"),
                        Queued::Rows(items) => seqs.extend(items.into_iter().map(|item| item.seq)),
                        Queued::End => break,
                        Queued::CaughtUp(_) | Queued::Intended(..) => {}
                    }
                }
                // A row that missed its own operation's end turns up in the next round.
                assert_eq!(seqs, [0, 1, 2], "round {round}");
            }
        });
        for round in 0..ROUNDS {
            if ends.is_finished() {
                break;
            }
            let op = OperationId::from_wire(format!("op-{round}"));
            journal.open(header(&op, OpKind::Copy));
            for name in ["a", "b", "c"] {
                journal.record_items(&op, vec![row(name)]);
            }
            journal.finalize(&op, ended(OpKind::Copy));
        }
        racing.store(false, std::sync::atomic::Ordering::SeqCst);
        // A failed round ends the reader early, and its panic is this cell's.
    });
}

/// The same race on a real database, full batches included.
#[test]
fn the_timer_racing_full_batches_and_the_end_loses_and_doubles_nothing() {
    // Kept to a few hundred inserts past two batches: Windows runners pay about 200 µs a row.
    const TOTAL: usize = 2 * RECORD_BATCH + 100;
    let disk = OnDisk::new();
    let op = disk.start("op", OpKind::Copy);
    let recording = std::sync::atomic::AtomicBool::new(true);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            while recording.load(std::sync::atomic::Ordering::SeqCst) {
                disk.journal.flush_by_timer();
                std::thread::yield_now();
            }
        });
        for i in 0..TOTAL {
            disk.journal.record_items(&op, vec![row(&format!("f{i}"))]);
        }
        // The end comes while the timer is still going.
        let outcome = disk.journal.finalize(&op, ended(OpKind::Copy));
        recording.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(outcome.rollback_unit_rows, TOTAL as u64);
    });
    let expected: Vec<String> = (0..TOTAL).map(|i| format!("f{i}")).collect();
    assert_eq!(disk.written(&op), expected);
    let conn = open_read_connection(&disk.path).expect("read conn");
    let state = read_operation(&conn, op.as_str()).expect("read").expect("row");
    assert_eq!(state.rollback_state, RollbackState::Rollbackable);
}
