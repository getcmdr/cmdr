//! What a synchronize run counted, for its completion: its steps by how they ended,
//! and why the ones it left out were (`WriteCompleteEvent::skip_reasons`).
//!
//! A step is one item, whatever is inside it, and the copy engine counts a folder's
//! files one by one. So a file left out inside a folder that copied as one step is
//! added on top of the steps, with the engine's own reason, ❌ never twice when the
//! folder itself was reported as skipped.

use cmdr_operation_log::types::SkipReason;

use super::super::skip_counts::ReasonCounts;
use super::super::types::{
    MayBeDeletedItems, RecoveredOriginal, SkipReasonCount, SourceItemOutcome, TrashRefusedItems,
};
use super::part_sink::PartSink;

// DEFAULT-OK: a run that has reported nothing yet has counted nothing.
#[derive(Default)]
pub(super) struct Tally {
    pub(super) done: usize,
    pub(super) skipped: usize,
    pub(super) failed: usize,
    pub(super) bytes: u64,
    pub(super) refused: Option<TrashRefusedItems>,
    pub(super) may_be_deleted: Option<MayBeDeletedItems>,
    /// The originals a stop left under another name, for the run's cancel report.
    pub(super) recovered: Vec<RecoveredOriginal>,
    reasons: ReasonCounts,
}

/// What was skipped before a copy batch reported its steps.
pub(super) struct BeforeBatch {
    skipped: usize,
    reasons: ReasonCounts,
}

impl Tally {
    /// One step ended.
    pub(super) fn note(&mut self, outcome: SourceItemOutcome, reason: Option<SkipReason>) {
        match outcome {
            SourceItemOutcome::Done => self.done += 1,
            SourceItemOutcome::Skipped => {
                self.skipped += 1;
                self.reasons.add(reason, 1);
            }
            SourceItemOutcome::Failed => self.failed += 1,
        }
    }

    /// Every step so far.
    pub(super) fn steps(&self) -> usize {
        self.done + self.skipped + self.failed
    }

    /// Adds what a part's driver said as it ended.
    pub(super) fn take_ending(&mut self, sink: &PartSink) {
        self.bytes += sink.bytes_completed();
        MayBeDeletedItems::add(&mut self.may_be_deleted, sink.take_may_be_deleted());
        self.recovered.extend(sink.take_recovered());
    }

    pub(super) fn before_batch(&self) -> BeforeBatch {
        BeforeBatch {
            skipped: self.skipped,
            reasons: self.reasons.clone(),
        }
    }

    /// A copy batch's steps are all reported: adds what the engine left out beyond
    /// them, `skipped` items in all, `reasons` of them for a reason.
    pub(super) fn add_left_inside(&mut self, before: &BeforeBatch, skipped: usize, reasons: ReasonCounts) {
        self.skipped += skipped.saturating_sub(self.skipped - before.skipped);
        for SkipReasonCount { reason, count } in reasons.into_counts() {
            let as_steps = self.reasons.of(reason) - before.reasons.of(reason);
            self.reasons.add(Some(reason), count.saturating_sub(as_steps));
        }
    }

    /// Adds what a replacement counted on its own.
    pub(super) fn add(&mut self, other: Self) {
        self.done += other.done;
        self.skipped += other.skipped;
        self.failed += other.failed;
        self.bytes += other.bytes;
        self.refused = match (self.refused.take(), other.refused) {
            (Some(so_far), Some(more)) => Some(so_far.and(more)),
            (so_far, more) => so_far.or(more),
        };
        MayBeDeletedItems::add(&mut self.may_be_deleted, other.may_be_deleted);
        self.recovered.extend(other.recovered);
        for SkipReasonCount { reason, count } in other.reasons.into_counts() {
            self.reasons.add(Some(reason), count);
        }
    }

    /// A replacement whose old entry came back: whatever landed for it didn't land after all, for
    /// `reason`.
    pub(super) fn undone(mut self, reason: Option<SkipReason>) -> Self {
        self.reasons.add(reason, self.done);
        self.skipped += self.done;
        self.done = 0;
        self
    }

    /// Whether anything inside a folder was left out for one of `reasons`.
    pub(super) fn left_out_for(&self, reasons: &[SkipReason]) -> Option<SkipReason> {
        reasons.iter().copied().find(|reason| self.reasons.of(*reason) > 0)
    }

    pub(super) fn take_reasons(&mut self) -> Vec<SkipReasonCount> {
        std::mem::take(&mut self.reasons).into_counts()
    }
}
