//! Who may still change a group: re-propose's pending-only guard, and the recovery sweep
//! that freezes what the app died on.

use super::super::*;
use super::{group_with_ops, migrated_conn, status_of};
use crate::types::{ProposalStatus, ProposalVerb};
use cmdr_fs::location::Location;

/// A move group over one source, for re-proposing a group into something else.
fn amended_group(source: &str) -> NewGroup {
    NewGroup {
        proposer: Initiator::Agent,
        intent: GroupIntent::Move {
            destination: WritableDestination::new(
                Location {
                    volume_id: "root".to_string(),
                    path: "/Users/someone/Documents/Invoices".to_string(),
                },
                |_| false,
            )
            .expect("an ordinary folder is a writable destination"),
            sources: vec![TransferOp {
                source_path: source.to_string(),
                new_name: None,
                snapshot: None,
            }],
        },
        source_volume_id: "root".to_string(),
        display_name: "one invoice".to_string(),
        rationale: None,
        selector: None,
    }
}

/// A pending group is its author's to amend: a re-propose replaces its ops and its text.
#[test]
fn re_proposing_a_pending_group_replaces_its_ops() {
    let conn = migrated_conn();
    let group_id = group_with_ops(&conn, 5);

    let outcome =
        repropose_group(&conn, group_id, &amended_group("/Users/someone/Downloads/inv.pdf"), 200).expect("re-propose");
    assert_eq!(outcome, ReproposeOutcome::Reproposed);

    let ops = page_ops(&conn, group_id, 100, 0).expect("ops");
    assert_eq!(ops.len(), 1, "the old op rows are gone, not merged with");
    assert_eq!(ops[0].source_path, "/Users/someone/Downloads/inv.pdf");
    let group = get_group(&conn, group_id).expect("read").expect("exists");
    assert_eq!(group.verb, ProposalVerb::Move);
    assert_eq!(
        group.destination.as_ref().map(|p| p.wire()).as_deref(),
        Some("/Users/someone/Documents/Invoices")
    );
}

/// A re-propose TEARS UP the acceptance record. Without this, a preflight taken against the
/// old op list would still bind, and an amended list could ride an older approval onto the
/// filesystem.
#[test]
fn re_proposing_tears_up_the_acceptance_record() {
    let conn = migrated_conn();
    let group_id = group_with_ops(&conn, 3);
    record_acceptance(&conn, group_id, 0, &OpSelection::all_except(&[]), 200).expect("preflight");

    repropose_group(&conn, group_id, &amended_group("/Users/someone/Downloads/inv.pdf"), 210).expect("re-propose");

    let outcome = claim_group_for_execution(&conn, group_id, 300).expect("claim");
    assert!(
        matches!(
            outcome,
            ClaimOutcome::Refused(ClaimRefusal::BindingMismatch { accepted: None, .. })
        ),
        "the old acceptance must not survive the amendment: {outcome:?}"
    );
}

/// The review-time race (#747 review): the user reads a trash group, the agent amends it into a
/// MOVE somewhere else, the user clicks approve. Preflight would happily bind the new list, so
/// the revision the user read is what refuses it: nothing recorded, nothing claimed, the group
/// still pending under its new verb.
#[test]
fn approving_the_revision_the_user_read_refuses_once_the_agent_amended_it() {
    let conn = migrated_conn();
    let group_id = group_with_ops(&conn, 3);
    let shown = get_group(&conn, group_id).expect("read").expect("exists").revision;

    repropose_group(&conn, group_id, &amended_group("/Users/someone/Downloads/inv.pdf"), 210).expect("re-propose");

    let outcome = record_acceptance(&conn, group_id, shown, &OpSelection::all_except(&[]), 220).expect("preflight");
    assert_eq!(
        outcome,
        AcceptanceOutcome::RevisionChanged {
            shown,
            found: shown + 1
        }
    );
    let claim = claim_group_for_execution(&conn, group_id, 300).expect("claim");
    assert!(
        matches!(
            claim,
            ClaimOutcome::Refused(ClaimRefusal::BindingMismatch { accepted: None, .. })
        ),
        "nothing was accepted, so nothing claims: {claim:?}"
    );
    let group = get_group(&conn, group_id).expect("read").expect("exists");
    assert_eq!(group.status, ProposalStatus::Pending);
    assert_eq!(group.verb, ProposalVerb::Move, "the amend itself stands");

    let fresh =
        record_acceptance(&conn, group_id, group.revision, &OpSelection::all_except(&[]), 230).expect("preflight");
    assert!(
        matches!(fresh, AcceptanceOutcome::Accepted { .. }),
        "the version the user re-read approves: {fresh:?}"
    );
}

