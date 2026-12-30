//! How a synchronize run's steps ended, until its completion takes it all from the run's record
//! (`endings.rs`).
//!
//! It's kept apart from the record until then because a replacement may be undone: what had landed
//! for it didn't land after all.
//!
//! A step is one item, whatever is inside it, and the copy engine counts a folder's
//! files one by one. So a file left out inside a folder that copied as one step is
//! added on top of the steps, with the engine's own reason, ❌ never twice when the
//! folder itself was reported as skipped.

use cmdr_operation_log::types::SkipReason;

use super::super::endings::{Endings, ItemEnding, LeftOut, LeftOutCounts, Stayed};
use super::super::types::{
    LostMetadata, LostMetadataClass, MayBeDeletedItems, MetadataLeftBehind, RecoveredOriginal, SourceItemOutcome,
    TrashRefusedItems,
};
use super::part_sink::PartSink;

/// A step nothing could be done for, and no reason came with it.
const FAILED: LeftOut = LeftOut::Because(SkipReason::Failed);

// DEFAULT-OK: a run that has reported nothing yet has counted nothing.
#[derive(Default)]
pub(super) struct Tally {
    landed: usize,
    removed: usize,
    left_out: LeftOutCounts,
    out_of_reach: usize,
    /// Steps skipped with no reason of their own: a folder whose files were left out for several,
    /// which [`Self::add_left_inside`] counts one by one.
    without_reason: usize,
    bytes: u64,
    /// What the trash turned down. ❌ No skip, and no ending here either, as in a batch trash
    /// ([`TrashRefusedItems`]): the completion says these apart.
    pub(super) refused: Option<TrashRefusedItems>,
    pub(super) may_be_deleted: Option<MayBeDeletedItems>,
    /// The items that landed without another program's data streams, which their originals keep.
    lost_streams: u32,
    /// The originals a stop left under another name, for the run's cancel report.
    pub(super) recovered: Vec<RecoveredOriginal>,
}

/// What was left out before a copy batch reported its steps.
pub(super) struct BeforeBatch(LeftOutCounts);

/// What a batch's engine says it left out, a file at a time.
pub(super) struct LeftOutByEngine {
    pub(super) reasons: LeftOutCounts,
    /// The ones no path reaches.
    pub(super) unreached: usize,
}

impl Tally {
    /// One step ended. `removed` says its item is gone, as asked.
    pub(super) fn note(&mut self, outcome: SourceItemOutcome, removed: bool, reason: Option<SkipReason>) {
        match (outcome, reason) {
            (SourceItemOutcome::Done, _) if removed => self.removed += 1,
            (SourceItemOutcome::Done, _) => self.landed += 1,
            (SourceItemOutcome::Skipped, Some(reason)) => self.left_out.add(LeftOut::Because(reason), 1),
            (SourceItemOutcome::Skipped, None) => self.without_reason += 1,
            (SourceItemOutcome::Failed, _) => self.left_out.add(FAILED, 1),
        }
    }

    /// `items` no path reaches, beside the steps.
    pub(super) fn note_unreached(&mut self, items: usize) {
        self.out_of_reach += items;
    }

    /// Every step carried out so far.
    pub(super) fn done(&self) -> usize {
        self.landed + self.removed
    }

    /// Adds what a part's driver said as it ended.
    pub(super) fn take_ending(&mut self, sink: &PartSink) {
        self.bytes += sink.bytes_completed();
        self.lost_streams = self.lost_streams.saturating_add(sink.lost_streams());
        MayBeDeletedItems::add(&mut self.may_be_deleted, sink.take_may_be_deleted());
        self.recovered.extend(sink.take_recovered());
    }

    pub(super) fn before_batch(&self) -> BeforeBatch {
        BeforeBatch(self.left_out.clone())
    }

    /// A copy batch's steps are all reported: adds what the engine left out beyond them.
    pub(super) fn add_left_inside(&mut self, before: &BeforeBatch, engine: LeftOutByEngine) {
        let as_steps = |tally: &Self, why| tally.left_out.of(why) - before.0.of(why);
        let mut inside = LeftOutCounts::default();
        for (why, items) in engine.reasons.iter().filter(|(why, _)| why.reason().is_some()) {
            inside.add(why, items.saturating_sub(as_steps(self, why)));
        }
        let explained = self.left_out.total() - before.0.total() + inside.total();
        let steps = self.left_out.total() - before.0.total() + std::mem::take(&mut self.without_reason);
        let mut rest = (engine.reasons.total() + engine.unreached)
            .max(steps)
            .saturating_sub(explained);
        let unreached = engine.unreached.min(rest);
        rest -= unreached;
        self.out_of_reach += unreached;
        inside.add(LeftOut::AlreadyThere, rest);
        self.left_out.add_all(&inside);
    }

    /// Adds what a replacement counted on its own.
    pub(super) fn add(&mut self, other: Self) {
        self.landed += other.landed;
        self.removed += other.removed;
        self.out_of_reach += other.out_of_reach;
        self.without_reason += other.without_reason;
        self.bytes += other.bytes;
        self.lost_streams = self.lost_streams.saturating_add(other.lost_streams);
        self.refused = match (self.refused.take(), other.refused) {
            (Some(so_far), Some(more)) => Some(so_far.and(more)),
            (so_far, more) => so_far.or(more),
        };
        MayBeDeletedItems::add(&mut self.may_be_deleted, other.may_be_deleted);
        self.recovered.extend(other.recovered);
        self.left_out.add_all(&other.left_out);
    }

    /// A replacement whose old entry came back: whatever landed for it didn't land after all, for
    /// `reason`.
    pub(super) fn undone(mut self, reason: Option<SkipReason>) -> Self {
        self.left_out.add(reason.map_or(FAILED, LeftOut::Because), self.done());
        (self.landed, self.removed, self.lost_streams) = (0, 0, 0);
        self
    }

    /// What the run's completion says stayed behind. ❗ The streams alone (#2321): a run repeats, and
    /// one that said each time that the server keeps no creation dates would be noise.
    pub(super) fn left_behind(&self) -> Option<MetadataLeftBehind> {
        (self.lost_streams > 0).then(|| MetadataLeftBehind {
            classes: vec![LostMetadata {
                class: LostMetadataClass::AlternateStreams,
                item_count: self.lost_streams,
            }],
        })
    }

    /// Whether anything inside a folder was left out for one of `reasons`.
    pub(super) fn left_out_for(&self, reasons: &[SkipReason]) -> Option<SkipReason> {
        let any = |reason: &SkipReason| self.left_out.of(LeftOut::Because(*reason)) > 0;
        reasons.iter().copied().find(any)
    }

    /// Says how each step ended, once nothing can be undone any more.
    pub(super) fn settle_into(&self, endings: &Endings) {
        // The drivers say their bytes together, a copy's and a delete's alike.
        let (landed, removed) = if self.landed > 0 {
            (self.bytes, 0)
        } else {
            (0, self.bytes)
        };
        let stayed = Stayed::Nothing;
        endings.record(ItemEnding::Landed { bytes: landed, stayed }, self.landed);
        endings.record(ItemEnding::Removed { bytes: removed }, self.removed);
        endings.record_left_out(&self.left_out);
        // A replacement that stopped short for something no review reason names.
        let why = FAILED;
        endings.record(ItemEnding::LeftOut { why, bytes: 0 }, self.without_reason);
        endings.record(ItemEnding::OutOfReach { bytes: 0 }, self.out_of_reach);
    }
}

#[cfg(test)]
#[path = "tally_tests.rs"]
mod tests;
