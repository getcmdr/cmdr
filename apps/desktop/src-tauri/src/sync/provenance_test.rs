//! Who a sync run credits: a person's own dialog is theirs, a proposal is its proposer's, and the
//! session decides "the person changed it" from the plan against the proposal the backend holds,
//! ❌ never from a touch or a chain of sessions. Each cell starts a real run on an engine
//! journaling into a scratch log and reads the rows' initiator back.

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;
use std::time::Duration;

use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OperationId};
use cmdr_operations::testing::{CollectorEventSink, TestOperationLog};
use cmdr_sync::model::{CompareOptions, PlanAction, SyncMode, SyncSide};
use cmdr_sync::presets::SyncLocation;

use super::session::{NamedKeys, Proposal, StartConsent, SyncSessions, resolve_side};
use super::test_support::{Disk, generation, opened_as, options, store};
use crate::settings::SyncSettings;
use crate::test_support::wait_until_async;

async fn pair() -> (Disk, Disk) {
    let (left, right) = (Disk::new("prov-left"), Disk::new("prov-right"));
    left.file("/L/docs/a.txt", b"new!", 2_000).await;
    left.file("/L/only-left.txt", b"l", 100).await;
    right.file("/R/docs/a.txt", b"old", 1_000).await;
    (left, right)
}

/// What `propose_sync` records: who asked, and the folders, mode, and options it asked for.
async fn propose(
    sessions: &SyncSessions,
    proposer: Initiator,
    left: &Disk,
    right: &Disk,
    mode: SyncMode,
    proposed: CompareOptions,
    named: NamedKeys,
) -> String {
    let side = |location: SyncLocation, side: SyncSide| async move {
        let resolved = resolve_side(&location, side).await.expect("a side resolves");
        (resolved.volume_id, resolved.root)
    };
    sessions.propose(Proposal::new(
        proposer,
        side(left.at("/L"), SyncSide::Left).await,
        side(right.at("/R"), SyncSide::Right).await,
        mode,
        proposed,
        named,
    ))
}

async fn propose_plain(sessions: &SyncSessions, proposer: Initiator, left: &Disk, right: &Disk) -> String {
    propose(
        sessions,
        proposer,
        left,
        right,
        SyncMode::UpdateRight,
        options(),
        NamedKeys::default(),
    )
    .await
}

/// Opens a session on `/L` and `/R` the way the dialog does, under `proposal`.
async fn open(sessions: &SyncSessions, left: &Disk, right: &Disk, proposal: Option<&str>) -> String {
    open_with(sessions, left, right, SyncMode::UpdateRight, options(), proposal).await
}

async fn open_with(
    sessions: &SyncSessions,
    left: &Disk,
    right: &Disk,
    mode: SyncMode,
    options: CompareOptions,
    proposal: Option<&str>,
) -> String {
    let (id, ready) = opened_as(sessions, left.at("/L"), right.at("/R"), mode, options, proposal).await;
    ready.expect("ready");
    id
}

/// Starts the run on a journaling engine and answers who its rows credit.
async fn credited(sessions: &SyncSessions, id: &str) -> Initiator {
    sessions.review(id, SyncSettings::default()).await.expect("a review");
    let log = TestOperationLog::new("sync-provenance");
    let engine = crate::operations_host::test_engine_journaling_into(&log);
    let started = sessions
        .start(
            id,
            SyncSettings::default(),
            &engine,
            Arc::new(CollectorEventSink::new()),
            100,
            StartConsent::default(),
        )
        .await
        .expect("the run starts");
    // A run journals no row of its own: its parts do, each under the run's initiator.
    let db = log.db().to_path_buf();
    let parts = started.part_operation_ids.clone();
    let rows = move || -> Vec<cmdr_operation_log::store::OperationRow> {
        let Ok(conn) = open_read_connection(&db) else {
            return Vec::new();
        };
        parts
            .iter()
            .filter_map(|id| read_operation(&conn, &OperationId::from_wire(id)).ok().flatten())
            .collect()
    };
    wait_until_async(Duration::from_secs(5), "the run's journal rows to finish", || {
        let rows = rows();
        !rows.is_empty() && rows.iter().all(|row| row.execution_status != ExecutionStatus::Running)
    })
    .await;
    let rows = rows();
    let first = rows.first().expect("the run journaled a row").initiator;
    assert!(
        rows.iter().all(|row| row.initiator == first),
        "every part of a run credits the same initiator"
    );
    first
}

