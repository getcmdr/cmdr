//! The failures the manager keeps after their operations settled, so a person can still read
//! why: retaining one, and dismissing one or all. How a kept one starts again is `retry.rs`.

use super::super::types::{
    LifecycleStatus, NotTransferred, RetryOf, TransferTally, WriteOperationError, WriteOperationType,
};
use super::retry::{RetainedFailure, starts_again};
use super::{
    ManagerInner, OperationDescriptor, OperationManager, OperationSnapshot, OperationSummaryText, RollbackSupport,
    StoppedMove,
};
use crate::brought_before::{is_a_missing_right, landed_whole};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::{OpKind, OperationId};
use std::sync::Arc;

/// How many failed operations stay readable after they settle. Mirrors
/// `ui_state::terminal_ops::CAPACITY` and its reasoning: enough that a user coming
/// back from lunch still finds what went wrong, small enough that a busy batch
/// session pays a bounded memory cost. Runtime-only — a restart clears them, and
/// the operation log is where a failure lives permanently.
pub(super) const FAILURE_CAPACITY: usize = 20;

/// What an operation ran as, for the row it leaves: its type, its summary, and what it reversed.
type RanAs = (WriteOperationType, OperationSummaryText, Option<OpKind>);

/// Off its live record, so the row reads like the running one it replaces. A reversal that stopped early is still
/// a reversal, and the row that explains it must not rename itself.
fn ran_as(descriptor: &OperationDescriptor) -> RanAs {
    (
        descriptor.operation_type,
        descriptor.summary.clone(),
        descriptor.reverses,
    )
}

/// The row of an operation that's over.
fn settled_row(
    operation_id: &OperationId,
    status: LifecycleStatus,
    (operation_type, summary, reverses): RanAs,
    error: Option<&WriteOperationError>,
    not_transferred: Option<NotTransferred>,
) -> OperationSnapshot {
    OperationSnapshot {
        operation_id: operation_id.to_string(),
        operation_type,
        status,
        source: summary.source,
        destination: summary.destination,
        // It offers no rollback from this row: the op is over, and there's no live intent machine left to
        // reverse it.
        rollback_support: RollbackSupport::Settled,
        reverses,
        error: error.cloned(),
        not_transferred,
        // Filled in by `RetainedFailure::row` from the recipe it holds.
        can_retry: false,
        items: summary.items,
        conflict_policy: None,
        started_at: None,
    }
}

