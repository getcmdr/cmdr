//! A rest that's canceled while it still waits in the queue never began, so its job is as it was before somebody
//! asked for the rest (#261): the row or the canceled dialog's button, and the cut's next paste. What that takes is
//! kept on the waiting operation's own record, so it goes with the record once the rest begins.

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;

use super::stopped_moves::Known;
use super::{ManagerInner, OperationManager, RetainedFailure};
use crate::types::LifecycleStatus;

/// What a job was that a waiting rest goes on from, right before the rest took its place.
pub(in super::super) struct BeforeTheRest {
    earlier: OperationId,
    /// What the clipboard goes by, and a canceled one's button.
    known: Option<Known>,
    /// Its row in the queue, if it had one.
    row: Option<RetainedFailure>,
    /// The press took the row out of the queue; a paste leaves it there without its Retry. ❗ A row that a person
    /// dismissed since stays away.
    row_was_taken: bool,
}

impl ManagerInner {
    /// The rest of `earlier` started as `rest`, so nothing offers it any more. `takes_the_row`: the new operation's
    /// row replaces the kept one's. Whether the queue's rows changed.
    pub(super) fn rest_started(&mut self, earlier: &OperationId, rest: &OperationId, takes_the_row: bool) -> bool {
        let known = self.stopped_moves.went_on_as(earlier, rest);
        let had_a_button = known.as_ref().is_some_and(Known::has_a_button);
        let is_it = |failure: &RetainedFailure| failure.snapshot.operation_id == earlier.as_str();
        let at = self.failures.iter().position(is_it);
        let row = at.and_then(|at| match takes_the_row {
            true => self.failures.remove(at),
            false => self.failures.get_mut(at).map(|kept| {
                let before = kept.clone();
                kept.retrying = false;
                kept.retry = None;
                before
            }),
        });
        let changed = had_a_button || row.is_some();
        // ❗ One that ran or is over by now says for itself what it did.
        if let Some(record) = self.records.get_mut(rest)
            && record.status == LifecycleStatus::Queued
        {
            record.before_the_rest = Some(BeforeTheRest {
                earlier: earlier.clone(),
                known,
                row,
                row_was_taken: takes_the_row,
            });
        }
        changed
    }
}

impl OperationManager {
    /// `rest` was canceled while it waited, so the job it was to go on from is as it was `before`.
    pub(in super::super) fn rest_never_began(&self, rest: &OperationId, before: Option<BeforeTheRest>) {
        let Some(before) = before else {
            return;
        };
        let inner = &mut *self.inner.lock_ignore_poison();
        let BeforeTheRest {
            earlier,
            known,
            row,
            row_was_taken,
        } = before;
        inner.stopped_moves.stands_again(&earlier, rest, known);
        let Some(mut row) = row else {
            return;
        };
        row.retrying = false;
        let is_it = |failure: &RetainedFailure| failure.snapshot.operation_id == earlier.as_str();
        match inner.failures.iter().position(is_it) {
            Some(at) => inner.failures[at] = row,
            None if row_was_taken => inner.keep_failure(row),
            None => {}
        }
    }
}
