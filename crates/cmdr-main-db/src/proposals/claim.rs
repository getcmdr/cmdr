//! Preflight, the claim transaction, and rejection.

use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use super::super::AgentStoreError;
use super::read::get_group;
use super::{ProposalGroup, decode_token};
use crate::types::{OpStatus, ProposalStatus};

/// What a group's live op set is, in constant memory: how many ops it holds and a hash of
/// the values they carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpBinding {
    /// How many ops the live set holds.
    pub op_count: u64,
    /// The hash of the values they carry.
    pub digest: String,
}

/// Which of a group's ops the user kept, in whichever form is SMALL: a review that turned a few
/// off sends those, one that turned a few on sends those, and one that started from the last
/// review's ticks sends only its flips. Ids only, never values: the
/// acceptance record the claim trusts is computed here, server-side, from the rows.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(tag = "mode", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OpSelection {
    /// Every op the group offers, except these.
    AllExcept {
        /// The ops left out.
        op_ids: Vec<i64>,
    },
    /// Only these ops. Empty is refused as [`AcceptanceOutcome::NothingSelected`], never run.
    Only {
        /// The ops picked.
        op_ids: Vec<i64>,
    },
    /// What the last review left (an earlier "no" stays `excluded`, which `SuggestedOpView.status`
    /// shows), with these flipped: the form for a review that seeded its ticks from the stored
    /// statuses, so it never has to name an op it didn't load.
    FromStored {
        /// Offered ops to leave out now.
        exclude_op_ids: Vec<i64>,
        /// Left-out ops to take back in.
        include_op_ids: Vec<i64>,
    },
}

impl OpSelection {
    /// Every op except `op_ids`; `&[]` keeps them all.
    pub fn all_except(op_ids: &[i64]) -> Self {
        Self::AllExcept {
            op_ids: op_ids.to_vec(),
        }
    }
}

/// What preflight did, or why it didn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcceptanceOutcome {
    /// Recorded: this is what an approval of the group binds to.
    Accepted {
        /// The op set the user accepted.
        binding: OpBinding,
    },
    /// The group already left `pending`, so there's nothing to accept.
    NotPending {
        /// Where it is instead.
        found: ProposalStatus,
    },
    /// No group with that id.
    Unknown,
    /// The group was amended since the review the user approved from: `shown` is the revision
    /// the review read, `found` the one it holds now. Nothing recorded; the user re-reads it.
    RevisionChanged {
        /// The revision the review read.
        shown: i64,
        /// The revision the group holds.
        found: i64,
    },
    /// The selection leaves nothing to run (`Only` with no ids, or ids the group doesn't
    /// have, or `AllExcept` every op). Refused and rolled back, so the rows keep the last
    /// review's statuses and nothing records an acceptance of an empty set.
    NothingSelected,
    /// A server group: it has no ops to accept, and takes `claim_server_group` instead. With no
    /// acceptance recorded, the file claim refuses it too, so neither path takes the other's
    /// kind.
    NotAFileGroup,
}

/// A group the claim transaction moved into `approved`, with the binding it ran against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedGroup {
    /// The group, as approved.
    pub group: ProposalGroup,
    /// The op set the claim matched.
    pub binding: OpBinding,
}

/// Why a claim didn't happen. Two refusals, because the user-facing recovery differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimRefusal {
    /// The group already left `pending` — somebody else approved it, or it was rejected.
    StaleStatus {
        /// Where the group is instead.
        found: ProposalStatus,
    },
    /// The live op set isn't what preflight accepted (or nothing was ever accepted).
    BindingMismatch {
        /// What preflight recorded, when it did.
        accepted: Option<OpBinding>,
        /// What the group's rows come to now.
        live: OpBinding,
    },
    /// No group with that id.
    Unknown,
}

/// The result of a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// The group is `approved`, and the caller runs it.
    Claimed(ClaimedGroup),
    /// Nothing changed.
    Refused(ClaimRefusal),
}

/// The result of a rejection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RejectOutcome {
    /// The group is `rejected`.
    Rejected,
    /// It already left `pending`. Nothing changed.
    NotPending {
        /// Where the group is instead.
        found: ProposalStatus,
    },
    /// No group with that id.
    Unknown,
}

