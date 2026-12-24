//! `operations_rollback`'s cells, through the tool's own door (decode, run, shape), over the write
//! rigs: real folders under a temp dir, a real local engine, a real journal. A rollback is a write,
//! so the cells are the data-safety ones: a copy is never taken from the only copy, a later change
//! survives, a new file on a restore target survives, an extract's landed copies come off and the
//! archive stays, a person's operation needs a person's yes, and a partial says so. The engine's
//! per-item rechecks have their own cells in `cmdr-operations`; these pin what THIS tool answers
//! and refuses. Unix only: the cells place real temp paths under `/`.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use cmdr_archive::test_fixtures::{build_zip, dir, stored};
use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::app_text;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume};
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, RollbackState};
use cmdr_operation_log::writer::OpenOperation;
use cmdr_operations::testing::{QueuedOperationFixture, TestOperationLog};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::transfer::tests::{Rig, done_row, names_in, refused, rig_with_journal};
use crate::ctx::{CallCtx, Consent, ToolAnswer};
use crate::jobs::operations_rollback;
use crate::test_support::{agent_call, host_with_engine};
use crate::write::{copy_items, extract_archive, move_items};

const WAIT: Duration = Duration::from_secs(10);

/// The agent's call, started by `initiator`.
fn call_by(initiator: Initiator) -> CallCtx {
    CallCtx {
        initiator,
        ..agent_call()
    }
}

/// A call that comes after a person said yes to taking `operation_id` back.
fn agreed_rollback(operation_id: &str) -> CallCtx {
    CallCtx {
        consent: Consent::AgreedRollback {
            operation_id: operation_id.to_string(),
            cautions: Vec::new(),
        },
        ..agent_call()
    }
}

/// A call after a person said yes to taking `operation_id` back with `cautions` named in the question.
fn agreed_rollback_to(operation_id: &str, cautions: Vec<crate::ctx::Caution>) -> CallCtx {
    CallCtx {
        consent: Consent::AgreedRollback {
            operation_id: operation_id.to_string(),
            cautions,
        },
        ..agent_call()
    }
}

async fn rollback(rig: &Rig, call: &CallCtx, id: &str) -> ToolAnswer {
    operations_rollback(&rig.host, call, &json!({ "operationId": id })).await
}

/// A copy of `paths` into `out`, started by `initiator`, finished and journaled. Answers its id.
async fn copied(rig: &Rig, log: &TestOperationLog, initiator: Initiator, paths: &[&str]) -> String {
    rig.dir("out");
    let answer = copy_items(&rig.host, &call_by(initiator), &rig.params(paths, "out"))
        .await
        .expect("it starts");
    finished(rig, log, &answer).await
}

/// Waits for the operation `answer` names to be over, and answers its id. The journal row reads
/// done a moment before the engine lets the operation go, and a rollback asks the engine first.
async fn finished(rig: &Rig, log: &TestOperationLog, answer: &Value) -> String {
    let id = answer["operationId"].as_str().expect("an id").to_string();
    done_row(log, &id).await;
    wait_until_async(WAIT, "the operation to leave the queue", || {
        !rig._engine.list_operations().iter().any(|op| op.operation_id == id)
    })
    .await;
    log.writer().flush_blocking().expect("the journal drains");
    id
}

/// The operation's journaled rollback state.
fn state_of(log: &TestOperationLog, id: &str) -> RollbackState {
    let conn = open_read_connection(log.db()).expect("read connection");
    read_operation(&conn, id).expect("read").expect("a row").rollback_state
}

fn read(rig: &Rig, rel: &str) -> String {
    std::fs::read_to_string(rig.root.join(rel)).expect("a file")
}

