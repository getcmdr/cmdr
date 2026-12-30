//! The sink a part's driver speaks into, and the run's one progress bar.
//!
//! A driver run for one part speaks as a whole operation: progress counted from
//! zero, its own terminal event, a verdict per source. The run is one operation
//! to every window, so [`PartSink`] keeps what the run reports itself and passes
//! on the rest: it withholds the part's terminal events (the run emits one) and
//! its per-source verdicts (the run reports each STEP, with the typed skip reason
//! only it knows), and it carries every progress frame onto the run's counters
//! (`Rebase`) before the run's own state enriches and emits it, so the run's
//! ETA, `last_progress`, and stall watchdog read the run's numbers.

use cmdr_operation_log::types::OperationId;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;

use super::super::endings::LeftOutCounts;
use super::super::event_sinks::{OperationEventSink, SinkDecorator};
use super::super::state::WriteOperationState;
use super::super::transfer::volume::failed_path_text;
use super::super::types::{
    CancelRollback, LostMetadataClass, MayBeDeletedItems, RecoveredOriginal, SourceItemOutcome, WriteCancelledEvent,
    WriteCompleteEvent, WriteErrorEvent, WriteOperationPhase, WriteOperationType, WriteProgressEvent,
    WriteSettledEvent, WriteSourceItemDoneEvent,
};

/// The run's progress counters: what finished parts and skipped steps counted,
/// what's still planned, and the part running now.
///
/// Units mix on purpose and stay honest: a part counts what its driver counts (a
/// copied folder's files), a step nobody has reached yet counts one item and its
/// size hint. Once a part ends, its own count replaces its estimate.
// DEFAULT-OK: the zero value is a run with nothing planned and nothing done.
#[derive(Debug, Default)]
pub(super) struct Rebase {
    files_base: usize,
    bytes_base: u64,
    files_rest: usize,
    bytes_rest: u64,
    /// The running part's estimate, as taken out of the rest at its start.
    estimate: (usize, u64),
    /// The running part's last frame: `(files_done, files_total, bytes_done, bytes_total)`.
    last: Option<(usize, usize, u64, u64)>,
}

impl Rebase {
    /// Counters for a run that plans `files` items of `bytes` bytes.
    pub(super) fn planned(files: usize, bytes: u64) -> Self {
        Self {
            files_rest: files,
            bytes_rest: bytes,
            ..Self::default()
        }
    }

    /// A part starts on `files` planned items of `bytes` bytes.
    pub(super) fn begin(&mut self, files: usize, bytes: u64) {
        self.files_rest = self.files_rest.saturating_sub(files);
        self.bytes_rest = self.bytes_rest.saturating_sub(bytes);
        self.estimate = (files, bytes);
        self.last = None;
    }

    /// The running part ended: what it counted (or, silent, its estimate) is done.
    pub(super) fn end(&mut self) {
        let (files, bytes) = match self.last.take() {
            Some((_, files_total, _, bytes_total)) => (files_total, bytes_total),
            None => self.estimate,
        };
        self.files_base += files;
        self.bytes_base += bytes;
        self.estimate = (0, 0);
    }

    /// The running part was stopped: what it counted so far is done, and the rest of it is still
    /// to do. ❌ Never [`Self::end`], which made a cancelled folder read as copied whole.
    pub(super) fn stop(&mut self) {
        let (done, total) = match self.last.take() {
            Some((files, files_total, bytes, bytes_total)) => ((files, bytes), (files_total, bytes_total)),
            None => ((0, 0), self.estimate),
        };
        self.files_base += done.0;
        self.bytes_base += done.1;
        self.files_rest += total.0.saturating_sub(done.0);
        self.bytes_rest += total.1.saturating_sub(done.1);
        self.estimate = (0, 0);
    }

    /// A step settled without a part running it (skipped, already gone).
    pub(super) fn settle_unrun(&mut self, bytes: u64) {
        self.files_rest = self.files_rest.saturating_sub(1);
        self.bytes_rest = self.bytes_rest.saturating_sub(bytes);
        self.files_base += 1;
        self.bytes_base += bytes;
    }

    /// The run's own frame between parts.
    pub(super) fn frame(&self, operation_id: &OperationId, phase: WriteOperationPhase) -> WriteProgressEvent {
        WriteProgressEvent::new(
            operation_id,
            WriteOperationType::Sync,
            phase,
            None,
            self.files_base,
            self.files_base + self.files_rest,
            self.bytes_base,
            self.bytes_base + self.bytes_rest,
        )
    }

    /// A part's frame, carried onto the run's counters.
    fn carry(&mut self, mut event: WriteProgressEvent) -> WriteProgressEvent {
        self.last = Some((event.files_done, event.files_total, event.bytes_done, event.bytes_total));
        let files_total = event.files_total.max(event.files_done);
        let bytes_total = event.bytes_total.max(event.bytes_done);
        event.operation_type = WriteOperationType::Sync;
        event.files_done += self.files_base;
        event.files_total = self.files_base + files_total + self.files_rest;
        event.bytes_done += self.bytes_base;
        event.bytes_total = self.bytes_base + bytes_total + self.bytes_rest;
        event
    }
}