/// Record what the user approved, as a server-owned acceptance record.
///
/// The client presents a group id and a [`OpSelection`] of op IDS — never values, and in
/// whichever form is small, so neither "all but three" nor "only three" of 60 000 carries
/// 60 000 ids. Preflight turns that into the live op set (unselected ops become `excluded`
/// rows, selected ones that an earlier review excluded come back) and stores a hash plus
/// count of what that set carries. From here on, that record is the only thing the claim
/// trusts about what the user saw, whichever form the selection came in.
///
/// `shown_revision` is the group revision the review displayed. A group amended since (any new
/// verb, target, or list) refuses as [`AcceptanceOutcome::RevisionChanged`] before anything is
/// touched, because preflighting the NEW list would approve something nobody read.
pub fn record_acceptance(
    conn: &Connection,
    group_id: i64,
    shown_revision: i64,
    selection: &OpSelection,
    now: i64,
) -> Result<AcceptanceOutcome, AgentStoreError> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let Some(group) = get_group(&tx, group_id)? else {
        return Ok(AcceptanceOutcome::Unknown);
    };
    if group.verb.is_server() {
        return Ok(AcceptanceOutcome::NotAFileGroup);
    }
    if group.status != ProposalStatus::Pending {
        return Ok(AcceptanceOutcome::NotPending { found: group.status });
    }
    // In the same transaction as the binding below, so an amend can't land between the check
    // and the record: the record describes the revision the user read, or there is none.
    if group.revision != shown_revision {
        return Ok(AcceptanceOutcome::RevisionChanged {
            shown: shown_revision,
            found: group.revision,
        });
    }

    // Only `pending` and `excluded` rows are ever moved, so an op that already ran keeps its
    // outcome whichever way the selection reads.
    let set_all = |from: OpStatus, to: OpStatus| {
        tx.prepare_cached("UPDATE proposal_ops SET status = ?2 WHERE group_id = ?1 AND status = ?3")?
            .execute(params![group_id, to.as_token(), from.as_token()])
    };
    let (excluding, including): (&[i64], &[i64]) = match selection {
        // Start from everything the group offers, then turn these off.
        OpSelection::AllExcept { op_ids } => {
            set_all(OpStatus::Excluded, OpStatus::Pending)?;
            (op_ids, &[])
        }
        // Start from nothing, then turn these on.
        OpSelection::Only { op_ids } => {
            set_all(OpStatus::Pending, OpStatus::Excluded)?;
            (&[], op_ids)
        }
        // Start from what the last review left, then flip these.
        OpSelection::FromStored {
            exclude_op_ids,
            include_op_ids,
        } => (exclude_op_ids, include_op_ids),
    };
    let mut flip =
        tx.prepare_cached("UPDATE proposal_ops SET status = ?3 WHERE group_id = ?1 AND id = ?2 AND status = ?4")?;
    for op_id in excluding {
        flip.execute(params![
            group_id,
            op_id,
            OpStatus::Excluded.as_token(),
            OpStatus::Pending.as_token()
        ])?;
    }
    for op_id in including {
        flip.execute(params![
            group_id,
            op_id,
            OpStatus::Pending.as_token(),
            OpStatus::Excluded.as_token()
        ])?;
    }
    drop(flip);

    let binding = live_binding(&tx, group_id)?;
    if binding.op_count == 0 {
        // Dropping `tx` rolls back: the rows keep the last review's statuses.
        return Ok(AcceptanceOutcome::NothingSelected);
    }
    tx.prepare_cached(
        "INSERT INTO proposal_acceptances (group_id, op_count, op_digest, created_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(group_id) DO UPDATE SET
            op_count = excluded.op_count, op_digest = excluded.op_digest, created_at = excluded.created_at",
    )?
    .execute(params![group_id, binding.op_count, binding.digest, now])?;
    tx.commit()?;
    Ok(AcceptanceOutcome::Accepted { binding })
}

/// Claim a group for execution: the one transition that hands ops to the write engine, and
/// the one place a bug would apply ops to real files twice.
///
/// ONE `BEGIN IMMEDIATE`, in this order:
///
/// 1. read the **stored** acceptance record (server-owned; the client presented ids only),
/// 2. re-read the live op set and compare it as a hash plus count, so this is O(1) in memory
///    at any group size,
/// 3. `UPDATE ... WHERE id = ? AND status = 'pending'`,
/// 4. refuse on a binding mismatch **or** `rows_affected == 0`, as two distinct typed
///    variants — the user-facing recovery differs ("review it again" versus "somebody already
///    answered this").
///
/// ❌ The op statuses are deliberately NOT touched here. Leaving the live set alone is what
/// makes a losing concurrent claim report the honest reason (stale status) instead of a
/// binding mismatch caused by the winner.
pub fn claim_group_for_execution(conn: &Connection, group_id: i64, now: i64) -> Result<ClaimOutcome, AgentStoreError> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;

    let accepted = read_acceptance(&tx, group_id)?;
    let live = live_binding(&tx, group_id)?;
    if accepted.as_ref() != Some(&live) {
        // No record at all can also mean the group is gone; say so rather than reporting a
        // mismatch against an op set that doesn't exist.
        if accepted.is_none() && read_status(&tx, group_id)?.is_none() {
            return Ok(ClaimOutcome::Refused(ClaimRefusal::Unknown));
        }
        return Ok(ClaimOutcome::Refused(ClaimRefusal::BindingMismatch { accepted, live }));
    }

    let updated = tx
        .prepare_cached("UPDATE proposals SET status = ?3, decided_at = ?4 WHERE id = ?1 AND status = ?2")?
        .execute(params![
            group_id,
            ProposalStatus::Pending.as_token(),
            ProposalStatus::Approved.as_token(),
            now
        ])?;
    if updated == 0 {
        let refusal = match read_status(&tx, group_id)? {
            Some(found) => ClaimRefusal::StaleStatus { found },
            None => ClaimRefusal::Unknown,
        };
        return Ok(ClaimOutcome::Refused(refusal));
    }

    let group = get_group(&tx, group_id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    tx.commit()?;
    Ok(ClaimOutcome::Claimed(ClaimedGroup { group, binding: live }))
}

