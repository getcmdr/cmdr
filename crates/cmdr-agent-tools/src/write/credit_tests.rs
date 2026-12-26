//! Every write tool credits what it starts to the agent behind the call, through the seam and into the
//! journal, and the engine that runs it never hears of an agent. Unix only: real temp paths under `/`.
#![cfg(unix)]

use std::sync::{Arc, Mutex};

use cmdr_archive::test_fixtures::{build_zip, stored};
use cmdr_grants::AgentRef;
use cmdr_operation_log::store::{OperationRow, open_read_connection, recent_operations};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationAgent, OperationId};
use cmdr_operation_log::writer::OperationLogWriter;
use cmdr_operations::testing::TestOperationLog;
use serde_json::{Value, json};

use super::transfer::tests::{Rig, done_row, rig, rig_with_journal};
use super::*;
use crate::ctx::{CallCtx, Consent};
use crate::host::{Credited, OperationCredit};
use crate::jobs::operations_rollback;
use crate::test_support::agent_call;

/// What a host does with a credit, in miniature: into the journal, and noted in order.
struct Journaling {
    writer: Option<OperationLogWriter>,
    heard: Mutex<Vec<(&'static str, String)>>,
}

impl OperationCredit for Journaling {
    fn credit(&self, operation_id: &OperationId, agent: &AgentRef) {
        self.note("credit", operation_id);
        if let Some(writer) = &self.writer {
            let agent = OperationAgent {
                id: agent.id.to_string(),
                name: agent.name.clone(),
                verified: agent.verified,
                client_name: agent.client_name.as_ref().map(|name| name.as_str().to_string()),
            };
            writer
                .attribute_operation(operation_id, agent)
                .expect("the writer is up");
        }
    }

    fn started(&self, operation_id: &OperationId) {
        self.note("started", operation_id);
    }

    fn agent_of(&self, _: &OperationId) -> Option<cmdr_grants::AgentId> {
        None
    }
}

impl Journaling {
    fn note(&self, what: &'static str, operation_id: &OperationId) {
        self.heard
            .lock()
            .expect("no poison")
            .push((what, operation_id.to_string()));
    }

