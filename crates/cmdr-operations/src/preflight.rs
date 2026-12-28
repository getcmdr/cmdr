//! The one pass a local start makes over its top-level sources before any work
//! (#1952).
//!
//! Each source is read ONCE (`lstat`), and every pre-flight question takes its
//! answer from that read: whether it's there, whether it's a real folder, which
//! device it's on, its Locked flags. A start over 200,000 sources used to make
//! seven such passes, each a few seconds long, none of which checked for cancel or
//! said anything, so the dialog sat on zeros and a Cancel took ~25 s to land.
//!
//! The pass runs inside the operation's task, so it has an id: it checks
//! [`WriteOperationState::stop_or_park_sync`] every [`CHECK_EVERY`] sources and
//! reports `Preparing`, n of total, on the progress interval ([`Preflight`]).

use cmdr_operation_log::types::OperationId;
use std::path::{Path, PathBuf};

pub(crate) use super::source_entry::{SourceEntry, refuse_missing};

use super::event_sinks::OperationEventSink;
use super::state::WriteOperationState;
use super::types::{
    CancelRollback, WriteCancelledEvent, WriteOperationError, WriteOperationPhase, WriteOperationType,
    WriteProgressEvent,
};

/// Sources between two cancel checks: a Cancel lands within milliseconds at any
/// count, and the check (an atomic read, plus the pause gate's) stays off the
/// per-source cost.
const CHECK_EVERY: usize = 64;
/// What the pass checks and reports between sources, for one operation.
pub(crate) struct Preflight<'a> {
    events: &'a dyn OperationEventSink,
    operation_id: &'a OperationId,
    operation_type: WriteOperationType,
    state: &'a WriteOperationState,
    total: usize,
    last_tick: crate::rt::Instant,
}

impl<'a> Preflight<'a> {
    pub(crate) fn new(
        events: &'a dyn OperationEventSink,
        operation_id: &'a OperationId,
        operation_type: WriteOperationType,
        state: &'a WriteOperationState,
        total: usize,
    ) -> Self {
        Self {
            events,
            operation_id,
            operation_type,
            state,
            total,
            last_tick: crate::rt::now(),
        }
    }

    /// Whether the person stopped the operation: a check for a long read inside the pass
    /// (a folder's ACLs in bulk), which the next [`Self::passed`] then acts on.
    pub(crate) fn stop_requested(&self) -> bool {
        self.state.intent().is_cancelled()
    }

    /// `done` sources are read. A stop ends the operation here, its `write-cancelled`
    /// already out: nothing was touched, so there's nothing to put back.
    fn passed(&mut self, done: usize) -> Result<(), WriteOperationError> {
        if done.is_multiple_of(CHECK_EVERY) && self.state.stop_or_park_sync() {
            self.events.emit_cancelled(WriteCancelledEvent {
                operation_id: self.operation_id.to_string(),
                operation_type: self.operation_type,
                not_transferred: None,
                files_processed: 0,
                rollback: CancelRollback::none(),
            });
            return Err(WriteOperationError::Cancelled {
                message: "Operation cancelled by user".into(),
            });
        }
        if crate::rt::since(self.last_tick) >= self.state.progress_interval {
            self.report(done);
        }
        Ok(())
    }

    /// Reports `Preparing`, `done` sources of all of them, now: the interval's tick, and
    /// the pass's first word before a long read inside it (a folder's ACLs in bulk), so
    /// the dialog names the phase rather than sitting on the start's zeros.
    pub(crate) fn report(&mut self, done: usize) {
        self.state.emit_progress_via_sink(
            self.events,
            WriteProgressEvent::new(
                self.operation_id,
                self.operation_type,
                WriteOperationPhase::Preparing,
                None,
                done,
                self.total,
                0,
                0,
            ),
        );
        self.state.scope().status().update(
            self.operation_id,
            WriteOperationPhase::Preparing,
            None,
            done,
            self.total,
            0,
            0,
        );
        self.last_tick = crate::rt::now();
    }
}

/// `read` over each source in order, through `preflight` when there is one (an
/// engine entry point a test drives directly has none).
pub(crate) fn each_source<T>(
    sources: &[PathBuf],
    mut preflight: Option<&mut Preflight<'_>>,
    mut read: impl FnMut(&Path) -> T,
) -> Result<Vec<T>, WriteOperationError> {
    let mut read_so_far = Vec::with_capacity(sources.len());
    for source in sources {
        read_so_far.push(read(source));
        if let Some(preflight) = preflight.as_deref_mut() {
            preflight.passed(read_so_far.len())?;
        }
    }
    Ok(read_so_far)
}

/// Each source's `lstat`, once.
pub(crate) fn read_sources(
    sources: &[PathBuf],
    preflight: Option<&mut Preflight<'_>>,
) -> Result<Vec<SourceEntry>, WriteOperationError> {
    each_source(sources, preflight, SourceEntry::read)
}

#[cfg(test)]
#[path = "preflight_tests.rs"]
mod tests;
