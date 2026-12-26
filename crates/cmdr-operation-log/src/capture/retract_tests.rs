//! Taking back a staged write's rows (`OperationJournal::retract_sources`): the buffered ones and
//! the durable ones go, the op keeps its eligibility, and the tree summary stays exactly what
//! the surviving rows add up to.

use super::open_ops::RECORD_BATCH;
use super::*;
use crate::store::{open_read_connection, operation_log_db_path, read_operation, read_operation_items};
use crate::tree::summary::{aggregate_op, read_tree_dirs};
use crate::types::{EntryType, Initiator, ItemOutcome, OperationId, test_op_id};

pub(super) fn temp_writer() -> (tempfile::TempDir, OperationLogWriter, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = operation_log_db_path(dir.path());
    drop(crate::store::OperationLogStore::open(&path, &|_| None).expect("open store"));
    let writer = OperationLogWriter::spawn(&path).expect("spawn writer");
    (dir, writer, path)
}

pub(super) fn open_move(journal: &WriterJournal, op_id: &str) {
    journal.open(OpenOperation {
        op_id: OperationId::from_wire(op_id),
        kind: OpKind::Move,
        archive_subkind: None,
        initiator: Initiator::Agent,
        source_volume_id: Some("root".into()),
        dest_volume_id: Some("root".into()),
        item_count: 0,
        started_at: 1,
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    });
}

