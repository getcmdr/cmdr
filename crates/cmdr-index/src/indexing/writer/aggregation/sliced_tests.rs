//! Tests for the sliced subtree aggregate (`pending_rollups/subtree_jobs.rs`) and
//! the empty index's ledger pay, the two halves of #1499: a first `C:` index held
//! the writer 42 s in one `ComputeSubtreeAggregates` and 51 s in the ledger heal's
//! full aggregate, and live changes waited behind both.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::tests::{dir_row, file_row};
use crate::indexing::store::{IndexStore, ROOT_ID};
use crate::indexing::stress_test_helpers::check_db_consistency;
use crate::indexing::writer::pending_rollups::INLINE_DIRS;
use crate::indexing::writer::tests::{flush_and_wait_for_a_drain_slice, settle_the_writer, setup_db};
use crate::indexing::writer::{IndexWriter, WriteMessage};

const MIDS: i64 = 50;
const SUBS: i64 = 50;
const BIG: i64 = 10;

fn mid(index: i64) -> i64 {
    1_000 + index
}

fn sub(mid_index: i64, index: i64) -> i64 {
    100_000 + mid_index * 1_000 + index * 2
}

/// `big` under the root, `MIDS` folders in it, `SUBS` in each of those, one file
/// of 10 bytes in every sub: 2,551 folders, past [`INLINE_DIRS`]. All listed, and
/// no `dir_stats` yet, the state a walk's rows are in when its aggregate arrives.
fn a_walked_subtree_past_the_inline_limit(writer: &IndexWriter) {
    let mut rows = vec![dir_row(BIG, ROOT_ID, "big")];
    let mut listed = vec![ROOT_ID, BIG];
    for m in 0..MIDS {
        rows.push(dir_row(mid(m), BIG, &format!("mid-{m}")));
        listed.push(mid(m));
        for s in 0..SUBS {
            let id = sub(m, s);
            rows.push(dir_row(id, mid(m), &format!("sub-{s}")));
            rows.push(file_row(id + 1, id, "leaf", 10));
            listed.push(id);
        }
    }
    assert!(
        listed.len() - 1 > INLINE_DIRS,
        "the fixture must be past the inline limit"
    );
    writer.send(WriteMessage::InsertEntriesV2(rows)).unwrap();
    writer
        .send(WriteMessage::MarkDirsListed { ids: listed, epoch: 1 })
        .unwrap();
    writer.flush_blocking().unwrap();
}

