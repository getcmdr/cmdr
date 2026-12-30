//! `queue`'s cells: what each outcome answers (pure), and the handler over a host with an engine of the
//! test's own, or with none. The app's golden cells (`apps/desktop/src-tauri/src/tool_cells/tests/queue_golden_tests.rs`) pin the
//! same answers through its dispatch.

use super::*;
use crate::ctx::{ToolAnswer, ToolFailure};
use crate::test_support::{agent_call, host_with_engine, host_without_engine};
use cmdr_operations::testing::QueuedOperationFixture;
use cmdr_operations::{WriteOperationError, WriteOperationType};

fn row(operation_id: &str, status: LifecycleStatus) -> OperationSnapshot {
    OperationSnapshot {
        operation_id: operation_id.to_string(),
        operation_type: WriteOperationType::Copy,
        status,
        source: Some("/test/photos".to_string()),
        destination: Some("Testnas".to_string()),
        rollback_support: cmdr_operations::testing::RollbackSupport::Supported,
        reverses: None,
        error: None,
        not_transferred: None,
        can_retry: false,
        items: None,
        conflict_policy: None,
        started_at: None,
    }
}

/// The whole answer `action` gives: the operations it was about, and the ones it changed.
fn did(action: &str, operation_ids: &[&str], changed: &[&str]) -> ToolAnswer {
    Ok(json!({ "action": action, "operationIds": operation_ids, "changed": changed }))
}

// ── Over a host ─────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_operation_pauses_and_resumes() {
    let (host, engine) = host_with_engine();
    let fixture = QueuedOperationFixture::park_on(&engine, "crate-queue-pause");
    let id = fixture.holder_id();
    let params = |action: &str| json!({ "action": action, "operationId": id.as_str() });

    for action in ["pause", "resume"] {
        let answer = queue(&host, &agent_call(), &params(action)).await;
        assert_eq!(answer, did(action, &[id.as_str()], &[id.as_str()]));
        let again = queue(&host, &agent_call(), &params(action)).await;
        assert_eq!(again, did(action, &[id.as_str()], &[]), "it already was");
    }
}

/// A queued operation is live, so the id guard waves it through, and pause is a documented
/// no-op for it (it isn't admitted, so there is no driver to park). An agent that reads
/// a paused one here goes on to act on a queue that never stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pausing_a_queued_operation_is_never_reported_as_paused() {
    let (host, engine) = host_with_engine();
    let fixture = QueuedOperationFixture::park_on(&engine, "crate-queue-queued");
    let params = json!({ "action": "pause", "operationId": fixture.queued_id().as_str() });
    let answer = queue(&host, &agent_call(), &params).await;
    assert!(answer.is_err(), "a pause that didn't happen is a refusal: {answer:?}");
}

/// A queued operation starts beside the one that holds its drive, once: then it isn't waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_operation_starts_now_and_a_running_one_is_refused() {
    let (host, engine) = host_with_engine();
    let fixture = QueuedOperationFixture::park_on(&engine, "crate-queue-start-now");
    let status = |id: &OperationId| {
        let rows = engine.list_operations();
        rows.iter()
            .find(|op| op.operation_id == id.as_str())
            .map(|op| op.status)
    };
    let id = fixture.queued_id();
    let params = json!({ "action": "start_now", "operationId": id.as_str() });

    let answer = queue(&host, &agent_call(), &params).await;
    assert_eq!(answer, did("start_now", &[id.as_str()], &[id.as_str()]));
    assert_eq!(status(id), Some(LifecycleStatus::Running));
    assert_eq!(status(fixture.holder_id()), Some(LifecycleStatus::Running));

    let again = queue(&host, &agent_call(), &params).await.expect_err("it runs already");
    assert_eq!(
        again.data,
        Some(json!({ "refusal": "notWaiting", "operationId": id.as_str() }))
    );
}

/// Only `Started` is an answer; the question about order goes to a person.
#[test]
fn a_start_that_did_not_happen_is_a_refusal() {
    let id = || OperationId::from_wire("op-1");
    assert!(start_now_answer(&id(), StartNowOutcome::Started).is_ok());
    for outcome in [
        StartNowOutcome::SharesFiles,
        StartNowOutcome::MayShareFiles,
        StartNowOutcome::RewritesSameFile,
        StartNowOutcome::DriveEjecting,
        StartNowOutcome::NotQueued,
    ] {
        assert!(start_now_answer(&id(), outcome).is_err(), "{outcome:?}");
    }
}

