//! Every op a crash left `queued` or `running` ends at the next open: `failed`, ended
//! when it started, and only as rollbackable as the facts it journaled allow.

use crate::types::OperationId;
use cmdr_fs::testing::test_volume_id;
use std::path::{Path, PathBuf};

use crate::store::{OperationRow, open_read_connection, open_write_connection, operation_log_db_path, read_operation};
use crate::types::{
    ArchiveSubkind, EntryType, ExecutionStatus, Initiator, ItemOutcome, NotRollbackableReason, OpKind, RollbackState,
    RowRole, SearchCoverage, SearchCoverageReason, test_op_id,
};
use crate::writer::{FinalizeOperation, JournalItem, OpenOperation, OperationLogWriter, PruneRequest};
use crate::{JobNote, OperationLog};

const STARTED: i64 = 1_000;

/// A journal a previous launch wrote and then crashed out of: each op opened (and
/// given a row) through the real writer, never finalized.
struct Crashed {
    _dir: tempfile::TempDir,
    path: PathBuf,
    writer: OperationLogWriter,
}

impl Crashed {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = operation_log_db_path(dir.path());
        drop(crate::store::OperationLogStore::open(&path, &|_| None).expect("store"));
        let writer = OperationLogWriter::spawn(&path).expect("writer");
        Crashed {
            _dir: dir,
            path,
            writer,
        }
    }

    fn left(&self, op_id: &str, kind: OpKind, status: ExecutionStatus, rolls_back: Option<&str>, overwrote: bool) {
        self.writer
            .open_operation(OpenOperation {
                op_id: OperationId::from_wire(op_id),
                kind,
                archive_subkind: (kind == OpKind::ArchiveEdit).then_some(ArchiveSubkind::Compress),
                initiator: Initiator::User,
                source_volume_id: Some(test_volume_id("v")),
                dest_volume_id: Some(test_volume_id("v")),
                item_count: 1,
                started_at: STARTED,
                rolls_back_op_id: rolls_back.map(OperationId::from_wire),
                execution_status: status,
            })
            .expect("open");
        self.writer
            .record_items(&OperationId::from_wire(op_id), vec![row(overwrote)])
            .expect("record");
    }

    /// The next launch: the handle opens the journal the crash left.
    fn relaunch(self) -> (OperationLog, PathBuf, tempfile::TempDir) {
        self.writer.flush_blocking().expect("flush");
        self.writer.shutdown();
        let log = OperationLog::detached();
        log.open(&self.path, &|_| None).expect("open");
        (log, self.path, self._dir)
    }
}

fn row(overwrote: bool) -> JournalItem {
    JournalItem {
        seq: 0,
        entry_type: EntryType::File,
        row_role: RowRole::RollbackUnit,
        source_volume_id: test_volume_id("v"),
        source_dir: "/src".to_string(),
        source_name: "a.txt".to_string(),
        dest_volume_id: Some(test_volume_id("v")),
        dest_dir: Some("/dst".to_string()),
        dest_name: Some("a.txt".to_string()),
        size: Some(1),
        mtime: Some(1),
        outcome: ItemOutcome::Done,
        overwrote,
        dest_identity: None,
        tags: None,
        attributes: None,
        source_mtime: None,
    }
}

fn read(path: &Path, op_id: &str) -> OperationRow {
    let conn = open_read_connection(path).expect("read connection");
    read_operation(&conn, &test_op_id(op_id))
        .expect("read")
        .expect("the op is there")
}