/// Every amend bumps the revision; a refused amend of an answered group doesn't.
#[test]
fn every_amend_bumps_the_revision() {
    let conn = migrated_conn();
    let group_id = group_with_ops(&conn, 2);
    let revision = |conn: &rusqlite::Connection| get_group(conn, group_id).expect("read").expect("exists").revision;
    assert_eq!(revision(&conn), 0);

    repropose_group(&conn, group_id, &amended_group("/a.pdf"), 200).expect("re-propose");
    repropose_group(&conn, group_id, &amended_group("/b.pdf"), 210).expect("re-propose");
    assert_eq!(revision(&conn), 2);

    reject_group(&conn, group_id, 220, None).expect("reject");
    repropose_group(&conn, group_id, &amended_group("/c.pdf"), 230).expect("refused re-propose");
    assert_eq!(
        revision(&conn),
        2,
        "an answered group isn't amended, so its revision stays"
    );
}

/// An approved group is frozen to its author: the user answered, and an agent that could
/// still rewrite it could rewrite what the user said yes to.
#[test]
fn re_proposing_an_approved_group_is_refused() {
    let conn = migrated_conn();
    let group_id = group_with_ops(&conn, 3);
    record_acceptance(&conn, group_id, 0, &OpSelection::all_except(&[]), 200).expect("preflight");
    claim_group_for_execution(&conn, group_id, 300).expect("claim");

    let outcome = repropose_group(&conn, group_id, &amended_group("/tmp/other"), 400).expect("re-propose");
    assert_eq!(
        outcome,
        ReproposeOutcome::NotPending {
            found: ProposalStatus::Approved
        }
    );
    assert_eq!(
        count_ops(&conn, group_id, None).expect("count"),
        3,
        "the ops are untouched"
    );
}

/// `interrupted` counts as frozen too. It is the state where nothing knows which ops already
/// ran, so it is the user's to re-approve or discard — never the agent's to rewrite.
#[test]
fn re_proposing_an_interrupted_group_is_refused() {
    let conn = migrated_conn();
    let group_id = group_with_ops(&conn, 3);
    record_acceptance(&conn, group_id, 0, &OpSelection::all_except(&[]), 200).expect("preflight");
    claim_group_for_execution(&conn, group_id, 300).expect("claim");
    recover_interrupted_groups(&conn).expect("sweep");

    let outcome = repropose_group(&conn, group_id, &amended_group("/tmp/other"), 400).expect("re-propose");
    assert_eq!(
        outcome,
        ReproposeOutcome::NotPending {
            found: ProposalStatus::Interrupted
        }
    );
}

/// Reopening the app with an approved group in the store yields `interrupted`: execution was
/// in flight when the app died, so nothing knows what ran.
#[test]
fn reopening_an_approved_group_yields_interrupted() {
    let conn = migrated_conn();
    let group_id = group_with_ops(&conn, 3);
    record_acceptance(&conn, group_id, 0, &OpSelection::all_except(&[]), 200).expect("preflight");
    claim_group_for_execution(&conn, group_id, 300).expect("claim");

    assert_eq!(recover_interrupted_groups(&conn).expect("sweep"), 1);
    assert_eq!(status_of(&conn, group_id), ProposalStatus::Interrupted);
}

/// The sweep is idempotent and minds its own business: a second run finds nothing, and
/// pending, rejected, and completed groups are left exactly where they are.
#[test]
fn the_recovery_sweep_is_idempotent_and_leaves_other_statuses_alone() {
    let conn = migrated_conn();
    let approved = group_with_ops(&conn, 1);
    let pending = group_with_ops(&conn, 1);
    let rejected = group_with_ops(&conn, 1);
    let completed = group_with_ops(&conn, 1);
    record_acceptance(&conn, approved, 0, &OpSelection::all_except(&[]), 200).expect("preflight");
    claim_group_for_execution(&conn, approved, 300).expect("claim");
    reject_group(&conn, rejected, 300, None).expect("reject");
    conn.execute(
        "UPDATE proposals SET status = ?2 WHERE id = ?1",
        rusqlite::params![completed, ProposalStatus::Completed.as_token()],
    )
    .expect("mark completed");

    assert_eq!(recover_interrupted_groups(&conn).expect("first sweep"), 1);
    assert_eq!(recover_interrupted_groups(&conn).expect("second sweep"), 0);

    assert_eq!(status_of(&conn, approved), ProposalStatus::Interrupted);
    assert_eq!(status_of(&conn, pending), ProposalStatus::Pending);
    assert_eq!(status_of(&conn, rejected), ProposalStatus::Rejected);
    assert_eq!(
        status_of(&conn, completed),
        ProposalStatus::Completed,
        "a finished group must never be swept: re-approving it would run its ops twice"
    );
}

