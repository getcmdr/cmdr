//! Tests for `endings.rs`.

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

/// "Copied 696 of 700 files": the ones a clash left out are of the 700 too.
#[test]
fn a_partly_done_header_says_out_of_how_many() {
    let endings = Endings::default();
    endings.plan(700, 7_000);
    endings.record(landed(6_960), 696);
    endings.record(NotLanded::FAILED.ending(30), 3);
    endings.record(NotLanded::ALREADY_THERE.ending(10), 1);
    assert_eq!(
        endings.header(ExecutionStatus::PartlyDone),
        HeaderCounts {
            item_count: Some(700),
            items_done: 696,
            items_skipped: 4,
            bytes_total: 7_000,
        }
    );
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

/// ❗ The numbers a stopped job's dialog shows add up to the whole job, whatever became of each file.
#[test]
fn a_tally_adds_up_to_the_whole_job() {
    let endings = Endings::default();
    assert_eq!(endings.tally(0, 0), None, "nobody knows how many there are");
    // One that was gone before the plan, which counts none of it.
    endings.record(NotLanded::FAILED.ending(0), 1);
    endings.plan(99, 1_000);
    endings.record(landed(10), 40);
    endings.record(NotLanded::ALREADY_THERE.ending(0), 5);
    endings.record(NotLanded::because(SkipReason::NameRefused).ending(0), 2);
    endings.record(NotLanded::FAILED.ending(0), 3);
    endings.record(ItemEnding::InPlace, 1);

    let tally = endings.tally(4, 2).expect("a plan");
    assert_eq!((tally.total, tally.done, tally.in_both_places), (100, 40, 0));
    assert_eq!((tally.skipped, tally.not_transferred, tally.not_sure), (8, 4, 2));
    assert_eq!(tally.not_reached, 46);

    // A move whose originals went for 30 of them.
    endings.only_went(30);
    let tally = endings.tally(4, 2).expect("a plan");
    assert_eq!((tally.done, tally.in_both_places), (30, 10));
    let sum = tally.done + tally.in_both_places + tally.skipped + tally.not_transferred;
    assert_eq!(sum + tally.not_sure + tally.not_reached, tally.total);
}

/// More items than the plan knew of never make a number go below zero.
#[test]
fn a_tally_past_its_plan_still_adds_up() {
    let endings = Endings::default();
    endings.plan(1, 1);
    endings.record(landed(1), 3);
    let tally = endings.tally(0, 1).expect("a plan");
    assert_eq!((tally.total, tally.not_reached), (4, 0));
}
