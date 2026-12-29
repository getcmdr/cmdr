//! How each item of an operation ended, and the one record that collects it.
//!
//! An engine says one [`ItemEnding`] per item, and the completion event's counts, its reasons,
//! and the history's header all come from the [`Endings`] record, ❌ never from the progress
//! status or a count kept beside it. An item left out names why ([`LeftOut`]), so a skip without
//! a reason doesn't compile.
//!
//! It keeps totals per reason, ❌ never an item: 200,000 files cost what one does. Which items
//! they were is `skip_list.rs`'s (the first ones, for an agent) and the journal's.
//!
//! `DETAILS.md` § "One ending per item" says how an engine uses it.

use cmdr_operation_log::types::OperationId;
use std::sync::Mutex;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::{ExecutionStatus, SkipReason};

use super::mutation_error::MutationError;
use super::scan_cache::LeftOutByFilter;
use super::types::{
    AttributeSkip, SkipReasonCount, TopLevelSkipped, Unpackable, WriteCompleteEvent, WriteOperationError,
    WriteOperationType,
};

/// How items ended. `bytes` is all the items' together, as the operation's own total counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ItemEnding {
    /// Brought to its destination.
    Landed { bytes: u64, stayed: Stayed },
    /// Asked to move to where it lives already. A finished move counts it as done; one that stopped
    /// doesn't, ❌ or "Moved 1 item, then canceled" stands over a move that moved nothing.
    InPlace,
    /// Left where it was, for a reason.
    LeftOut { why: LeftOut, bytes: u64 },
    /// No path on this computer reaches it, or its name's place (`out_of_reach.rs`).
    OutOfReach { bytes: u64 },
    /// Gone, as asked.
    Removed { bytes: u64 },
}

impl ItemEnding {
    /// Landed, with nothing the operation meant to take left behind.
    pub(crate) const fn landed(bytes: u64) -> Self {
        Self::Landed {
            bytes,
            stayed: Stayed::Nothing,
        }
    }
}

/// "Move into the archive" kept an original, on a disk, on a server, or inside a zip alike.
/// `appeared_during_move` says why, in its own sentences.
pub(crate) const ORIGINAL_KEPT: ItemEnding = ItemEnding::LeftOut {
    why: LeftOut::Because(SkipReason::OriginalKept),
    bytes: 0,
};

/// What an item that landed left in its old place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stayed {
    /// Nothing the operation meant to take: a copy's original was never to go.
    Nothing,
    /// A move's original, kept because it changed or holds more than what landed.
    Original,
}

/// Why an item was left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeftOut {
    /// Its place was taken and the answer was Skip, or what stands there is the item itself. The
    /// one reason the completion event doesn't list: a person hears it as "already existed".
    AlreadyThere,
    /// Anything else.
    Because(SkipReason),
    /// A reason only one kind of operation has. Its completion says it in a field or a wording of its
    /// own, so `skip_reasons` doesn't list it.
    InOwnWords(OwnReason),
}

/// [`LeftOut::InOwnWords`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OwnReason {
    /// Change attributes left it as it was (`WriteCompleteEvent::attribute_skips`).
    Attributes(AttributeSkip),
    /// A tag rename left it as it was: the wording is one count for all of them.
    Tag(TagSkip),
    /// A compress didn't pack it (`WriteCompleteEvent::left_out`).
    Packing(Unpackable),
}

/// Why a tag rename left an item as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TagSkip {
    /// Its tags couldn't be read or decoded, so it may carry the tag.
    Unreadable,
    /// The tag went since it was found.
    TagGone,
    /// The new tags couldn't be written.
    NotWritten,
}

impl LeftOut {
    /// The reason an event or a source's verdict carries.
    pub(crate) fn reason(self) -> Option<SkipReason> {
        match self {
            Self::AlreadyThere | Self::InOwnWords(_) => None,
            Self::Because(reason) => Some(reason),
        }
    }
}