#[test]
fn every_kind_ends_failed_at_its_start_with_only_the_rollback_its_rows_allow() {
    use NotRollbackableReason::*;
    let rollbackable = (RollbackState::Rollbackable, None);
    let refused = |reason| (RollbackState::NotRollbackable, Some(reason));
    let cases = [
        ("copy", OpKind::Copy, false, rollbackable),
        ("copy-over", OpKind::Copy, true, refused(Overwrote)),
        ("move", OpKind::Move, false, refused(JournalIncomplete)),
        ("compress", OpKind::ArchiveEdit, false, refused(JournalIncomplete)),
        ("delete", OpKind::Delete, false, refused(PermanentDelete)),
        ("trash", OpKind::Trash, false, rollbackable),
        ("rename", OpKind::Rename, false, rollbackable),
        ("mkdir", OpKind::CreateFolder, false, rollbackable),
        ("mkfile", OpKind::CreateFile, false, rollbackable),
        ("tag", OpKind::Tag, false, rollbackable),
    ];
    let crashed = Crashed::new();
    for (op_id, kind, overwrote, _) in &cases {
        crashed.left(op_id, *kind, ExecutionStatus::Running, None, *overwrote);
    }
    crashed.left("queued", OpKind::Copy, ExecutionStatus::Queued, None, false);

    let (_log, path, _dir) = crashed.relaunch();

    for (op_id, _, _, (state, reason)) in cases {
        let op = read(&path, op_id);
        assert_eq!(op.execution_status, ExecutionStatus::Failed, "{op_id}");
        assert_eq!(
            op.ended_at,
            Some(STARTED),
            "{op_id}: ended when it started, never at launch"
        );
        assert_eq!(
            (op.rollback_state, op.not_rollbackable_reason),
            (state, reason),
            "{op_id}"
        );
        assert_eq!(
            (op.search_coverage, op.search_coverage_reason),
            (SearchCoverage::TopLevelOnly, Some(SearchCoverageReason::Interrupted)),
            "{op_id}: rows it never wrote are missing from search, and it says so"
        );
    }
    let queued = read(&path, "queued");
    assert_eq!(queued.execution_status, ExecutionStatus::Failed);
    assert_eq!(queued.rollback_state, RollbackState::Rollbackable);
}

/// The rows a crash lost may have been of items that did land, so an operation with none at all
/// can't say that nothing happened. It says its record isn't whole, and offers no empty undo.
#[test]
fn one_with_no_row_left_offers_no_undo_and_does_not_claim_nothing_happened() {
    let crashed = Crashed::new();
    crashed.left("copy", OpKind::Copy, ExecutionStatus::Running, None, false);
    let source =
        crate::writer::SourceItem::on_volume(&test_volume_id("v"), vec![("/src".to_string(), "a.txt".to_string())]);
    crashed
        .writer
        .retract_sources(&OperationId::from_wire("copy"), source)
        .expect("the row goes");

    let (_log, path, _dir) = crashed.relaunch();

    let op = read(&path, "copy");
    assert_eq!(
        (op.rollback_state, op.not_rollbackable_reason),
        (
            RollbackState::NotRollbackable,
            Some(NotRollbackableReason::JournalIncomplete)
        )
    );
}

/// A tag or attributes row is one item, so the history can say how many surely changed, where it
/// said "0 items" about an edit that had changed thousands. One in doubt isn't counted, and an
/// undo's own count stays with the reconcile.
#[test]
fn a_metadata_edit_a_crash_cut_off_counts_the_items_it_surely_changed() {
    let crashed = Crashed::new();
    for (op_id, kind, undo_of) in [
        ("tag", OpKind::Tag, None),
        ("attributes", OpKind::Attributes, None),
        ("undo", OpKind::Tag, Some("tag")),
    ] {
        crashed.left(op_id, kind, ExecutionStatus::Running, undo_of, false);
        let mut in_doubt = row(false);
        in_doubt.outcome = ItemOutcome::Pending;
        crashed
            .writer
            .record_items(&OperationId::from_wire(op_id), vec![row(false), in_doubt])
            .expect("record");
    }

    let (_log, path, _dir) = crashed.relaunch();

    assert_eq!(read(&path, "tag").items_done, 2);
    assert_eq!(read(&path, "attributes").items_done, 2);
    assert_eq!(read(&path, "undo").items_done, 0);
}

