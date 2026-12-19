//! `queue`'s cells: the reply wording (pure), and the handler over a host with an engine of the
//! test's own, or with none. The app's golden cells (`tools/tests/queue_golden_tests.rs`) pin the
//! same answers through its dispatch.

use super::*;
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
        can_retry: false,
        items: None,
        conflict_policy: None,
        started_at: None,
    }
}

fn text(answer: ToolAnswer) -> String {
    answer
        .expect("an OK answer")
        .as_str()
        .expect("the answer is a string")
        .to_string()
}

// ── Over a host ─────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_operation_pauses_and_resumes() {
    let (host, engine) = host_with_engine();
    let fixture = QueuedOperationFixture::park_on(&engine, "crate-queue-pause");
    let id = fixture.holder_id();
    let params = |action: &str| json!({ "action": action, "operationId": id.as_str() });

    let answer = queue(&host, &agent_call(), &params("pause")).await;
    assert_eq!(text(answer), format!("OK: Paused operation {id}."));
    let answer = queue(&host, &agent_call(), &params("resume")).await;
    assert_eq!(text(answer), format!("OK: Resumed operation {id}."));
}

/// A queued operation is live, so the id guard waves it through, and pause is a documented
/// no-op for it (it isn't admitted, so there is no driver to park). An agent that reads
/// "OK: Paused …" here goes on to act on a queue that never stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pausing_a_queued_operation_is_never_reported_as_paused() {
    let (host, engine) = host_with_engine();
    let fixture = QueuedOperationFixture::park_on(&engine, "crate-queue-queued");
    let params = json!({ "action": "pause", "operationId": fixture.queued_id().as_str() });
    let answer = queue(&host, &agent_call(), &params).await;
    assert!(answer.is_err(), "a pause that didn't happen is a refusal: {answer:?}");
}

/// Carrying on and the Locked-items answers are answers to a question, so asking an operation
/// that isn't asking one is refused, ❌ never an `OK` an agent would act on.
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
/// through and the tool would answer "OK: Cancelled …" for an operation that ended minutes ago.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retained_failure_is_refused_as_unknown() {
    let (host, engine) = host_with_engine();
    let id = OperationId::from_wire("crate-queue-retained");
    engine.retain_failure(
        &id,
        WriteOperationType::Copy,
        &WriteOperationError::IoError {
            path: "/test/photos/a.raw".to_string(),
            message: "disk went away".into(),
        },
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
        Err(ToolFailure::invalid_params(format!(
            "Unknown operationId '{id}': it isn't a currently queued, running, or paused operation. See cmdr://state operations."
        )))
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
    assert_eq!(
        text(answer),
        "OK: Nothing to pause: no operation is running. See cmdr://state operations."
    );
    let answer = queue(&host, &call, &json!({ "action": "resume_all" })).await;
    assert_eq!(
        text(answer),
        "OK: Nothing to resume: no operation is paused. See cmdr://state operations."
    );

    let unknown = ToolFailure::invalid_params(
        "Unknown operationId 'op-1': it isn't a currently queued, running, or paused operation. See cmdr://state operations.",
    );
    for action in ["pause", "resume", "cancel", "continue_without_gone", "skip_locked"] {
        let answer = queue(&host, &call, &json!({ "action": action, "operationId": "op-1" })).await;
        assert_eq!(answer, Err(unknown.clone()), "{action}");
    }
    let answer = queue_move_locked(&host, &call, &json!({ "operationId": "op-1" })).await;
    assert_eq!(answer, Err(unknown));

    // Cancelling several names no id it checks, so it says what it asked for.
    let answer = queue(&host, &call, &json!({ "action": "cancel", "operationIds": ["a", "b"] })).await;
    assert_eq!(text(answer), "OK: Cancelled 2 operations (kept already-copied files).");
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
        assert!(is_controllable(&operations, id), "{id} should still be actionable");
    }
}

#[test]
fn a_retained_failure_is_not_controllable() {
    // It's in the snapshot so the queue window can show why it stopped, but
    // pausing or cancelling it does nothing at all.
    let operations = vec![row("op-failed", LifecycleStatus::Failed)];
    assert!(!is_controllable(&operations, "op-failed"));
}

#[test]
fn an_unknown_id_is_not_controllable() {
    assert!(!is_controllable(
        &[row("op-running", LifecycleStatus::Running)],
        "op-other"
    ));
}

// ── The replies ─────────────────────────────────────────────────────────────

/// The whole mapping in one place: an `OK` means the caller's intent holds
/// (the queue stopped, or already was stopped), and nothing else may be
/// phrased as one.
#[test]
fn only_an_outcome_the_caller_asked_for_answers_ok() {
    for (outcome, expected_ok) in [
        (PauseOutcome::Applied, true),
        (PauseOutcome::AlreadyInState, true),
        (PauseOutcome::NotApplicable, false),
    ] {
        assert_eq!(
            pause_reply(&OperationId::from_wire("op-1"), outcome).is_ok(),
            expected_ok,
            "pause reply for {outcome:?}"
        );
        assert_eq!(
            resume_reply(&OperationId::from_wire("op-1"), outcome).is_ok(),
            expected_ok,
            "resume reply for {outcome:?}"
        );
    }
}

