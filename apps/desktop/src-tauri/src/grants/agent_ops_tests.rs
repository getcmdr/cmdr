//! `AgentOps`: an entry lives from the credit until its operation is over and the journal holds what
//! it was going to, and the map stays within its bound whatever never ends.

use cmdr_operation_log::store::{open_read_connection, operation_log_db_path, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId};
use cmdr_operation_log::writer::{OpenOperation, OperationLogWriter};
use cmdr_operations::testing::QueuedOperationFixture;

use super::*;
use crate::test_support::TestDir;

fn agent(n: u8) -> AgentId {
    format!("{n:032x}").parse().expect("an id")
}

fn op(id: &str) -> OperationId {
    OperationId::from_wire(id)
}

/// A real queue with one operation running and one waiting, and its rows.
fn parked(tag: &str) -> (cmdr_operations::Operations, QueuedOperationFixture) {
    let log = cmdr_operations::testing::TestOperationLog::opened(tag);
    let engine = crate::operations_host::test_engine_journaling_into(&log);
    let fixture = QueuedOperationFixture::park_on(&engine, tag);
    (engine, fixture)
}

#[tokio::test]
async fn an_entry_goes_when_its_operation_leaves_the_queue_and_not_before() {
    let (engine, fixture) = parked("agent-ops-settle");
    let ops = Arc::new(AgentOps::default());
    let log = OperationLog::detached();
    let waiting = fixture.queued_id().clone();
    ops.credit(&waiting, agent(1));
    ops.credit(&op("made-up"), agent(1));

    // Still being started: not in the queue yet says nothing.
    ops.sweep(&engine.list_operations(), &log);
    assert_eq!(ops.len(), 2);

    ops.started(&waiting, &log, |_| true);
    ops.sweep(&engine.list_operations(), &log);
    assert_eq!(ops.agent_of(&waiting), Some(agent(1)), "it still waits its turn");
    ops.started(&op("made-up"), &log, |_| false);
    assert_eq!(ops.agent_of(&op("made-up")), None, "over before anyone looked");

    engine.cancel_operation(&waiting);
    ops.sweep(&engine.list_operations(), &log);
    assert_eq!(ops.len(), 0, "cancelled in the queue");
}

#[test]
fn a_failed_operation_that_stays_listed_is_over() {
    assert!(!is_live(LifecycleStatus::Failed));
    assert!(is_live(LifecycleStatus::Queued) && is_live(LifecycleStatus::Paused));
}

/// Operations that never settle fill the map to its bound and no further; the ones past it are
/// still credited in the journal, and room comes back as operations end.
#[test]
fn the_map_stays_within_its_bound_when_nothing_ever_settles() {
    let ops = Arc::new(AgentOps::default());
    let log = OperationLog::detached();
    let ids: Vec<OperationId> = (0..MAX_LIVE + 50).map(|n| op(&format!("op-{n:05}"))).collect();
    for id in &ids {
        ops.credit(id, agent(1));
        ops.started(id, &log, |_| true);
    }
    assert_eq!(ops.len(), MAX_LIVE);
    assert_eq!(ops.agent_of(&ids[0]), Some(agent(1)));
    assert_eq!(ops.agent_of(&ids[MAX_LIVE]), None);

    ops.sweep(&[], &log);
    assert_eq!(ops.len(), 0);
    ops.credit(&ids[MAX_LIVE], agent(2));
    assert_eq!(ops.agent_of(&ids[MAX_LIVE]), Some(agent(2)));
}

/// Holds `writer` at one message until the answer is sent to.
fn busy(writer: &OperationLogWriter) -> std::sync::mpsc::Sender<()> {
    let (at_it, is_at_it) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let block = Box::new(move || {
        let _ = at_it.send(());
        let _ = wait.recv();
    });
    assert!(
        writer
            .release_attributions(Vec::new(), block)
            .expect("the writer is up")
    );
    is_at_it.recv().expect("the writer is at it");
    go
}

/// The sweep runs inside the queue's announcement, which every start, pause, and Cancel waits for. A
/// history that can't keep up (another program holds its file) costs it nothing, and the entry goes at a
/// later change.
#[test]
fn a_history_that_cant_keep_up_never_holds_up_the_queue() {
    let dir = TestDir::new("agent-ops-behind");
    let log = OperationLog::detached();
    log.open(&operation_log_db_path(&dir), &|_| None).expect("open");
    let writer = log.writer().expect("writer");
    let ops = Arc::new(AgentOps::default());
    ops.credit(&op("op-1"), agent(1));
    ops.started(&op("op-1"), &log, |_| true);
    let go = busy(&writer);
    while writer
        .release_attributions(Vec::new(), Box::new(|| ()))
        .expect("the writer is up")
    {}

    // One that waited would never come back: nothing moves until `go`.
    ops.sweep(&[], &log);
    assert_eq!(ops.agent_of(&op("op-1")), Some(agent(1)), "not let go of yet");

    go.send(()).expect("let the writer go on");
    writer.flush_blocking().expect("flush");
    ops.sweep(&[], &log);
    writer.flush_blocking().expect("flush");
    assert_eq!(ops.agent_of(&op("op-1")), None);
}

/// "Is this mine?" never has a gap: whoever sees the entry gone finds the journal answering.
#[test]
fn an_entry_outlives_its_operation_until_the_journal_holds_the_credit() {
    let dir = TestDir::new("agent-ops-journal");
    let log = OperationLog::detached();
    let path = operation_log_db_path(&dir);
    log.open(&path, &|_| None).expect("open");
    let writer = log.writer().expect("writer");
    let ops = Arc::new(AgentOps::default());

    // Busy the writer, so the credit is still on its way when the operation is over.
    let go = busy(&writer);
    drop(log.journal_open(OpenOperation {
        op_id: op("op-1"),
        kind: OpKind::CreateFolder,
        archive_subkind: None,
        initiator: Initiator::AiClient,
        source_volume_id: Some("root".into()),
        dest_volume_id: None,
        item_count: 1,
        started_at: 1,
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    }));
    let credited = OperationAgent {
        id: agent(1).to_string(),
        name: "test-agent".into(),
        verified: false,
        client_name: None,
    };
    writer
        .attribute_operation(&op("op-1"), credited.clone())
        .expect("credit");
    ops.credit(&op("op-1"), agent(1));
    ops.started(&op("op-1"), &log, |_| false);
    assert_eq!(ops.agent_of(&op("op-1")), Some(agent(1)), "over, and not stored yet");

    go.send(()).expect("let the writer go on");
    writer.flush_blocking().expect("flush");
    assert_eq!(ops.agent_of(&op("op-1")), None);
    let conn = open_read_connection(&path).expect("read");
    let row = read_operation(&conn, &OperationId::from_wire("op-1"))
        .expect("read")
        .expect("the row");
    assert_eq!(row.agent, Some(credited));
}
