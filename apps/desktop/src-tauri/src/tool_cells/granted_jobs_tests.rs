//! The job tools and `await` under a grant: an agent sees and steers the operations it started, and
//! another's id answers byte for byte like one that never was.

use cmdr_agent_tools::{SettledEnding, SettledOp, SkipList};
use cmdr_operation_log::types::OperationId;
use cmdr_operations::WriteOperationType;
use cmdr_operations::testing::QueuedOperationFixture;
use serde_json::{Value, json};

use super::tests::stand;
use crate::tool_cells::grant_rig::{Given, Rig, rig, token};
use cmdr_tools::testing::{ToolError, ToolResult};

/// The other agent in these cells.
const OTHER: &str = "/bin/other-agent";

/// An answer with `id` taken out, so two ids' answers compare.
fn without(id: &str, answer: ToolResult) -> Result<Value, ToolError> {
    let scrub =
        |value: Value| -> Value { serde_json::from_str(&value.to_string().replace(id, "<id>")).expect("still JSON") };
    answer.map(scrub).map_err(|error| ToolError {
        message: error.message.replace(id, "<id>"),
        data: error.data.map(scrub),
        ..error
    })
}

fn listed(answer: &Value) -> Vec<&str> {
    let rows = answer["operations"].as_array().expect("operations");
    assert_eq!(answer["total"], rows.len(), "{answer}");
    rows.iter()
        .map(|row| row["operationId"].as_str().expect("an id"))
        .collect()
}

async fn made(rig: &Rig, who: &str, name: &str) -> String {
    let made = rig
        .call_as(
            who,
            "create_folder",
            json!({ "parent": rig.text("Work"), "name": name }),
        )
        .await
        .expect("made");
    rig.log.writer().flush_blocking().expect("the journal's writer");
    made["operationId"].as_str().expect("an id").to_string()
}

/// Every way to ask about one operation.
fn asks(id: &str) -> Vec<(&'static str, Value)> {
    let mut asks = vec![
        ("operation_status", json!({ "operationId": id })),
        ("operation_status", json!({ "operationId": id, "waitSeconds": 1 })),
        ("operations_get", json!({ "operationId": id })),
        (
            "await",
            json!({ "condition": "operation_complete", "value": id, "timeoutSeconds": 0 }),
        ),
        ("queue", json!({ "action": "cancel", "operationIds": [id] })),
    ];
    asks.extend(
        [
            "pause",
            "resume",
            "cancel",
            "start_now",
            "continue_without_gone",
            "skip_locked",
        ]
        .map(|action| ("queue", json!({ "action": action, "operationId": id }))),
    );
    asks
}

/// The plan's own line: two agents, and each sees only its own creates.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_agent_lists_only_its_own_operations() {
    let rig = rig("jobs-list", Given::home(&[]));
    let (mine, other) = (made(&rig, Rig::AGENT, "mine").await, made(&rig, OTHER, "other").await);
    let none = json!({});
    for (who, theirs) in [(Rig::AGENT, &mine), (OTHER, &other)] {
        for filter in [
            none.clone(),
            json!({ "kind": "createFolder" }),
            json!({ "initiator": "aiClient" }),
        ] {
            let answer = rig
                .call_as(who, "operations_list", filter.clone())
                .await
                .expect("listed");
            assert_eq!(listed(&answer), [theirs.as_str()], "{filter}");
        }
        let got = rig
            .call_as(who, "operations_get", json!({ "operationId": theirs }))
            .await
            .expect("its own");
        assert_eq!(got["operation"]["operationId"], **theirs);
        let status = rig
            .call_as(who, "operation_status", json!({ "operationId": theirs }))
            .await
            .expect("its own");
        assert_eq!(status["state"], "settled", "{status}");
    }
    let by_the_others_name = json!({ "name": "other" });
    assert!(listed(&rig.call("operations_list", by_the_others_name).await.expect("listed")).is_empty());
}

