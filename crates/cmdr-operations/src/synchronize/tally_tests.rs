//! What a run's steps and its copy engine say together, counted once.

use cmdr_operation_log::types::ExecutionStatus;

use super::*;
use crate::types::WriteOperationType;

const DRIFT: LeftOut = LeftOut::Because(SkipReason::Drift);
const NO_CONTENT: LeftOut = LeftOut::Because(SkipReason::NoContent);

fn counts(reasons: &[(LeftOut, usize)]) -> LeftOutCounts {
    let mut counts = LeftOutCounts::default();
    for &(why, items) in reasons {
        counts.add(why, items);
    }
    counts
}

fn completed(tally: &Tally) -> (usize, usize, Vec<(SkipReason, usize)>) {
    let endings = Endings::default();
    tally.settle_into(&endings);
    let event = endings.completion("sync", WriteOperationType::Sync);
    let reasons = event.skip_reasons.iter().map(|r| (r.reason, r.count)).collect();
    (event.files_processed, event.files_skipped, reasons)
}

#[test]
fn a_file_left_out_inside_a_folder_counts_beside_the_steps_and_never_twice() {
    let mut tally = Tally::default();
    tally.note(SourceItemOutcome::Skipped, false, Some(SkipReason::Drift));
    let before = tally.before_batch();
    // A folder that landed in part, a link left out as its own step, and a folder whose two files
    // were left out for a reason each.
    tally.note(SourceItemOutcome::Done, false, None);
    tally.note(SourceItemOutcome::Skipped, false, Some(SkipReason::NoContent));
    tally.note(SourceItemOutcome::Skipped, false, None);
    let engine = LeftOutByEngine {
        reasons: counts(&[(NO_CONTENT, 3), (DRIFT, 1)]),
        unreached: 1,
    };
    tally.add_left_inside(&before, engine);

    // One landed; five the engine left out, and the one from before the batch.
    let reasons = vec![(SkipReason::Drift, 2), (SkipReason::NoContent, 3)];
    assert_eq!(completed(&tally), (7, 6, reasons));
}

#[test]
fn a_step_that_couldnt_be_done_is_no_synchronized_item() {
    let mut tally = Tally::default();
    tally.note(SourceItemOutcome::Done, true, None);
    tally.note(SourceItemOutcome::Failed, false, None);
    assert_eq!(completed(&tally), (2, 1, vec![(SkipReason::Failed, 1)]));
}

#[test]
fn what_landed_for_an_undone_replacement_was_left_out() {
    let mut copies = Tally::default();
    copies.note(SourceItemOutcome::Done, false, None);
    copies.note(SourceItemOutcome::Done, false, None);
    let mut run = Tally::default();
    run.note(SourceItemOutcome::Done, false, None);
    run.add(copies.undone(Some(SkipReason::TargetChanged)));

    assert_eq!(run.done(), 1);
    assert_eq!(completed(&run), (3, 2, vec![(SkipReason::TargetChanged, 2)]));
}

/// A part's state goes to one driver call after another, and each completion says what its own
/// call did, while the part's history counts them all.
#[test]
fn each_call_on_a_parts_state_starts_its_record_over() {
    use super::super::SyncSide;
    use super::super::parts::{PartKind, PartVolumes, Parts};

    let engine = crate::testing::TestOperations::new();
    let run = engine.new_state();
    let kind = PartKind::Copy {
        from: SyncSide::Left,
        overwrite: false,
    };
    let volumes = PartVolumes {
        left: "left",
        right: "right",
    };
    let mut parts = Parts::minted(vec![(kind, 2)]);
    let mut open = || {
        parts.open(kind, &run, &volumes, cmdr_operation_log::types::Initiator::User, || {
            None
        })
    };
    let landed = ItemEnding::Landed {
        bytes: 1,
        stayed: Stayed::Nothing,
    };
    open().endings.record(landed, 1);
    let second = open();
    assert_eq!(second.endings.landed(), 0);
    assert_eq!(second.endings.header(ExecutionStatus::Done).items_done, 0);
}