/// A staged file row: the source's own path, the destination it will live at.
pub(super) fn staged(seq: i64, src_dir: &str, name: &str, dest_dir: &str) -> JournalItem {
    JournalItem {
        seq,
        entry_type: EntryType::File,
        row_role: RowRole::RollbackUnit,
        source_volume_id: "root".into(),
        source_dir: src_dir.into(),
        source_name: name.into(),
        dest_volume_id: Some("root".into()),
        dest_dir: Some(dest_dir.into()),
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

/// One picked item in `/src`, as the engine names it to a retraction.
fn picked(name: &str) -> Vec<(String, String)> {
    vec![("/src".to_string(), name.to_string())]
}

pub(super) fn done() -> FinalizeInputs {
    FinalizeInputs {
        execution_status: ExecutionStatus::Done,
        kind: OpKind::Move,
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

/// The names the op's rows still carry, sorted.
fn survivors(path: &std::path::Path, op_id: &str) -> Vec<String> {
    let conn = open_read_connection(path).expect("read conn");
    let mut names: Vec<String> = read_operation_items(&conn, &test_op_id(op_id), 10_000)
        .expect("items")
        .into_iter()
        .map(|item| item.source_name)
        .collect();
    names.sort();
    names
}

#[test]
fn a_retracted_source_leaves_the_op_rollbackable_with_only_the_rows_that_landed() {
    let (_dir, writer, path) = temp_writer();
    let journal = WriterJournal::stepped(writer.clone());
    let op = OperationId::from_wire("op-retract");
    open_move(&journal, "op-retract");

    // Some of the clashing source's rows are durable and some still buffered when the
    // retraction comes: it has to take back both kinds.
    let clash = |range: std::ops::Range<i64>| -> Vec<JournalItem> {
        range
            .map(|i| staged(i, "/src/album/disc", &format!("t{i}.flac"), "/dst/album/disc"))
            .collect()
    };
    journal.record_items(&op, clash(0..40));
    journal.record_items(&op, vec![staged(40, "/src", "kept.txt", "/dst")]);
    journal.flush_by_timer();
    journal.record_items(&op, clash(41..60));

    assert_eq!(
        journal.retract_sources(&op, "root", picked("album")),
        Some(vec![59]),
        "every row of the source, durable and buffered"
    );
    journal.finalize(&op, done());
    writer.flush_blocking().expect("flush");

    assert_eq!(survivors(&path, "op-retract"), vec!["kept.txt"]);
    let conn = open_read_connection(&path).expect("read conn");
    let row = read_operation(&conn, &test_op_id("op-retract"))
        .expect("read")
        .expect("row");
    assert_eq!(
        row.rollback_state,
        RollbackState::Rollbackable,
        "a retraction counted as a dropped row would read journal_incomplete"
    );
    assert_eq!(row.not_rollbackable_reason, None);
    assert_eq!(
        read_tree_dirs(&conn, &test_op_id("op-retract")).expect("summary"),
        aggregate_op(&conn, &test_op_id("op-retract")).expect("aggregate"),
        "the summary moved in the retraction's own transaction"
    );
}

#[test]
fn a_retraction_stops_at_the_end_of_the_name_and_the_edge_of_the_volume() {
    let (_dir, writer, path) = temp_writer();
    let journal = WriterJournal::stepped(writer.clone());
    let op = OperationId::from_wire("op-edge");
    open_move(&journal, "op-edge");

    let other_volume = JournalItem {
        source_volume_id: "other".into(),
        ..staged(3, "/src/album", "x.txt", "/dst/album")
    };
    journal.record_items(
        &op,
        vec![
            staged(0, "/src/album", "a.txt", "/dst/album"),
            staged(1, "/src/album2", "b.txt", "/dst/album2"),
            staged(2, "/src", "album.txt", "/dst"),
            other_volume,
        ],
    );
    journal.flush_by_timer();
    assert!(journal.retract_sources(&op, "root", picked("album")).is_some());
    journal.finalize(&op, done());
    writer.flush_blocking().expect("flush");

    assert_eq!(
        survivors(&path, "op-edge"),
        vec!["album.txt", "b.txt", "x.txt"],
        "`album2`, `album.txt`, and another volume's `album` are other items"
    );
}

#[test]
fn retracting_a_source_nothing_recorded_changes_nothing() {
    let (_dir, writer, path) = temp_writer();
    let journal = WriterJournal::stepped(writer.clone());
    let op = OperationId::from_wire("op-none");
    open_move(&journal, "op-none");
    journal.record_items(&op, vec![staged(0, "/src", "a.txt", "/dst")]);
    journal.flush_by_timer();

    assert_eq!(
        journal.retract_sources(&op, "root", picked("nowhere")),
        Some(vec![0]),
        "nothing matched, and it says so"
    );
    journal.finalize(&op, done());
    writer.flush_blocking().expect("flush");

    assert_eq!(survivors(&path, "op-none"), vec!["a.txt"]);
    let conn = open_read_connection(&path).expect("read conn");
    let row = read_operation(&conn, &test_op_id("op-none"))
        .expect("read")
        .expect("row");
    assert_eq!(row.rollback_state, RollbackState::Rollbackable);
}

#[test]
fn a_retraction_the_writer_cant_make_is_reported_so_the_caller_voids_the_op() {
    let (_dir, writer, _path) = temp_writer();
    let journal = WriterJournal::stepped(writer.clone());
    let op = OperationId::from_wire("op-gone");
    open_move(&journal, "op-gone");
    writer.shutdown();

    assert!(
        journal.retract_sources(&op, "root", picked("album")).is_none(),
        "a writer that's gone can't say the rows are gone"
    );
}

#[test]
fn a_retracted_folder_row_marks_the_summary_unbuilt_rather_than_leaving_it_wrong() {
    let (_dir, writer, path) = temp_writer();
    let journal = WriterJournal::stepped(writer.clone());
    let op = OperationId::from_wire("op-dir");
    open_move(&journal, "op-dir");
    let folder = JournalItem {
        entry_type: EntryType::Dir,
        ..staged(0, "/src", "album", "/dst")
    };
    journal.record_items(&op, vec![folder, staged(1, "/src/album", "a.txt", "/dst/album")]);
    journal.flush_by_timer();
    // A folder's own `self_seq` can't be unset by a delta.
    assert!(journal.retract_sources(&op, "root", picked("album")).is_some());
    journal.finalize(&op, done());
    writer.flush_blocking().expect("flush");

    let conn = open_read_connection(&path).expect("read conn");
    assert!(survivors(&path, "op-dir").is_empty());
    let state: Option<String> = conn
        .query_row(
            "SELECT tree_summary FROM operations WHERE op_id = 'op-dir'",
            [],
            |row| row.get(0),
        )
        .expect("op row");
    assert_eq!(state, None, "unbuilt: the next open rebuilds it from the rows");
}

/// The same edges as the durable cell, with every row still in the journal's buffer: what
/// `SourceItems::covering` decides.
#[test]
fn a_retraction_stops_at_the_end_of_the_name_and_the_edge_of_the_volume_in_the_buffer_too() {
    let (_dir, writer, path) = temp_writer();
    let journal = WriterJournal::stepped(writer.clone());
    let op = OperationId::from_wire("op-edge-buffered");
    open_move(&journal, "op-edge-buffered");
    let other_volume = JournalItem {
        source_volume_id: "other".into(),
        ..staged(3, "/src/album", "x.txt", "/dst/album")
    };
    journal.record_items(
        &op,
        vec![
            staged(0, "/src/album", "a.txt", "/dst/album"),
            staged(1, "/src/album2", "b.txt", "/dst/album2"),
            staged(2, "/src", "album.txt", "/dst"),
            other_volume,
        ],
    );

    assert_eq!(journal.retract_sources(&op, "root", picked("album")), Some(vec![1]));
    journal.finalize(&op, done());
    writer.flush_blocking().expect("flush");

    assert_eq!(
        survivors(&path, "op-edge-buffered"),
        vec!["album.txt", "b.txt", "x.txt"]
    );
}

/// A retraction on one thread against batches another thread is sending: the rows of the
/// retracted source are all gone however the two interleave, since the journal sends in the order
/// it decided (`send_order`).
#[test]
fn a_retraction_on_another_thread_never_lets_a_batch_land_after_it() {
    // One store and writer for every round, one op per round. The cost is row inserts (about
    // 50 µs each on macOS, 4x that on Windows, where 2,048 rows a round times 20 rounds hit the
    // 8 s timeout), so a round sends ONE full batch: the only drain a retraction can race, and it
    // carries the source's still-buffered rows with it.
    let (_dir, writer, path) = temp_writer();
    let journal = Arc::new(WriterJournal::new(writer.clone()));
    for round in 0..20 {
        let op_name = format!("op-threads-{round}");
        let op = OperationId::from_wire(&op_name);
        open_move(&journal, &op_name);
        // The source's rows are recorded and their record calls have returned; the other thread
        // is still filling batches that will drain the shared buffer.
        journal.record_items(
            &op,
            (0..5)
                .map(|i| staged(i, "/src/album", &format!("a{i}"), "/dst/album"))
                .collect(),
        );
        let filler = {
            let (journal, op) = (journal.clone(), op.clone());
            std::thread::spawn(move || {
                for batch in 0..1 {
                    let rows = (0..RECORD_BATCH as i64)
                        .map(|i| {
                            staged(
                                100 + batch * 1000 + i,
                                "/src/other",
                                &format!("f{batch}-{i}"),
                                "/dst/other",
                            )
                        })
                        .collect();
                    journal.record_items(&op, rows);
                }
            })
        };
        assert!(
            journal.retract_sources(&op, "root", picked("album")).is_some(),
            "round {round}"
        );
        filler.join().expect("the filler finished");
        journal.finalize(&op, done());
        writer.flush_blocking().expect("flush");

        let left = survivors(&path, &op_name);
        assert!(
            left.iter().all(|name| !name.starts_with('a')),
            "round {round}: an album row survived"
        );
        assert_eq!(
            left.len(),
            RECORD_BATCH,
            "round {round}: the other source keeps every row"
        );
    }
}

/// Many sources go in one retraction, each answering for its own rows, durable and buffered alike;
/// one with no rows says zero beside the others.
#[test]
fn one_retraction_takes_back_many_sources_and_counts_each() {
    let (_dir, writer, path) = temp_writer();
    let journal = WriterJournal::stepped(writer.clone());
    let op = OperationId::from_wire("op-many");
    open_move(&journal, "op-many");
    journal.record_items(
        &op,
        vec![
            staged(0, "/src", "one.txt", "/dst"),
            staged(1, "/src/album", "a.txt", "/dst/album"),
            staged(2, "/src/album/disc", "b.txt", "/dst/album/disc"),
            staged(3, "/src", "kept.txt", "/dst"),
        ],
    );
    journal.flush_by_timer();
    journal.record_items(
        &op,
        vec![
            staged(4, "/src/album/disc", "c.txt", "/dst/album/disc"),
            staged(5, "/src/kept", "one.txt", "/dst/kept"),
        ],
    );

    let sources = ["one.txt", "album", "nowhere"].map(picked).concat();
    assert_eq!(journal.retract_sources(&op, "root", sources), Some(vec![1, 3, 0]));
    journal.finalize(&op, done());
    writer.flush_blocking().expect("flush");

    assert_eq!(survivors(&path, "op-many"), vec!["kept.txt", "one.txt"]);
    let conn = open_read_connection(&path).expect("read conn");
    let row = read_operation(&conn, &test_op_id("op-many"))
        .expect("read")
        .expect("row");
    assert_eq!(row.rollback_state, RollbackState::Rollbackable);
    assert_eq!(
        read_tree_dirs(&conn, &test_op_id("op-many")).expect("summary"),
        aggregate_op(&conn, &test_op_id("op-many")).expect("aggregate")
    );
}