/// Carrying on and the Locked-items answers are answers to a question, so asking an operation
/// that isn't asking one is refused, ❌ never an answer an agent would act on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answering_a_question_nobody_asked_is_refused() {
    let (host, engine) = host_with_engine();
    let fixture = QueuedOperationFixture::park_on(&engine, "crate-queue-answers");
    let id = fixture.queued_id().as_str();
    for action in ["continue_without_gone", "skip_locked"] {
        let answer = queue(&host, &agent_call(), &json!({ "action": action, "operationId": id })).await;
        assert!(answer.is_err(), "{action}: nothing was asked: {answer:?}");
    }
    let answer = queue_move_locked(&host, &agent_call(), &json!({ "operationId": id })).await;
    assert!(answer.is_err(), "queue_move_locked: nothing was asked: {answer:?}");
}

/// `queue` can't clear a user's lock: that's `queue_move_locked`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_has_no_move_locked_action() {
    let (host, engine) = host_with_engine();
    let fixture = QueuedOperationFixture::park_on(&engine, "crate-queue-no-move-locked");
    let params = json!({ "action": "move_locked", "operationId": fixture.queued_id().as_str() });
    let answer = queue(&host, &agent_call(), &params).await;
    assert!(answer.is_err(), "move_locked left queue: {answer:?}");
}

/// The premise: a retained failure IS on `list_operations()`, so plain membership would wave it
/// through and the tool would list it as `changed` for an operation that ended minutes ago.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retained_failure_is_refused_as_unknown() {
    let (host, engine) = host_with_engine();
    let id = OperationId::from_wire("crate-queue-retained");
    engine.retain_unfinished(
        &id,
        WriteOperationType::Copy,
        Some(&WriteOperationError::IoError {
            path: "/test/photos/a.raw".to_string(),
            message: "disk went away".into(),
        }),
        None,
    );
    assert!(engine.list_operations().iter().any(|op| op.operation_id == id.as_str()));

    let answer = queue(
        &host,
        &agent_call(),
        &json!({ "action": "cancel", "operationId": id.as_str() }),
    )
    .await;
    assert_eq!(
        answer,
        Err(ToolFailure {
            data: Some(json!({ "refusal": "notControllable", "operationId": id.as_str() })),
            ..ToolFailure::invalid_params(format!(
                "Unknown operationId '{id}': it isn't a currently queued, running, or paused operation. See cmdr://state operations."
            ))
        })
    );
}

/// Before the host installs an engine, every answer is what an engine with nothing running
/// gives: the sweeps find nothing, and every id is unknown. The app's test binary always has
/// an engine, so this is the one place the answer is pinned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_engine_the_queue_answers_as_empty() {
    let host = host_without_engine();
    let call = agent_call();

    let answer = queue(&host, &call, &json!({ "action": "pause_all" })).await;
    assert_eq!(answer, did("pause_all", &[], &[]));
    let answer = queue(&host, &call, &json!({ "action": "resume_all" })).await;
    assert_eq!(answer, did("resume_all", &[], &[]));

    let unknown = ToolFailure {
        data: Some(json!({ "refusal": "notControllable", "operationId": "op-1" })),
        ..ToolFailure::invalid_params(
            "Unknown operationId 'op-1': it isn't a currently queued, running, or paused operation. See cmdr://state operations.",
        )
    };
    for action in [
        "pause",
        "resume",
        "cancel",
        "start_now",
        "continue_without_gone",
        "skip_locked",
    ] {
        let answer = queue(&host, &call, &json!({ "action": action, "operationId": "op-1" })).await;
        assert_eq!(answer, Err(unknown.clone()), "{action}");
    }
    let answer = queue_move_locked(&host, &call, &json!({ "operationId": "op-1" })).await;
    assert_eq!(answer, Err(unknown));

    // Cancelling several refuses no id: it says which ones it was sent, and that none changed.
    let answer = queue(&host, &call, &json!({ "action": "cancel", "operationIds": ["a", "b"] })).await;
    assert_eq!(answer, did("cancel", &["a", "b"], &[]));
}

// ── The id guard ────────────────────────────────────────────────────────────

#[test]
fn live_operations_are_controllable() {
    let operations = vec![
        row("op-queued", LifecycleStatus::Queued),
        row("op-running", LifecycleStatus::Running),
        row("op-paused", LifecycleStatus::Paused),
    ];
    for id in ["op-queued", "op-running", "op-paused"] {
        assert!(
            is_controllable(&operations, &OperationId::from_wire(id)),
            "{id} should still be actionable"
        );
    }
}

#[test]
fn a_retained_failure_is_not_controllable() {
    // It's in the snapshot so the queue window can show why it stopped, but
    // pausing or cancelling it does nothing at all.
    let operations = vec![row("op-failed", LifecycleStatus::Failed)];
    assert!(!is_controllable(&operations, &OperationId::from_wire("op-failed")));
}