fn bytes_on_disk(conn: &rusqlite::Connection) -> u64 {
    conn.query_row(
        "SELECT COALESCE(SUM(logical_size), 0) FROM entries WHERE is_directory = 0",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

/// **The #1499 guard: a huge subtree's aggregate doesn't hold the writer.** The
/// message returns at once, and the work runs in steps a waiting message can cut
/// in between. Read off the gauges, not a stopwatch alone: the steps ran, and the
/// settle gave the writer back between them.
#[test]
fn a_subtree_past_the_inline_limit_is_aggregated_in_steps_and_lands_exact() {
    let (db_path, _dir) = setup_db();
    let writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).unwrap();
    a_walked_subtree_past_the_inline_limit(&writer);
    let gauges = writer.rollup_gauges();
    gauges.set_slice_for_test(Duration::from_nanos(1));
    gauges.yield_always.store(true, Ordering::Relaxed);

    let sent = Instant::now();
    writer
        .send(WriteMessage::ComputeSubtreeAggregates { root_id: BIG })
        .unwrap();
    writer.flush_blocking().unwrap();
    let message_took = sent.elapsed();

    let mut flushes = 0;
    while gauges.owed.load(Ordering::Relaxed) > 0 {
        flush_and_wait_for_a_drain_slice(&writer);
        flushes += 1;
        assert!(flushes <= 100, "every slice makes progress");
    }
    gauges.yield_always.store(false, Ordering::Relaxed);
    settle_the_writer(&writer);

    let steps = gauges.subtree_steps.load(Ordering::Relaxed);
    assert!(
        steps >= 4,
        "listing and computing 2,551 folders takes several steps, ran {steps}"
    );
    assert!(
        gauges.yields.load(Ordering::Relaxed) >= 2,
        "the settle gave the writer back between steps"
    );
    assert!(
        message_took < Duration::from_secs(5),
        "the message only queues the job ({message_took:?})"
    );
    let conn = IndexStore::open_read_connection(&db_path).unwrap();
    check_db_consistency(&conn);
    let big = IndexStore::get_dir_stats_by_id(&conn, BIG).unwrap().unwrap();
    assert_eq!(
        (
            big.recursive_logical_size,
            big.recursive_file_count,
            big.recursive_dir_count,
            big.min_subtree_epoch
        ),
        (
            (MIDS * SUBS * 10) as u64,
            (MIDS * SUBS) as u64,
            (MIDS + MIDS * SUBS) as u64,
            1
        ),
    );
    let root = IndexStore::get_dir_stats_by_id(&conn, ROOT_ID).unwrap().unwrap();
    assert_eq!(
        root.recursive_logical_size,
        bytes_on_disk(&conn),
        "the root's parent roll-up ran"
    );

    writer.shutdown();
}

/// **Live changes between the steps, and failed commits, still end exact.** One
/// step per iteration, the first two settles' transactions fail (so their steps
/// run again), and between steps: a reaped subtree, a file typed into a folder, a
/// new folder, a folder moved to another mid and one moved OUT of the subtree,
/// and a file deleted. Once nothing is owed, every folder must equal a
/// from-scratch computation.
#[test]
fn live_changes_between_the_steps_and_failed_commits_still_end_exact() {
    let (db_path, _dir) = setup_db();
    let writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).unwrap();
    // A sibling outside the job, for the move out.
    writer
        .send(WriteMessage::InsertEntriesV2(vec![dir_row(20, ROOT_ID, "elsewhere")]))
        .unwrap();
    a_walked_subtree_past_the_inline_limit(&writer);
    writer
        .send(WriteMessage::ComputeSubtreeAggregates { root_id: 20 })
        .unwrap();
    settle_the_writer(&writer);
    let gauges = writer.rollup_gauges();
    gauges.set_slice_for_test(Duration::from_nanos(1));
    gauges.yield_always.store(true, Ordering::Relaxed);
    gauges.fail_commits.store(2, Ordering::Relaxed);

    writer
        .send(WriteMessage::ComputeSubtreeAggregates { root_id: BIG })
        .unwrap();
    let live = vec![
        WriteMessage::DeleteSubtreeById(sub(0, 0)),
        WriteMessage::UpsertEntryV2 {
            parent_id: sub(1, 1),
            name: "typed-just-now.txt".to_string(),
            is_directory: false,
            is_symlink: false,
            logical_size: Some(7),
            physical_size: Some(7),
            modified_at: None,
            inode: None,
            nlink: None,
            tags: Vec::new(),
        },
        WriteMessage::UpsertEntryV2 {
            parent_id: mid(2),
            name: "new-folder".to_string(),
            is_directory: true,
            is_symlink: false,
            logical_size: None,
            physical_size: None,
            modified_at: None,
            inode: None,
            nlink: None,
            tags: Vec::new(),
        },
        WriteMessage::MoveEntryV2 {
            entry_id: sub(3, 3),
            new_parent_id: mid(4),
            new_name: "moved-sub".to_string(),
        },
        WriteMessage::MoveEntryV2 {
            entry_id: sub(5, 5),
            new_parent_id: 20,
            new_name: "moved-out".to_string(),
        },
        WriteMessage::DeleteEntryById(sub(6, 6) + 1),
    ];
    for message in live {
        writer.send(message).unwrap();
        flush_and_wait_for_a_drain_slice(&writer);
    }
    assert!(
        gauges.owed.load(Ordering::Relaxed) > 0,
        "the live changes landed mid-job"
    );

    let mut flushes = 0;
    while gauges.owed.load(Ordering::Relaxed) > 0 {
        flush_and_wait_for_a_drain_slice(&writer);
        flushes += 1;
        assert!(flushes <= 200, "every slice makes progress");
    }
    gauges.yield_always.store(false, Ordering::Relaxed);
    settle_the_writer(&writer);

    assert_eq!(
        gauges.fail_commits.load(Ordering::Relaxed),
        0,
        "both failed commits ran"
    );
    let conn = IndexStore::open_read_connection(&db_path).unwrap();
    check_db_consistency(&conn);
    let root = IndexStore::get_dir_stats_by_id(&conn, ROOT_ID).unwrap().unwrap();
    assert_eq!(root.recursive_logical_size, bytes_on_disk(&conn));

    writer.shutdown();
}