/// The row a pick lands on: the first one, `docs`.
fn first_row(sessions: &SyncSessions, id: &str) -> u32 {
    sessions.rows(id, 0, 1).expect("rows").rows[0].item_id
}

fn skip_first_row(sessions: &SyncSessions, id: &str) {
    let docs = first_row(sessions, id);
    sessions
        .set_action(id, generation(sessions, id), docs, Some(PlanAction::Skip))
        .expect("a pick");
}

#[tokio::test]
async fn a_dialog_a_person_opened_credits_the_person() {
    let (left, right) = pair().await;
    let sessions = store();
    let id = open(&sessions, &left, &right, None).await;
    skip_first_row(&sessions, &id);

    assert_eq!(credited(&sessions, &id).await, Initiator::User);
}

#[tokio::test]
async fn a_proposal_nobody_changed_credits_its_proposer() {
    for proposer in [Initiator::Agent, Initiator::AiClient] {
        let (left, right) = pair().await;
        let sessions = store();
        let proposal = propose_plain(&sessions, proposer, &left, &right).await;
        let id = open(&sessions, &left, &right, Some(&proposal)).await;

        assert_eq!(credited(&sessions, &id).await, proposer);
    }
}

#[tokio::test]
async fn a_row_the_person_changed_makes_the_agents_proposal_mixed_provenance() {
    let (left, right) = pair().await;
    let sessions = store();
    let proposal = propose_plain(&sessions, Initiator::Agent, &left, &right).await;
    let id = open(&sessions, &left, &right, Some(&proposal)).await;
    skip_first_row(&sessions, &id);

    assert_eq!(credited(&sessions, &id).await, Initiator::AgentEdited);
}

/// "Edited" is a diff: a pick put back on the plan's own action changed nothing.
#[tokio::test]
async fn a_pick_put_back_is_no_edit() {
    let (left, right) = pair().await;
    let sessions = store();
    let proposal = propose_plain(&sessions, Initiator::Agent, &left, &right).await;
    let id = open(&sessions, &left, &right, Some(&proposal)).await;
    let docs = first_row(&sessions, &id);
    skip_first_row(&sessions, &id);
    sessions
        .set_action(&id, generation(&sessions, &id), docs, None)
        .expect("back to the plan's");

    assert_eq!(credited(&sessions, &id).await, Initiator::Agent);
}

/// An outside client's proposal stays the client's, whatever the person changed: the log has
/// no mixed variant for a client, and Ask Cmdr never proposed it.
#[tokio::test]
async fn an_outside_clients_proposal_stays_the_clients_after_an_edit() {
    let (left, right) = pair().await;
    let sessions = store();
    let proposal = propose_plain(&sessions, Initiator::AiClient, &left, &right).await;
    let id = open(&sessions, &left, &right, Some(&proposal)).await;
    skip_first_row(&sessions, &id);

    assert_eq!(credited(&sessions, &id).await, Initiator::AiClient);
}

/// A preset re-opens the dialog on its plan, a new session under the same proposal. One that
/// lands back on what was proposed changed nothing.
#[tokio::test]
async fn a_preset_that_lands_on_the_proposed_plan_is_no_edit() {
    let (left, right) = pair().await;
    let sessions = store();
    let proposal = propose_plain(&sessions, Initiator::Agent, &left, &right).await;
    let first = open(&sessions, &left, &right, Some(&proposal)).await;
    sessions.close(&first);
    let id = open(&sessions, &left, &right, Some(&proposal)).await;

    assert_eq!(credited(&sessions, &id).await, Initiator::Agent);
}

/// A preset that moves the dialog to other folders is the person's change to the proposal.
#[tokio::test]
async fn a_preset_that_changes_the_folders_is_an_edit() {
    let (left, right) = pair().await;
    let other = Disk::new("prov-other-left");
    other.file("/L/docs/a.txt", b"other", 2_000).await;
    let sessions = store();
    let proposal = propose_plain(&sessions, Initiator::Agent, &left, &right).await;
    open(&sessions, &left, &right, Some(&proposal)).await;
    let id = open(&sessions, &other, &right, Some(&proposal)).await;

    assert_eq!(credited(&sessions, &id).await, Initiator::AgentEdited);
}