#[test]
fn an_unknown_id_is_not_controllable() {
    assert!(!is_controllable(
        &[row("op-running", LifecycleStatus::Running)],
        &OperationId::from_wire("op-other")
    ));
}

// ── The answers ─────────────────────────────────────────────────────────────

/// The whole mapping in one place: an answer means the caller's intent holds (it stopped, or already
/// was stopped), `changed` says which of the two, and anything else is a refusal.
#[test]
fn only_an_outcome_the_caller_asked_for_is_an_answer() {
    let id = || OperationId::from_wire("op-1");
    let changed = |answer: Result<bool, Failure<QueueRefusal>>| answer.ok();
    assert_eq!(changed(pause_answer(&id(), PauseOutcome::Applied)), Some(true));
    assert_eq!(changed(pause_answer(&id(), PauseOutcome::AlreadyInState)), Some(false));
    assert!(matches!(
        pause_answer(&id(), PauseOutcome::NotApplicable),
        Err(Failure::Tool(QueueRefusal::NotRunning { .. }))
    ));
    assert_eq!(changed(resume_answer(&id(), PauseOutcome::Applied)), Some(true));
    assert_eq!(changed(resume_answer(&id(), PauseOutcome::AlreadyInState)), Some(false));
    assert!(matches!(
        resume_answer(&id(), PauseOutcome::NotApplicable),
        Err(Failure::Tool(QueueRefusal::NotPaused { .. }))
    ));
}

/// Every action comes back spelled as the request spells it, so a caller matches the two.
#[test]
fn an_answer_names_its_action_as_the_request_does() {
    for action in [
        "pause",
        "resume",
        "cancel",
        "start_now",
        "continue_without_gone",
        "skip_locked",
        "pause_all",
        "resume_all",
    ] {
        let request: QueueRequest = json::decode_request(&json!({ "action": action })).expect("an action");
        let answer = QueueAnswer {
            action: request.action,
            operation_ids: vec!["op-1".to_string()],
            changed: Vec::new(),
        };
        assert_eq!(Ok(QueueTool::shape(answer, usize::MAX)), did(action, &["op-1"], &[]));
    }
}

/// `queue_move_locked` keeps its sentence: only an answer that reached the move earns the `OK`.
#[test]
fn moving_locked_items_says_what_it_does() {
    assert_eq!(
        QueueMoveLockedTool::shape(OperationId::from_wire("op-1"), usize::MAX),
        json!(
            "OK: Operation op-1 is moving its Locked items too, unlocking each for the move and locking it again where it lands."
        )
    );
}

/// Several at once: the ones that were live are `changed`, and an id nobody has, or one that ended,
/// is in `operationIds` alone. A flat "cancelled two" would claim the other one too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_several_says_which_ones_it_cancelled() {
    let (host, engine) = host_with_engine();
    let fixture = QueuedOperationFixture::park_on(&engine, "crate-queue-several");
    let queued = fixture.queued_id().as_str();
    let params = json!({ "action": "cancel", "operationIds": [queued, "nobodys", queued] });
    let answer = queue(&host, &agent_call(), &params).await;
    assert_eq!(answer, did("cancel", &[queued, "nobodys"], &[queued]));
    let again = queue(&host, &agent_call(), &params).await;
    assert_eq!(again, did("cancel", &[queued, "nobodys"], &[]));
}

/// A sweep names what it found and what it flipped, ❌ never a bare "done": an agent told every
/// running operation paused, by a sweep that found none, believes the device went quiet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_names_the_operations_it_flipped_and_no_queued_one() {
    let (host, engine) = host_with_engine();
    let fixture = QueuedOperationFixture::park_on(&engine, "crate-queue-sweep");
    let holder = fixture.holder_id().as_str();
    for action in ["pause_all", "resume_all"] {
        let params = json!({ "action": action });
        let answer = queue(&host, &agent_call(), &params).await;
        assert_eq!(answer, did(action, &[holder], &[holder]));
        let again = queue(&host, &agent_call(), &params).await;
        assert_eq!(again, did(action, &[], &[]), "nothing left to sweep");
    }
}

// ── The refusals ────────────────────────────────────────────────────────────

