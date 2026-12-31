//! Golden results for `queue` and `queue_move_locked`, through the dispatch on a mock app.
//!
//! Each cell pins the WHOLE answer (its data, or the refusal's code, message, and data), so a
//! handler that moves (into `cmdr-agent-tools`, #1993) has to give the same bytes. The tools-list
//! fixture pins only schemas; these pin results.
//!
//! What can't be driven here: `pause_all` / `resume_all` (the app's engine is process-wide, so a
//! real sweep would park a sibling test's operation; their answers are pinned beside the
//! handler), and an engine that isn't installed (a test binary always builds one on first read;
//! the handler's own cells pin that answer over a host with no engine).

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::operations_host::app_engine;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::testing::QueuedOperationFixture;
use cmdr_operations::{WriteOperationError, WriteOperationType};
use cmdr_tools::testing::{Caller, ToolCtx, ToolResult};

const INVALID_PARAMS: i32 = cmdr_tools::testing::error_codes::INVALID_PARAMS;

/// One call through `execute_tool`, as a direct-mode outside client (which `admit` lets run both
/// tools: `queue` is `AppState`, `queue_move_locked` is `DevOnly`).
async fn call(name: &str, params: Value) -> Value {
    let app = tauri::test::mock_app();
    let ctx = ToolCtx::for_test(Caller::External { direct: true }, CancellationToken::new());
    shape(cmdr_tools::testing::execute_tool(app.handle(), &ctx, name, &params).await)
}

/// The whole answer as one comparable value.
fn shape(result: ToolResult) -> Value {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "code": error.code, "message": error.message, "data": error.data }),
    }
}

/// An answer: the action, the operations it was about, and the ones it changed.
fn did(action: &str, operation_ids: &[&OperationId], changed: &[&OperationId]) -> Value {
    let ids = |ids: &[&OperationId]| ids.iter().map(|id| json!(id.as_str())).collect::<Vec<_>>();
    json!({ "ok": { "action": action, "operationIds": ids(operation_ids), "changed": ids(changed) } })
}

/// A refusal: the sentence, and the typed `data` (`refusal` first) an agent branches on.
fn refused(message: String, data: Value) -> Value {
    json!({ "code": INVALID_PARAMS, "message": message, "data": data })
}