impl ManagerInner {
    /// The newest one, in the oldest one's room where there's no other.
    pub(super) fn keep_failure(&mut self, failure: RetainedFailure) {
        if self.failures.len() == FAILURE_CAPACITY {
            self.failures.pop_front();
        }
        self.failures.push_back(failure);
    }
}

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
    /// just what stayed, where it's known where each was headed (`stayed.rs`).
    pub(crate) fn retain_partly_done(
        &self,
        operation_id: &OperationId,
        operation_type: WriteOperationType,
        not_transferred: &NotTransferred,
    ) {
        self.retain(operation_id, operation_type, None, Some(not_transferred));
    }

    /// Remembers what a move that `error` stopped, or a Cancel without one, brought over. A canceled copy or
    /// move keeps its way on as well, for its dialog's button. ❗ Asked at its terminal event, while its state is
    /// there, and ❌ not once a rollback took anything back. Nothing when nobody can vouch for it: a drive was
    /// pulled out, or a write wasn't confirmed.
    pub(crate) fn remember_stopped(
        &self,
        operation_id: &OperationId,
        operation_type: WriteOperationType,
        error: Option<&WriteOperationError>,
    ) {
        let counts = match operation_type {
            WriteOperationType::Move => error.is_none_or(landed_whole),
            WriteOperationType::Copy => error.is_none(),
            _ => false,
        };
        if !counts {
            return;
        }
        let state = self.registry.get(operation_id);
        let Some(state) = state.filter(|state| !state.is_in_doubt_about_what_landed()) else {
            return;
        };
        let start = {
            let inner = self.inner.lock_ignore_poison();
            inner.records.get(operation_id).and_then(|record| record.retry.clone())
        };
        let Some(start) = start else {
            return;
        };
        let earlier = start.goes_on_from();
        let is_a_rest = earlier.is_some();
        let stopped = match state.what_stayed() {
            Some(stayed) => start.stopped_with(&stayed),
            // It never knew its destination, so it landed nothing.
            None => earlier,
        };
        let Some(stopped) = stopped else {
            return;
        };
        let tally = state.transfer_tally();
        let is_move = operation_type == WriteOperationType::Move;
        let offers_the_rest = error.is_none()
            && !start.is_an_agents()
            && !state.was_asked_to_roll_back()
            && tally.map_or(is_a_rest, |tally| tally.stopped_midway(is_move));
        let list = offers_the_rest
            .then(|| self.kept_list(operation_id, None, tally))
            .flatten();
        let mut inner = self.inner.lock_ignore_poison();
        let canceled = inner
            .records
            .get(operation_id)
            .filter(|_| offers_the_rest)
            .map(|record| {
                let status = LifecycleStatus::Cancelled;
                let row = settled_row(operation_id, status, ran_as(&record.descriptor), None, list);
                RetainedFailure::canceled(row, Arc::clone(&stopped.rest))
            });
        if is_move || canceled.is_some() {
            inner.stopped_moves.remember(operation_id, stopped, canceled);
        }
    }

    /// What the stopped move `operation_id` brought, if that's still known, and which one says so
    /// ([`StoppedMoves::of`](super::StoppedMoves::of)).
    pub(crate) fn stopped_move(&self, operation_id: &OperationId) -> Option<(OperationId, StoppedMove)> {
        self.inner.lock_ignore_poison().stopped_moves.of(operation_id)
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
        let may_retry = match (error, not_transferred) {
            (None, Some(list)) => list.not_sure.is_empty() && list.retry_may_help,
            (None, None) => false,
            (Some(_), _) => true,
        };
        let state = self.registry.get(operation_id);
        let kept_list = self.kept_list(
            operation_id,
            not_transferred,
            state.as_ref().and_then(|state| state.transfer_tally()),
        );
        let mut stayed = state.filter(|_| may_retry).and_then(|state| state.what_stayed());
        if let (Some(stayed), Some(error)) = (&mut stayed, error) {
            stayed.landed_whole = landed_whole(error);
        }
        let status = match error {
            Some(_) => LifecycleStatus::Failed,
            None => LifecycleStatus::PartlyDone,
        };
        let start = {
            let inner = self.inner.lock_ignore_poison();
            inner.records.get(operation_id).and_then(|record| record.retry.clone())
        };
        let had_start = start.is_some();
        let lacked_a_right = error.is_some_and(is_a_missing_right);
        let starts = |stayed: Option<&_>, start| starts_again(status, lacked_a_right, stayed, start);
        let retry = start.and_then(|start| starts(stayed.as_ref(), start));
        if had_start {
            stayed = None;
        }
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
            let retry_of = inner.records.get(operation_id).and_then(|record| record.retry_of);
            let list = kept_list.map(|list| NotTransferred { retry_of, ..list });
            let (row, late_start, record_gone) = match inner.records.get(operation_id) {
                Some(rec) => (
                    settled_row(operation_id, status, ran_as(&rec.descriptor), error, list),
                    // One attached since the look above.
                    rec.retry.clone().filter(|_| !had_start),
                    false,
                ),
                // It settled before its own error event landed, and the event's own type is all there is.
                None => {
                    let ran_as = (operation_type, OperationSummaryText::default(), None);
                    (settled_row(operation_id, status, ran_as, error, list), None, true)
                }
            };

            let retry = match late_start {
                Some(start) => starts(stayed.as_ref(), start),
                None => retry,
            };
            inner.keep_failure(RetainedFailure::new(row, stayed, retry));
            record_gone
        };
        log::info!(target: "op_manager", "retain ended op={operation_id} failed={}", error.is_some());
        // No record means no `on_settled` to carry the row out, so without this
        // there'd be no toast and no chip until the queue window next opens.
        if record_gone {
            self.emit_changed();
        }
    }

    /// The list a kept row has: `list`, or an empty one beside the `tally` of an operation that stopped with
    /// nothing on it.
    fn kept_list(
        &self,
        operation_id: &OperationId,
        list: Option<&NotTransferred>,
        tally: Option<TransferTally>,
    ) -> Option<NotTransferred> {
        let started = self.status.snapshot(operation_id, None).map(|status| status.started_at);
        let now = crate::rt::wall_now().duration_since(std::time::UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_millis() as u64);
        let elapsed_ms = started.map(|started| now.saturating_sub(started));
        let tally = tally.map(|tally| TransferTally { elapsed_ms, ..tally });
        match list {
            Some(list) => Some(NotTransferred { tally, ..list.clone() }),
            None => tally.map(|tally| NotTransferred {
                tally: Some(tally),
                ..NotTransferred::of(0, Vec::new(), Vec::new())
            }),
        }
    }

    /// Notes on `operation_id`, whose Retry of what stayed just started, which job it goes on from. It may
    /// have ended in between, so its kept row takes it too.
    pub(super) fn note_retry_of(&self, operation_id: &OperationId, first: RetryOf) {
        let mut inner = self.inner.lock_ignore_poison();
        if let Some(record) = inner.records.get_mut(operation_id) {
            record.retry_of = Some(first);
        }
        let kept = inner
            .failures
            .iter_mut()
            .find(|failure| failure.snapshot.operation_id == operation_id.as_str());
        if let Some(list) = kept.and_then(|failure| failure.snapshot.not_transferred.as_mut()) {
            list.retry_of = Some(first);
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