/// One cell per variant: its token rides `refusal`, its fields beside it (camelCase), and its
/// sentence is the one a model reads. A refusal's tag comes first.
#[test]
fn every_queue_refusal_has_its_token_its_fields_and_its_sentence() {
    use crate::tool::WireRefusal;
    let expected = [
        (
            json!({ "refusal": "notRunning", "operationId": "op-1" }),
            "Operation op-1 isn't running, so there's nothing to pause: it's queued or already over. See cmdr://state operations for its current status.",
        ),
        (
            json!({ "refusal": "notPaused", "operationId": "op-1" }),
            "Operation op-1 isn't paused, so there's nothing to resume: it's queued or already over. See cmdr://state operations for its current status.",
        ),
        (
            json!({ "refusal": "notWaiting", "operationId": "op-1" }),
            "Operation op-1 isn't waiting, so there's nothing to start: it's already running, paused, or over. See cmdr://state operations for its current status.",
        ),
        (
            json!({ "refusal": "orderMatters", "operationId": "op-1" }),
            "Operation op-1 works, or may work, with the same files or folder as an operation ahead of it, so it keeps waiting for its turn. A person can start it anyway in Cmdr's operation queue.",
        ),
        (
            json!({ "refusal": "rewritesSameFile", "operationId": "op-1" }),
            "Operation op-1 is still waiting: it changes the same file as an operation that's already running or paused. It starts by itself once that one ends.",
        ),
        (
            json!({ "refusal": "driveEjecting", "operationId": "op-1" }),
            "Operation op-1 is still waiting: one of its drives is being ejected.",
        ),
        (
            json!({ "refusal": "notAsking", "operationId": "op-1", "question": "sourcesGone" }),
            "Operation op-1 isn't asking about sources that left, so there's nothing to carry on: someone answered first, or it never asked. See pendingSourcesGone in cmdr://state operations.",
        ),
        (
            json!({ "refusal": "notAsking", "operationId": "op-1", "question": "lockedSources" }),
            "Operation op-1 isn't asking about Locked items, so there's nothing to answer: someone answered first, or it never asked. See pendingLockedSources in cmdr://state operations.",
        ),
        (
            json!({ "refusal": "notControllable", "operationId": "op-1" }),
            "Unknown operationId 'op-1': it isn't a currently queued, running, or paused operation. See cmdr://state operations.",
        ),
        (
            json!({ "refusal": "settledMeanwhile", "operationId": "op-1" }),
            "Unknown operationId 'op-1': it settled before the answer arrived. See cmdr://state operations.",
        ),
    ];
    let every = QueueRefusal::every_variant();
    // A variant added without a row above fails the build here, not silently.
    for refusal in &every {
        match refusal {
            QueueRefusal::NotRunning { .. }
            | QueueRefusal::NotPaused { .. }
            | QueueRefusal::NotAsking { .. }
            | QueueRefusal::NotControllable { .. }
            | QueueRefusal::NotWaiting { .. }
            | QueueRefusal::OrderMatters { .. }
            | QueueRefusal::RewritesSameFile { .. }
            | QueueRefusal::DriveEjecting { .. }
            | QueueRefusal::SettledMeanwhile { .. } => {}
        }
    }
    assert_eq!(every.len(), expected.len(), "a cell per variant");
    for (refusal, (wire, sentence)) in every.iter().zip(expected) {
        assert_eq!(json::wire(refusal), wire);
        assert_eq!(refusal.message(), sentence);
    }
}

/// A by-id action that names no id, or an empty one, is the decode-level refusal, and an empty
/// `operationIds` is `invalidParams` too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_or_empty_id_is_an_invalid_param() {
    let host = host_without_engine();
    let call = agent_call();
    for params in [
        json!({ "action": "pause" }),
        json!({ "action": "pause", "operationId": "" }),
    ] {
        let failure = queue(&host, &call, &params).await.expect_err("no id");
        let data = failure.data.expect("typed");
        assert_eq!(data["refusal"], "invalidParams");
        assert_eq!(data["field"], "operationId");
        assert_eq!(data["takes"], "an operation id for that action");
    }
    let failure = queue(&host, &call, &json!({ "action": "cancel", "operationIds": [] }))
        .await
        .expect_err("empty list");
    let data = failure.data.expect("typed");
    assert_eq!(data["field"], "operationIds");
    assert_eq!(data["takes"], "a non-empty array of strings");
    assert_eq!(
        failure.message,
        "'operationIds' takes a non-empty array of strings; got []."
    );

    let failure = queue(&host, &call, &json!({ "action": "cancel", "operationIds": [7] }))
        .await
        .expect_err("a misshapen list");
    assert_eq!(failure.data.expect("typed")["field"], "operationIds[0]");

    let failure = queue(&host, &call, &json!({ "action": "move_locked", "operationId": "op-1" }))
        .await
        .expect_err("no such action");
    let data = failure.data.expect("typed");
    assert_eq!(
        (data["refusal"].as_str(), data["field"].as_str()),
        (Some("invalidParams"), Some("action"))
    );
}