/// Another agent's operation, and a person's: over, and still going.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anothers_operation_reads_like_one_that_never_was() {
    let rig = rig("jobs-unknown", Given::home(&[]));
    let over = made(&rig, OTHER, "other").await;
    // The app keeps the last endings in memory too.
    let ended = SettledOp {
        operation_type: WriteOperationType::Copy,
        ending: SettledEnding::Completed,
        files_done: Some(3),
        files_skipped: None,
        bytes_done: Some(9),
        originals_kept: 0,
        error: None,
        skipped: SkipList::Unrecorded,
        not_transferred: None,
    };
    cmdr_ui_state::terminal_ops::record(&OperationId::from_wire(&over), ended.clone());
    cmdr_ui_state::terminal_ops::record(&OperationId::from_wire("a-persons-op"), ended);
    let live = QueuedOperationFixture::park_on(rig.engine(), "jobs-unknown");
    let (holder, queued) = (live.holder_id().to_string(), live.queued_id().to_string());
    rig.credit(OTHER, &OperationId::from_wire(&queued));

    for (n, (tool, never)) in asks("never-was").into_iter().enumerate() {
        let never = without("never-was", rig.call(tool, never).await);
        for id in [over.as_str(), "a-persons-op", &holder, &queued] {
            let (_, params) = asks(id).swap_remove(n);
            let answer = without(id, rig.call(tool, params.clone()).await);
            assert_eq!(answer, never, "{tool} {params}");
        }
    }
    let still = rig.engine().list_operations();
    assert!(still.iter().any(|op| op.operation_id == holder), "nothing stopped it");
    assert!(still.iter().any(|op| op.operation_id == queued), "nor this one");
}

/// The app keeps the last endings in memory, everybody's: others' coming after an agent's own say nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn how_its_own_operation_ended_doesnt_go_away_as_others_end() {
    use crate::host_wiring::operations::terminal_effects::{AppTerminalEffects, TerminalEffects};

    let rig = rig("jobs-ended", Given::home(&[]));
    let live = QueuedOperationFixture::park_on(rig.engine(), "jobs-ended");
    let mine = live.queued_id().to_string();
    rig.credit(Rig::AGENT, &OperationId::from_wire(&mine));
    rig.credit(OTHER, live.holder_id());
    let ends = |id: &str| {
        let ended = SettledOp {
            operation_type: WriteOperationType::Copy,
            ending: SettledEnding::Completed,
            files_done: Some(3),
            files_skipped: None,
            bytes_done: Some(9),
            originals_kept: 0,
            error: None,
            skipped: SkipList::Unrecorded,
            not_transferred: None,
        };
        AppTerminalEffects { operations: None }.record_terminal(&OperationId::from_wire(id), ended);
    };
    ends(&mine);
    let ask = async || {
        let complete = json!({ "condition": "operation_complete", "value": mine, "timeoutSeconds": 0 });
        rig.call("await", complete).await
    };
    let before = ask().await.expect("it ended");
    for n in 0..30 {
        ends(&format!("a-persons-op-{n}"));
        ends(live.holder_id().as_str());
    }
    assert_eq!(ask().await.expect("it still did"), before);
}

