//! How a failed run starts again: the queue window's Retry on its row.
//!
//! **A retry runs the SAME reviewed plan, binding included**, unlike a copy's
//! retry, which drops its source binding (`routing/retry.rs`). A run's binding
//! is what makes it safe to run at all: its deletes and overwrites act only on
//! what the person reviewed. And it makes the retry converge rather than redo:
//! an item the failed run already carried out no longer matches its
//! expectation (its copy now sits where the plan saw nothing; its delete left
//! nothing), so it reads as done or skipped, and only the rest runs.

use cmdr_operation_log::types::OperationId;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_operation_log::types::Initiator;

use super::super::Operations;
use super::super::event_sinks::OperationEventSink;
use super::super::manager::StartAgain;
use super::super::stayed::WhatStayed;
use super::super::types::{WriteOperationError, WriteOperationStartResult, WriteOperationType};
use super::SyncRun;

/// A run's way to start again.
struct SyncRetry {
    events: Arc<dyn OperationEventSink>,
    run: SyncRun,
}

/// Hands `run` to `engine`'s manager as `operation_id`'s way to start again.
pub(super) fn attach(
    engine: &Operations,
    operation_id: &OperationId,
    events: Arc<dyn OperationEventSink>,
    run: SyncRun,
) {
    engine
        .manager()
        .attach_retry(operation_id, Arc::new(SyncRetry { events, run }));
}

impl StartAgain for SyncRetry {
    /// A run stops at its first failure, so it never leaves anything behind that it carried on past.
    fn of_what_stayed(&self, _stayed: &WhatStayed) -> Option<Arc<dyn StartAgain>> {
        None
    }

    fn start_again<'a>(
        &'a self,
        engine: &'a Operations,
    ) -> Pin<Box<dyn Future<Output = Result<WriteOperationStartResult, WriteOperationError>> + Send + 'a>> {
        Box::pin(async move {
            // The click is the person's, whoever started the original.
            let started = engine
                .start_sync_unattached(Arc::clone(&self.events), self.run.clone(), Initiator::User)
                .await?;
            attach(
                engine,
                &started.operation_id,
                Arc::clone(&self.events),
                self.run.clone(),
            );
            Ok(WriteOperationStartResult {
                operation_id: started.operation_id.to_string(),
                operation_type: WriteOperationType::Sync,
            })
        })
    }
}