/// The history said "Copied 0 items" above a list with the file it had copied (#2670). A folder the copy
/// made is no item of its own, as in a finished copy's count, and one that failed isn't done.
#[test]
fn one_a_crash_cut_off_counts_the_items_its_rows_have() {
    let crashed = Crashed::new();
    let named = |name: &str| JournalItem {
        source_name: name.to_string(),
        dest_name: Some(name.to_string()),
        ..row(false)
    };
    let made_folder = JournalItem {
        entry_type: EntryType::Dir,
        source_dir: "/dst".to_string(),
        ..named("made")
    };
    let failed = JournalItem {
        outcome: ItemOutcome::Failed,
        ..named("failed.txt")
    };
    for (op_id, kind, undo_of) in [
        ("copy", OpKind::Copy, None),
        ("move", OpKind::Move, None),
        ("trash", OpKind::Trash, None),
        ("delete", OpKind::Delete, None),
        ("compress", OpKind::ArchiveEdit, None),
        ("undo", OpKind::Copy, Some("copy")),
    ] {
        crashed.left(op_id, kind, ExecutionStatus::Running, undo_of, false);
        let mut more = vec![named("b.txt")];
        if matches!(kind, OpKind::Copy | OpKind::Move) {
            more.extend([made_folder.clone(), failed.clone()]);
        }
        crashed
            .writer
            .record_items(&OperationId::from_wire(op_id), more)
            .expect("record");
    }

    let (_log, path, _dir) = crashed.relaunch();

    for op_id in ["copy", "move", "trash", "delete"] {
        let op = read(&path, op_id);
        // Each opened with one picked item, a folder say, so the plan is never below what's done.
        assert_eq!((op.items_done, op.item_count), (2, 2), "{op_id}");
    }
    for op_id in ["compress", "undo"] {
        assert_eq!(read(&path, op_id).items_done, 0, "{op_id}");
    }
}

/// The history words an archive edit by its subkind, so a compress the crash cut off
/// must still read as one (#2263).
#[test]
fn a_compress_cut_off_by_a_crash_is_still_a_compress() {
    let crashed = Crashed::new();
    crashed.left("compress", OpKind::ArchiveEdit, ExecutionStatus::Running, None, false);
    let (_log, path, _dir) = crashed.relaunch();
    let op = read(&path, "compress");
    assert_eq!(op.execution_status, ExecutionStatus::Failed);
    assert_eq!(op.archive_subkind, Some(ArchiveSubkind::Compress));
}

/// A crash between a staged move's rows and the retraction of one of its sources leaves a journal
/// that never claims rollbackable: the move was never finalized, so it ends refused, whatever
/// the retraction had or hadn't taken back yet.
#[test]
fn a_move_that_crashed_around_a_staged_retraction_still_ends_not_rollbackable() {
    let crashed = Crashed::new();
    crashed.left("staged", OpKind::Move, ExecutionStatus::Running, None, false);
    let gone = crashed
        .writer
        .retract_sources(
            &OperationId::from_wire("staged"),
            crate::writer::SourceItem::on_volume(&test_volume_id("v"), vec![("/src".into(), "a.txt".into())]),
        )
        .expect("the retraction ran");
    assert_eq!(
        gone.rollback_unit, 1,
        "it took the staged row back, and the crash came after"
    );
    crashed.left(
        "staged-unretracted",
        OpKind::Move,
        ExecutionStatus::Running,
        None,
        false,
    );

    let (_log, path, _dir) = crashed.relaunch();

    for op_id in ["staged", "staged-unretracted"] {
        let op = read(&path, op_id);
        assert_eq!(
            (op.rollback_state, op.not_rollbackable_reason),
            (
                RollbackState::NotRollbackable,
                Some(NotRollbackableReason::JournalIncomplete)
            ),
            "{op_id}"
        );
    }
}

