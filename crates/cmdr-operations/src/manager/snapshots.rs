//! What every queue view is told: the snapshot off the records, the list with each live row's
//! policy and start time joined in, and the `operations-changed` broadcast.

use std::sync::atomic::Ordering;

use super::retry::RetainedFailure;
use super::{ManagerInner, OperationManager, OperationSnapshot, OperationsChanged};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;

impl ManagerInner {
    /// Builds the thin snapshot for `operations-changed`: the live records in
    /// FIFO order, then the retained failures in failure order.
    ///
    /// ⚠️ A failure whose record is STILL LIVE is skipped, and that's
    /// load-bearing: `emit_error` fires inside the op's own task, before
    /// `on_settled` removes the record, so for a moment the same operation is
    /// both running and failed. Emitting both rows would put one `operationId`
    /// in the list twice, and the queue window's keyed `{#each}` throws on a
    /// duplicate key. The failure row surfaces on `on_settled`'s existing emit,
    /// which is the honest moment anyway: until then the op hasn't stopped.
    pub(super) fn snapshot(&self) -> Vec<OperationSnapshot> {
        let live = self
            .order
            .iter()
            .filter_map(|id| self.records.get(id))
            .map(|rec| OperationSnapshot {
                operation_id: rec.descriptor.operation_id.to_string(),
                operation_type: rec.descriptor.operation_type,
                status: rec.status,
                source: rec.descriptor.summary.source.clone(),
                destination: rec.descriptor.summary.destination.clone(),
                rollback_support: rec.descriptor.rollback_support,
                reverses: rec.descriptor.reverses,
                error: None,
                not_transferred: None,
                can_retry: false,
                items: rec.descriptor.summary.items.clone(),
                // Read off the operation's state by `OperationManager::list`.
                conflict_policy: None,
                started_at: None,
            });
        let settled_failures = self
            .failures
            .iter()
            .filter(|failure| !self.records.contains_key(failure.snapshot.operation_id.as_str()))
            .map(RetainedFailure::row);
        live.chain(settled_failures).collect()
    }
}

impl OperationManager {
    /// The thin registry snapshot (membership + status), FIFO order.
    pub(crate) fn list(&self) -> Vec<OperationSnapshot> {
        self.numbered_list().1
    }

    /// [`Self::list`] with the snapshot's number: a higher one was read off
    /// the records later.
    fn numbered_list(&self) -> (u64, Vec<OperationSnapshot>) {
        let (number, mut rows, need_their_drives) = {
            let mut inner = self.inner.lock_ignore_poison();
            inner.snapshots += 1;
            let ways = inner.failures.iter().filter_map(|failure| {
                let way = failure.needs_its_drives()?;
                Some((failure.snapshot.operation_id.clone(), way))
            });
            let ways: Vec<_> = ways.collect();
            (inner.snapshots, inner.snapshot(), ways)
        };
        // Off the lock: it asks the host.
        for (id, way) in need_their_drives {
            if !way.is_served_as_before(&self.host) {
                let of_it = rows.iter_mut().filter(|row| row.operation_id == id);
                of_it.for_each(|row| row.can_retry = false);
            }
        }
        // The live policy is the operation's own state, and the start time is the
        // status cache's admission stamp, both joined here after the records lock
        // is released. A retained failure has neither left, so its row keeps
        // `None` for both.
        for row in rows.iter_mut().filter(|row| row.status.is_live()) {
            let operation_id = OperationId::from_wire(row.operation_id.as_str());
            if let Some(state) = self.registry.get(&operation_id) {
                row.conflict_policy = state.conflict_policy.current();
            }
            row.started_at = self.status.snapshot(&operation_id, None).map(|s| s.started_at);
        }
        (number, rows)
    }

    /// `operation_id` once it's over, off the queue's kept rows, or a canceled one the person can go on with.
    /// A rest that was canceled while it waited never began, so that's the job before it.
    pub(crate) fn kept_operation(&self, asked: &OperationId) -> Option<OperationSnapshot> {
        let operation_id = &self.inner.lock_ignore_poison().stopped_moves.stands_for(asked);
        let mut rows = self.list().into_iter();
        let in_the_queue = rows.find(|row| row.operation_id == operation_id.as_str());
        if in_the_queue.is_some() {
            return in_the_queue.filter(|row| !row.status.is_live());
        }
        let (mut row, way) = {
            let inner = self.inner.lock_ignore_poison();
            let canceled = inner.stopped_moves.canceled(operation_id)?;
            (canceled.row(), canceled.needs_its_drives())
        };
        row.can_retry &= way.is_some_and(|way| way.is_served_as_before(&self.host));
        Some(row)
    }

    /// Re-broadcasts `operations-changed` for a change the records don't hold:
    /// an operation's latched conflict policy (`conflict_policy_cell.rs`).
    pub(crate) fn broadcast_changed(&self) {
        self.emit_changed();
    }

    /// Tells the host the queue as it stands. Broadcasts race (a quick
    /// operation settles on the runtime while its registration is still
    /// broadcasting on the caller's thread), so each snapshot is numbered under
    /// the records lock, and one older than what the host already heard is
    /// dropped: the newer one said everything it would, and landing after it
    /// would leave every queue view on a list that no longer holds.
    ///
    /// The host call runs under the `sent` lock, the documented exception to
    /// `src/host/CLAUDE.md`'s rule, for the same reason as the busy set's: a
    /// stale snapshot must never land last.
    pub(super) fn emit_changed(&self) {
        self.emits.fetch_add(1, Ordering::SeqCst);
        let (number, mut operations) = self.numbered_list();
        for list in operations.iter_mut().filter_map(|row| row.not_transferred.as_mut()) {
            *list = list.numbers_only();
        }
        let mut sent = self.sent.lock_ignore_poison();
        if number < *sent {
            return;
        }
        *sent = number;
        self.host.events().operations_changed(OperationsChanged { operations });
    }
}
