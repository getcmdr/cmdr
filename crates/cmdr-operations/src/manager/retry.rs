//! The queue window's Retry on a "Couldn't finish" row: how a retained failure
//! keeps a way to start again, and the one call that does it.
//!
//! The manager holds the recipe as a [`StartAgain`] trait object, never as the
//! routing type that implements it (`routing/retry.rs`): the recipe re-enters
//! routing, routing starts operations through the manager, and a manager that
//! named the routing type would weld the two into one module cycle.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use super::super::Operations;
use super::super::types::{
    FirstTry, LifecycleStatus, RetryOf, RetryOutcome, WriteOperationError, WriteOperationStartResult,
};
use crate::stayed::WhatStayed;

use super::{OperationManager, OperationSnapshot};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::OperationId;

/// Starts a failed operation again, as a NEW operation. Implemented by the
/// routing that started the original (`routing/retry.rs`), which says what
/// carries over and what resets.
pub(crate) trait StartAgain: Send + Sync {
    /// Starts it on `engine`, the engine whose queue holds the failed row.
    fn start_again<'a>(
        &'a self,
        engine: &'a Operations,
    ) -> Pin<Box<dyn Future<Output = Result<WriteOperationStartResult, WriteOperationError>> + Send + 'a>>;

    /// The start of just what `stayed` behind, for an operation that did the rest. `None` where no
    /// start does all of that.
    fn of_what_stayed(&self, stayed: &WhatStayed) -> Option<Arc<dyn StartAgain>>;

    /// The whole start again, for an operation that failed, kept from replacing what that one landed.
    /// `None` where this start as it is never would, and there is nothing it could leave alone.
    fn sparing_what_landed(&self, stayed: &WhatStayed) -> Option<Arc<dyn StartAgain>>;

    /// What [`Self::sparing_what_landed`] goes by, for the same job asked for again without its row
    /// (`first_try.rs`). `None` for a start nobody asks for that way.
    fn first_try(&self, _stayed: &WhatStayed) -> Option<FirstTry> {
        None
    }
}

/// How an operation that ended as `status` starts again, from its own start. ❗ A partly done one takes only
/// what stayed behind: the whole would transfer again what landed.
///
/// It goes through everything the operation landed, so ask it off the manager's lock, all but for a start
/// attached in the moment between two looks.
pub(super) fn starts_again(
    status: LifecycleStatus,
    stayed: Option<&WhatStayed>,
    start: Arc<dyn StartAgain>,
) -> Option<Arc<dyn StartAgain>> {
    match status {
        LifecycleStatus::PartlyDone => stayed.and_then(|stayed| start.of_what_stayed(stayed)),
        _ => Some(
            stayed
                .and_then(|stayed| start.sparing_what_landed(stayed))
                .unwrap_or(start),
        ),
    }
}

/// One retained failure: the row the queue window shows, and how to start the
/// operation again when the person asks.
pub(super) struct RetainedFailure {
    pub(super) snapshot: OperationSnapshot,
    /// What it left behind and what it landed, while its start hasn't said how it starts again.
    stayed: Option<WhatStayed>,
    retry: Option<Arc<dyn StartAgain>>,
    /// A Retry for this row is starting right now. A second click in that
    /// window must not start a second copy of the same transfer.
    retrying: bool,
}

impl RetainedFailure {
    pub(super) fn new(
        snapshot: OperationSnapshot,
        stayed: Option<WhatStayed>,
        retry: Option<Arc<dyn StartAgain>>,
    ) -> Self {
        Self {
            snapshot,
            stayed: stayed.filter(|_| retry.is_none()),
            retry,
            retrying: false,
        }
    }

    /// The row as the snapshot carries it.
    pub(super) fn row(&self) -> OperationSnapshot {
        OperationSnapshot {
            can_retry: self.retry.is_some() && !self.retrying,
            ..self.snapshot.clone()
        }
    }
}

/// The job a Retry of `row` takes the rest of, so its own ending can say how much of the whole is there.
/// `None` for a stopped one: its Retry is the whole start again, and counts everything itself.
fn first_job_of(row: &OperationSnapshot) -> Option<RetryOf> {
    let list = row.not_transferred.as_ref()?;
    let tally = list.tally.filter(|_| row.status == LifecycleStatus::PartlyDone)?;
    Some(match list.retry_of {
        Some(first) => RetryOf {
            done: first.done + tally.done,
            ..first
        },
        None => RetryOf {
            total: tally.total,
            done: tally.done,
        },
    })
}