/// A backfill that arrives while a job is owed waits for it: every folder the job
/// hasn't reached reads as missing, and backfilling them would be the whole job in
/// one message. It still runs, and the result is exact.
#[test]
fn a_backfill_waits_for_the_owed_job() {
    let (db_path, _dir) = setup_db();
    let writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).unwrap();
    a_walked_subtree_past_the_inline_limit(&writer);
    let gauges = writer.rollup_gauges();
    gauges.set_slice_for_test(Duration::from_nanos(1));
    gauges.yield_always.store(true, Ordering::Relaxed);

    writer
        .send(WriteMessage::ComputeSubtreeAggregates { root_id: BIG })
        .unwrap();
    writer.send(WriteMessage::BackfillMissingDirStats).unwrap();
    writer.flush_blocking().unwrap();
    let conn = IndexStore::open_read_connection(&db_path).unwrap();
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM dir_stats", [], |row| row.get(0))
        .unwrap();
    assert!(
        rows < (MIDS * SUBS),
        "the backfill didn't fill the job's folders in one message (dir_stats holds {rows})"
    );

    gauges.yield_always.store(false, Ordering::Relaxed);
    settle_the_writer(&writer);
    settle_the_writer(&writer);
    check_db_consistency(&conn);

    writer.shutdown();
}

/// **An index that started empty is paid without a full rebuild** (#1499: the
/// heal's full aggregate held a first `C:` index 51 s). Its rows are this
/// session's own exact work, so the marker lands once the roll-ups settle.
#[test]
fn an_empty_index_is_paid_without_a_full_aggregate() {
    let (db_path, _dir) = setup_db();
    let writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).unwrap();
    writer
        .send(WriteMessage::ArmLedgerHealLatch { empty_index: true })
        .unwrap();
    a_walked_subtree_past_the_inline_limit(&writer);
    writer
        .send(WriteMessage::ComputeSubtreeAggregates { root_id: BIG })
        .unwrap();
    writer.send(WriteMessage::PayLedgerIfUnpaid).unwrap();
    settle_the_writer(&writer);
    settle_the_writer(&writer);

    assert_eq!(writer.take_last_full_aggregate_ms(), None, "no full aggregate ran");
    let conn = IndexStore::open_read_connection(&db_path).unwrap();
    assert!(
        IndexStore::ledger_heal_done(&conn).unwrap(),
        "and the ledger is marked paid"
    );
    check_db_consistency(&conn);

    writer.shutdown();
}

/// A bulk window's suppressed propagation is real debt, even on an index that
/// started empty: after `MarkLedgerUnpaid` the pay runs the full aggregate.
#[test]
fn a_bulk_window_on_an_empty_index_still_pays_in_full() {
    let (db_path, _dir) = setup_db();
    let writer = IndexWriter::spawn(&db_path, crate::NoopEventSink::shared()).unwrap();
    writer
        .send(WriteMessage::ArmLedgerHealLatch { empty_index: true })
        .unwrap();
    writer
        .send(WriteMessage::InsertEntriesV2(vec![
            dir_row(BIG, ROOT_ID, "big"),
            file_row(11, BIG, "f", 400),
        ]))
        .unwrap();
    writer.send(WriteMessage::MarkLedgerUnpaid).unwrap();
    writer.send(WriteMessage::PayLedgerIfUnpaid).unwrap();
    settle_the_writer(&writer);

    assert!(
        writer.take_last_full_aggregate_ms().is_some(),
        "the debt is paid by a full aggregate"
    );
    let conn = IndexStore::open_read_connection(&db_path).unwrap();
    assert!(IndexStore::ledger_heal_done(&conn).unwrap());
    check_db_consistency(&conn);

    writer.shutdown();
}