/// An interrupted group can't be claimed straight back into execution. Re-approval mints a
/// NEW group with a fresh preflight, so the old decision record stays whole.
#[test]
fn an_interrupted_group_cannot_be_claimed() {
    let conn = migrated_conn();
    let group_id = group_with_ops(&conn, 2);
    record_acceptance(&conn, group_id, 0, &OpSelection::all_except(&[]), 200).expect("preflight");
    claim_group_for_execution(&conn, group_id, 300).expect("claim");
    recover_interrupted_groups(&conn).expect("sweep");

    let outcome = claim_group_for_execution(&conn, group_id, 400).expect("claim");
    assert!(
        matches!(
            outcome,
            ClaimOutcome::Refused(ClaimRefusal::StaleStatus {
                found: ProposalStatus::Interrupted
            })
        ),
        "{outcome:?}"
    );
}

/// Preflighting a frozen group is refused too, so a review surface that opened before the
/// sweep can't quietly re-arm it.
#[test]
fn preflighting_a_frozen_group_is_refused() {
    let conn = migrated_conn();
    let group_id = group_with_ops(&conn, 2);
    reject_group(&conn, group_id, 300, None).expect("reject");

    assert_eq!(
        record_acceptance(&conn, group_id, 0, &OpSelection::all_except(&[]), 400).expect("preflight"),
        AcceptanceOutcome::NotPending {
            found: ProposalStatus::Rejected
        }
    );
}

/// A group summary counts its ops without loading them, and separates the live set from
/// what the group offered.
#[test]
fn group_summaries_count_live_and_total_ops() {
    let conn = migrated_conn();
    let group_id = group_with_ops(&conn, 4);
    let all = page_ops(&conn, group_id, 100, 0).expect("ops");
    record_acceptance(&conn, group_id, 0, &OpSelection::all_except(&[all[0].id]), 200).expect("preflight");

    let summaries = list_groups(&conn, Some(ProposalStatus::Pending)).expect("list");
    let summary = summaries
        .iter()
        .find(|s| s.group.id == group_id)
        .expect("the group is listed");
    assert_eq!(summary.live_op_count, 3);
    assert_eq!(summary.total_op_count, 4);
}

/// A group remembers who proposed it, and an amend by another caller makes the group that
/// caller's: the approval credits whoever wrote the plan the person reads.
#[test]
fn a_group_keeps_its_proposer_and_an_amend_hands_it_to_the_amender() {
    let conn = migrated_conn();
    let sweep = create_sweep(&conn, &NewSweep::default(), 100).expect("sweep");
    let mut by_client = amended_group("/Users/someone/Downloads/inv.pdf");
    by_client.proposer = Initiator::AiClient;
    let group_id = create_group(&conn, sweep, &by_client, 100).expect("group");
    assert_eq!(
        get_group(&conn, group_id).expect("read").expect("exists").proposer,
        Initiator::AiClient
    );

    let outcome = repropose_group(
        &conn,
        group_id,
        &amended_group("/Users/someone/Downloads/inv2.pdf"),
        200,
    )
    .expect("re-propose");
    assert_eq!(outcome, ReproposeOutcome::Reproposed);
    assert_eq!(
        get_group(&conn, group_id).expect("read").expect("exists").proposer,
        Initiator::Agent
    );
}

/// A group stored before the proposer column existed reads as `Agent`: what every stored
/// group was credited as, so no old approval changes who it credits.
#[test]
fn a_group_stored_before_the_proposer_column_reads_as_the_agent() {
    let conn = migrated_conn();
    conn.execute("INSERT INTO proposal_sets (id, created_at) VALUES (1, 100)", [])
        .expect("sweep");
    conn.execute(
        "INSERT INTO proposals (id, set_id, seq, verb, status, source_volume_id, reversible, display_name, created_at)
         VALUES (1, 1, 0, 'trash', 'pending', 'root', 'restore_move', 'three files', 100)",
        [],
    )
    .expect("a row without a proposer, as an older build wrote it");
    assert_eq!(
        get_group(&conn, 1).expect("read").expect("exists").proposer,
        Initiator::Agent
    );
}