// ============================================================================
// Taking back what an agent did
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_copy_is_taken_back_and_the_original_stays() {
    let (rig, log) = rig_with_journal("rollback-copy");
    rig.make("docs/a.txt", "from a");
    let id = copied(&rig, &log, Initiator::Agent, &["docs/a.txt"]).await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt"]);

    let answer = rollback(&rig, &agent_call(), &id).await.expect("it rolls back");

    assert_eq!(answer["outcome"], "rolledBack");
    assert_eq!(answer["restored"], 1);
    assert_eq!(answer["skipped"], 0);
    assert!(
        answer.get("skips").is_none() && answer.get("note").is_none(),
        "{answer}"
    );
    assert_eq!(answer["rollbackState"], "rolledBack");
    assert!(names_in(&rig.root.join("out")).is_empty(), "the copy came off");
    assert_eq!(read(&rig, "docs/a.txt"), "from a", "the original was never touched");
    assert_eq!(state_of(&log, &id), RollbackState::RolledBack);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_move_goes_back_where_it_came_from() {
    let (rig, log) = rig_with_journal("rollback-move");
    rig.make("docs/m.txt", "moved");
    rig.dir("out");
    let answer = move_items(&rig.host, &agent_call(), &rig.params(&["docs/m.txt"], "out"))
        .await
        .expect("it starts");
    let id = finished(&rig, &log, &answer).await;
    assert_eq!(names_in(&rig.root.join("out")), ["m.txt"]);

    let answer = rollback(&rig, &agent_call(), &id).await.expect("it rolls back");

    assert_eq!(answer["outcome"], "rolledBack");
    assert_eq!(read(&rig, "docs/m.txt"), "moved");
    assert!(names_in(&rig.root.join("out")).is_empty());
}

/// An archive at `name` under the rig's root, routed the way the app's volume manager routes it.
fn zip_in(rig: &Rig, name: &str, bytes: &[u8]) -> String {
    std::fs::write(rig.root.join(name), bytes).expect("an archive file");
    let path = rig.path(name);
    let at = app_text::parse(&path).expect("an app path");
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    let volume = ArchiveVolume::new_at(parent, at.clone(), ArchiveFormat::Zip, VolumeHost::detached());
    rig._engine.volumes().route(&at, RoutedKind::Archive, Arc::new(volume));
    path
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_extracts_landed_copies_come_off_and_the_archive_stays_whole() {
    let (rig, log) = rig_with_journal("rollback-extract");
    rig.dir("out");
    let zip = zip_in(
        &rig,
        "photos.zip",
        &build_zip(&[
            stored("top.txt", "t"),
            dir("docs/"),
            stored("docs/a.txt", "from a"),
            stored("docs/sub/b.txt", "from b"),
        ]),
    );
    let answer = extract_archive(
        &rig.host,
        &agent_call(),
        &json!({ "path": zip, "destination": rig.path("out") }),
    )
    .await
    .expect("it starts");
    let id = finished(&rig, &log, &answer).await;
    assert_eq!(names_in(&rig.root.join("out")), ["docs", "top.txt"]);
    let archive_before = std::fs::read(rig.root.join("photos.zip")).expect("the archive");

    let answer = rollback(&rig, &agent_call(), &id).await.expect("it rolls back");

    assert_eq!(answer["outcome"], "rolledBack", "{answer}");
    assert_eq!(answer["skipped"], 0, "{answer}");
    assert!(
        names_in(&rig.root.join("out")).is_empty(),
        "every landed copy came off, folders included"
    );
    assert_eq!(
        std::fs::read(rig.root.join("photos.zip")).expect("the archive"),
        archive_before,
        "the archive is untouched"
    );
}

// ============================================================================
// What a later change keeps
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_changed_since_stays_and_the_answer_is_partial_never_rolled_back() {
    let (rig, log) = rig_with_journal("rollback-partial");
    rig.make("docs/a.txt", "from a");
    rig.make("docs/b.txt", "from b");
    let id = copied(&rig, &log, Initiator::Agent, &["docs/a.txt", "docs/b.txt"]).await;
    // Someone edits one copy after the operation.
    std::fs::write(rig.root.join("out/b.txt"), "edited later, and longer than before").expect("an edit");

    let answer = rollback(&rig, &agent_call(), &id).await.expect("it runs");

    assert_eq!(answer["outcome"], "partiallyRolledBack", "{answer}");
    assert_eq!(answer["restored"], 1);
    assert_eq!(answer["skipped"], 1);
    assert_eq!(answer["rollbackState"], "partiallyRolledBack");
    assert_eq!(
        answer["skips"],
        json!([{ "reason": "drift", "count": 1, "example": "b.txt" }])
    );
    assert!(answer["note"].is_string(), "a partial says what happened to the rest");
    assert_eq!(
        names_in(&rig.root.join("out")),
        ["b.txt"],
        "the unchanged copy came off"
    );
    assert_eq!(
        read(&rig, "out/b.txt"),
        "edited later, and longer than before",
        "the edit survived"
    );
    assert_eq!(state_of(&log, &id), RollbackState::PartiallyRolledBack);

    // Rolling back again retries the rest, and the edit still survives: nothing comes back.
    let again = rollback(&rig, &agent_call(), &id).await.expect("it runs");
    assert_eq!(again["outcome"], "nothingRolledBack", "{again}");
    assert_eq!(again["restored"], 0);
    assert_eq!(read(&rig, "out/b.txt"), "edited later, and longer than before");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_whose_original_is_gone_is_kept_because_it_is_the_only_one_left() {
    let (rig, log) = rig_with_journal("rollback-original-gone");
    rig.make("docs/a.txt", "the only copy now");
    let id = copied(&rig, &log, Initiator::Agent, &["docs/a.txt"]).await;
    std::fs::remove_file(rig.root.join("docs/a.txt")).expect("the original goes");

    let answer = rollback(&rig, &agent_call(), &id).await.expect("it runs");

    assert_eq!(answer["outcome"], "nothingRolledBack", "{answer}");
    assert_eq!(answer["restored"], 0);
    assert_eq!(answer["skips"][0]["reason"], "originalGone");
    assert_eq!(
        read(&rig, "out/a.txt"),
        "the only copy now",
        "undoing the copy would have deleted the only one"
    );

    // Nothing came back, so the next try isn't "the rest".
    let again = operations_rollback(&rig.host, &agent_call(), &json!({ "operationId": id, "dryRun": true }))
        .await
        .expect("a plan");
    assert_eq!(again["wouldRollBack"]["picksUpTheRest"], false, "{again}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_file_on_a_moves_old_place_is_never_overwritten_by_the_way_back() {
    let (rig, log) = rig_with_journal("rollback-occupied");
    rig.make("docs/x.txt", "moved away");
    rig.dir("out");
    let answer = move_items(&rig.host, &agent_call(), &rig.params(&["docs/x.txt"], "out"))
        .await
        .expect("it starts");
    let id = finished(&rig, &log, &answer).await;
    // A new write lands where the file used to be, before the rollback.
    rig.make("docs/x.txt", "a new file, written meanwhile");

    let answer = rollback(&rig, &agent_call(), &id).await.expect("it runs");

    assert_eq!(answer["outcome"], "nothingRolledBack", "{answer}");
    assert_eq!(answer["skips"][0]["reason"], "restoreTargetOccupied");
    assert_eq!(read(&rig, "docs/x.txt"), "a new file, written meanwhile");
    assert_eq!(
        read(&rig, "out/x.txt"),
        "moved away",
        "the moved file stayed where it went"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_gained_a_file_is_not_removed_with_it() {
    let (rig, log) = rig_with_journal("rollback-dir-not-empty");
    rig.make("docs/folder/a.txt", "from a");
    let id = copied(&rig, &log, Initiator::Agent, &["docs/folder"]).await;
    rig.make("out/folder/added-later.txt", "someone's new file");

    let answer = rollback(&rig, &agent_call(), &id).await.expect("it runs");

    assert_eq!(answer["outcome"], "partiallyRolledBack", "{answer}");
    assert_eq!(read(&rig, "out/folder/added-later.txt"), "someone's new file");
    assert!(
        !rig.root.join("out/folder/a.txt").exists(),
        "the copy's own file came off"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_rollbacks_racing_run_it_once_and_refuse_the_other_typed() {
    let (rig, log) = rig_with_journal("rollback-race");
    rig.make("docs/a.txt", "from a");
    let id = copied(&rig, &log, Initiator::Agent, &["docs/a.txt"]).await;

    let (one, two) = (agent_call(), agent_call());
    let (first, second) = tokio::join!(rollback(&rig, &one, &id), rollback(&rig, &two, &id));

    let (done, other) = match (first, second) {
        (Ok(done), other) | (other, Ok(done)) => (done, other),
        (first, second) => panic!("neither ran: {first:?} / {second:?}"),
    };
    assert_eq!(done["outcome"], "rolledBack");
    let (_, token, _) = refused(other);
    assert!(
        ["alreadyRollingBack", "alreadyRolledBack"].contains(&token.as_str()),
        "the second is refused typed, got {token}"
    );
    assert_eq!(read(&rig, "docs/a.txt"), "from a");
    assert!(names_in(&rig.root.join("out")).is_empty());
}

// ============================================================================
// Whose operation it was
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_operation_is_not_undone_by_an_agent_with_nobody_to_ask() {
    let (rig, log) = rig_with_journal("rollback-person");
    rig.make("docs/a.txt", "from a");
    let id = copied(&rig, &log, Initiator::User, &["docs/a.txt"]).await;

    let (code, token, data) = refused(rollback(&rig, &agent_call(), &id).await);

    assert_eq!((code, token.as_str()), (-32602, "needsPerson"));
    assert_eq!(data["startedBy"], "user");
    assert_eq!(read(&rig, "out/a.txt"), "from a", "nothing came off");
    assert_eq!(state_of(&log, &id), RollbackState::Rollbackable);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_kinds_operation_needs_a_person_too_and_so_does_an_unasked_call() {
    let (rig, log) = rig_with_journal("rollback-other-agent");
    rig.make("docs/a.txt", "from a");
    let id = copied(&rig, &log, Initiator::AiClient, &["docs/a.txt"]).await;

    // The in-app agent rolling back an outside client's copy.
    let (_, token, data) = refused(rollback(&rig, &call_by(Initiator::Agent), &id).await);
    assert_eq!(
        (token.as_str(), &data["startedBy"]),
        ("needsPerson", &json!("aiClient"))
    );
    // A call that would have asked, with no yes behind it.
    let unasked = CallCtx {
        consent: Consent::NotAsked,
        ..call_by(Initiator::AiClient)
    };
    let (_, token, _) = refused(rollback(&rig, &unasked, &id).await);
    assert_eq!(token, "needsPerson");
    assert_eq!(read(&rig, "out/a.txt"), "from a");

    // The same kind, nobody to ask: its own operation.
    let answer = rollback(&rig, &call_by(Initiator::AiClient), &id)
        .await
        .expect("its own");
    assert_eq!(answer["outcome"], "rolledBack");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_yes_covers_their_operation_and_only_the_one_they_saw() {
    let (rig, log) = rig_with_journal("rollback-yes");
    rig.make("docs/a.txt", "from a");
    rig.make("docs/b.txt", "from b");
    let first = copied(&rig, &log, Initiator::User, &["docs/a.txt"]).await;
    let second = copied(&rig, &log, Initiator::User, &["docs/b.txt"]).await;

    // A yes to the first is no yes to the second: the handler refuses, and nothing comes off.
    let wrong = rollback(&rig, &agreed_rollback(&first), &second)
        .await
        .expect_err("a different operation");
    assert_eq!(wrong.code, -32603, "a host's break, not a token");
    assert!(rig.root.join("out/b.txt").exists());

    let answer = rollback(&rig, &agreed_rollback(&first), &first)
        .await
        .expect("their yes");
    assert_eq!(answer["outcome"], "rolledBack");
    assert!(!rig.root.join("out/a.txt").exists());
    assert!(rig.root.join("out/b.txt").exists(), "the other stays");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_says_what_would_come_back_and_who_must_agree_and_starts_nothing() {
    let (rig, log) = rig_with_journal("rollback-dry");
    rig.make("docs/a.txt", "from a");
    rig.make("docs/b.txt", "from b");
    let own = copied(&rig, &log, Initiator::Agent, &["docs/a.txt"]).await;
    let persons = copied(&rig, &log, Initiator::User, &["docs/b.txt"]).await;
    let dry = |id: &str| json!({ "operationId": id, "dryRun": true });

    let answer = operations_rollback(&rig.host, &agent_call(), &dry(&own))
        .await
        .expect("a plan");
    assert_eq!(answer["dryRun"], true);
    assert_eq!(answer["wouldRollBack"]["operationId"], own.as_str());
    assert_eq!(answer["wouldRollBack"]["kind"], "copy");
    assert_eq!(answer["wouldRollBack"]["startedBy"], "agent");
    assert_eq!(answer["needsPerson"], false);

    let answer = operations_rollback(&rig.host, &agent_call(), &dry(&persons))
        .await
        .expect("a plan");
    assert_eq!(answer["needsPerson"], true);

    assert_eq!(state_of(&log, &own), RollbackState::Rollbackable, "nothing started");
    assert_eq!(state_of(&log, &persons), RollbackState::Rollbackable);
    assert!(rig.root.join("out/a.txt").exists() && rig.root.join("out/b.txt").exists());
}

// ============================================================================
// What it refuses, before anything is set or touched
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_journal_refuses_comes_back_typed_and_changes_nothing() {
    let (rig, log) = rig_with_journal("rollback-refusals");
    rig.make("docs/a.txt", "from a");
    let id = copied(&rig, &log, Initiator::Agent, &["docs/a.txt"]).await;

    let (code, token, data) = refused(rollback(&rig, &agent_call(), "no-such-operation").await);
    assert_eq!((code, token.as_str()), (-32602, "unknownOperation"));
    assert_eq!(data, json!({ "refusal": "unknownOperation" }));

    rollback(&rig, &agent_call(), &id).await.expect("it rolls back");
    let (_, token, _) = refused(rollback(&rig, &agent_call(), &id).await);
    assert_eq!(token, "alreadyRolledBack");

    // A rollback is never rolled back in turn.
    let row = done_row(&log, &id).await;
    let inverse = row.inverse_op_id.expect("the rollback's own id");
    done_row(&log, &inverse).await;
    let (_, token, _) = refused(rollback(&rig, &agent_call(), &inverse).await);
    assert_eq!(token, "isARollback");

    let (_, token, data) = refused(operations_rollback(&rig.host, &agent_call(), &json!({ "operationId": "" })).await);
    assert_eq!(token, "invalidParams");
    assert_eq!(data["field"], "operationId");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_operation_that_is_still_running_refuses_and_points_at_cancel() {
    let (host, engine) = host_with_engine();
    let fixture = QueuedOperationFixture::park_on(&engine, "rollback-live");
    let holder = fixture.holder_id().as_str().to_string();

    let (code, token, data) =
        refused(operations_rollback(&host, &agent_call(), &json!({ "operationId": holder })).await);

    assert_eq!((code, token.as_str()), (-32602, "stillRunning"));
    assert_eq!(data["operationId"], holder.as_str());
}

/// A tag edit isn't the engine's: only the journal knows it's still going. Until it ends its row has
/// no undo, which is ❌ never a reason to say it can't be undone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tag_edit_that_is_still_being_written_is_running_not_beyond_undo() {
    let (rig, log) = rig_with_journal("rollback-tag-live");
    let id = cmdr_operation_log::new_operation_id();
    let _writing = log.log().journal_open(OpenOperation {
        op_id: id.clone(),
        kind: OpKind::Tag,
        archive_subkind: None,
        initiator: Initiator::Agent,
        source_volume_id: Some("root".into()),
        dest_volume_id: None,
        item_count: 2,
        started_at: 1,
        rolls_back_op_id: None,
        execution_status: ExecutionStatus::Running,
    });
    log.writer().flush_blocking().expect("the journal drains");

    let (code, token, data) = refused(rollback(&rig, &agent_call(), id.as_str()).await);

    assert_eq!((code, token.as_str()), (-32602, "stillRunning"));
    assert_eq!(data["operationId"], id.as_str());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_call_leaves_the_rollback_running_and_it_still_finishes() {
    let (rig, log) = rig_with_journal("rollback-stopped");
    rig.make("docs/a.txt", "from a");
    let id = copied(&rig, &log, Initiator::Agent, &["docs/a.txt"]).await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let stopped = CallCtx { cancel, ..agent_call() };

    let answer = rollback(&rig, &stopped, &id).await.expect("an answer");

    // The call stopped waiting, never the rollback: it's a managed operation of its own.
    assert!(["rollingBack", "rolledBack"].contains(&answer["outcome"].as_str().expect("an outcome")));
    wait_until_async(WAIT, "the rollback to finish", || {
        state_of(&log, &id) == RollbackState::RolledBack
    })
    .await;
    assert!(names_in(&rig.root.join("out")).is_empty());
}

// ============================================================================
// An identified agent is never "nobody to ask"
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_identified_agent_never_rolls_back_unasked_even_its_own_kinds_operation() {
    let (rig, log) = rig_with_journal("rollback-identified");
    rig.make("docs/a.txt", "from a");
    let id = copied(&rig, &log, Initiator::AiClient, &["docs/a.txt"]).await;
    let agent = cmdr_grants::AgentRef {
        id: "00000000000000000000000000000001".parse().expect("an id"),
        name: "another-client".to_string(),
        client_name: None,
    };
    let identified = CallCtx {
        agent: Some(agent),
        ..call_by(Initiator::AiClient)
    };

    let (_, token, data) = refused(rollback(&rig, &identified, &id).await);

    assert_eq!(token, "needsPerson");
    assert_eq!(data["startedBy"], "aiClient");
    assert_eq!(read(&rig, "out/a.txt"), "from a", "nothing came off");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rollbacks_own_row_is_credited_to_the_caller() {
    let (rig, log) = rig_with_journal("rollback-credit");
    rig.make("docs/a.txt", "from a");
    let id = copied(&rig, &log, Initiator::Agent, &["docs/a.txt"]).await;

    rollback(&rig, &agent_call(), &id).await.expect("it rolls back");

    let original = done_row(&log, &id).await;
    let inverse = original.inverse_op_id.expect("the rollback's own id");
    let row = done_row(&log, &inverse).await;
    assert_eq!(row.initiator, Initiator::Agent);
    assert_eq!(row.rolls_back_op_id.as_deref(), Some(id.as_str()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_naming_an_unknown_field_is_refused_by_name() {
    let (rig, _log) = rig_with_journal("rollback-unknown-field");
    let (_, token, _) = refused(
        operations_rollback(
            &rig.host,
            &agent_call(),
            &json!({ "operationId": "x", "autoConfirm": true }),
        )
        .await,
    );
    assert_eq!(token, "invalidParams");
}

// ============================================================================
// A rollback is a write: where it puts things back
// ============================================================================

/// A move out of a `LaunchAgents` folder (the way a person disables a launch agent), journaled.
async fn disabled_launch_agent(rig: &Rig, log: &TestOperationLog) -> String {
    rig.make("home/LaunchAgents/x.plist", "runs later");
    rig.dir("off");
    let answer = move_items(
        &rig.host,
        &agent_call(),
        &rig.params(&["home/LaunchAgents/x.plist"], "off"),
    )
    .await
    .expect("it starts");
    finished(rig, log, &answer).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn putting_a_launch_agent_back_is_a_caution_no_unasked_call_runs() {
    let (rig, log) = rig_with_journal("rollback-autostart");
    let id = disabled_launch_agent(&rig, &log).await;

    // Direct mode, the caller's own operation: the restore would land in an autostart place.
    let (_, token, data) = refused(rollback(&rig, &agent_call(), &id).await);
    assert_eq!(token, "needsPerson");
    assert_eq!(data["cautions"][0]["why"], "landsInProtected");
    assert_eq!(data["cautions"][0]["kinds"], json!(["autostart"]));
    assert!(rig.root.join("off/x.plist").exists(), "nothing went back");
    assert!(!rig.root.join("home/LaunchAgents/x.plist").exists());

    // A dry run says so.
    let plan = operations_rollback(&rig.host, &agent_call(), &json!({ "operationId": id, "dryRun": true }))
        .await
        .expect("a plan");
    assert_eq!(plan["needsPerson"], true);
    assert_eq!(plan["wouldRollBack"]["cautions"].as_array().map(Vec::len), Some(1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_that_names_the_ground_puts_it_back_and_one_that_does_not_is_refused() {
    let (rig, log) = rig_with_journal("rollback-autostart-yes");
    let id = disabled_launch_agent(&rig, &log).await;
    let plan = crate::jobs::plan_rollback(&rig.host, &json!({ "operationId": id }), &CancellationToken::new())
        .await
        .expect("a plan");
    assert_eq!(plan.cautions.len(), 1, "the question names the place");

    // A yes to the operation that names no ground isn't a yes to this ground.
    let (_, token, _) = refused(rollback(&rig, &agreed_rollback(&id), &id).await);
    assert_eq!(token, "needsPerson");
    assert!(rig.root.join("off/x.plist").exists());

    let answer = rollback(&rig, &agreed_rollback_to(&id, plan.cautions), &id)
        .await
        .expect("a yes that named it");
    assert_eq!(answer["outcome"], "rolledBack");
    assert_eq!(read(&rig, "home/LaunchAgents/x.plist"), "runs later");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_into_cmdrs_own_data_or_an_unprovable_place_refuses_even_with_a_yes() {
    for (kind, token) in [
        (crate::host::WriteTargetRefusal::CmdrData, "writeProtected"),
        (crate::host::WriteTargetRefusal::Unchecked, "writeTargetUnchecked"),
    ] {
        let (rig, log) = rig_with_journal("rollback-protected");
        rig.make("docs/m.txt", "moved");
        rig.dir("out");
        let answer = move_items(&rig.host, &agent_call(), &rig.params(&["docs/m.txt"], "out"))
            .await
            .expect("it starts");
        let id = finished(&rig, &log, &answer).await;
        rig.gate.deny.lock().expect("the log").push((rig.path("docs"), kind));

        let (_, got, _) = refused(rollback(&rig, &agreed_rollback(&id), &id).await);

        assert_eq!(got, token, "{kind:?}");
        assert_eq!(read(&rig, "out/m.txt"), "moved", "{kind:?}: nothing went back");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copys_rollback_only_removes_so_it_checks_no_landing() {
    let (rig, log) = rig_with_journal("rollback-copy-no-landing");
    rig.make("home/LaunchAgents/x.plist", "runs later");
    let id = copied(&rig, &log, Initiator::Agent, &["home/LaunchAgents/x.plist"]).await;
    rig.gate
        .deny
        .lock()
        .expect("the log")
        .push((rig.path("home"), crate::host::WriteTargetRefusal::Autostart));

    let answer = rollback(&rig, &agent_call(), &id)
        .await
        .expect("a removal needs no landing");
    assert_eq!(answer["outcome"], "rolledBack");
}