#[test]
fn an_interrupted_rollback_ends_but_never_becomes_rollbackable_and_its_original_is_the_reconciles_call() {
    let crashed = Crashed::new();
    crashed.left("op", OpKind::Move, ExecutionStatus::Done, None, false);
    crashed
        .writer
        .set_rollback_state(&OperationId::from_wire("op"), RollbackState::RollingBack)
        .expect("rolling back");
    // The inverse reversed the one row and crashed before it finalized.
    crashed.left("undo", OpKind::Move, ExecutionStatus::Running, Some("op"), false);

    let (_log, path, _dir) = crashed.relaunch();

    let undo = read(&path, "undo");
    assert_eq!(undo.execution_status, ExecutionStatus::Failed);
    assert_eq!(undo.ended_at, Some(STARTED));
    assert_eq!(
        (undo.rollback_state, undo.not_rollbackable_reason),
        (RollbackState::NotRollbackable, None),
        "it keeps what it opened with"
    );
    let op = read(&path, "op");
    assert_eq!(
        op.execution_status,
        ExecutionStatus::Done,
        "a finished op is never touched"
    );
    assert_eq!(
        op.rollback_state,
        RollbackState::PartiallyRolledBack,
        "the reconcile read the inverse's `done` row"
    );
}

#[test]
fn an_op_this_launch_journals_is_never_taken_for_an_interrupted_one() {
    // The step runs inside `open`, before the journal is published: an op the engine
    // opens afterwards stays running until it finalizes itself.
    let crashed = Crashed::new();
    crashed.left("stale", OpKind::Copy, ExecutionStatus::Running, None, false);
    let (log, path, _dir) = crashed.relaunch();

    let journal = log.journal_open(OpenOperation {
        op_id: OperationId::from_wire("fresh"),
        kind: OpKind::Copy,
        archive_subkind: None,
        initiator: Initiator::User,
        source_volume_id: Some(test_volume_id("v")),
        dest_volume_id: Some(test_volume_id("v")),
        item_count: 1,
        started_at: STARTED + 5,
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    });
    journal.record_items(vec![row(false)]);
    log.writer().expect("published").flush_blocking().expect("flush");

    assert_eq!(read(&path, "fresh").execution_status, ExecutionStatus::Running);
    assert_eq!(read(&path, "fresh").ended_at, None);
    assert_eq!(read(&path, "stale").execution_status, ExecutionStatus::Failed);
}

#[test]
fn a_finalize_that_landed_first_wins() {
    // `end_interrupted` only ever touches an op still queued or running.
    let crashed = Crashed::new();
    crashed.left("op", OpKind::Copy, ExecutionStatus::Running, None, false);
    crashed
        .writer
        .finalize_operation(FinalizeOperation {
            op_id: OperationId::from_wire("op"),
            execution_status: ExecutionStatus::Canceled,
            rollback_state: RollbackState::Rollbackable,
            not_rollbackable_reason: None,
            archive_subkind: None,
            search_coverage: SearchCoverage::Full,
            search_coverage_reason: None,
            ended_at: STARTED + 30,
            item_count: None,
            items_done: 1,
            items_skipped: None,
            items_brought_before: 0,
            bytes_total: 1,
            dev_summary: None,
            not_transferred: None,
        })
        .expect("finalize");

    crashed
        .writer
        .end_interrupted(
            &OperationId::from_wire("op"),
            Some((RollbackState::NotRollbackable, None)),
        )
        .expect("end");

    let op = read(&crashed.path, "op");
    assert_eq!(op.execution_status, ExecutionStatus::Canceled);
    assert_eq!(op.ended_at, Some(STARTED + 30));
    assert_eq!(op.rollback_state, RollbackState::Rollbackable);
}