/// Give a claimed group back to the user: `approved` → `pending`, for an approval the write
/// engine refused to start.
///
/// The claim has to come before the engine is asked (it is what makes a group un-replayable),
/// so an engine refusal lands AFTER it. Nothing ran, and leaving the group `approved` would
/// drop it off the review list with no operation behind it. Answers whether it moved.
///
/// Conditional twice over: only an `approved` group moves, and only one whose ops carry no
/// outcome yet. ❌ A group any op of which reported done, skipped, or failed never goes back:
/// something ran, and offering it again is how the same files get acted on twice.
pub fn release_claim(conn: &Connection, group_id: i64) -> Result<bool, AgentStoreError> {
    let updated = conn
        .prepare_cached(
            "UPDATE proposals SET status = ?2, decided_at = NULL
             WHERE id = ?1 AND status = ?3
               AND NOT EXISTS (
                   SELECT 1 FROM proposal_ops WHERE group_id = ?1 AND status IN (?4, ?5, ?6)
               )",
        )?
        .execute(params![
            group_id,
            ProposalStatus::Pending.as_token(),
            ProposalStatus::Approved.as_token(),
            OpStatus::Done.as_token(),
            OpStatus::Skipped.as_token(),
            OpStatus::Failed.as_token(),
        ])?;
    Ok(updated == 1)
}

/// Reject a group, with the reason the user typed when they gave one. The same conditional shape
/// as the claim: only a `pending` group moves, so a rejection can never overwrite an answer
/// already given, nor its reason.
pub fn reject_group(
    conn: &Connection,
    group_id: i64,
    now: i64,
    reason: Option<&str>,
) -> Result<RejectOutcome, AgentStoreError> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let updated = tx
        .prepare_cached(
            "UPDATE proposals SET status = ?3, decided_at = ?4, reject_reason = ?5 WHERE id = ?1 AND status = ?2",
        )?
        .execute(params![
            group_id,
            ProposalStatus::Pending.as_token(),
            ProposalStatus::Rejected.as_token(),
            now,
            reason
        ])?;
    if updated == 0 {
        let outcome = match read_status(&tx, group_id)? {
            Some(found) => RejectOutcome::NotPending { found },
            None => RejectOutcome::Unknown,
        };
        return Ok(outcome);
    }
    tx.commit()?;
    Ok(RejectOutcome::Rejected)
}

/// The group's live op set as a hash plus a count, computed by STREAMING the rows.
///
/// One row is in memory at a time, so this is O(1) in memory at any group size: a 60 000-op
/// group compares as cheaply as a three-op one, which is what lets the spine carry a group
/// that large without a cap. ❌ Never rewrite this to load the ops and hash the list.
///
/// Each field is length-prefixed before it's hashed, so no two different op sets can
/// concatenate to the same bytes.
pub fn live_binding(conn: &Connection, group_id: i64) -> Result<OpBinding, AgentStoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, source_path, destination FROM proposal_ops
         WHERE group_id = ?1 AND status = ?2 ORDER BY seq",
    )?;
    let mut rows = stmt.query(params![group_id, OpStatus::Pending.as_token()])?;
    let mut hasher = Sha256::new();
    let mut op_count: u64 = 0;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let source_path: String = row.get(1)?;
        let destination: Option<String> = row.get(2)?;
        hasher.update(id.to_le_bytes());
        hash_field(&mut hasher, Some(&source_path));
        hash_field(&mut hasher, destination.as_deref());
        op_count += 1;
    }
    let digest = Sha256::finalize(hasher).iter().map(|b| format!("{b:02x}")).collect();
    Ok(OpBinding { op_count, digest })
}

/// Feed one optional field into the hash, length-prefixed and presence-tagged.
fn hash_field(hasher: &mut Sha256, value: Option<&str>) {
    match value {
        Some(text) => {
            hasher.update([1u8]);
            hasher.update((text.len() as u64).to_le_bytes());
            hasher.update(text.as_bytes());
        }
        None => hasher.update([0u8]),
    }
}

/// The group's stored status, or `None` when there's no such group.
fn read_status(conn: &Connection, group_id: i64) -> Result<Option<ProposalStatus>, AgentStoreError> {
    let mut stmt = conn.prepare_cached("SELECT status FROM proposals WHERE id = ?1")?;
    let mut rows = stmt.query(params![group_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(decode_token(
            "proposals.status",
            row.get(0)?,
            ProposalStatus::from_token,
        )?)),
        None => Ok(None),
    }
}

/// The acceptance record preflight stored for this group, if any.
fn read_acceptance(conn: &Connection, group_id: i64) -> Result<Option<OpBinding>, AgentStoreError> {
    let mut stmt = conn.prepare_cached("SELECT op_count, op_digest FROM proposal_acceptances WHERE group_id = ?1")?;
    let mut rows = stmt.query(params![group_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(OpBinding {
            op_count: row.get(0)?,
            digest: row.get(1)?,
        })),
        None => Ok(None),
    }
}