/// Its own, while it's live and nothing is journaled yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_steers_its_own_operation_and_a_sweep_touches_no_other() {
    let rig = rig("jobs-own", Given::home(&[]));
    let mine = QueuedOperationFixture::park_on(rig.engine(), "jobs-own-mine");
    let (holder, queued) = (mine.holder_id().to_string(), mine.queued_id().to_string());
    rig.credit(Rig::AGENT, &OperationId::from_wire(&queued));
    let status = rig
        .call("operation_status", json!({ "operationId": queued }))
        .await
        .expect("its own");
    assert_eq!(status["state"], "queued", "{status}");

    let nothing = rig
        .call("queue", json!({ "action": "pause_all" }))
        .await
        .expect("swept");
    assert_eq!(
        nothing,
        json!({ "action": "pause_all", "operationIds": [], "changed": [] })
    );
    rig.credit(Rig::AGENT, &OperationId::from_wire(&holder));
    let paused = rig
        .call("queue", json!({ "action": "pause_all" }))
        .await
        .expect("swept");
    assert_eq!(
        paused,
        json!({ "action": "pause_all", "operationIds": [holder], "changed": [holder] })
    );
    let resumed = rig
        .call("queue", json!({ "action": "resume_all" }))
        .await
        .expect("swept");
    assert_eq!(
        resumed,
        json!({ "action": "resume_all", "operationIds": [holder], "changed": [holder] })
    );
    let cancelled = json!({ "action": "cancel", "operationId": queued });
    rig.call("queue", cancelled).await.expect("its own to cancel");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_for_an_idle_queue_waits_for_the_agents_own_operations() {
    let rig = rig("jobs-idle", Given::home(&[]));
    let live = QueuedOperationFixture::park_on(rig.engine(), "jobs-idle");
    let idle = json!({ "condition": "operations_idle", "timeoutSeconds": 0 });
    rig.call("await", idle.clone()).await.expect("nothing of its own runs");
    rig.credit(Rig::AGENT, live.queued_id());
    let waiting = rig.refusal("await", idle).await;
    assert!(
        waiting.message.contains("(1 still"),
        "one of the two is its own: {waiting:?}"
    );
}

/// A pane outside answers no condition, whichever way it would go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn await_says_nothing_about_a_pane_outside() {
    let rig = rig("await-pane", Given::home(&[]));
    let row = super::tests::row(&rig.text("Documents/salary.txt"));
    let documents = rig.text("Documents");
    stand(&rig, |left, right| {
        left.path = documents;
        left.files = vec![row];
        right.path = rig.text("Work");
        right.files = vec![super::tests::row(&rig.text("Work/mine.txt"))];
    });
    let on = |pane: &str, condition: &str, value: &str| json!({ "pane": pane, "condition": condition, "value": value, "timeoutSeconds": 0 });
    let mut answers = Vec::new();
    for (condition, value) in [
        ("has_item", "salary.txt"),
        ("has_item", "nope.txt"),
        ("not_has_item", "salary.txt"),
        ("item_count_gte", "1"),
        ("item_count_lte", "0"),
        ("path_contains", "Documents"),
        ("path_contains", "nope"),
    ] {
        answers.push(rig.refusal("await", on("left", condition, value)).await);
    }
    assert_eq!(token(&answers[0]), "paneOutsideGrant");
    assert!(answers.windows(2).all(|pair| pair[0] == pair[1]), "{answers:?}");
    let path = rig.refusal("await", on("left", "path", &rig.text("Documents"))).await;
    assert_eq!(token(&path), "outsideGrant");

    let met = rig
        .call("await", on("right", "has_item", "mine.txt"))
        .await
        .expect("met");
    let met = met.as_str().expect("words");
    assert!(met.contains("mine.txt") && !met.contains("generation"), "{met}");
    let stale = rig
        .refusal(
            "await",
            json!({ "pane": "right", "condition": "has_item", "value": "mine.txt", "timeoutSeconds": 0, "afterGeneration": 0 }),
        )
        .await;
    assert!(stale.message.contains("afterGeneration"), "{stale:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(
    clippy::await_holding_lock,
    reason = "the process-wide index lock spans the whole cell"
)]
async fn await_an_index_outside_reads_like_no_index() {
    let rig = rig("await-index", Given::home(&[]));
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = crate::test_support::TestDir::new("await-index-data");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let _share = cmdr_index::testing::reserve_initializing_index_for_test(
        &cmdr_fs::volume::VolumeId::from_wire("smb-nas"),
        cmdr_index::IndexVolumeKind::Smb,
    );
    let known = crate::index_host::index().volume_ids();
    assert!(known.iter().any(|id| id.as_str() == "smb-nas"), "it has an index");
    let ask = |id: &str| json!({ "condition": "index_status", "volumeId": id, "value": "fresh", "timeoutSeconds": 0 });
    let nobody = without("nobody", rig.call("await", ask("nobody")).await);
    assert_eq!(without("smb-nas", rig.call("await", ask("smb-nas")).await), nobody);
}