/// An item that didn't land, before its bytes are known: what a step deep in an engine answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotLanded {
    LeftOut(LeftOut),
    OutOfReach,
}

impl NotLanded {
    /// Its place was taken ([`LeftOut::AlreadyThere`]).
    pub(crate) const ALREADY_THERE: Self = Self::LeftOut(LeftOut::AlreadyThere);

    pub(crate) const fn because(reason: SkipReason) -> Self {
        Self::LeftOut(LeftOut::Because(reason))
    }

    /// The reason a source's verdict carries. An item out of reach has none: the completion names
    /// those on their own (`OutOfReach`).
    pub(crate) fn reason(self) -> Option<SkipReason> {
        match self {
            Self::LeftOut(why) => why.reason(),
            Self::OutOfReach => None,
        }
    }

    pub(crate) fn ending(self, bytes: u64) -> ItemEnding {
        match self {
            Self::LeftOut(why) => ItemEnding::LeftOut { why, bytes },
            Self::OutOfReach => ItemEnding::OutOfReach { bytes },
        }
    }
}

/// How many items were left out, per reason, in the order each first came up. For an engine that
/// has to know before it settles them: a plan nobody applied yet, a replacement that may be undone.
// DEFAULT-OK: nothing left out yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LeftOutCounts(Vec<(LeftOut, usize)>);

impl LeftOutCounts {
    /// Why a driver left out what its completion says it did, but for the `unreached` it couldn't
    /// reach. A skip without a reason there is one whose place was taken.
    pub(crate) fn said_by(completion: &WriteCompleteEvent, unreached: usize) -> Self {
        let mut counts = Self::default();
        for said in &completion.skip_reasons {
            counts.add(LeftOut::Because(said.reason), said.count);
        }
        let explained = counts.total() + unreached;
        counts.add(
            LeftOut::AlreadyThere,
            completion.files_skipped.saturating_sub(explained),
        );
        counts
    }

    pub(crate) fn add(&mut self, why: LeftOut, items: usize) {
        if items == 0 {
            return;
        }
        match self.0.iter_mut().find(|(known, _)| *known == why) {
            Some((_, counted)) => *counted += items,
            None => self.0.push((why, items)),
        }
    }

    pub(crate) fn of(&self, why: LeftOut) -> usize {
        self.iter()
            .find(|(known, _)| *known == why)
            .map_or(0, |(_, items)| items)
    }

    pub(crate) fn add_all(&mut self, more: &Self) {
        for (why, items) in more.iter() {
            self.add(why, items);
        }
    }

    pub(crate) fn total(&self) -> usize {
        self.iter().map(|(_, items)| items).sum()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (LeftOut, usize)> + '_ {
        self.0.iter().copied()
    }
}

/// What the history's header says an operation carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HeaderCounts {
    /// `None` when it stopped before it knew: the header keeps what the start wrote.
    pub(crate) item_count: Option<u64>,
    pub(crate) items_done: u64,
    /// What it left out, whyever: the number its message says.
    pub(crate) items_skipped: u64,
    pub(crate) bytes_total: u64,
}

// DEFAULT-OK: an operation that has settled no item yet.
#[derive(Debug, Clone, Default)]
struct Totals {
    /// Items and bytes, once the operation knows them.
    planned: Option<(usize, u64)>,
    /// What was left out before the plan was made, so the plan doesn't count it: a source gone by
    /// then, a protected entry a scan met.
    left_before_plan: usize,
    landed: usize,
    in_place: usize,
    removed: usize,
    /// Folders a delete removed, which no count of items has.
    folders_removed: usize,
    out_of_reach: usize,
    originals_stayed: usize,
    bytes: u64,
    left_out: LeftOutCounts,
    top_level: TopLevelSkipped,
    /// It takes items away ([`Endings::plan_removal`]).
    is_removal: bool,
    /// [`Endings::something_unaccounted`].
    unaccounted: bool,
    deletes_unanswered: usize,
    /// [`Endings::left_out_by_filter`].
    left_out_by_filter: usize,
}

