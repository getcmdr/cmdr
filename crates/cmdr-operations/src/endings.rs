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
//! `DETAILS.md` § "One ending per item" says how an engine changes over, and which are left.

use std::sync::Mutex;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::{ExecutionStatus, SkipReason};

use super::types::{
    AttributeSkip, SkipReasonCount, TopLevelSkipped, Unpackable, WriteCompleteEvent, WriteOperationType,
};

/// How items ended. `bytes` is all the items' together, as the operation's own total counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ItemEnding {
    /// At its destination: brought there, or there already because that's where it lives.
    Landed { bytes: u64, stayed: Stayed },
    /// Left where it was, for a reason.
    LeftOut { why: LeftOut, bytes: u64 },
    /// No path on this computer reaches it, or its name's place (`out_of_reach.rs`).
    OutOfReach { bytes: u64 },
    /// Gone, as asked.
    #[allow(dead_code, reason = "a delete's ending, for when those engines report here")]
    Removed { bytes: u64 },
}

/// What an item that landed left in its old place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stayed {
    /// Nothing the operation meant to take: a copy's original was never to go.
    Nothing,
    /// A move's original, kept because it changed or holds more than what landed.
    #[allow(
        dead_code,
        reason = "for an engine that settles each original as it goes; the local move settles its originals after the \
                  landing (`Endings::originals_stayed`)"
    )]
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

    /// `items` counted as [`LeftOut::AlreadyThere`] were left out for `why`: the caller knows more
    /// than the engine that skipped them. More than are there are added.
    pub(crate) fn explain(&mut self, why: LeftOut, items: usize) {
        if let Some((_, unexplained)) = self.0.iter_mut().find(|(known, _)| *known == LeftOut::AlreadyThere) {
            *unexplained = unexplained.saturating_sub(items);
        }
        self.0.retain(|(_, items)| *items > 0);
        self.add(why, items);
    }

    pub(crate) fn of(&self, why: LeftOut) -> usize {
        self.iter()
            .find(|(known, _)| *known == why)
            .map_or(0, |(_, items)| items)
    }

    /// What these hold beyond `before`, an earlier reading of the same counts.
    fn since(&self, before: &Self) -> Self {
        let mut more = Self::default();
        for (why, items) in self.iter() {
            more.add(why, items - before.of(why));
        }
        more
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
    pub(crate) bytes_total: u64,
}

// DEFAULT-OK: an operation that has settled no item yet.
#[derive(Debug, Clone, Default)]
struct Totals {
    /// Items and bytes, once the operation knows them.
    planned: Option<(usize, u64)>,
    landed: usize,
    removed: usize,
    out_of_reach: usize,
    originals_stayed: usize,
    bytes: u64,
    left_out: LeftOutCounts,
    top_level: TopLevelSkipped,
    /// Planned items beyond the one that each source left out whole counts as.
    inside_whole: usize,
}

impl Totals {
    /// What these hold beyond `before`, an earlier reading of the same record.
    fn since(&self, before: &Self) -> Self {
        Self {
            planned: self.planned,
            landed: self.landed.saturating_sub(before.landed),
            removed: self.removed - before.removed,
            out_of_reach: self.out_of_reach - before.out_of_reach,
            originals_stayed: self.originals_stayed - before.originals_stayed,
            bytes: self.bytes - before.bytes,
            left_out: self.left_out.since(&before.left_out),
            top_level: TopLevelSkipped {
                files: self.top_level.files - before.top_level.files,
                folders: self.top_level.folders - before.top_level.folders,
            },
            inside_whole: self.inside_whole - before.inside_whole,
        }
    }

    /// What didn't land, whyever: `files_skipped`.
    fn skipped(&self) -> usize {
        self.left_out.total() + self.out_of_reach
    }

    /// Every item the operation settled: `files_processed`.
    fn settled(&self) -> usize {
        self.landed + self.removed + self.skipped()
    }
}

/// What a record held when one of several runs on it began ([`Endings::so_far`]).
pub(crate) struct SoFar(Totals);

/// One operation's record (`WriteOperationState::endings`).
// DEFAULT-OK: an operation that has settled no item yet.
#[derive(Debug, Default)]
pub(crate) struct Endings(Mutex<Totals>);

