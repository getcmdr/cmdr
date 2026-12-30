//! Credits through the writer: before the row, after it, and with none to come.

use cmdr_fs::volume::root_volume_id;
use std::sync::atomic::{AtomicBool, Ordering};

use super::attribution::{HeldAttributions, MAX_HELD, apply_open_credited};
use super::tests::fresh;
use super::*;
use crate::OperationLog;
use crate::capture::FinalizeInputs;
use crate::query::{OperationSearchFilters, get_operation, recent_operations, search_operations};
use crate::store::{open_read_connection, operation_log_db_path, read_operation};

fn agent(n: u32) -> OperationAgent {
    OperationAgent {
        id: format!("{n:032x}"),
        name: format!("test-agent-{n}"),
        verified: n.is_multiple_of(2),
        client_name: Some(format!("Test client {n}")),
    }
}

fn op(id: &str) -> OperationId {
    OperationId::from_wire(id)
}

fn header(id: &str, started_at: i64) -> OpenOperation {
    OpenOperation {
        op_id: op(id),
        kind: OpKind::CreateFolder,
        archive_subkind: None,
        initiator: Initiator::AiClient,
        source_volume_id: Some(root_volume_id()),
        dest_volume_id: None,
        item_count: 1,
        started_at,
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    }
}

fn finish(writer: &OperationLogWriter, id: &str, ended_at: i64) {
    writer
        .finalize_operation(FinalizeOperation {
            op_id: op(id),
            execution_status: ExecutionStatus::Done,
            rollback_state: RollbackState::Rollbackable,
            not_rollbackable_reason: None,
            archive_subkind: None,
            search_coverage: SearchCoverage::Full,
            search_coverage_reason: None,
            ended_at,
            item_count: None,
            items_done: 1,
            items_skipped: None,
            bytes_total: 0,
            dev_summary: None,
            not_transferred: None,
        })
        .expect("finalize");
}

fn credited(conn: &Connection, id: &str) -> Option<OperationAgent> {
    read_operation(conn, &op(id)).expect("read").expect("the row").agent
}

#[test]
fn a_credit_lands_whether_it_comes_after_the_row_or_long_before() {
    let (store, writer, _dir) = fresh();
    writer.open_operation(header("after", 1)).expect("open");
    writer.attribute_operation(&op("after"), agent(1)).expect("credit");
    // A queued operation: credited at its start, its row opened only when it runs.
    writer.attribute_operation(&op("queued"), agent(2)).expect("credit");
    writer.open_operation(header("between", 2)).expect("open");
    writer.open_operation(header("queued", 3)).expect("open");
    writer.flush_blocking().expect("flush");

    assert_eq!(credited(store.conn(), "after"), Some(agent(1)));
    assert_eq!(credited(store.conn(), "queued"), Some(agent(2)));
    assert_eq!(credited(store.conn(), "between"), None, "nobody credited this one");
}

#[test]
fn every_read_carries_the_agent_and_one_agents_operations_can_be_asked_for() {
    let (store, writer, _dir) = fresh();
    for (n, id) in ["a", "b", "c"].into_iter().enumerate() {
        writer.open_operation(header(id, n as i64)).expect("open");
        finish(&writer, id, n as i64);
    }
    writer.attribute_operation(&op("a"), agent(1)).expect("credit");
    writer.attribute_operation(&op("b"), agent(2)).expect("credit");
    writer.flush_blocking().expect("flush");
    let conn = store.conn();

    let feed = recent_operations(conn, 10, 0).expect("feed");
    let agents: Vec<_> = feed.into_iter().map(|row| row.agent).collect();
    assert_eq!(agents, [None, Some(agent(2)), Some(agent(1))]);
    let detail = get_operation(conn, &op("a"), 10, 0).expect("get").expect("the op");
    assert_eq!(detail.operation.agent, Some(agent(1)));

    let of = |id: String| {
        let filters = OperationSearchFilters {
            agent_id: Some(id),
            ..OperationSearchFilters::default()
        };
        let rows = search_operations(conn, &filters, 10, 0).expect("search");
        rows.into_iter().map(|row| row.op_id).collect::<Vec<_>>()
    };
    assert_eq!(of(agent(2).id), ["b"]);
    assert!(of(agent(3).id).is_empty());
}

