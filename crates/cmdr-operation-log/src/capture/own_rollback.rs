//! A rollback an operation ran on itself, as part of its cancel: what the journal is told of it,
//! and what the operation then ends as (`DETAILS.md` § "A rollback that was part of a cancel").

use crate::types::{NotRollbackableReason, OperationId, RollbackState};
use crate::writer::{DecidedItems, OperationLogWriter};

/// How a rollback that was part of a cancel went.
#[derive(Debug, Clone)]
pub struct OwnRollback {
    /// Where it left the operation: `RolledBack` or `PartiallyRolledBack`, or `Rollbackable`
    /// when it was stopped before it did anything.
    pub left: RollbackState,
    /// What became of each item it decided, by where the item had LANDED: volume id, then folder,
    /// then name, spelled as a row's destination is. The outcome is the original row's, as after
    /// a Roll back from the history.
    pub items: DecidedItems,
}

/// Writes `own` down on `op_id`'s rows, and answers what the operation ends as. `eligible` is what
/// it would have ended as without a rollback, and a reason against undoing it still stands: the
/// file it replaced isn't back.
///
/// The rule for the rest is `rollback::resolve_final_state`'s: everything back is `RolledBack`,
/// anything left is `PartiallyRolledBack`, and "Roll back the rest" takes it from there. ❗ Rows
/// that couldn't be written still say `done` about items that are home, and undoing those could
/// take back a later operation's work, so such an operation isn't offered at all.
pub(super) fn settle(
    writer: &OperationLogWriter,
    op_id: &OperationId,
    own: OwnRollback,
    eligible: (RollbackState, Option<NotRollbackableReason>),
) -> (RollbackState, Option<NotRollbackableReason>) {
    let written = writer.record_own_rollback(op_id, own.items);
    if eligible.0 != RollbackState::Rollbackable {
        return eligible;
    }
    match written {
        Ok(rows_wait) => (state_after(own.left, rows_wait), None),
        Err(e) => {
            log::warn!(target: "operation_log", "journal own rollback({op_id}) failed: {e}");
            (
                RollbackState::NotRollbackable,
                Some(NotRollbackableReason::JournalIncomplete),
            )
        }
    }
}

/// What a rollback that `left` the operation so ends it as, when `rows_wait` for an undo or not.
fn state_after(left: RollbackState, rows_wait: bool) -> RollbackState {
    match left {
        RollbackState::Rollbackable => RollbackState::Rollbackable,
        RollbackState::RolledBack if !rows_wait => RollbackState::RolledBack,
        _ => RollbackState::PartiallyRolledBack,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Rolled back" takes both words for it: the rollback's own, and no row still waiting.
    #[test]
    fn an_operation_is_rolled_back_only_when_nothing_waits_any_more() {
        use RollbackState::{PartiallyRolledBack, Rollbackable, RolledBack};
        for (left, rows_wait, ends) in [
            (RolledBack, false, RolledBack),
            (RolledBack, true, PartiallyRolledBack),
            (PartiallyRolledBack, true, PartiallyRolledBack),
            (PartiallyRolledBack, false, PartiallyRolledBack),
            (Rollbackable, true, Rollbackable),
        ] {
            assert_eq!(state_after(left, rows_wait), ends, "{left:?}, rows wait: {rows_wait}");
        }
    }
}