impl Endings {
    /// What a driver this operation ran as one of its steps says it did.
    pub(crate) fn said_by(completion: &WriteCompleteEvent) -> Self {
        let this = Self::default();
        let out_of_reach = completion.out_of_reach.as_ref().map_or(0, |items| items.skipped_files);
        let landed = ItemEnding::Landed {
            bytes: completion.bytes_processed,
            stayed: Stayed::Nothing,
        };
        this.plan(completion.files_processed, completion.bytes_processed);
        this.record(
            landed,
            completion.files_processed.saturating_sub(completion.files_skipped),
        );
        this.record_left_out(&LeftOutCounts::said_by(completion, out_of_reach));
        this.record(ItemEnding::OutOfReach { bytes: 0 }, out_of_reach);
        this.sources_left_out(completion.top_level_skipped.unwrap_or_default());
        this
    }

    /// The operation knows what it's asked to carry: `items` in the unit its endings count, and
    /// their `bytes`.
    pub(crate) fn plan(&self, items: usize, bytes: u64) {
        self.0.lock_ignore_poison().planned = Some((items, bytes));
    }

    /// [`Self::plan`] for one of several runs on the same record, or for one that adds to what is
    /// planned already.
    pub(crate) fn plan_more(&self, items: usize, bytes: u64) {
        let mut totals = self.0.lock_ignore_poison();
        let (known_items, known_bytes) = totals.planned.unwrap_or((0, 0));
        totals.planned = Some((known_items + items, known_bytes + bytes));
    }