/// The self-declared name crosses under a name of its own, never as the agent's.
#[test]
fn the_wire_keeps_the_proven_name_and_the_claim_apart() {
    assert_eq!(
        serde_json::to_value(agent(1)).expect("wire"),
        serde_json::json!({
            "id": agent(1).id, "name": "test-agent-1", "verified": false, "clientName": "Test client 1",
        })
    );
}

#[test]
fn both_prunes_take_the_credit_with_the_operation() {
    let (store, writer, _dir) = fresh();
    let prune = |max_age_secs, max_size_bytes| {
        writer
            .prune(PruneRequest {
                max_age_secs,
                max_size_bytes,
                now_secs: 1_000,
                vacuum: false,
            })
            .expect("prune");
        writer.flush_blocking().expect("flush");
    };
    let credits = || -> Vec<String> {
        let mut stmt = store
            .conn()
            .prepare("SELECT op_id FROM operation_agents ORDER BY op_id")
            .expect("query");
        let rows = stmt.query_map([], |row| row.get(0)).expect("rows");
        rows.collect::<Result<_, _>>().expect("rows")
    };
    for (id, at) in [("old", 1), ("recent", 990)] {
        writer.open_operation(header(id, at)).expect("open");
        writer.attribute_operation(&op(id), agent(1)).expect("credit");
        finish(&writer, id, at);
    }
    assert_eq!(credits(), ["old", "recent"]);

    prune(Some(100), None);
    assert_eq!(credits(), ["recent"], "the age prune");
    prune(None, Some(1));
    assert!(credits().is_empty(), "the size prune");
}

/// Recording switched off, and an operation cancelled in the queue, both mean no row: the
/// credit then goes nowhere, quietly, and an operation recorded later is untouched by it.
#[test]
fn with_recording_off_a_credit_stores_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = operation_log_db_path(dir.path());
    let log = OperationLog::detached();
    log.open(&path, &|_| None).expect("open");
    let writer = log.writer().expect("writer");
    let run = |id: &str| {
        writer.attribute_operation(&op(id), agent(1)).expect("credit");
        log.journal_open(header(id, 1)).finalize(FinalizeInputs {
            execution_status: ExecutionStatus::Done,
            kind: OpKind::CreateFolder,
            archive_subkind: None,
            net_new: false,
            ended_at: 1,
            item_count: None,
            items_done: 1,
            items_skipped: None,
            landed: 1,
            bytes_total: 0,
            dev_summary: None,
        });
        writer.attribute_operation(&op(id), agent(1)).expect("credit");
    };
    log.set_recording(false);
    run("off");
    log.set_recording(true);
    run("on");
    writer.flush_blocking().expect("flush");

    let conn = open_read_connection(&path).expect("read");
    let rows = |table: &str| -> Vec<String> {
        let mut stmt = conn.prepare(&format!("SELECT op_id FROM {table}")).expect("query");
        let ids = stmt.query_map([], |row| row.get(0)).expect("rows");
        ids.collect::<Result<_, _>>().expect("rows")
    };
    assert_eq!(rows("operations"), ["on"]);
    assert_eq!(rows("operation_agents"), ["on"]);
}

