//! The one signal that says the pending suggestion set moved.
//!
//! The status-corner indicator is always mounted and shows a live pending count, and the
//! review dialog needs to know when the agent amends a group somebody has open. Both are
//! subscribe-shaped questions, and without an event both would have to poll `main.db` on a
//! timer — against principle 5 and against subscribe-don't-poll, for a store that changes a
//! handful of times a day.
//!
//! ❌ No path, filename, rationale, or selector pattern ever rides on this. It crosses to
//! every window, and `main.db` is a map of the user's life that stays local; the ids and
//! counts here are enough to render an indicator and to decide whether an open group is the
//! one that moved.

use crate::host;
use crate::pending_move::{PendingMove, SuggestionChange};
use cmdr_main_db::AgentStoreError;
use cmdr_main_db::proposals::count_pending;
use cmdr_main_db::types::ProposalStatus;
use rusqlite::Connection;

/// Announce that the pending set changed, counting it fresh from the store.
///
/// Counts come from `COUNT(*)`, never from loading rows: a group of 60 000 ops is legitimate
/// and an indicator must not cost 60 000 rows to draw.
///
/// A count that can't be read is logged and dropped rather than propagated. This is a UI
/// notification: failing the approval that just succeeded, because the badge could not be
/// refreshed, would be the tail wagging the dog.
pub fn announce(conn: &Connection, reason: SuggestionChange, group_id: Option<i64>) {
    match pending_counts(conn) {
        Ok((group_count, op_count)) => host::pending_moved(PendingMove {
            group_count,
            op_count,
            group_id,
            reason,
        }),
        Err(e) => log::warn!(
            target: "agent::suggested_ops",
            "couldn't count pending suggestions after {reason:?}: {e}"
        ),
    }
}

/// How many groups are pending, and how many ops they hold between them.
fn pending_counts(conn: &Connection) -> Result<(u64, u64), AgentStoreError> {
    count_pending(conn, ProposalStatus::Pending)
}
