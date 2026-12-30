//! The failures the manager keeps after their operations settled, so a person can still read
//! why: retaining one, and dismissing one or all. How a kept one starts again is `retry.rs`.

use super::super::types::{LifecycleStatus, NotTransferred, WriteOperationError, WriteOperationType};
use super::retry::RetainedFailure;
use super::{OperationManager, OperationSnapshot, OperationSummaryText, RollbackSupport};
use crate::stayed::Stayed;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;

/// How many failed operations stay readable after they settle. Mirrors
/// `ui_state::terminal_ops::CAPACITY` and its reasoning: enough that a user coming
/// back from lunch still finds what went wrong, small enough that a busy batch
/// session pays a bounded memory cost. Runtime-only — a restart clears them, and
/// the operation log is where a failure lives permanently.
pub(super) const FAILURE_CAPACITY: usize = 20;

impl OperationManager {
    /// Retains a failed operation so its reason outlives the record. Called from
    /// the app's `TauriEventSink::emit_error`, next to the terminal-ops ring. Three things
    /// it deliberately does NOT do (rationale: DETAILS § "Retained failures"):
    ///
    /// - **Retain a non-failure**: `write-error` also carries `Cancelled` and
    ///   `ArchiveNeedsPassword` (a recoverable prompt). Excluded by typed
    ///   variant, never by message text. A synchronize run's password stop IS one:
    ///   the prompt starts a transfer again, and it has no way to start a run.
    /// - **Overwrite an existing entry**: `write-error` can fire twice for one
    ///   op, and the FIRST error is the one that stopped it.
    /// - **Emit while the record is LIVE**: the snapshot would carry the same
    ///   `operation_id` twice (see [`ManagerInner::snapshot`](super::ManagerInner::snapshot)), and `on_settled`
    ///   always comes to emit it. With the record already GONE it DOES emit: no
    ///   duplicate is possible, and nothing else would broadcast the row.
    pub(crate) fn retain_failure(
        &self,
        operation_id: &OperationId,
        operation_type: WriteOperationType,
        error: &WriteOperationError,
        not_transferred: Option<&NotTransferred>,
    ) {
        let is_told_elsewhere = match error {
            WriteOperationError::Cancelled { .. } => true,
            WriteOperationError::ArchiveNeedsPassword { .. } => operation_type != WriteOperationType::Sync,
            _ => false,
        };
        if is_told_elsewhere {
            return;
        }
        self.retain(operation_id, operation_type, Some(error), not_transferred);
    }

    /// Retains an operation that went through and left files behind, so its list is still there when a
    /// person looks, on the same terms as a failure (cap, dismissal, when it's broadcast). Its Retry takes
    /// just what stayed, where one start can (`stayed.rs`).
    pub(crate) fn retain_partly_done(
        &self,
        operation_id: &OperationId,
        operation_type: WriteOperationType,
        not_transferred: &NotTransferred,
    ) {
        self.retain(operation_id, operation_type, None, Some(not_transferred));
    }

    /// Keeps the row: `Failed` with an `error`, `PartlyDone` without one.
    fn retain(
        &self,
        operation_id: &OperationId,
        operation_type: WriteOperationType,
        error: Option<&WriteOperationError>,
        not_transferred: Option<&NotTransferred>,
    ) {
        // Everything below runs inside this block so the lock is released before
        // the log call and the emit: the manager's critical sections stay tiny,
        // and a logger doing file I/O must never hold up admission.
        // ❗ Asked while the operation's state is still there. Nobody retries what may have landed.
        let stayed = match (error, not_transferred) {
            (None, Some(list)) if list.not_sure.is_empty() && list.a_retry_may_help() => {
                let state = self.registry.get(operation_id);
                state.map_or(Stayed::Elsewhere, |state| state.carry_on.stayed())
            }
            _ => Stayed::Elsewhere,
        };
        let record_gone = {
            let mut inner = self.inner.lock_ignore_poison();
            if inner
                .failures
                .iter()
                .any(|f| f.snapshot.operation_id == operation_id.as_str())
            {
                return;
            }

            // Prefer the live record's descriptor, so the failed row reads like the
            // running row it replaces. It's gone only if the op settled before its
            // own error event landed, and then the event's own type is all there is.
            let (operation_type, summary, reverses, retry, record_gone) = match inner.records.get(operation_id) {
                Some(rec) => (
                    rec.descriptor.operation_type,
                    rec.descriptor.summary.clone(),
                    rec.descriptor.reverses,
                    rec.retry.clone(),
                    false,
                ),
                None => (operation_type, OperationSummaryText::default(), None, None, true),
            };

            if inner.failures.len() == FAILURE_CAPACITY {
                inner.failures.pop_front();
            }
            inner.failures.push_back(RetainedFailure::new(
                OperationSnapshot {
                    operation_id: operation_id.to_string(),
                    operation_type,
                    status: match error {
                        Some(_) => LifecycleStatus::Failed,
                        None => LifecycleStatus::PartlyDone,
                    },
                    source: summary.source,
                    destination: summary.destination,
                    // A settled failure offers no rollback from this row: the op is over,
                    // and there's no live intent machine left to reverse it.
                    rollback_support: RollbackSupport::Settled,
                    // Kept from the live record: a reversal that stopped early is still
                    // a reversal, and the row that explains it must not rename itself.
                    reverses,
                    error: error.cloned(),
                    not_transferred: not_transferred.cloned(),
                    // Filled in by `RetainedFailure::row` from the recipe it holds.
                    can_retry: false,
                    items: summary.items,
                    conflict_policy: None,
                    started_at: None,
                },
                stayed,
                retry,
            ));
            record_gone
        };
        log::info!(target: "op_manager", "retain ended op={operation_id} failed={}", error.is_some());
        // No record means no `on_settled` to carry the row out, so without this
        // there'd be no toast and no chip until the queue window next opens.
        if record_gone {
            self.emit_changed();
        }
    }

    /// Drops one retained failure and re-broadcasts. Unknown id: a no-op that
    /// doesn't broadcast either.
    pub(crate) fn dismiss_failure(&self, operation_id: &OperationId) {
        let removed = {
            let mut inner = self.inner.lock_ignore_poison();
            let before = inner.failures.len();
            inner
                .failures
                .retain(|f| f.snapshot.operation_id != operation_id.as_str());
            inner.failures.len() != before
        };
        if removed {
            self.emit_changed();
        }
    }

    /// Drops every retained failure and re-broadcasts. No-op (and no broadcast)
    /// when nothing is retained.
    pub(crate) fn dismiss_all_failures(&self) {
        let removed = {
            let mut inner = self.inner.lock_ignore_poison();
            let had_any = !inner.failures.is_empty();
            inner.failures.clear();
            had_any
        };
        if removed {
            self.emit_changed();
        }
    }
}