#[tokio::test]
async fn a_preset_that_changes_the_mode_is_an_edit() {
    let (left, right) = pair().await;
    let sessions = store();
    let proposal = propose_plain(&sessions, Initiator::Agent, &left, &right).await;
    open(&sessions, &left, &right, Some(&proposal)).await;
    let id = open_with(&sessions, &left, &right, SyncMode::BothWays, options(), Some(&proposal)).await;

    assert_eq!(credited(&sessions, &id).await, Initiator::AgentEdited);
}

/// A key the proposer named is held to its value; one it left to the person's settings is not.
#[tokio::test]
async fn an_option_the_proposer_named_is_held_to_its_value() {
    let (left, right) = pair().await;
    let sessions = store();
    let proposed = CompareOptions {
        subfolders: false,
        ..options()
    };
    let proposal = propose(
        &sessions,
        Initiator::Agent,
        &left,
        &right,
        SyncMode::UpdateRight,
        proposed.clone(),
        NamedKeys {
            subfolders: true,
            ..NamedKeys::default()
        },
    )
    .await;
    let as_proposed = open_with(
        &sessions,
        &left,
        &right,
        SyncMode::UpdateRight,
        proposed,
        Some(&proposal),
    )
    .await;
    let changed = open_with(
        &sessions,
        &left,
        &right,
        SyncMode::UpdateRight,
        options(),
        Some(&proposal),
    )
    .await;

    assert_eq!(credited(&sessions, &as_proposed).await, Initiator::Agent);
    assert_eq!(credited(&sessions, &changed).await, Initiator::AgentEdited);
}

// ── The broken chains: the proposal outlives every way a session can go missing ──────────────

/// The proposer's first open fails (here: a side that doesn't resolve), the person picks other
/// folders, and the dialog opens again.
#[tokio::test]
async fn an_open_that_failed_first_doesnt_hand_the_person_s_plan_to_the_agent() {
    let (left, right) = pair().await;
    let other = Disk::new("prov-failed-other");
    other.file("/L/docs/a.txt", b"x", 2_000).await;
    let sessions = store();
    let proposal = propose_plain(&sessions, Initiator::Agent, &left, &right).await;
    let missing = SyncLocation {
        volume_id: test_volume_id("no-such-volume"),
        path: "/L".to_string(),
    };
    assert!(super::session::resolve_sides(&missing, &right.at("/R")).await.is_err());
    let id = open(&sessions, &other, &right, Some(&proposal)).await;

    assert_eq!(credited(&sessions, &id).await, Initiator::AgentEdited);
}

/// A preset re-open fails after the old session was closed, and the dialog opens again.
#[tokio::test]
async fn a_preset_reopen_after_the_old_session_closed_keeps_the_proposal() {
    let (left, right) = pair().await;
    let other = Disk::new("prov-closed-other");
    other.file("/L/docs/a.txt", b"x", 2_000).await;
    let sessions = store();
    let proposal = propose_plain(&sessions, Initiator::Agent, &left, &right).await;
    let first = open(&sessions, &left, &right, Some(&proposal)).await;
    sessions.close(&first);
    let id = open(&sessions, &other, &right, Some(&proposal)).await;

    assert_eq!(credited(&sessions, &id).await, Initiator::AgentEdited);
}

/// Two opens overlap: each stands on its own against the one proposal.
#[tokio::test]
async fn overlapping_opens_each_compare_against_the_proposal() {
    let (left, right) = pair().await;
    let other = Disk::new("prov-overlap-other");
    other.file("/L/docs/a.txt", b"x", 2_000).await;
    let other_right = Disk::new("prov-overlap-other-right");
    other_right.file("/R/docs/a.txt", b"old", 1_000).await;
    let sessions = store();
    let proposal = propose_plain(&sessions, Initiator::Agent, &left, &right).await;
    let (as_proposed, elsewhere) = tokio::join!(
        open(&sessions, &left, &right, Some(&proposal)),
        open(&sessions, &other, &other_right, Some(&proposal)),
    );

    assert_eq!(credited(&sessions, &as_proposed).await, Initiator::Agent);
    assert_eq!(credited(&sessions, &elsewhere).await, Initiator::AgentEdited);
}

/// The webview can only point at a proposal: one the backend doesn't hold credits the outside
/// client, ❌ never the person.
#[tokio::test]
async fn a_proposal_the_backend_doesnt_hold_credits_the_outside_client() {
    let (left, right) = pair().await;
    let sessions = store();
    let id = open(&sessions, &left, &right, Some("made-up")).await;

    assert_eq!(credited(&sessions, &id).await, Initiator::AiClient);
}