#[test]
fn an_interrupted_op_ages_out_from_when_it_started() {
    let crashed = Crashed::new();
    crashed.left("op", OpKind::Copy, ExecutionStatus::Running, None, false);
    let (log, path, _dir) = crashed.relaunch();
    let writer = log.writer().expect("published");

    // A day past its start, a week's retention keeps it; a week and a day past, it goes.
    let day = 86_400;
    for (now, kept) in [(STARTED as u64 + day, true), (STARTED as u64 + 8 * day, false)] {
        writer
            .prune(PruneRequest {
                max_age_secs: Some(7 * day),
                max_size_bytes: None,
                now_secs: now,
                vacuum: false,
            })
            .expect("prune");
        writer.flush_blocking().expect("flush");
        let conn = open_read_connection(&path).expect("read connection");
        assert_eq!(
            read_operation(&conn, &test_op_id("op")).expect("read").is_some(),
            kept,
            "at {now}"
        );
    }
}

// ── What the person is told (#2670) ─────────────────────────────────────────

fn noted(run: &str, text: &str) -> JobNote {
    JobNote {
        run: test_op_id(run),
        text: text.to_string(),
    }
}

fn told(log: &OperationLog) -> Vec<(String, Option<JobNote>)> {
    let cut_off = log.take_interrupted().into_iter();
    let mut told: Vec<_> = cut_off
        .map(|op| (op.operation.map_or("waited".into(), |row| row.op_id), op.job))
        .collect();
    told.sort_by(|a, b| a.0.cmp(&b.0));
    told
}

#[test]
fn what_a_crash_cut_off_is_handed_out_once_and_never_at_a_later_open() {
    let crashed = Crashed::new();
    crashed.left("copy", OpKind::Copy, ExecutionStatus::Running, None, false);
    crashed
        .writer
        .note_job(&test_op_id("copy"), noted("copy", "a.txt to /dst"));
    crashed.left("old", OpKind::Move, ExecutionStatus::Running, None, false);

    let (log, path, _dir) = crashed.relaunch();
    let expected = [
        ("copy".to_string(), Some(noted("copy", "a.txt to /dst"))),
        ("old".to_string(), None),
    ];
    assert_eq!(told(&log), expected);
    assert_eq!(told(&log), [], "a second ask");

    // The next run crashes too, before anybody took a thing.
    log.writer().expect("published").shutdown();
    let next = OperationLog::detached();
    next.open(&path, &|_| None).expect("open");
    assert_eq!(told(&next), []);
}

#[test]
fn what_somebody_stopped_or_quit_over_is_not_handed_out() {
    let crashed = Crashed::new();
    for op_id in ["cancelled", "part-1", "part-2", "cut-off"] {
        crashed.left(op_id, OpKind::Copy, ExecutionStatus::Running, None, false);
    }
    for part in ["part-1", "part-2"] {
        crashed
            .writer
            .note_job(&test_op_id(part), noted("sync", "Left to Right"));
    }
    crashed.writer.note_stopped(&test_op_id("cancelled"));
    crashed.writer.note_stopped(&test_op_id("sync"));
    let (log, path, _dir) = crashed.relaunch();
    assert_eq!(told(&log), [("cut-off".to_string(), None)]);
    assert_eq!(read(&path, "cancelled").execution_status, ExecutionStatus::Failed);

    let quit = Crashed::new();
    quit.left("copy", OpKind::Copy, ExecutionStatus::Running, None, false);
    quit.writer.note_quit(std::time::Duration::from_secs(5));
    let (log, _path, _dir) = quit.relaunch();
    assert_eq!(told(&log), []);
}

/// The mark is the operation's own, so a quit doesn't silence a crash of a later run.
#[test]
fn a_crash_after_an_ordinary_quit_is_handed_out() {
    let crashed = Crashed::new();
    crashed.writer.note_quit(std::time::Duration::from_secs(5));
    crashed.left("later", OpKind::Copy, ExecutionStatus::Running, None, false);
    let (log, _path, _dir) = crashed.relaunch();
    assert_eq!(told(&log), [("later".to_string(), None)]);
}

