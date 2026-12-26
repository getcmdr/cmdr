//! What the user's answer to a suggestion does: the claim that starts it, the operation it becomes, the
//! server it saves, and what the agent learns from it either way.
//!
//! The rows and the claim transaction are `crates/cmdr-main-db/src/proposals/`'s, and proposing is `crates/cmdr-suggested-ops/`'s,
//! both below this module and below `tools/`. This half sits in `agent/` because every answer ends in
//! the assistant's own memory, thread, and wake loop (`../outcomes.rs`).
//!
//! ❌ **No agent-specific safety behaviour on this path.** Once the user approves, it is exactly as if
//! they started the action, because they did. The principle: `crates/cmdr-suggested-ops/src/lib.rs`.
//!
//! Depth: `DETAILS.md`.

pub mod bridge;
pub mod server;

#[cfg(test)]
mod tests;

use rusqlite::Connection;

use super::from_app::from_app;
use super::outcomes::{self, ReasonLeftOut, RejectSource, RejectedCard};
use cmdr_agent_memory::MemoryStore;
use cmdr_main_db::AgentStoreError;
use cmdr_main_db::proposals::{
    ClaimOutcome, ClaimedGroup, ProposalGroup, RejectOutcome, Retirement, claim_group_for_execution, count_ops,
    get_group, read_server_proposal, reject_group, release_claim, retire_handled_elsewhere,
};
use cmdr_main_db::types::OpStatus;
use cmdr_suggested_ops::{SuggestionChange, announce};

/// Claim a group for execution on the user's say-so, and announce that it left the pending set.
///
/// A thin wrapper on the store's claim: the transaction, and every refusal it can produce,
/// belongs there. ❌ It doesn't count an approval: the engine can still refuse to start, and
/// the group then goes back ([`give_back`]). The caller reports [`started`] once it runs.
pub fn approve(conn: &Connection, group_id: i64, now: i64) -> Result<ClaimOutcome, AgentStoreError> {
    let outcome = claim_group_for_execution(conn, group_id, now)?;
    if matches!(outcome, ClaimOutcome::Claimed(_)) {
        announce(conn, SuggestionChange::Approved, Some(group_id));
    }
    Ok(outcome)
}

/// Report an approval: the claimed group's operation is running.
///
/// ⚠️ **Counted at START, never at the claim.** A claim the engine refuses goes back to
/// pending, so counting it would report an approval nothing came of, and count the same group
/// again when the user re-approves it. A started group never returns to pending, so this fires
/// exactly once per group that ran.
pub fn started(claimed: &ClaimedGroup) {
    (from_app().counts.suggestion_approved)(claimed.group.verb, claimed.binding.op_count);
}

/// Give a claimed group back to the user after the write engine refused to start it, and
/// announce it so the badge and an open review see it pending again.
///
/// Nothing was counted ([`started`] never ran), so re-approving it later counts once. Nothing
/// reaches the agent either, since nothing settled ([`crate::agent::outcomes`] hears an
/// approval at SETTLE only).
pub fn give_back(conn: &Connection, group_id: i64) -> Result<bool, AgentStoreError> {
    let released = release_claim(conn, group_id)?;
    if released {
        announce(conn, SuggestionChange::GivenBack, Some(group_id));
    }
    Ok(released)
}

/// After `group_id`'s run settled: every other pending op still naming a file it moved away is
/// handled elsewhere, and a group left with nothing to offer retires (#1524). Announced when any
/// group changed, so the badge and an open review re-read.
///
/// ❌ No analytics and nothing for the agent: nobody answered those groups. The agent already
/// hears the run that handled the files (`outcomes::record_completion`), and a retired group
/// is neither an approval nor a rejection.
pub fn retire_handled(conn: &Connection, group_id: i64, now: i64) -> Result<Retirement, AgentStoreError> {
    let retirement = retire_handled_elsewhere(conn, group_id, now)?;
    if !retirement.is_empty() {
        announce(conn, SuggestionChange::HandledElsewhere, None);
    }
    Ok(retirement)
}

/// Reject a group on the user's say-so, and report the rejection.
///
/// The verb and count are read BEFORE the transition, because that's the group the user was
/// looking at when they said no.
///
/// ⚠️ **The `Rejected` arm is where the agent hears about it**, and that is not an accident of
/// placement: `reject_group` is a conditional `UPDATE … WHERE status = 'pending'` that answers
/// `Rejected` only when a row actually moved, so the hook fires exactly once per group, across
/// restarts, with no new column to keep in step.
///
/// ⚠️ **`source` decides whether anything is learned.** A dismissed dialog is the same store
/// transition and a completely different signal; see [`crate::agent::outcomes::RejectSource`].
pub fn reject(
    conn: &Connection,
    group_id: i64,
    now: i64,
    source: RejectSource,
    memory: Option<&MemoryStore>,
) -> Result<Rejection, AgentStoreError> {
    let before = get_group(conn, group_id)?;
    let (source, reason_left_out) = without_private_parts(conn, before.as_ref(), source);
    let outcome = reject_group(conn, group_id, now, source.reason())?;
    if let (RejectOutcome::Rejected, Some(group)) = (&outcome, before) {
        let op_count = count_ops(conn, group_id, Some(OpStatus::Pending))?;
        // ❌ Never the reason: analytics carry a verb and a bucketed count, nothing the user wrote.
        (from_app().counts.suggestion_rejected)(group.verb, op_count);
        outcomes::record_rejection(conn, memory, &source, &group, op_count as u32, now);
        announce(conn, SuggestionChange::Rejected, Some(group_id));
    }
    // Only for a no that was recorded: over an older answer, nothing typed was kept or left out.
    let reason_left_out = reason_left_out.filter(|_| outcome == RejectOutcome::Rejected);
    Ok(Rejection {
        outcome,
        reason_left_out,
    })
}

/// What [`reject`] did: the store's answer, and how much of the typed reason was kept back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    pub outcome: RejectOutcome,
    /// `None` when the whole reason was kept, or there was none.
    pub reason_left_out: Option<ReasonLeftOut>,
}

/// A rejection with its reason cleaned before it's stored (`../private_text.rs`), and how much
/// went. A server draft that won't read costs only the card's own address, never the cleaning.
fn without_private_parts(
    conn: &Connection,
    group: Option<&ProposalGroup>,
    source: RejectSource,
) -> (RejectSource, Option<ReasonLeftOut>) {
    let (RejectSource::Review { reason: Some(reason) }, Some(group)) = (&source, group) else {
        return (source, None);
    };
    let draft = group.verb.is_server().then(|| {
        read_server_proposal(conn, group.id)
            .ok()
            .flatten()
            .map(|proposal| proposal.draft)
    });
    let about = match &draft {
        Some(draft) => RejectedCard::Server(draft.as_ref()),
        None => RejectedCard::Files,
    };
    let (reason, left_out) = reason.without_private_parts(about);
    (RejectSource::Review { reason }, left_out)
}