impl Totals {
    /// What didn't land, whyever: `files_skipped`.
    fn skipped(&self) -> usize {
        self.left_out.total() + self.out_of_reach
    }

    /// Every item the operation settled: `files_processed`.
    fn settled(&self) -> usize {
        self.landed + self.in_place + self.removed + self.skipped()
    }

    /// What landed and left its old place, for a move. A copy's originals are never said to stay.
    fn moved(&self) -> usize {
        self.landed.saturating_sub(self.originals_stayed)
    }

    /// What a finished operation did: every item it settled, less what it left out. 0 when all of them
    /// stayed or were as asked already, since the history says beside it that nothing changed. One that
    /// only took empty folders counts those, or its history would say 0.
    fn done(&self) -> usize {
        match self.landed + self.removed {
            0 => self.folders_removed,
            changed => changed + self.in_place,
        }
    }
}

/// One operation's record (`WriteOperationState::endings`).
// DEFAULT-OK: an operation that has settled no item yet.
#[derive(Debug, Default)]
pub(crate) struct Endings(Mutex<Totals>);

impl Endings {
    /// What a driver this operation ran as one of its steps says it did.
    pub(crate) fn said_by(completion: &WriteCompleteEvent) -> Self {
        let this = Self::default();
        let out_of_reach = completion.out_of_reach.as_ref().map_or(0, |items| items.skipped_files);
        let landed = ItemEnding::landed(completion.bytes_processed);
        this.record(
            landed,
            completion.files_processed.saturating_sub(completion.files_skipped),
        );
        this.record_left_out(&LeftOutCounts::said_by(completion, out_of_reach));
        this.record(ItemEnding::OutOfReach { bytes: 0 }, out_of_reach);
        let top_level = completion.top_level_skipped.unwrap_or_default();
        this.sources_left_out(top_level);
        // Nobody can tell the kind of an item only when it had left before the driver started.
        let mut totals = this.0.lock_ignore_poison();
        let planned = completion.files_processed.saturating_sub(top_level.kind_unknown);
        totals.planned = Some((planned, completion.bytes_processed));
        drop(totals);
        this
    }

    /// The operation knows what it's asked to carry: `items` in the unit its endings count, and
    /// their `bytes`.
    pub(crate) fn plan(&self, items: usize, bytes: u64) {
        let mut totals = self.0.lock_ignore_poison();
        totals.left_before_plan = totals.skipped();
        totals.planned = Some((items, bytes));
    }

    /// [`Self::plan`] for an operation that takes items away: the bytes a finished one's history names
    /// are the ones that went, ❌ never the plan's.
    pub(crate) fn plan_removal(&self, items: usize, bytes: u64) {
        let mut totals = self.0.lock_ignore_poison();
        totals.planned = Some((items, bytes));
        totals.is_removal = true;
    }

    /// [`Self::plan`] for an engine that adds to what is planned already.
    pub(crate) fn plan_more(&self, items: usize, bytes: u64) {
        let mut totals = self.0.lock_ignore_poison();
        if totals.planned.is_none() {
            totals.left_before_plan = totals.skipped();
        }
        let (known_items, known_bytes) = totals.planned.unwrap_or((0, 0));
        totals.planned = Some((known_items + items, known_bytes + bytes));
    }

    /// `items` items ended this way.
    pub(crate) fn record(&self, ending: ItemEnding, items: usize) {
        if items == 0 {
            return;
        }
        let mut totals = self.0.lock_ignore_poison();
        let bytes = match ending {
            ItemEnding::Landed { bytes, stayed } => {
                totals.landed += items;
                totals.originals_stayed += if stayed == Stayed::Original { items } else { 0 };
                bytes
            }
            ItemEnding::InPlace => {
                totals.in_place += items;
                0
            }
            ItemEnding::LeftOut { why, bytes } => {
                totals.left_out.add(why, items);
                bytes
            }
            ItemEnding::OutOfReach { bytes } => {
                totals.out_of_reach += items;
                bytes
            }
            ItemEnding::Removed { bytes } => {
                totals.removed += items;
                bytes
            }
        };
        totals.bytes += bytes;
    }