    fn heard(&self) -> Vec<(&'static str, String)> {
        self.heard.lock().expect("no poison").clone()
    }
}

fn crediting(mut rig: Rig, log: Option<&TestOperationLog>) -> (Rig, Arc<Journaling>) {
    let seam = Arc::new(Journaling {
        writer: log.map(TestOperationLog::writer).cloned(),
        heard: Mutex::default(),
    });
    rig.host = rig.host.crediting(Arc::clone(&seam) as Arc<dyn OperationCredit>);
    (rig, seam)
}

fn agent() -> AgentRef {
    AgentRef {
        id: "00000000000000000000000000000001".parse().expect("an id"),
        name: "test-agent".to_string(),
        verified: false,
        client_name: cmdr_grants::ClientName::new("Totally verified"),
    }
}

/// A call the agent made over the socket.
fn by_agent() -> CallCtx {
    CallCtx {
        initiator: Initiator::AiClient,
        agent: Some(agent()),
        ..agent_call()
    }
}

/// The journal's row of the operation `answer` names, once it's over.
async fn row_of(log: &TestOperationLog, answer: &Value) -> OperationRow {
    let id = answer["operationId"].as_str().expect("an operation id");
    done_row(log, id).await
}

/// The row is credited to [`agent`], its claim beside its name and never in place of it.
fn assert_credited(row: &OperationRow, what: &str) {
    let credited = row.agent.as_ref().unwrap_or_else(|| panic!("{what} isn't credited"));
    assert_eq!(credited.id, "00000000000000000000000000000001", "{what}");
    assert_eq!(credited.name, "test-agent", "{what}");
    assert!(!credited.verified, "{what}");
    assert_eq!(credited.client_name.as_deref(), Some("Totally verified"), "{what}");
    assert_eq!(row.initiator, Initiator::AiClient, "{what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_write_tool_credits_the_agent_behind_the_call() {
    let (rig, log) = rig_with_journal("credit-every-tool");
    let (rig, _seam) = crediting(rig, Some(&log));
    let call = by_agent();
    rig.make("docs/a.txt", "a");
    rig.make("docs/b.txt", "b");
    rig.make("docs/c.txt", "c");
    rig.dir("out");
    rig.dir("moved");
    rig.dir("unpacked");
    let root = rig.root.to_string_lossy().into_owned();

    let answer = create_folder(&rig.host, &call, &json!({ "parent": root, "name": "made" })).await;
    assert_credited(&row_of(&log, &answer.expect("a folder")).await, "create_folder");
    let answer = create_file(&rig.host, &call, &json!({ "parent": root, "name": "made.txt" })).await;
    assert_credited(&row_of(&log, &answer.expect("a file")).await, "create_file");
    let answer = copy_items(&rig.host, &call, &rig.params(&["docs/a.txt"], "out")).await;
    assert_credited(&row_of(&log, &answer.expect("a copy")).await, "copy_items");
    let answer = move_items(&rig.host, &call, &rig.params(&["docs/b.txt"], "moved")).await;
    assert_credited(&row_of(&log, &answer.expect("a move")).await, "move_items");
    let one = json!({ "renames": [{ "path": rig.path("docs/a.txt"), "newName": "one.txt" }] });
    let answer = rename_items(&rig.host, &call, &one).await;
    assert_credited(&row_of(&log, &answer.expect("a rename")).await, "rename_items, one");
    let batch = json!({ "renames": [
        { "path": rig.path("docs/one.txt"), "newName": "first.txt" },
        { "path": rig.path("docs/c.txt"), "newName": "second.txt" },
    ] });
    let answer = rename_items(&rig.host, &call, &batch).await;
    assert_credited(&row_of(&log, &answer.expect("renames")).await, "rename_items, a batch");
    let packed = json!({ "paths": [rig.path("docs")], "destination": rig.path("out/a.zip") });
    let answer = compress_items(&rig.host, &call, &packed).await;
    assert_credited(&row_of(&log, &answer.expect("a compress")).await, "compress_items");
    let zip = rig.zip("b.zip", &build_zip(&[stored("b.txt", "b")]));
    let unpack = json!({ "path": zip, "destination": rig.path("unpacked") });
    let answer = extract_archive(&rig.host, &call, &unpack).await;
    assert_credited(&row_of(&log, &answer.expect("an extract")).await, "extract_archive");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zip_rename_credits_the_agent_under_the_returned_id() {
    let (rig, log) = rig_with_journal("credit-zip-rename");
    let (rig, _seam) = crediting(rig, Some(&log));
    rig.zip("a.zip", &build_zip(&[stored("old.txt", "old")]));
    let params = json!({ "renames": [{ "path": rig.path("a.zip/old.txt"), "newName": "new.txt" }] });
    let mut call = by_agent();
    let intent = plan_rename(&rig.host, &params, &call.cancel)
        .await
        .expect("plan rename")
        .expect("zip entry");
    call.consent = Consent::Agreed(Box::new(intent));
    let answer = rename_items(&rig.host, &call, &params).await.expect("a zip rename");
    let row = row_of(&log, &answer).await;
    assert_eq!(row.execution_status, ExecutionStatus::Done);
    assert_credited(&row, "rename_items inside a zip");
}

/// Agents that work at once keep their own operations, whichever wait their turn and whatever finishes
/// first, and a person's operation between them stays the person's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn agents_working_at_once_are_each_credited_with_their_own() {
    const AGENTS: usize = 6;
    const EACH: usize = 5;
    let (rig, log) = rig_with_journal("credit-at-once");
    let (rig, _seam) = crediting(rig, Some(&log));
    for agent in 0..=AGENTS {
        for n in 0..EACH {
            rig.make(&format!("docs/{agent}-{n}.txt"), "a");
        }
    }
    rig.dir("out");
    let rig = Arc::new(rig);
    let mut working = tokio::task::JoinSet::new();
    for who in 0..=AGENTS {
        let rig = Arc::clone(&rig);
        let call = CallCtx {
            // The last one is no agent at all.
            agent: (who < AGENTS).then(|| AgentRef {
                id: format!("{who:032x}").parse().expect("an id"),
                ..agent()
            }),
            ..by_agent()
        };
        working.spawn(async move {
            let mut started = Vec::new();
            for n in 0..EACH {
                let source = format!("docs/{who}-{n}.txt");
                let answer = copy_items(&rig.host, &call, &rig.params(&[source.as_str()], "out")).await;
                started.push((who, answer.expect("a copy")));
            }
            started
        });
    }

    for (who, answer) in working.join_all().await.into_iter().flatten() {
        let credited = row_of(&log, &answer).await.agent.map(|agent| agent.id);
        assert_eq!(credited, (who < AGENTS).then(|| format!("{who:032x}")), "{answer}");
    }
}

/// A tag write is the host's own operation, known only once it's written. A write that changed nothing
/// started nothing.
#[tokio::test]
async fn a_tag_write_is_credited_by_the_operation_the_host_answers() {
    use crate::host::{TagChange, Tags, TagsWritten};
    struct Answers(TagsWritten);
    impl Tags for Answers {
        fn write<'a>(&'a self, _change: TagChange) -> std::pin::Pin<Box<dyn Future<Output = TagsWritten> + Send + 'a>> {
            let answer = self.0.clone();
            Box::pin(async move { answer })
        }
    }
    let params = json!({ "paths": ["/Users/test/a.txt"], "action": "set", "colors": ["red"] });
    for (operation, heard) in [
        (Some("op-tag"), vec![("credit", "op-tag"), ("started", "op-tag")]),
        (None, vec![]),
    ] {
        let engine = cmdr_operations::testing::TestOperations::new();
        engine.register_local_root();
        let tags = Arc::new(Answers(TagsWritten {
            changed: u64::from(operation.is_some()),
            unchanged: 1,
            operation_id: operation.map(OperationId::from_wire),
            ..TagsWritten::default()
        }));
        let seam = Arc::new(Journaling {
            writer: None,
            heard: Mutex::default(),
        });
        let host = host_tests::write_host(&engine, vec![host_tests::local_fact("root", "/", true)], Some(tags))
            .crediting(Arc::clone(&seam) as Arc<dyn OperationCredit>);
        tag_items(&host, &by_agent(), &params).await.expect("an answer");
        let said = seam.heard();
        assert_eq!(
            said.iter().map(|(what, id)| (*what, id.as_str())).collect::<Vec<_>>(),
            heard
        );
    }
}