#[test]
fn a_released_credit_is_dropped_and_the_caller_hears_when_the_rest_is_stored() {
    let (store, writer, _dir) = fresh();
    writer.attribute_operation(&op("cancelled"), agent(1)).expect("credit");
    writer.open_operation(header("ran", 1)).expect("open");
    writer.attribute_operation(&op("ran"), agent(2)).expect("credit");
    let stored = Arc::new(AtomicBool::new(false));
    let path = writer.db_path().to_path_buf();
    let heard = Arc::clone(&stored);
    writer
        .release_attributions(
            vec![op("cancelled"), op("ran")],
            Box::new(move || {
                let conn = open_read_connection(&path).expect("read");
                heard.store(credited(&conn, "ran") == Some(agent(2)), Ordering::SeqCst);
            }),
        )
        .expect("release");
    writer.open_operation(header("cancelled", 2)).expect("open");
    writer.flush_blocking().expect("flush");

    assert!(stored.load(Ordering::SeqCst), "the credit was stored by then");
    assert_eq!(credited(store.conn(), "ran"), Some(agent(2)), "a stored credit stays");
    assert_eq!(
        credited(store.conn(), "cancelled"),
        None,
        "nothing was held for it anymore"
    );
}

/// A credit the store can't take costs the operation nothing: its row opens and ends, and it reads
/// back whole, so it can still be undone.
#[test]
fn a_credit_that_cant_be_stored_never_costs_the_operation_its_row() {
    let (store, writer, _dir) = fresh();
    store
        .conn()
        .execute_batch("DROP TABLE operation_agents;")
        .expect("break the table");
    writer.attribute_operation(&op("before"), agent(1)).expect("credit");
    writer.open_operation(header("before", 1)).expect("open");
    writer.attribute_operation(&op("before"), agent(1)).expect("credit");
    finish(&writer, "before", 2);

    let row = read_operation(store.conn(), &op("before"))
        .expect("credits that can't be read never hide the operation")
        .expect("the row");
    assert_eq!(row.execution_status, ExecutionStatus::Done);
    assert_eq!(row.rollback_state, RollbackState::Rollbackable);
    assert_eq!(row.agent, None);
}

/// Room for the operation's row and none for its credit: the credit is what goes. SQLite ends the
/// whole transaction on a full disk, the row in it included.
#[test]
fn a_disk_too_full_for_the_credit_still_takes_the_operation() {
    let (store, writer, _dir) = fresh();
    writer.shutdown();
    let conn = open_write_connection(writer.db_path()).expect("the writer's own kind of connection");
    let pages: i64 = conn
        .query_row("PRAGMA page_count", [], |row| row.get(0))
        .expect("page count");
    conn.query_row(&format!("PRAGMA max_page_count = {pages}"), [], |_| Ok(()))
        .expect("no page more");
    let wants_pages = OperationAgent {
        client_name: Some("x".repeat(100_000)),
        ..agent(1)
    };

    apply_open_credited(&conn, &header("full", 1), Some(wants_pages)).expect("the row opens");

    assert_eq!(credited(store.conn(), "full"), None);
}

/// The host releases from the queue's own announcement, which a person's Cancel stands behind. A
/// writer that's far behind (another program holds the file) says so at once.
#[test]
fn a_release_never_waits_for_a_writer_that_is_behind() {
    let (_store, writer, _dir) = fresh();
    let (busy, is_busy) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let block = Box::new(move || {
        let _ = busy.send(());
        let _ = wait.recv();
    });
    assert!(
        writer
            .release_attributions(Vec::new(), block)
            .expect("the writer is up")
    );
    is_busy.recv().expect("the writer is at it");
    let release = || {
        writer
            .release_attributions(vec![op("over")], Box::new(|| ()))
            .expect("the writer is up")
    };

    // One that waited would never come back: nothing moves until `go`.
    let taken = std::iter::repeat_with(release).take_while(|taken| *taken).count();

    assert_eq!(taken, CHANNEL_CAPACITY);
    go.send(()).expect("let the writer go on");
    writer.flush_blocking().expect("flush");
    assert!(release(), "asked again later, it's taken");
}

#[test]
fn held_credits_stay_within_their_bound_and_the_oldest_goes_first() {
    let mut held = HeldAttributions::new();
    for n in 0..MAX_HELD + 3 {
        held.hold(op(&format!("{n:08}")), agent(1));
    }
    assert_eq!(held.len(), MAX_HELD);
    assert_eq!(held.take(&op("00000002")), None);
    assert_eq!(held.take(&op("00000003")), Some(agent(1)));
}