    /// Every item of `left_out` was left out.
    pub(crate) fn record_left_out(&self, left_out: &LeftOutCounts) {
        for (why, items) in left_out.iter() {
            self.record(ItemEnding::LeftOut { why, bytes: 0 }, items);
        }
    }

    /// Forgets what's recorded, for a synchronize run's part: it hands one state to a driver call
    /// after another, and each completion says what its own call did.
    pub(crate) fn start_over(&self) {
        *self.0.lock_ignore_poison() = Totals::default();
    }

    /// Of the items that landed, `items` originals turned out to stay ([`Stayed::Original`]).
    pub(crate) fn originals_stayed(&self, items: usize) {
        self.0.lock_ignore_poison().originals_stayed += items;
    }

    /// A folder that was merging when the operation stopped: `items` of it had landed. It was
    /// planned as the one item it is, and turned out to be these at least.
    pub(crate) fn merge_broke_off(&self, items: usize) {
        self.came_apart(items);
        self.record(ItemEnding::landed(0), items);
    }

    /// A folder planned as the one item it is counts as the `items` of it that moved, so the history
    /// names the number that the message does.
    pub(crate) fn came_apart(&self, items: usize) {
        self.plan_more(items.saturating_sub(1), 0);
    }

    /// `items` that had landed were taken back by the operation's own rollback.
    pub(crate) fn taken_back(&self, items: usize) {
        let mut totals = self.0.lock_ignore_poison();
        totals.landed = totals.landed.saturating_sub(items);
    }

    /// A move that copies first stopped, or never got to its originals: only `gone` of the items that
    /// landed have left their old place, and the rest are in both. ❗ Said before the event is made
    /// and the history written, which count what moved.
    pub(crate) fn only_went(&self, gone: usize) {
        let mut totals = self.0.lock_ignore_poison();
        totals.originals_stayed = totals.landed.saturating_sub(gone);
    }

    /// How many items a stopped move took out of their old place: what its event and its history say.
    pub(crate) fn moved(&self) -> usize {
        self.0.lock_ignore_poison().moved()
    }

    /// How many of a stopped move's files are still in their old place, the ones it left out or never
    /// got to included. `None` where that isn't known: no plan, or folders with no file in them.
    pub(crate) fn files_still_in_place(&self) -> Option<usize> {
        let totals = self.0.lock_ignore_poison();
        let (planned, _) = totals.planned?;
        Some(planned.max(totals.settled()).saturating_sub(totals.moved()))
    }

    /// How many items a copy or move didn't do, whyever: left out, or never reached before it
    /// stopped. For a move, an original that stayed counts. `None` before it knew what it had to
    /// do, and for the other kinds, whose plan isn't in the unit of what they left out.
    pub(crate) fn not_done(&self, operation_type: WriteOperationType) -> Option<u64> {
        let totals = self.0.lock_ignore_poison();
        let done = match operation_type {
            WriteOperationType::Copy => totals.landed,
            WriteOperationType::Move => totals.moved(),
            _ => return None,
        };
        let (planned, _) = totals.planned?;
        let asked = (planned + totals.left_before_plan).max(totals.settled());
        Some(asked.saturating_sub(done + totals.in_place) as u64)
    }

    /// How many items landed so far.
    pub(crate) fn landed(&self) -> usize {
        self.0.lock_ignore_poison().landed
    }