/// What one part call's driver said, kept for the run to read.
pub(super) struct PartSink {
    inner: Arc<dyn OperationEventSink>,
    run: Arc<WriteOperationState>,
    rebase: Arc<Mutex<Rebase>>,
    reports: Mutex<Vec<WriteSourceItemDoneEvent>>,
    completed: Mutex<Option<WriteCompleteEvent>>,
    /// What the driver's own cancel report says: the run says it in its one ending.
    stopped: Mutex<Option<CancelRollback>>,
}

impl PartSink {
    /// A sink over the run's `inner` sink, carrying frames onto `rebase` and
    /// emitting them through the run's `run` state.
    pub(super) fn new(
        inner: Arc<dyn OperationEventSink>,
        run: Arc<WriteOperationState>,
        rebase: Arc<Mutex<Rebase>>,
    ) -> Self {
        Self {
            inner,
            run,
            rebase,
            reports: Mutex::new(Vec::new()),
            completed: Mutex::new(None),
            stopped: Mutex::new(None),
        }
    }

    /// The verdicts the driver gave its sources, in the order it gave them.
    pub(super) fn take_reports(&self) -> Vec<WriteSourceItemDoneEvent> {
        std::mem::take(&mut *self.reports.lock_ignore_poison())
    }

    /// The bytes the driver's completion said it carried, if it completed.
    pub(super) fn bytes_completed(&self) -> u64 {
        self.completed
            .lock_ignore_poison()
            .as_ref()
            .map_or(0, |c| c.bytes_processed)
    }

    /// How many items the driver's completion said landed without another program's data streams.
    pub(super) fn lost_streams(&self) -> u32 {
        let completed = self.completed.lock_ignore_poison();
        let left = completed.as_ref().and_then(|c| c.metadata_left_behind.as_ref());
        left.into_iter()
            .flat_map(|left| &left.classes)
            .filter(|lost| lost.class == LostMetadataClass::AlternateStreams)
            .map(|lost| lost.item_count)
            .sum()
    }

    /// What the driver said may be deleted for good, once, whether it completed or was stopped.
    pub(super) fn take_may_be_deleted(&self) -> Option<MayBeDeletedItems> {
        let mut items = None;
        if let Some(completed) = self.completed.lock_ignore_poison().as_mut() {
            MayBeDeletedItems::add(&mut items, completed.may_be_deleted.take());
        }
        if let Some(stopped) = self.stopped.lock_ignore_poison().as_mut() {
            MayBeDeletedItems::add(&mut items, stopped.may_be_deleted.take());
        }
        items
    }

    /// The originals a stopped driver couldn't put back at their names, once.
    pub(super) fn take_recovered(&self) -> Vec<RecoveredOriginal> {
        self.stopped
            .lock_ignore_poison()
            .as_mut()
            .map_or_else(Vec::new, |stopped| std::mem::take(&mut stopped.recovered))
    }

    /// What the driver's completion said it left out, one by one inside a folder too, but for the
    /// `unreached` no path reaches. Nothing when it didn't complete.
    pub(super) fn left_out(&self, unreached: usize) -> LeftOutCounts {
        let completed = self.completed.lock_ignore_poison();
        completed
            .as_ref()
            .map_or_else(LeftOutCounts::default, |said| LeftOutCounts::said_by(said, unreached))
    }
}

impl SinkDecorator for PartSink {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_progress(&self, event: WriteProgressEvent) {
        let event = self.rebase.lock_ignore_poison().carry(event);
        self.run.emit_progress_via_sink(&*self.inner, event);
    }
    fn emit_complete(&self, event: WriteCompleteEvent) {
        *self.completed.lock_ignore_poison() = Some(event);
    }
    fn emit_cancelled(&self, event: WriteCancelledEvent) {
        *self.stopped.lock_ignore_poison() = Some(event.rollback);
    }
    fn emit_error(&self, _event: WriteErrorEvent) {}
    fn emit_settled(&self, _event: WriteSettledEvent) {}
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        self.reports.lock_ignore_poison().push(event);
    }
}

/// The LAST verdict a driver gave `path` (a move speaks twice; the last wins).
pub(super) fn report_of<'a>(
    reports: &'a [WriteSourceItemDoneEvent],
    path: &AppPath,
) -> Option<&'a WriteSourceItemDoneEvent> {
    let native = failed_path_text(path);
    reports
        .iter()
        .rev()
        .find(|r| r.source_path == native || r.source_path == path.wire())
}

/// [`report_of`]'s outcome.
pub(super) fn verdict_of(reports: &[WriteSourceItemDoneEvent], path: &AppPath) -> Option<SourceItemOutcome> {
    report_of(reports, path).map(|r| r.outcome)
}

#[cfg(test)]
#[path = "part_sink_tests.rs"]
mod tests;
