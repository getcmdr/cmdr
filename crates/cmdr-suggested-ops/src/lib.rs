// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! Suggested ops: the service over the proposal spine, for whoever PROPOSES.
//!
//! The store (`cmdr-main-db`'s `proposals`) owns rows, the lifecycle machine, and the claim transaction.
//! This layer owns what a proposal needs above them: turning a selector into a frozen op list against the
//! drive index, the facts about a group's sources, and reporting what was proposed. It sits below the
//! app's `tools/`, whose propose tools call it, and can name neither `tools` nor `agent`. What the user's
//! answer does (approve, run, reject) is `agent/suggestion_answers/`.
//!
//! ## The guiding principle
//!
//! We do not trust the agent. Its suggestions can be formally valid and factually
//! hallucinated, and we can never know which — so the job is not to make the agent safe, it is
//! to lay everything out for the user to decide. Once the user approves, it is exactly as if
//! the user started the action, because they did.
//!
//! Two consequences this module keeps:
//!
//! - ❌ **No agent-specific safety behaviour on the execution path.** Approved ops are queued
//!   ops. An irreversible group is disclosed, never refused.
//! - ✅ **The effort goes into disclosure**: the deterministic facts (size, dates, the frozen
//!   snapshot) that let a user check a suggestion against something the agent could not
//!   invent.
//!
//! Depth: `DETAILS.md`.

mod changed;
pub mod facts;
mod host;
mod pending_move;
mod selector;
pub mod server;

#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(test)]
mod tests;

pub use changed::announce;
pub use host::{SuggestionHost, connect};
pub use pending_move::{PendingMove, SuggestionChange};
pub use selector::{DriveIndex, IndexedFile, OpSelector, SelectorIndex, SelectorRefusal, SleepingIndex};

use cmdr_operation_log::types::Initiator;
use rusqlite::Connection;

use cmdr_main_db::AgentStoreError;
use cmdr_main_db::proposals::{
    GroupIntent, NewGroup, NewOp, NewSweep, OpSnapshot, ReproposeOutcome, create_group, create_sweep, repropose_group,
};

/// A sweep as created: its id and the ids of the groups inside it, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedSweep {
    /// The sweep's row id.
    pub set_id: i64,
    /// Its groups' row ids, in the order given.
    pub group_ids: Vec<i64>,
}

/// Create a sweep and its groups, and report each group as proposed.
///
/// The op lists arrive already concrete: a caller working from a selector resolves it with
/// [`resolve_selector_ops`] first, so the freeze happens before anything is written and a
/// group's rows are the only account of what it proposes.
pub fn propose(
    conn: &Connection,
    sweep: &NewSweep,
    groups: &[NewGroup],
    now: i64,
) -> Result<ProposedSweep, AgentStoreError> {
    let set_id = create_sweep(conn, sweep, now)?;
    let mut group_ids = Vec::with_capacity(groups.len());
    for group in groups {
        group_ids.push(create_group(conn, set_id, group, now)?);
        host::group_proposed(group.intent.verb(), group.intent.op_count());
    }
    announce(conn, SuggestionChange::Proposed, None);
    Ok(ProposedSweep { set_id, group_ids })
}

/// Add one more group to a sweep that already exists, and report it as proposed.
///
/// The same act as a group inside [`propose`], for the caller that is extending a sweep it
/// created earlier rather than opening a new one.
pub fn add_group(conn: &Connection, set_id: i64, group: &NewGroup, now: i64) -> Result<i64, AgentStoreError> {
    let group_id = create_group(conn, set_id, group, now)?;
    host::group_proposed(group.intent.verb(), group.intent.op_count());
    announce(conn, SuggestionChange::Proposed, Some(group_id));
    Ok(group_id)
}

/// Replace a pending group's op list with a new one, on its author's say-so.
///
/// ❌ Deliberately emits NO analytics event, and just as deliberately DOES announce. The two
/// go together, and reading only the first half is how the announcement gets missed.
///
/// **No analytics**: a re-propose AMENDS a proposal the user hasn't answered yet, so counting
/// it as a second proposal would inflate the denominator of the acceptance rate and make an
/// agent that revises its own suggestions look worse than one that doesn't — punishing
/// exactly the behaviour we want. Same reasoning as the plan's re-approval rule: one
/// decision, counted once.
///
/// **Announce anyway**: counting decisions and refreshing a view are different questions. An
/// amend under a group the user has open is precisely what the dialog's "this changed"
/// affordance exists for, and a view that missed it would show stale rows for a group the
/// agent has already revised.
pub fn repropose(
    conn: &Connection,
    group_id: i64,
    group: &NewGroup,
    now: i64,
) -> Result<ReproposeOutcome, AgentStoreError> {
    let outcome = repropose_group(conn, group_id, group, now)?;
    // Announce but don't count: see the asymmetry above. Only a re-propose that actually
    // landed changed anything to announce.
    if matches!(outcome, ReproposeOutcome::Reproposed) {
        announce(conn, SuggestionChange::Amended, Some(group_id));
    }
    Ok(outcome)
}

/// Resolve a selector into the ops a group will freeze, and the text that names the pattern.
///
/// This is where "every installer in Downloads you've already opened" becomes a concrete list.
/// It happens ONCE, before the group is written, against the drive index (or, when the root's
/// volume has none, the index a member of its share left on disk: `sleeping`, freshest first,
/// [`selector::resolve_over_share`]). ❌ Nothing re-resolves a selector afterwards: the group's
/// rows are what the user reviews and what the executor runs, and re-resolving would break the
/// equality between the two.
pub fn resolve_selector_ops(
    index: &dyn SelectorIndex,
    selector: &OpSelector,
    sleeping: &[SleepingIndex],
) -> Result<SelectorOps, SelectorRefusal> {
    let resolved = selector::resolve_over_share(index, selector, sleeping)?;
    let ops = resolved
        .files
        .into_iter()
        .map(|file| NewOp {
            source_path: file.path,
            snapshot: Some(OpSnapshot {
                size: file.size,
                mtime: file.modified_at,
                inode: file.inode,
            }),
        })
        .collect();
    Ok(SelectorOps {
        ops,
        offline: resolved.offline,
    })
}

/// A selector's frozen ops, and the sleeping member whose index on disk answered for them when
/// the root's own volume had no live index.
#[derive(Debug)]
pub struct SelectorOps {
    /// The concrete ops, by path.
    pub ops: Vec<NewOp>,
    /// The sleeping member, or `None` when the live index answered.
    pub offline: Option<SleepingIndex>,
}

/// Wrap an intent built from a resolved selector into a group, carrying the pattern as the
/// group's display text and the selector itself as provenance.
///
/// The selector rides along as JSON so the review dialog can render its predicates in the
/// user's own language, and so "why is this file here?" has an answer. ❌ It is stored to be
/// SHOWN, never to be re-run.
pub fn selector_group(
    selector: &OpSelector,
    intent: GroupIntent,
    rationale: Option<String>,
    proposer: Initiator,
) -> Result<NewGroup, serde_json::Error> {
    Ok(NewGroup {
        proposer,
        intent,
        source_volume_id: selector.root.volume_id.clone(),
        display_name: selector.pattern_text(),
        rationale,
        selector: Some(selector.to_json()?),
    })
}