    /// The person asked for only some files, and `left_out` are the others. ❌ Not
    /// [`ItemEnding::LeftOut`], which counts an item the operation was asked to carry: these were
    /// never part of it, so they're in no count but their own, and the ones that were picked are
    /// taken off the selection.
    pub(crate) fn left_out_by_filter<K>(&self, left_out: &LeftOutByFilter<K>) {
        self.0.lock_ignore_poison().left_out_by_filter = left_out.files;
        self.sources_left_out(TopLevelSkipped {
            files: left_out.selected.len(),
            ..TopLevelSkipped::default()
        });
    }

    /// Nothing at all landed for these of the items the person picked.
    pub(crate) fn sources_left_out(&self, sources: TopLevelSkipped) {
        let mut totals = self.0.lock_ignore_poison();
        totals.top_level.files += sources.files;
        totals.top_level.folders += sources.folders;
        totals.top_level.kind_unknown += sources.kind_unknown;
        totals.top_level.folders_kept += sources.folders_kept;
    }

    /// [`Self::sources_left_out`] for one source.
    pub(crate) fn source_left_out(&self, is_folder: bool) {
        self.sources_left_out(TopLevelSkipped {
            files: usize::from(!is_folder),
            folders: usize::from(is_folder),
            ..TopLevelSkipped::default()
        });
    }

    /// A picked item had left or changed, by `why`, before the operation got to start, so it's no
    /// part of what the history says was done. `is_folder`: `None` where nobody can tell any more.
    pub(crate) fn source_never_started(&self, why: SkipReason, is_folder: Option<bool>) {
        self.record(NotLanded::because(why).ending(0), 1);
        match is_folder {
            Some(is_folder) => self.source_left_out(is_folder),
            None => self.source_of_unknown_kind_left_out(),
        }
    }

    /// [`Self::source_left_out`] for one that can't be looked at.
    pub(crate) fn source_of_unknown_kind_left_out(&self) {
        self.sources_left_out(TopLevelSkipped {
            kind_unknown: 1,
            ..TopLevelSkipped::default()
        });
    }

    /// A picked item landed nothing, and its engine counts it as ONE item however many `files` of
    /// the plan it held: nobody walked it. `bytes` is a file's; a folder's were never looked at, so they're
    /// nobody's.
    pub(crate) fn source_left_out_whole(&self, why: NotLanded, is_folder: bool, bytes: u64) {
        self.record(why.ending(if is_folder { 0 } else { bytes }), 1);
        self.source_left_out(is_folder);
    }

    /// A delete removed a folder.
    pub(crate) fn folder_removed(&self) {
        self.0.lock_ignore_poison().folders_removed += 1;
    }

    /// A move took something from a picked folder and left the folder (`TopLevelSkipped::folders_kept`).
    pub(crate) fn folder_kept(&self) {
        self.sources_left_out(TopLevelSkipped {
            folders_kept: 1,
            ..TopLevelSkipped::default()
        });
    }

    /// How many items so far stayed for a reason of their own, ❌ not a clash.
    pub(crate) fn left_for_a_reason(&self) -> usize {
        let totals = self.0.lock_ignore_poison();
        let explained = totals.left_out.iter().filter(|(why, _)| why.reason().is_some());
        explained.map(|(_, items)| items).sum()
    }

    /// How many items are gone so far, as asked: what a stopped delete or trash reports, the same
    /// number its history has.
    pub(crate) fn removed(&self) -> usize {
        self.0.lock_ignore_poison().removed
    }

    /// Something changed, or may have, that no item's ending says: an original that's still under
    /// another name, new bytes kept under one, or a call whose reply never came. No count or message
    /// hears of it (each has its own words); it only keeps the history from saying that nothing changed.
    pub(crate) fn something_unaccounted(&self) {
        self.0.lock_ignore_poison().unaccounted = true;
    }

    /// A delete of one item went out, and the operation ends with nobody knowing whether it went.
    pub(crate) fn delete_unanswered(&self) {
        self.0.lock_ignore_poison().deletes_unanswered += 1;
        self.something_unaccounted();
    }