impl OperationManager {
    /// How the running `operation_id` starts again, once its start said so.
    pub(crate) fn start_of(&self, operation_id: &OperationId) -> Option<Arc<dyn StartAgain>> {
        let inner = self.inner.lock_ignore_poison();
        inner.records.get(operation_id).and_then(|record| record.retry.clone())
    }

    /// Gives `operation_id` a way to start again if it fails. Called by the
    /// routing that started it, right after the start returned the id.
    ///
    /// The operation may have run and failed in the moment between the two (a
    /// destination refusing its first write), so a retained failure takes the
    /// recipe too, and the queue re-broadcasts so its row grows the Retry.
    pub(crate) fn attach_retry(&self, operation_id: &OperationId, retry: Arc<dyn StartAgain>) {
        let is_it = |failure: &RetainedFailure| failure.snapshot.operation_id == operation_id.as_str();
        let (status, stayed) = {
            let mut inner = self.inner.lock_ignore_poison();
            if let Some(record) = inner.records.get_mut(operation_id) {
                record.retry = Some(Arc::clone(&retry));
            }
            match inner.failures.iter_mut().find(|failure| is_it(failure)) {
                Some(failure) if failure.retry.is_none() => (failure.snapshot.status, failure.stayed.take()),
                _ => return,
            }
        };
        let Some(retry) = starts_again(status, stayed.as_ref(), retry) else {
            return;
        };
        let failure_changed = {
            let mut inner = self.inner.lock_ignore_poison();
            let failure = inner.failures.iter_mut().find(|failure| is_it(failure));
            failure.is_some_and(|failure| failure.retry.replace(retry).is_none())
        };
        if failure_changed {
            self.emit_changed();
        }
    }

    /// Starts a retained failure again. On a start, the failed row is gone (the
    /// new operation's row replaces it); on a refusal, it stays, with its Retry,
    /// and the refusal goes back to the caller.
    pub(super) async fn retry_failure(
        &self,
        engine: &Operations,
        operation_id: &OperationId,
    ) -> Result<RetryOutcome, WriteOperationError> {
        let (retry, first) = {
            let mut inner = self.inner.lock_ignore_poison();
            let Some(failure) = inner
                .failures
                .iter_mut()
                .find(|failure| failure.snapshot.operation_id == operation_id.as_str())
            else {
                return Ok(RetryOutcome::NothingToRetry);
            };
            match (&failure.retry, failure.retrying) {
                (Some(retry), false) => {
                    let retry = Arc::clone(retry);
                    failure.retrying = true;
                    (retry, first_job_of(&failure.snapshot))
                }
                _ => return Ok(RetryOutcome::NothingToRetry),
            }
        };
        log::info!(target: "op_manager", "retry failed op={operation_id}");
        let started = retry.start_again(engine).await;
        match started {
            Ok(result) => {
                if let Some(first) = first {
                    self.note_retry_of(&OperationId::from_wire(result.operation_id.as_str()), first);
                }
                if let Some(writer) = engine.operation_log().writer() {
                    writer.note_retried(operation_id, &OperationId::from_wire(result.operation_id.as_str()));
                }
                self.dismiss_failure(operation_id);
                Ok(RetryOutcome::Started {
                    operation_id: result.operation_id,
                })
            }
            Err(error) => {
                if let Some(failure) = self
                    .inner
                    .lock_ignore_poison()
                    .failures
                    .iter_mut()
                    .find(|failure| failure.snapshot.operation_id == operation_id.as_str())
                {
                    failure.retrying = false;
                }
                Err(error)
            }
        }
    }
}

impl Operations {
    /// Starts a failed operation again from its queue row. Backs the
    /// `retry_failed_operation` IPC command.
    ///
    /// [`RetryOutcome::NothingToRetry`] for an id with no retained failure, one
    /// with no way to start again, or one already starting; a refused start (a
    /// volume that is gone) comes back as the typed error and leaves the row as it
    /// was.
    pub async fn retry_failed_operation(
        &self,
        operation_id: &OperationId,
    ) -> Result<RetryOutcome, WriteOperationError> {
        self.manager().retry_failure(self, operation_id).await
    }
}