#[test]
fn a_cut_off_rollback_says_what_it_was_undoing() {
    let crashed = Crashed::new();
    crashed.left("orig", OpKind::Move, ExecutionStatus::Done, None, false);
    crashed
        .writer
        .note_job(&test_op_id("orig"), noted("orig", "a.txt to /dst"));
    crashed.left("undo", OpKind::Move, ExecutionStatus::Running, Some("orig"), false);
    let (log, _path, _dir) = crashed.relaunch();
    let cut_off = log.take_interrupted();
    assert_eq!(cut_off.len(), 1);
    assert_eq!(cut_off[0].reverses, Some(OpKind::Move));
    assert_eq!(cut_off[0].job, Some(noted("undo", "a.txt to /dst")));
}

/// One the database didn't end stays for the next open, which would tell it again.
#[test]
fn one_that_could_not_be_ended_is_not_handed_out_yet() {
    let crashed = Crashed::new();
    crashed.left("copy", OpKind::Copy, ExecutionStatus::Running, None, false);
    crashed.writer.flush_blocking().expect("flush");
    let conn = open_write_connection(&crashed.path).expect("connection");
    conn.execute_batch(
        "CREATE TRIGGER refuses BEFORE UPDATE OF ended_at ON operations BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .expect("trigger");
    let (log, path, _dir) = crashed.relaunch();
    assert_eq!(told(&log), []);

    log.writer().expect("published").shutdown();
    conn.execute_batch("DROP TRIGGER refuses;").expect("drop");
    let next = OperationLog::detached();
    next.open(&path, &|_| None).expect("open");
    assert_eq!(told(&next), [("copy".to_string(), None)]);
}

/// A job in the queue has no row yet, and the person thinks that it's on its way all the same.
#[test]
fn what_still_waited_is_handed_out_once_after_what_had_begun() {
    let crashed = Crashed::new();
    for run in ["second", "third", "begins", "dropped"] {
        crashed.writer.note_job(&test_op_id(run), noted(run, run));
    }
    // One gets its turn, and one is taken out of the queue.
    crashed.left("begins", OpKind::Copy, ExecutionStatus::Running, None, false);
    crashed
        .writer
        .note_job(&test_op_id("begins"), noted("begins", "begins"));
    crashed.writer.note_stopped(&test_op_id("dropped"));

    let (log, path, _dir) = crashed.relaunch();
    let cut_off = log.take_interrupted();
    let said: Vec<_> = cut_off
        .iter()
        .map(|op| (op.operation.is_some(), op.job.as_ref().expect("a note").text.as_str()))
        .collect();
    assert_eq!(said, [(true, "begins"), (false, "second"), (false, "third")]);

    log.writer().expect("published").shutdown();
    let next = OperationLog::detached();
    next.open(&path, &|_| None).expect("open");
    assert_eq!(told(&next), []);
}

/// The crash came between a job's row and the note on it: one job, with the words it had in the queue.
#[test]
fn a_job_cut_off_right_as_it_began_is_told_once() {
    let crashed = Crashed::new();
    crashed
        .writer
        .note_job(&test_op_id("copy"), noted("copy", "a.txt to /dst"));
    crashed.left("copy", OpKind::Copy, ExecutionStatus::Running, None, false);
    let (log, _path, _dir) = crashed.relaunch();
    assert_eq!(told(&log), [("copy".to_string(), Some(noted("copy", "a.txt to /dst")))]);
}

#[test]
fn a_quit_over_waiting_jobs_says_nothing() {
    let crashed = Crashed::new();
    crashed.writer.note_job(&test_op_id("copy"), noted("copy", "a.txt"));
    crashed.writer.note_quit(std::time::Duration::from_secs(5));
    let (log, _path, _dir) = crashed.relaunch();
    assert_eq!(told(&log), []);
}