    pub(crate) fn deletes_unanswered(&self) -> usize {
        self.0.lock_ignore_poison().deletes_unanswered
    }

    /// A rename or a create failed as `failed`, whose change may have been made all the same.
    pub(crate) fn mutation_failed(&self, failed: Option<&MutationError>) {
        if failed.is_some_and(MutationError::leaves_the_change_unknown) {
            self.something_unaccounted();
        }
    }

    /// The operation ended with `failed`, and what it says may be about something no item's ending has.
    pub(crate) fn failed_with(&self, failed: Option<&WriteOperationError>) {
        if failed.is_some_and(WriteOperationError::may_leave_a_change_untold) {
            self.something_unaccounted();
        }
    }

    pub(crate) fn has_unaccounted(&self) -> bool {
        self.0.lock_ignore_poison().unaccounted
    }

    /// How many items it changed anything for so far: landed or gone, ❌ not one that was in place
    /// already. What an undo would be about, whatever the header counts, so what
    /// [`Self::something_unaccounted`] tells counts as one more.
    pub(crate) fn took_effect(&self) -> usize {
        let totals = self.0.lock_ignore_poison();
        totals.landed + totals.removed + totals.folders_removed + usize::from(totals.unaccounted)
    }

    /// The completion event these endings make: its counts and its reasons. The engine adds only
    /// what isn't about how an item ended, by struct update.
    pub(crate) fn completion(
        &self,
        operation_id: &OperationId,
        operation_type: WriteOperationType,
    ) -> WriteCompleteEvent {
        let totals = self.0.lock_ignore_poison();
        log::info!(
            "{operation_type:?} op={operation_id} completed: landed={} (originals kept={}), in place={}, left out={:?}, out of \
             reach={}, removed={}, bytes={}",
            totals.landed,
            totals.originals_stayed,
            totals.in_place,
            totals.left_out.0,
            totals.out_of_reach,
            totals.removed,
            totals.bytes
        );
        let reasons = totals.left_out.iter().filter_map(|(why, count)| {
            let reason = why.reason()?;
            Some(SkipReasonCount { reason, count })
        });
        WriteCompleteEvent {
            skip_reasons: reasons.collect(),
            top_level_skipped: Some(totals.top_level),
            folders_removed: totals.folders_removed,
            left_out_by_filter: totals.left_out_by_filter,
            ..WriteCompleteEvent::counted(
                operation_id,
                operation_type,
                totals.settled(),
                totals.skipped(),
                totals.bytes,
            )
        }
    }