    /// The record as it stands, for a run that reports only what it adds
    /// ([`Self::completion_since`]).
    pub(crate) fn so_far(&self) -> SoFar {
        SoFar(self.0.lock_ignore_poison().clone())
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

    /// `items` that had landed were taken back by the operation's own rollback.
    pub(crate) fn taken_back(&self, items: usize) {
        let mut totals = self.0.lock_ignore_poison();
        totals.landed = totals.landed.saturating_sub(items);
    }

    /// How many items landed so far.
    pub(crate) fn landed(&self) -> usize {
        self.0.lock_ignore_poison().landed
    }

    /// Nothing at all landed for these of the items the person picked.
    pub(crate) fn sources_left_out(&self, sources: TopLevelSkipped) {
        let mut totals = self.0.lock_ignore_poison();
        totals.top_level.files += sources.files;
        totals.top_level.folders += sources.folders;
    }

    /// [`Self::sources_left_out`] for one source.
    pub(crate) fn source_left_out(&self, is_folder: bool) {
        self.sources_left_out(TopLevelSkipped {
            files: usize::from(!is_folder),
            folders: usize::from(is_folder),
        });
    }

    /// A picked item landed nothing, and its engine counts it as ONE item however many `files` of
    /// the plan it held: nobody walked it. The history's header still counts them all. `bytes` is a
    /// file's; a folder's were never looked at, so they're nobody's.
    pub(crate) fn source_left_out_whole(&self, why: NotLanded, is_folder: bool, files: usize, bytes: u64) {
        self.record(why.ending(if is_folder { 0 } else { bytes }), 1);
        self.source_left_out(is_folder);
        self.0.lock_ignore_poison().inside_whole += files.saturating_sub(1);
    }

    /// How many items the operation settled, landed or not: what a stopped move reports.
    pub(crate) fn settled(&self) -> usize {
        self.0.lock_ignore_poison().settled()
    }

    /// How many items the operation settled since `before`, for a copy that shares the record.
    pub(crate) fn settled_since(&self, before: &SoFar) -> usize {
        self.0.lock_ignore_poison().since(&before.0).settled()
    }

    /// The completion event these endings make: its counts and its reasons. The engine adds only
    /// what isn't about how an item ended, by struct update.
    pub(crate) fn completion(&self, operation_id: &str, operation_type: WriteOperationType) -> WriteCompleteEvent {
        let nothing = SoFar(Totals::default());
        self.completion_since(&nothing, operation_id, operation_type)
    }

    /// [`Self::completion`] for what was added since `before`: a synchronize run hands one record to
    /// copy after copy, and each says only what it did itself.
    pub(crate) fn completion_since(
        &self,
        before: &SoFar,
        operation_id: &str,
        operation_type: WriteOperationType,
    ) -> WriteCompleteEvent {
        let totals = self.0.lock_ignore_poison().since(&before.0);
        log::info!(
            "{operation_type:?} op={operation_id} completed: landed={} (originals kept={}), left out={:?}, out of \
             reach={}, removed={}, bytes={}",
            totals.landed,
            totals.originals_stayed,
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
            ..WriteCompleteEvent::counted(
                operation_id,
                operation_type,
                totals.settled(),
                totals.skipped(),
                totals.bytes,
            )
        }
    }

    /// The history's header. A finished operation settled every item it planned; one that stopped
    /// says how many it carried out, ❌ never the ones it left out as well ("Copied 30 items, then
    /// canceled").
    pub(crate) fn header(&self, execution_status: ExecutionStatus) -> HeaderCounts {
        let totals = self.0.lock_ignore_poison();
        let done = match execution_status {
            ExecutionStatus::Done => totals.settled() + totals.inside_whole,
            _ => totals.landed + totals.removed,
        };
        match totals.planned {
            Some((items, bytes)) if items > 0 => HeaderCounts {
                item_count: Some(items as u64),
                // What a scan left out was never planned, and still settled.
                items_done: done.min(items) as u64,
                bytes_total: bytes,
            },
            _ => HeaderCounts {
                item_count: None,
                items_done: done as u64,
                bytes_total: 0,
            },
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

        let event = endings.completion("op", COPY);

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

        let event = endings.completion("op", COPY);
        assert_eq!((event.files_processed, event.files_skipped), (4, 4));
        assert_eq!(event.skip_reasons.len(), 1);
        assert_eq!(left_out.of(LeftOut::Because(SkipReason::NameRefused)), 2);

        endings.start_over();
        assert_eq!(endings.completion("op", COPY).files_processed, 0);
    }

    #[test]
    fn a_drivers_completion_says_the_same_when_its_caller_passes_it_on() {
        let endings = Endings::default();
        endings.record(landed(10), 2);
        endings.record(NotLanded::ALREADY_THERE.ending(0), 3);
        endings.record(NotLanded::because(SkipReason::LinkLoop).ending(0), 1);
        endings.source_left_out(false);
        let said = endings.completion("op", COPY);

        let passed_on = Endings::said_by(&said);
        let again = passed_on.completion("op", WriteOperationType::Move);

        assert_eq!((again.files_processed, again.files_skipped), (6, 4));
        assert_eq!((again.skip_reasons, again.bytes_processed), (said.skip_reasons, 10));
        assert_eq!(again.top_level_skipped.map(|top| top.files), Some(1));
        assert_eq!(passed_on.header(ExecutionStatus::Canceled).items_done, 2);
    }

    #[test]
    fn a_header_counts_what_was_settled_when_done_and_what_landed_when_stopped() {
        let endings = Endings::default();
        endings.plan(4, 40);
        endings.record(landed(10), 2);
        endings.record(NotLanded::ALREADY_THERE.ending(20), 2);
        endings.record(NotLanded::because(SkipReason::LinkLoop).ending(0), 1);
        let header = |items_done| HeaderCounts {
            item_count: Some(4),
            items_done,
            bytes_total: 40,
        };

        assert_eq!(endings.header(ExecutionStatus::Done), header(4), "capped at the plan");
        assert_eq!(endings.header(ExecutionStatus::Canceled), header(2));
        endings.taken_back(2);
        assert_eq!(endings.header(ExecutionStatus::Canceled), header(0));
    }

    #[test]
    fn a_source_left_out_whole_is_one_item_and_every_file_of_it_in_the_header() {
        let endings = Endings::default();
        endings.plan_more(3, 30);
        endings.plan_more(2, 20);
        endings.source_left_out_whole(NotLanded::because(SkipReason::Locked), true, 3, 30);
        endings.source_left_out_whole(NotLanded::ALREADY_THERE, false, 1, 10);
        endings.record(landed(10), 1);

        let event = endings.completion("op", COPY);
        assert_eq!((event.files_processed, event.files_skipped), (3, 2));
        assert_eq!(event.bytes_processed, 20, "none of the folder's");
        let top = event.top_level_skipped.expect("a tally");
        assert_eq!((top.files, top.folders), (1, 1));
        let done = endings.header(ExecutionStatus::Done);
        assert_eq!((done.item_count, done.items_done, done.bytes_total), (Some(5), 5, 50));
        assert_eq!(endings.header(ExecutionStatus::Canceled).items_done, 1);
    }

    #[test]
    fn a_later_run_on_one_record_reports_only_what_it_added() {
        let endings = Endings::default();
        endings.record(landed(10), 1);
        endings.record(NotLanded::because(SkipReason::NameRefused).ending(5), 2);
        let before = endings.so_far();
        endings.record(NotLanded::because(SkipReason::NameRefused).ending(5), 1);
        endings.record(NotLanded::because(SkipReason::LinkLoop).ending(0), 1);
        endings.record(landed(7), 1);

        let event = endings.completion_since(&before, "op", COPY);
        assert_eq!((event.files_processed, event.files_skipped), (3, 2));
        assert_eq!((event.bytes_processed, endings.settled_since(&before)), (12, 3));
        let counts: Vec<_> = event.skip_reasons.iter().map(|c| (c.reason, c.count)).collect();
        assert_eq!(counts, [(SkipReason::NameRefused, 1), (SkipReason::LinkLoop, 1)]);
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