/// A pause during the scan reads exactly like any other pause, because it
/// IS one: the walk parks on the same gate. The reply must not hedge: the
/// hedged version told users a pause was coming that never arrived.
#[test]
fn a_pause_that_happened_says_so_without_hedging() {
    let reply = pause_reply(&OperationId::from_wire("op-1"), PauseOutcome::Applied);
    assert_eq!(text(reply), "OK: Paused operation op-1.");
}

/// Only the answer that reached the operation earns an `OK`, worded for what it did.
#[test]
fn an_answer_that_reached_the_operation_says_what_it_does() {
    let id = OperationId::from_wire("op-1");
    assert_eq!(
        text(continue_reply(&id, SourcesGoneAnswerOutcome::Continued)),
        "OK: Operation op-1 is carrying on with the sources that are still there."
    );
    assert_eq!(
        text(locked_reply(
            &id,
            LockedSourcesAnswer::Skip,
            LockedSourcesAnswerOutcome::Answered
        )),
        "OK: Operation op-1 is leaving its Locked items where they are and moving the rest."
    );
    assert_eq!(
        text(locked_reply(
            &id,
            LockedSourcesAnswer::MoveAnyway,
            LockedSourcesAnswerOutcome::Answered
        )),
        "OK: Operation op-1 is moving its Locked items too, unlocking each for the move and locking it again where it lands."
    );
    let settled = ToolFailure::invalid_params(
        "Unknown operationId 'op-1': it settled before the answer arrived. See cmdr://state operations.",
    );
    assert_eq!(
        continue_reply(&id, SourcesGoneAnswerOutcome::UnknownOperation),
        Err(settled.clone())
    );
    assert_eq!(
        locked_reply(
            &id,
            LockedSourcesAnswer::Skip,
            LockedSourcesAnswerOutcome::UnknownOperation
        ),
        Err(settled)
    );
}

// ── The sweeps (`pause_all` / `resume_all`) ─────────────────────────────────
//
// The fold from per-operation outcomes into counts (`PauseAllOutcome`) is tested in
// `crates/cmdr-operations/src/manager/tests.rs`; what's here is the wording.

/// The defect this closes: an empty sweep used to answer "OK: Paused every
/// running operation", and an agent acting on that believes the device went
/// quiet.
#[test]
fn a_sweep_that_touched_nothing_never_claims_it_paused_anything() {
    assert_eq!(
        pause_all_reply(PauseAllOutcome::default()),
        "OK: Nothing to pause: no operation is running. See cmdr://state operations."
    );
    assert_eq!(
        resume_all_reply(PauseAllOutcome::default()),
        "OK: Nothing to resume: no operation is paused. See cmdr://state operations."
    );
}

#[test]
fn a_sweep_counts_what_it_paused() {
    let text = pause_all_reply(PauseAllOutcome {
        applied: 3,
        ..PauseAllOutcome::default()
    });
    assert_eq!(text, "OK: Paused 3 operations.");
}

/// Every count in a mixed sweep gets said. An agent reconciles the answer
/// against `cmdr://state`, so a reply that mentions only the flips reads as
/// a sweep that did more than it did.
#[test]
fn a_sweep_says_what_happened_to_every_operation_it_asked() {
    let text = pause_all_reply(PauseAllOutcome {
        applied: 1,
        already_in_state: 2,
        not_applicable: 0,
    });
    assert_eq!(text, "OK: Paused 1 operation. 2 operations were already paused.");
}

/// A settle race is the only way a sweep meets `NotApplicable`, and saying
/// so beats a count the agent can't reconcile with `cmdr://state`.
#[test]
fn a_sweep_owns_up_to_the_ones_that_got_away() {
    let text = resume_all_reply(PauseAllOutcome {
        applied: 1,
        not_applicable: 1,
        ..PauseAllOutcome::default()
    });
    assert_eq!(
        text,
        "OK: Resumed 1 operation. 1 operation finished before the resume reached it."
    );
}

/// Nothing flipped, so the answer opens by saying so whatever the counts say.
#[test]
fn a_sweep_that_flipped_nothing_opens_with_nothing() {
    let text = pause_all_reply(PauseAllOutcome {
        already_in_state: 4,
        ..PauseAllOutcome::default()
    });
    assert_eq!(text, "OK: Nothing to pause: 4 operations were already paused.");
}

/// Every sweep reply names the intent that now holds, so nothing reads as a
/// bare "done" (`docs/style-guide.md`: no "error" / "failed" either).
///
/// The two `contains` below assert a COPY rule on our own English prose, not error
/// classification: the wording IS what's under test, so there is no typed value to
/// match instead.
#[test]
fn no_sweep_reply_uses_the_words_this_app_refuses() {
    let shapes = [
        PauseAllOutcome::default(),
        PauseAllOutcome {
            applied: 2,
            already_in_state: 1,
            not_applicable: 1,
        },
        PauseAllOutcome {
            already_in_state: 4,
            ..PauseAllOutcome::default()
        },
    ];
    for shape in shapes {
        for text in [pause_all_reply(shape), resume_all_reply(shape)] {
            let lowered = text.to_lowercase();
            // allowed-error-string-match: a copy rule on our own prose, not classification
            assert!(!lowered.contains("error"), "got {text}");
            // allowed-error-string-match: a copy rule on our own prose, not classification
            assert!(!lowered.contains("failed"), "got {text}");
            assert!(text.starts_with("OK: "), "got {text}");
        }
    }
}