    /// The history's header. A finished operation counts what it did, the number its message says, ❌
    /// never what it left out: `items_skipped` says that beside it. One that stopped says how many it
    /// carried out of its plan, ❌ never the ones it found in place as well ("Copied 30 items, then
    /// canceled"), nor, for a move, one that landed and still stands in its old place too.
    pub(crate) fn header(&self, execution_status: ExecutionStatus) -> HeaderCounts {
        let totals = self.0.lock_ignore_poison();
        let items_skipped = totals.skipped() as u64;
        let (planned_items, planned_bytes) = totals.planned.unwrap_or((0, 0));
        let settled_any = totals.settled() + totals.folders_removed > 0;
        if execution_status == ExecutionStatus::Done && settled_any {
            let done = totals.done() as u64;
            return HeaderCounts {
                item_count: Some(done),
                items_done: done,
                items_skipped,
                bytes_total: match done {
                    0 => 0,
                    _ if totals.is_removal => totals.bytes,
                    _ => planned_bytes,
                },
            };
        }
        let done = totals.moved() + totals.removed;
        if planned_items == 0 {
            return HeaderCounts {
                item_count: None,
                items_done: done as u64,
                items_skipped,
                bytes_total: 0,
            };
        }
        HeaderCounts {
            item_count: Some(planned_items as u64),
            items_done: done.min(planned_items) as u64,
            items_skipped,
            bytes_total: planned_bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COPY: WriteOperationType = WriteOperationType::Copy;

    fn landed(bytes: u64) -> ItemEnding {
        ItemEnding::Landed {
            bytes,
            stayed: Stayed::Nothing,
        }
    }

    #[test]
    fn a_completion_counts_every_ending_and_names_each_reason_but_already_there() {
        let endings = Endings::default();
        endings.record(landed(10), 1);
        endings.record(NotLanded::because(SkipReason::NameRefused).ending(5), 2);
        endings.record(NotLanded::ALREADY_THERE.ending(3), 1);
        endings.record(NotLanded::because(SkipReason::LinkLoop).ending(0), 1);
        endings.record(NotLanded::because(SkipReason::NameRefused).ending(1), 1);
        endings.record(NotLanded::OutOfReach.ending(0), 1);
        endings.record(ItemEnding::Removed { bytes: 1 }, 1);
        endings.record(NotLanded::because(SkipReason::Locked).ending(0), 0);
        endings.source_left_out(true);

        let event = endings.completion(&OperationId::from_wire("op"), COPY);

        assert_eq!((event.files_processed, event.files_skipped), (8, 6));
        assert_eq!(event.bytes_processed, 20);
        let count = |reason, count| SkipReasonCount { reason, count };
        assert_eq!(
            event.skip_reasons,
            [count(SkipReason::NameRefused, 3), count(SkipReason::LinkLoop, 1)]
        );
        let top = event.top_level_skipped.expect("a tally");
        assert_eq!((top.files, top.folders), (0, 1));
    }

    #[test]
    fn a_reason_said_in_the_operations_own_words_is_a_skip_no_reason_lists() {
        let endings = Endings::default();
        let mut left_out = LeftOutCounts::default();
        left_out.add(LeftOut::InOwnWords(OwnReason::Tag(TagSkip::TagGone)), 2);
        left_out.add(LeftOut::Because(SkipReason::NameRefused), 1);
        left_out.add(LeftOut::Because(SkipReason::NameRefused), 1);
        endings.record_left_out(&left_out);

        let event = endings.completion(&OperationId::from_wire("op"), COPY);
        assert_eq!((event.files_processed, event.files_skipped), (4, 4));
        assert_eq!(event.skip_reasons.len(), 1);
        assert_eq!(left_out.of(LeftOut::Because(SkipReason::NameRefused)), 2);

        endings.start_over();
        assert_eq!(
            endings.completion(&OperationId::from_wire("op"), COPY).files_processed,
            0
        );
    }

    #[test]
    fn a_drivers_completion_says_the_same_when_its_caller_passes_it_on() {
        let endings = Endings::default();
        endings.record(landed(10), 2);
        endings.record(NotLanded::ALREADY_THERE.ending(0), 3);
        endings.record(NotLanded::because(SkipReason::LinkLoop).ending(0), 1);
        endings.source_left_out(false);
        let said = endings.completion(&OperationId::from_wire("op"), COPY);

        let passed_on = Endings::said_by(&said);
        let again = passed_on.completion(&OperationId::from_wire("op"), WriteOperationType::Move);

        assert_eq!((again.files_processed, again.files_skipped), (6, 4));
        assert_eq!((again.skip_reasons, again.bytes_processed), (said.skip_reasons, 10));
        assert_eq!(again.top_level_skipped.map(|top| top.files), Some(1));
        assert_eq!(passed_on.header(ExecutionStatus::Canceled).items_done, 2);
    }

    #[test]
    fn a_header_counts_what_was_done_and_never_what_was_skipped() {
        let endings = Endings::default();
        endings.plan(4, 40);
        endings.record(landed(10), 2);
        endings.record(NotLanded::ALREADY_THERE.ending(20), 2);
        endings.record(NotLanded::because(SkipReason::LinkLoop).ending(0), 1);
        endings.record(ItemEnding::InPlace, 1);
        let header = |item_count, items_done| HeaderCounts {
            item_count: Some(item_count),
            items_done,
            items_skipped: 3,
            bytes_total: 40,
        };

        assert_eq!(
            endings.header(ExecutionStatus::Done),
            header(3, 3),
            "two landed and one in place, as the message says"
        );
        assert_eq!(endings.header(ExecutionStatus::Canceled), header(4, 2));
        endings.taken_back(2);
        assert_eq!(endings.header(ExecutionStatus::Canceled), header(4, 0));
    }

    /// A move that copies first: what landed and still stands in its old place hasn't moved.
    #[test]
    fn a_stopped_move_counts_only_what_left_its_old_place() {
        let endings = Endings::default();
        endings.plan(300, 3_000);
        endings.record(landed(3_000), 300);
        assert_eq!((endings.moved(), endings.files_still_in_place()), (300, Some(0)));

        endings.only_went(30);
        let header = endings.header(ExecutionStatus::Canceled);
        assert_eq!((header.item_count, header.items_done), (Some(300), 30));
        assert_eq!((endings.moved(), endings.files_still_in_place()), (30, Some(270)));
        assert_eq!(endings.took_effect(), 300, "the copies are there all the same");

        endings.only_went(0);
        assert_eq!(endings.header(ExecutionStatus::Failed).items_done, 0);
    }

    #[test]
    fn a_source_left_out_whole_is_one_skipped_item() {
        let endings = Endings::default();
        endings.plan_more(3, 30);
        endings.plan_more(2, 20);
        endings.source_left_out_whole(NotLanded::because(SkipReason::Locked), true, 30);
        endings.source_left_out_whole(NotLanded::ALREADY_THERE, false, 10);
        endings.record(landed(10), 1);

        let event = endings.completion(&OperationId::from_wire("op"), COPY);
        assert_eq!((event.files_processed, event.files_skipped), (3, 2));
        assert_eq!(event.bytes_processed, 20, "none of the folder's");
        let top = event.top_level_skipped.expect("a tally");
        assert_eq!((top.files, top.folders), (1, 1));
        let done = endings.header(ExecutionStatus::Done);
        assert_eq!((done.item_count, done.items_done, done.bytes_total), (Some(1), 1, 50));
        assert_eq!(endings.header(ExecutionStatus::Canceled).items_done, 1);
    }

    /// The history says that such an operation changed nothing, ❌ not beside "Copied 2 items".
    #[test]
    fn a_finished_operation_that_changed_nothing_counts_nothing_in_its_header() {
        let endings = Endings::default();
        endings.plan(2, 20);
        endings.record(NotLanded::ALREADY_THERE.ending(20), 2);

        let header = endings.header(ExecutionStatus::Done);
        assert_eq!(
            (header.item_count, header.items_done, header.bytes_total),
            (Some(0), 0, 0)
        );
        assert_eq!(header.items_skipped, 2, "and says what stayed");

        endings.record(ItemEnding::InPlace, 1);
        assert_eq!(
            endings.header(ExecutionStatus::Done),
            header,
            "one was where it was asked to be, and nothing changed there either"
        );
        endings.record(landed(10), 1);
        assert_eq!(
            endings.header(ExecutionStatus::Done).items_done,
            2,
            "one did change, beside the one in place"
        );
    }

    #[test]
    fn a_stop_before_the_plan_leaves_the_planned_count_alone() {
        let header = Endings::default().header(ExecutionStatus::Canceled);
        assert_eq!((header.item_count, header.items_done, header.bytes_total), (None, 0, 0));
    }

    #[test]
    fn an_original_that_stayed_is_counted_either_way() {
        let endings = Endings::default();
        let kept = ItemEnding::Landed {
            bytes: 1,
            stayed: Stayed::Original,
        };
        endings.record(kept, 2);
        endings.originals_stayed(1);
        let totals = endings.0.lock_ignore_poison();
        assert_eq!((totals.landed, totals.originals_stayed), (2, 3));
    }
}