fn queue(action: &str, id: &OperationId) -> Value {
    json!({ "action": action, "operationId": id.as_str() })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pause_and_resume_a_running_operation_answer_each_step() {
    let fixture = QueuedOperationFixture::park_on(app_engine(), "golden-queue-pause");
    let id = fixture.holder_id();

    assert_eq!(call("queue", queue("pause", id)).await, did("pause", &[id], &[id]));
    assert_eq!(call("queue", queue("pause", id)).await, did("pause", &[id], &[]));
    assert_eq!(call("queue", queue("resume", id)).await, did("resume", &[id], &[id]));
    assert_eq!(call("queue", queue("resume", id)).await, did("resume", &[id], &[]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pause_and_resume_refuse_a_queued_operation() {
    let fixture = QueuedOperationFixture::park_on(app_engine(), "golden-queue-queued");
    let id = fixture.queued_id();

    assert_eq!(
        call("queue", queue("pause", id)).await,
        refused(
            format!(
                "Operation {id} isn't running, so there's nothing to pause: it's queued or already over. See cmdr://state operations for its current status."
            ),
            json!({ "refusal": "notRunning", "operationId": id.as_str() })
        )
    );
    assert_eq!(
        call("queue", queue("resume", id)).await,
        refused(
            format!(
                "Operation {id} isn't paused, so there's nothing to resume: it's queued or already over. See cmdr://state operations for its current status."
            ),
            json!({ "refusal": "notPaused", "operationId": id.as_str() })
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_answers_for_one_and_for_several() {
    let fixture = QueuedOperationFixture::park_on(app_engine(), "golden-queue-cancel");
    let queued = fixture.queued_id();

    assert_eq!(
        call("queue", queue("cancel", queued)).await,
        did("cancel", &[queued], &[queued])
    );

    let several = json!({
        "action": "cancel",
        "operationIds": [fixture.holder_id().as_str(), queued.as_str()],
    });
    assert_eq!(
        call("queue", several).await,
        did("cancel", &[fixture.holder_id(), queued], &[fixture.holder_id()]),
        "the queued one is over already"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_refuses_an_empty_or_misshapen_list() {
    assert_eq!(
        call("queue", json!({ "action": "cancel", "operationIds": [] })).await,
        refused(
            "'operationIds' takes a non-empty array of strings; got [].".to_string(),
            json!({
                "refusal": "invalidParams",
                "field": "operationIds",
                "got": [],
                "takes": "a non-empty array of strings",
            })
        )
    );
    assert_eq!(
        call("queue", json!({ "action": "cancel", "operationIds": [7] })).await,
        refused(
            "'operationIds[0]' takes a string; got 7.".to_string(),
            json!({ "refusal": "invalidParams", "field": "operationIds[0]", "got": 7, "takes": "a string" })
        )
    );
}

/// The two answers (`continue_without_gone`, `skip_locked`) and `queue_move_locked` refuse an
/// operation that isn't asking.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_answers_refuse_an_operation_that_is_not_asking() {
    let fixture = QueuedOperationFixture::park_on(app_engine(), "golden-queue-answers");
    let id = fixture.queued_id();

    assert_eq!(
        call("queue", queue("continue_without_gone", id)).await,
        refused(
            format!(
                "Operation {id} isn't asking about sources that left, so there's nothing to carry on: someone answered first, or it never asked. See pendingSourcesGone in cmdr://state operations."
            ),
            json!({ "refusal": "notAsking", "operationId": id.as_str(), "question": "sourcesGone" })
        )
    );
    let locked = format!(
        "Operation {id} isn't asking about Locked items, so there's nothing to answer: someone answered first, or it never asked. See pendingLockedSources in cmdr://state operations."
    );
    let locked_data = json!({ "refusal": "notAsking", "operationId": id.as_str(), "question": "lockedSources" });
    assert_eq!(
        call("queue", queue("skip_locked", id)).await,
        refused(locked.clone(), locked_data.clone())
    );
    assert_eq!(
        call("queue_move_locked", json!({ "operationId": id.as_str() })).await,
        refused(locked, locked_data)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_by_id_action_refuses_an_unknown_id() {
    let id = OperationId::from_wire(format!("golden-queue-unknown-{}", std::process::id()));
    let unknown = format!(
        "Unknown operationId '{id}': it isn't a currently queued, running, or paused operation. See cmdr://state operations."
    );
    let unknown_data = json!({ "refusal": "notControllable", "operationId": id.as_str() });
    for action in ["pause", "resume", "cancel", "continue_without_gone", "skip_locked"] {
        assert_eq!(
            call("queue", queue(action, &id)).await,
            refused(unknown.clone(), unknown_data.clone()),
            "{action}"
        );
    }
    assert_eq!(
        call("queue_move_locked", json!({ "operationId": id.as_str() })).await,
        refused(unknown, unknown_data)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_by_id_action_without_an_id_is_refused() {
    for action in ["pause", "resume", "cancel", "continue_without_gone", "skip_locked"] {
        assert_eq!(
            call("queue", json!({ "action": action })).await,
            refused(
                "'operationId' takes an operation id for that action; got nothing.".to_string(),
                json!({
                    "refusal": "invalidParams",
                    "field": "operationId",
                    "takes": "an operation id for that action",
                })
            ),
            "{action}"
        );
    }
}

/// A retained failure is on the engine's snapshot (the queue window shows why it stopped), yet
/// it's long over, so acting on it is refused as unknown, never listed as `changed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retained_failure_is_refused_as_unknown() {
    let id = OperationId::from_wire(format!("golden-queue-retained-{}", std::process::id()));
    let _guard = RetainedFailureGuard::record(&id);
    assert!(
        app_engine()
            .list_operations()
            .iter()
            .any(|op| op.operation_id == id.as_str()),
        "the premise: the retained failure is on the snapshot"
    );

    let unknown = format!(
        "Unknown operationId '{id}': it isn't a currently queued, running, or paused operation. See cmdr://state operations."
    );
    let unknown_data = json!({ "refusal": "notControllable", "operationId": id.as_str() });
    for action in ["pause", "cancel"] {
        assert_eq!(
            call("queue", queue(action, &id)).await,
            refused(unknown.clone(), unknown_data.clone()),
            "{action}"
        );
    }
}

/// `queue` can't clear a user's lock: that's `queue_move_locked`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_has_no_move_locked_action() {
    let fixture = QueuedOperationFixture::park_on(app_engine(), "golden-queue-no-move-locked");
    let answer = call("queue", queue("move_locked", fixture.queued_id())).await;
    assert_eq!(answer["code"], json!(INVALID_PARAMS), "{answer}");
}

/// A retained failure parked in the app's engine, dropped again on `Drop` so a failing assertion
/// can't leave it behind for a sibling test.
struct RetainedFailureGuard(OperationId);

impl RetainedFailureGuard {
    fn record(operation_id: &OperationId) -> Self {
        app_engine().retain_unfinished(
            operation_id,
            WriteOperationType::Copy,
            Some(&WriteOperationError::IoError {
                path: "/test/photos/a.raw".to_string(),
                message: "disk went away".into(),
            }),
            None,
        );
        Self(operation_id.clone())
    }
}

impl Drop for RetainedFailureGuard {
    fn drop(&mut self) {
        app_engine().dismiss_failed_operations(Some(&self.0));
    }
}
