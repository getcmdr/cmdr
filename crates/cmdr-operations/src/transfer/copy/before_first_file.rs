//! How a local copy stops before its first file: at the next step of its preparation, saying
//! `write-cancelled` once, with nothing left at the destination (#2462).

use cmdr_operation_log::types::OperationId;
use std::sync::Arc;

use super::rollback::roll_back_and_report;
use super::settle::stop_keeping_displaced_aside;
use crate::event_sinks::OperationEventSink;
use crate::ledger::CopyTransaction;
use crate::reversal::{OnDisk, remove_local_dir_if_empty};
use crate::state::{OperationIntent, WriteOperationState};
use crate::types::{CancelRollback, WriteCancelledEvent, WriteOperationError, WriteOperationType};
use cmdr_operation_log::rollback::ItemResult;

/// A copy that hasn't reached its first file. Whoever returns a `Cancelled` from here on owes
/// the event, which only this sends.
pub(super) struct BeforeFirstFile<'a> {
    events: &'a dyn OperationEventSink,
    operation_id: &'a OperationId,
    state: &'a Arc<WriteOperationState>,
}

impl<'a> BeforeFirstFile<'a> {
    pub(super) fn new(
        events: &'a dyn OperationEventSink,
        operation_id: &'a OperationId,
        state: &'a Arc<WriteOperationState>,
    ) -> Self {
        Self {
            events,
            operation_id,
            state,
        }
    }

    /// The cooperative boundary between two steps that make nothing.
    pub(super) fn carry_on(&self) -> Result<(), WriteOperationError> {
        if self.state.stop_or_park_sync() {
            return Err(self.stop(CopyTransaction::new()));
        }
        Ok(())
    }

    /// `error`, from a step that makes nothing: one that saw the cancel itself ends the copy here.
    pub(super) fn ended(&self, error: WriteOperationError) -> WriteOperationError {
        match error {
            WriteOperationError::Cancelled { .. } => self.stop(CopyTransaction::new()),
            other => other,
        }
    }

    /// Ends the copy: the folders it claimed for duplicates (`transaction` holds nothing else
    /// yet) go again, a Cancel's too, since nothing was copied into them.
    pub(super) fn stop(&self, mut transaction: CopyTransaction) -> WriteOperationError {
        if self.state.intent().load() == OperationIntent::RollingBack {
            roll_back_and_report(transaction, self.events, self.operation_id, self.state, 0, 0, 0, 0);
        } else {
            // One that something else moved into stays, and the history names it.
            transaction
                .created_dirs
                .retain(|dir| !matches!(remove_local_dir_if_empty(dir, &OnDisk), ItemResult::Reversed));
            let recovered = stop_keeping_displaced_aside(transaction, self.state, self.operation_id);
            self.events.emit_cancelled(WriteCancelledEvent {
                operation_id: self.operation_id.to_string(),
                operation_type: WriteOperationType::Copy,
                not_transferred: self.state.carry_on.not_transferred(),
                files_processed: 0,
                rollback: CancelRollback::none().with_recovered(recovered),
            });
        }
        WriteOperationError::Cancelled {
            message: "Operation cancelled by user".into(),
        }
    }
}