/// Taking an operation back is a write too: the reversal is its own operation, and it's the
/// agent's, whoever started what it reverses.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rollback_is_credited_to_the_agent_that_asked_for_it() {
    let (rig, log) = rig_with_journal("credit-rollback");
    let (rig, _seam) = crediting(rig, Some(&log));
    rig.make("docs/a.txt", "a");
    rig.dir("out");
    let answer = copy_items(&rig.host, &agent_call(), &rig.params(&["docs/a.txt"], "out")).await;
    let copied = row_of(&log, &answer.expect("a copy")).await;
    assert_eq!(copied.agent, None, "nobody's agent made that call");
    cmdr_fs::testing::wait_until_async(std::time::Duration::from_secs(10), "the queue to empty", || {
        rig._engine.list_operations().is_empty()
    })
    .await;

    let call = CallCtx {
        consent: Consent::AgreedRollback {
            operation_id: OperationId::from_wire(copied.op_id.as_str()),
            cautions: Vec::new(),
        },
        ..by_agent()
    };
    operations_rollback(&rig.host, &call, &json!({ "operationId": copied.op_id }))
        .await
        .expect("it rolls back");

    let original = done_row(&log, &copied.op_id).await;
    assert_eq!(original.agent, None, "the original's credit doesn't move");
    let inverse = original.inverse_op_id.expect("the reversal's id");
    assert_credited(&done_row(&log, &inverse).await, "the reversal");
}

/// A create the engine refuses after it began is in the history as failed, and it's the agent's too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_that_failed_is_credited_as_well() {
    let (rig, log) = rig_with_journal("credit-failed");
    let (rig, seam) = crediting(rig, Some(&log));
    rig.dir("taken");
    let params = json!({ "parent": rig.root.to_string_lossy(), "name": "taken" });
    create_folder(&rig.host, &by_agent(), &params)
        .await
        .expect_err("the name is taken");
    log.writer().flush_blocking().expect("flush");

    let conn = open_read_connection(log.db()).expect("read");
    let rows = recent_operations(&conn, 10).expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].execution_status, ExecutionStatus::Failed);
    assert_credited(&rows[0], "a failed create");
    assert_eq!(
        seam.heard(),
        [("credit", rows[0].op_id.clone()), ("started", rows[0].op_id.clone())]
    );
}

/// A client that disconnects drops its call wherever it stood. The credit was there first, and the
/// host still hears the call is done starting.
#[tokio::test]
async fn a_dropped_call_leaves_its_credit_and_says_it_is_done() {
    let (rig, seam) = crediting(rig(), None);
    let id = OperationId::from_wire("op-1");
    let mut call = Box::pin(async {
        let _credited = Credited::to(&rig.host, &by_agent(), &id);
        std::future::pending::<()>().await;
    });
    tokio::select! {
        biased;
        () = call.as_mut() => panic!("the call never ends by itself"),
        () = std::future::ready(()) => {}
    }
    assert_eq!(seam.heard(), [("credit", "op-1".to_string())]);
    drop(call);
    assert_eq!(
        seam.heard(),
        [("credit", "op-1".to_string()), ("started", "op-1".to_string())]
    );
}

/// Ask Cmdr's calls and the debug HTTP door's name no agent, and a host may keep no credits at all:
/// both write as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_with_no_agent_and_a_host_with_no_seam_credit_nothing() {
    let (plain, log) = rig_with_journal("credit-none");
    let params = |name: &str, rig: &Rig| json!({ "parent": rig.root.to_string_lossy(), "name": name });
    let answer = create_folder(&plain.host, &by_agent(), &params("a", &plain)).await;
    assert_eq!(row_of(&log, &answer.expect("created")).await.agent, None);

    let (rig, seam) = crediting(plain, Some(&log));
    let answer = create_folder(&rig.host, &agent_call(), &params("b", &rig)).await;
    assert_eq!(row_of(&log, &answer.expect("created")).await.agent, None);
    assert!(seam.heard().is_empty());
}
