//! The committed programs: each replays on the real disk on every land, one
//! test apiece, and must end the way it's listed to. A mutant record names
//! the seed that catches it (`seeds.mutants.json`), so ❌ never rename one
//! without its record. Adding one: `DETAILS.md` § "Seeds".

use super::super::program::Layout;
use super::super::scripted_volume::Side::{self, A, B};
use super::hunt_tests::kind_of;
use super::program::StepKind::{Copy, Move, Touch, Undo};
use super::program::{Cancel, Fault, Program, Step, StepKind, World};
use super::run::{StepRecord, run_program};
use super::world::links_keep_their_text;
use crate::types::ConflictResolution::{
    self as Policy, Overwrite, OverwriteOlder, OverwriteSmaller, Rename, Skip, Stop,
};

/// A program over a tree of eight files a side.
fn on(layout: Layout, seed: u16, links: bool, steps: Vec<Step>) -> Program {
    Program {
        world: World {
            layout,
            files: 8,
            links,
            carries_on: false,
            seed,
        },
        steps,
    }
}

/// Both sides hold `a/notes.txt`, `album/{one,two}.bin`, `album/inner/deep.bin`, `docs/x.txt`,
/// `inbox/`, `notes.txt`, `x (1).txt`, and `x.txt`, so everything clashes.
fn twins(steps: Vec<Step>) -> Program {
    on(Layout::Mirrored, 3, false, steps)
}

/// As [`twins`], but `/right/a` is a file, and `/right/album/two.bin` isn't there.
fn cousins(steps: Vec<Step>) -> Program {
    on(Layout::Deep, 3, false, steps)
}

/// `/right/shortcut` leads to `/right/x.txt`, and `/right/docs/again` to its own folder.
fn linked(steps: Vec<Step>) -> Program {
    on(Layout::Mirrored, 2, true, steps)
}

/// `/right/x.txt` is a link that leads nowhere, which the harness puts on another disk
/// (`run.rs`): a move of it stages a copy, then removes the sources.
fn led_nowhere(steps: Vec<Step>) -> Program {
    on(Layout::Deep, 4, true, steps)
}

// Entries of `twins`, and of the left side of `cousins`.
const A_FOLDER: u8 = 0;
const ALBUM: u8 = 2;
const EMPTY: u8 = 8;
const NOTES: u8 = 9;
const X: u8 = 11;
// Folders of every tree above.
const ROOT: u8 = 0;
const INBOX: u8 = 5;

/// A transfer of the entry `first`, and those after it that `more` picks (bit 0 is `first` + 1).
fn transfer(kind: StepKind, (from, first, more): (Side, u8, u8), (into, to): (Side, u8), policy: Policy) -> Step {
    Step {
        kind,
        from,
        into,
        first,
        sources: more << 1 | 1,
        to,
        policy,
        answer: Overwrite,
        apply_to_all: true,
        cancel: Cancel::Never,
        fault: Fault::Never,
    }
}

fn undo(which: u8) -> Step {
    let step = transfer(Undo, (A, 0, 0), (A, ROOT), Skip);
    Step { sources: which, ..step }
}

fn touch(side: Side, file: u8) -> Step {
    let step = transfer(Touch, (side, 0, 0), (A, ROOT), Skip);
    Step { sources: file, ..step }
}

fn cancelled(step: Step, cancel: Cancel) -> Step {
    Step { cancel, ..step }
}

/// A step in which something goes wrong for some of its items.
fn with_fault(step: Step, fault: Fault) -> Step {
    Step { fault, ..step }
}

/// `program` with an engine that carries on past an item that fails.
fn carrying_on(mut program: Program) -> Program {
    program.world.carries_on = true;
    program
}

/// How a step ended, and how many files it listed as failed, when it did any.
fn end_of(record: &StepRecord) -> String {
    let end = kind_of(&record.outcome);
    match (record.listed, record.not_sure) {
        (0, 0) => end.to_owned(),
        (files, 0) => format!("{end} but for {files}"),
        (0, items) => format!("{end}, not sure of {items}"),
        (files, items) => format!("{end} but for {files}, not sure of {items}"),
    }
}

/// Runs `program` and holds each step to its listed end; a cancel it draws must fire.
fn replay(program: &Program, ends: &[&str]) {
    if program.world.links && !links_keep_their_text() {
        return; // Its picks count on links the tree doesn't hold there.
    }
    let ran = run_program(program);
    let came: Vec<String> = ran.steps.iter().map(end_of).collect();
    let resolved: Vec<&str> = ran.steps.iter().map(|step| step.resolved.as_str()).collect();
    assert_eq!(came, ends, "{program:?}{resolved:#?}");
    for (at, (step, record)) in program.steps.iter().zip(&ran.steps).enumerate() {
        let draws = step.cancel != Cancel::Never;
        assert_eq!(
            record.cancelled, draws,
            "step {at}'s cancel went dead: {program:?}{resolved:#?}"
        );
        let faulted = step.fault != Fault::Never;
        assert_eq!(
            record.faulted, faulted,
            "step {at}'s fault went dead: {program:?}{resolved:#?}"
        );
    }
}

/// One `#[test]` per seed: its name, its program, and how each step ends.
macro_rules! seeds {
    ($($name:ident: $program:expr => [$($end:literal),+];)+) => {
        $(
            #[test]
            fn $name() {
                replay(&$program, &[$($end),+]);
            }
        )+
    };
}

seeds! {
    a_copy_merges_folders_and_skips_what_is_there:
        twins(vec![transfer(Copy, (A, ALBUM, 0b1000), (B, ROOT), Skip)]) => ["completed"];
    a_copy_overwrites_files_in_a_merged_folder:
        twins(vec![transfer(Copy, (A, ALBUM, 0b1000), (B, ROOT), Overwrite)]) => ["completed"];
    a_copy_keeps_both_past_a_number_that_is_taken:
        twins(vec![transfer(Copy, (A, NOTES, 0b11), (B, ROOT), Rename)]) => ["completed"];
    a_copy_keeps_both_past_a_number_somebody_else_has:
        twins(vec![transfer(Copy, (A, X, 0), (B, ROOT), Rename)]) => ["completed"];
    a_copy_overwrites_only_smaller_files:
        twins(vec![transfer(Copy, (A, NOTES, 0b11), (B, ROOT), OverwriteSmaller)]) => ["completed"];
    a_copy_overwrites_only_older_files:
        twins(vec![transfer(Copy, (A, ALBUM, 0b1000), (B, ROOT), OverwriteOlder)]) => ["completed"];
    a_copied_folder_replaces_a_file_once_asked:
        cousins(vec![transfer(Copy, (A, A_FOLDER, 0), (B, ROOT), Stop)]) => ["completed"];
    a_copied_file_replaces_a_folder_once_asked:
        cousins(vec![transfer(Copy, (B, 0, 0), (A, ROOT), Stop)]) => ["completed"];
    a_moved_file_replaces_a_folder_once_asked:
        cousins(vec![transfer(Move, (B, 0, 0), (A, ROOT), Stop)]) => ["completed"];
    a_move_merges_folders_and_leaves_what_it_skips:
        cousins(vec![transfer(Move, (A, ALBUM, 0b1000), (B, ROOT), Skip)]) => ["completed"];
    a_move_overwrites_files_in_a_merged_folder:
        twins(vec![transfer(Move, (A, ALBUM, 0b1000), (B, ROOT), Overwrite)]) => ["completed"];
    a_copy_beside_itself_duplicates_and_undoes:
        twins(vec![transfer(Copy, (A, ALBUM, 0), (A, ROOT), Skip), undo(0)]) => ["completed", "undone"];
    links_are_copied_and_moved_as_links:
        linked(vec![
            transfer(Copy, (B, 10, 0), (A, ROOT), Skip),
            transfer(Move, (B, 4, 0b100000), (A, INBOX), Skip),
        ]) => ["completed", "completed"];
    a_staged_move_leaves_what_it_skips:
        led_nowhere(vec![transfer(Move, (B, 11, 0b1), (A, ROOT), Skip)]) => ["completed"];
    a_copy_cancelled_midway_keeps_what_landed_and_undoes:
        twins(vec![
            cancelled(transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip), Cancel::Keep(20)),
            undo(0),
        ]) => ["cancelled", "undone"];
    // A move, whose cancel never falls between a name's reservation and its landing: a copy's
    // can, at a moment each OS counts to in its own way
    // (`type_mismatch_rename_tests::a_copy_that_fails_leaves_no_held_name_behind`).
    a_move_cancelled_while_keeping_both_loses_neither:
        twins(vec![cancelled(transfer(Move, (A, NOTES, 0b11), (B, ROOT), Rename), Cancel::Keep(9))]) => ["cancelled"];
    a_copy_rolled_back_midway_takes_everything_away:
        twins(vec![cancelled(transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip), Cancel::RollBack(20))])
            => ["cancelled"];
    a_folder_over_a_file_rolled_back_brings_the_file_home:
        cousins(vec![cancelled(transfer(Copy, (A, A_FOLDER, 0b10), (B, ROOT), Stop), Cancel::RollBack(20))])
            => ["cancelled"];
    a_merging_move_rolled_back_midway_puts_everything_home:
        cousins(vec![cancelled(transfer(Move, (A, ALBUM, 0b1000), (B, ROOT), Rename), Cancel::RollBack(5))])
            => ["cancelled"];
    a_move_cancelled_at_its_question_stops_there:
        twins(vec![cancelled(transfer(Move, (A, NOTES, 0b11), (B, ROOT), Stop), Cancel::Keep(8))]) => ["cancelled"];
    a_copy_undone_right_away_leaves_nothing:
        twins(vec![transfer(Copy, (A, ALBUM, 0b1000000), (B, INBOX), Skip), undo(0)]) => ["completed", "undone"];
    a_move_undone_right_away_puts_everything_home:
        twins(vec![transfer(Move, (A, ALBUM, 0b1000000), (B, ROOT + 1), Rename), undo(0), undo(0)])
            => ["completed", "undone", "undo refused"];
    an_undo_keeps_a_copy_someone_saved_over:
        twins(vec![transfer(Copy, (A, NOTES, 0b11), (B, INBOX), Skip), touch(B, 5), undo(0)])
            => ["completed", "touched", "undone in part"];
    an_undo_keeps_a_copy_whose_original_changed:
        twins(vec![transfer(Copy, (A, NOTES, 0b11), (B, INBOX), Skip), touch(A, 5), undo(0)])
            => ["completed", "touched", "undone in part"];
    two_moves_undone_newest_last_put_back_what_they_can:
        twins(vec![
            transfer(Move, (A, NOTES, 0b1), (B, INBOX), Skip),
            transfer(Move, (B, 8, 0), (A, ROOT + 1), Skip),
            undo(0),
            undo(1),
            undo(0),
        ]) => ["completed", "completed", "undone in part", "undone", "undone"];
    a_copy_takes_an_empty_folder_along:
        twins(vec![transfer(Copy, (A, EMPTY, 0), (B, 1), Skip), undo(0)]) => ["completed", "undone"];
    a_move_takes_an_empty_folder_inside_another_along:
        twins(vec![
            transfer(Copy, (A, EMPTY, 0), (A, 2), Skip),
            transfer(Move, (A, ALBUM, 0), (B, ROOT), Skip),
        ]) => ["completed", "completed"];
    a_moved_link_and_the_file_beside_it_come_home_from_another_disk:
        led_nowhere(vec![transfer(Move, (B, 11, 0b1), (A, INBOX), Skip), undo(0)]) => ["completed", "undone"];
    a_copied_folder_kept_beside_a_file_lands_and_undoes:
        cousins(vec![transfer(Copy, (A, A_FOLDER, 0), (B, ROOT), Rename), undo(0)]) => ["completed", "undone"];
    a_moved_folder_kept_beside_a_file_lands_and_undoes:
        cousins(vec![transfer(Move, (A, A_FOLDER, 0), (B, ROOT), Rename), undo(0)]) => ["completed", "undone"];
    a_staged_move_takes_an_empty_folder_along:
        led_nowhere(vec![
            transfer(Copy, (B, EMPTY, 0), (B, 1), Skip),
            transfer(Move, (B, 13, 0b10), (A, INBOX), Skip),
        ]) => ["completed", "completed"];
    a_staged_move_cancelled_while_it_lands_keeps_every_original:
        led_nowhere(vec![cancelled(transfer(Move, (B, 11, 0b11), (A, 1), Skip), Cancel::Keep(24))]) => ["cancelled"];
    a_staged_move_stopped_while_it_removes_its_originals_keeps_the_rest:
        led_nowhere(vec![cancelled(transfer(Move, (B, 11, 0b11), (A, 1), Skip), Cancel::Keep(29))]) => ["cancelled"];
    // #2453: the count ends it, before the engine has anything of its own to say.
    a_staged_move_cancelled_while_it_counts_says_so:
        led_nowhere(vec![cancelled(transfer(Move, (B, 11, 0b1), (A, ROOT), Skip), Cancel::RollBack(0))]) => ["cancelled"];
    a_staged_move_rolled_back_midway_leaves_nothing:
        led_nowhere(vec![cancelled(transfer(Move, (B, 11, 0b11), (A, 1), Skip), Cancel::RollBack(14))]) => ["cancelled"];
    a_copy_that_overwrote_rolls_the_new_file_back:
        twins(vec![cancelled(transfer(Copy, (A, NOTES, 0b11), (B, ROOT), Overwrite), Cancel::RollBack(14))])
            => ["cancelled"];
    a_move_that_overwrote_rolls_the_new_file_back:
        twins(vec![cancelled(transfer(Move, (A, NOTES, 0b11), (B, ROOT), Overwrite), Cancel::RollBack(6))])
            => ["cancelled"];
    a_merge_of_empty_folders_rolled_back_brings_the_folder_home:
        twins(vec![cancelled(transfer(Move, (A, EMPTY, 0b1), (B, ROOT), Rename), Cancel::RollBack(3))])
            => ["cancelled"];
    a_file_never_replaces_a_folder_by_its_size:
        cousins(vec![Step { answer: OverwriteSmaller, ..transfer(Copy, (B, 0, 0), (A, ROOT), Stop) }]) => ["completed"];
    // As the hunt found it: the copy was an empty folder, and the link was skipped.
    a_link_to_a_folder_copied_beside_itself_is_a_link:
        Program::from_hex("20438d1800100000") => ["completed"];
    a_big_file_arrives_whole:
        on(Layout::Mirrored, 18, false, vec![transfer(Copy, (A, 8, 0b1), (B, INBOX), Skip)]) => ["completed"];
    a_copy_stopped_inside_a_big_file_leaves_no_part_of_it:
        on(Layout::Mirrored, 18, false, vec![
            cancelled(transfer(Copy, (A, 8, 0b1), (B, INBOX), Skip), Cancel::Keep(7)),
        ]) => ["cancelled"];
    an_undo_takes_what_was_added_to_a_moved_folder_home_with_it:
        twins(vec![
            transfer(Move, (A, ALBUM, 0), (B, INBOX), Skip),
            transfer(Copy, (A, 0, 0), (B, INBOX + 1), Skip),
            undo(0),
        ]) => ["completed", "completed", "undone"];
    a_picked_file_a_merge_kept_in_place_still_moves_on:
        twins(vec![
            transfer(Copy, (B, ALBUM, 0), (A, 2), Skip),
            transfer(Move, (A, 3, 0b10), (A, ROOT), Skip),
        ]) => ["completed", "completed"];
    // #2454: `/left/album` holds another `album`, whose files would land on the picked ones.
    a_copy_leaves_out_what_would_replace_another_picked_file:
        twins(vec![
            transfer(Copy, (B, ALBUM, 0), (A, 2), Skip),
            transfer(Copy, (A, 3, 0b10), (A, ROOT), Overwrite),
        ]) => ["completed", "completed"];
    a_move_leaves_out_what_would_replace_another_picked_file:
        twins(vec![
            transfer(Copy, (B, ALBUM, 0), (A, 2), Skip),
            transfer(Move, (A, 3, 0b10), (A, ROOT), Overwrite),
        ]) => ["completed", "completed"];
    // As the hunt shrunk it: "Overwrite all smaller", answered at a question nobody gets asked.
    a_copy_asks_nothing_where_another_picked_file_waits:
        Program::from_hex("032dbe10601f020019021532001818000b00") => ["completed", "completed", "completed"];
    a_copy_stops_at_a_name_somebody_took:
        twins(vec![with_fault(transfer(Copy, (A, NOTES, 0b11), (B, INBOX), Skip), Fault::NameTaken(0))]) => ["failed"];
    a_copy_goes_on_past_a_name_somebody_took_and_undoes:
        carrying_on(twins(vec![
            with_fault(transfer(Copy, (A, NOTES, 0b11), (B, INBOX), Skip), Fault::NameTaken(0)),
            undo(0),
        ])) => ["completed but for 1", "undone"];
    a_copy_goes_on_past_what_the_disk_refuses_and_undoes:
        carrying_on(twins(vec![
            with_fault(transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip), Fault::Refused(0)),
            undo(0),
        ])) => ["completed but for 2", "undone"];
    a_move_goes_on_past_what_the_disk_refuses_and_undoes:
        carrying_on(twins(vec![
            with_fault(transfer(Move, (A, NOTES, 0b11), (B, INBOX), Skip), Fault::Refused(0)),
            undo(0),
        ])) => ["completed but for 1", "undone"];
    a_merging_move_goes_on_past_what_the_disk_refuses:
        carrying_on(twins(vec![
            with_fault(transfer(Move, (A, ALBUM, 0b1000), (B, ROOT), Overwrite), Fault::Refused(0)),
        ])) => ["completed but for 1"];
    a_staged_move_goes_on_past_what_it_cannot_copy_and_undoes:
        carrying_on(led_nowhere(vec![
            with_fault(transfer(Move, (B, 11, 0b11), (A, 1), Skip), Fault::Refused(0)),
            undo(0),
        ])) => ["completed but for 2", "undone"];
    a_staged_move_goes_on_past_what_it_cannot_land_and_undoes:
        carrying_on(led_nowhere(vec![
            with_fault(transfer(Move, (B, 11, 0b11), (A, 1), Skip), Fault::Refused(24)),
            undo(0),
        ])) => ["completed but for 1", "undone"];
    // As the hunt found it: the one file in a folder wasn't copied, and then the folder didn't land.
    a_folder_that_fails_after_a_file_in_it_is_listed_once:
        Program::from_hex("62803e5170b07200") => ["completed but for 1"];
    a_copy_goes_on_past_a_bad_spot:
        carrying_on(twins(vec![
            with_fault(transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip), Fault::BadSpot(0)),
            undo(0),
        ])) => ["completed but for 1", "undone"];
    a_copy_stops_at_a_bad_spot:
        twins(vec![with_fault(transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip), Fault::BadSpot(0))]) => ["failed"];
    a_copy_off_a_dying_drive_stops:
        carrying_on(twins(vec![
            with_fault(transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip), Fault::DyingDrive(0)),
        ])) => ["failed but for 2"];
    a_copy_goes_on_past_a_folder_that_wont_open:
        carrying_on(twins(vec![
            with_fault(transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip), Fault::ClosedFolder(2)),
            undo(0),
        ])) => ["completed but for 1", "undone"];
    a_copy_stops_at_a_folder_that_wont_open:
        twins(vec![with_fault(transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip), Fault::ClosedFolder(2))])
            => ["failed"];
    a_move_whose_rename_went_unanswered_names_the_file:
        carrying_on(twins(vec![
            with_fault(transfer(Move, (A, NOTES, 0b11), (B, INBOX), Skip), Fault::LostDone(0)),
        ])) => ["failed, not sure of 1"];
    a_staged_move_whose_landing_went_unanswered_keeps_every_original:
        carrying_on(led_nowhere(vec![
            with_fault(transfer(Move, (B, 11, 0b11), (A, 1), Skip), Fault::LostDone(24)),
        ])) => ["failed, not sure of 1"];
    // An empty one, which nothing but the move's own list keeps from its last sweep.
    a_staged_move_leaves_an_empty_folder_that_wont_open:
        carrying_on(led_nowhere(vec![
            with_fault(transfer(Move, (B, EMPTY, 0b1000), (A, 1), Skip), Fault::ClosedFolder(INBOX - 1)),
        ])) => ["completed but for 1"];
    a_copy_whose_landing_went_unanswered_names_the_file:
        carrying_on(twins(vec![
            with_fault(transfer(Copy, (A, NOTES, 0b11), (B, INBOX), Skip), Fault::LostUndone(0)),
        ])) => ["failed, not sure of 1"];
    an_overwrite_cannot_be_undone:
        twins(vec![transfer(Copy, (A, NOTES, 0), (B, ROOT), Overwrite), undo(0)]) => ["completed", "undo refused"];
}

/// ❗ Every seed with a working disk ends the same whether its engine would carry on past a failure or not:
/// the same moments, events, and files.
#[test]
fn the_switch_changes_nothing_where_nothing_fails() {
    for program in [rolled_back(), undone(), staged()] {
        let (off, on) = (run_program(&program), run_program(&carrying_on(program.clone())));
        assert!(!off.transcript.is_empty());
        assert_eq!(off.transcript, on.transcript, "{program:?}");
    }
}

/// A staged move that lands whole.
fn staged() -> Program {
    led_nowhere(vec![transfer(Move, (B, 11, 0b1), (A, INBOX), Skip)])
}

/// `step`'s program with a fault at every third moment of its first ones, each kind: every step is judged, and
/// some of them list a failure.
fn sweep(program: fn(Vec<Step>) -> Program, step: Step, moments: std::ops::Range<u8>) {
    let mut listed = 0;
    for k in moments.step_by(3) {
        for fault in [Fault::NameTaken(k), Fault::Refused(k)] {
            let program = carrying_on(program(vec![with_fault(step, fault), undo(0)]));
            listed += run_program(&program).steps[0].listed;
        }
    }
    assert!(listed > 2, "too little failed, the listed files: {listed}");
}

#[test]
fn a_copy_carries_on_past_a_failure_at_any_moment() {
    sweep(twins, transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip), 0..30);
}

#[test]
fn a_copy_that_overwrites_carries_on_past_a_failure_at_any_moment() {
    sweep(twins, transfer(Copy, (A, ALBUM, 0b1000), (B, ROOT), Overwrite), 0..30);
}

#[test]
fn a_merging_move_carries_on_past_a_failure_at_any_moment() {
    sweep(twins, transfer(Move, (A, ALBUM, 0b1000), (B, ROOT), Overwrite), 0..18);
}

/// ❗ In its copy phase, in its landing, and at a name somebody took.
#[test]
fn a_staged_move_carries_on_past_a_failure_at_any_moment() {
    let step = transfer(Move, (B, 11, 0b11), (A, 1), Skip);
    if links_keep_their_text() {
        sweep(led_nowhere, step, 0..27);
    }
}

/// `step`'s program with a bad spot, a dying drive, a folder that won't open, and a rename that went
/// unanswered at some of its first moments, on an engine that carries on, and at one of them on an engine
/// that stops at its first failure. Every step is judged, and only the first engine lists anything.
fn trouble(program: fn(Vec<Step>) -> Program, step: Step) {
    let mut listed = [0, 0];
    for k in [0, 5, 10, 15] {
        for fault in [
            Fault::BadSpot(k),
            Fault::DyingDrive(k),
            Fault::ClosedFolder(k / 5),
            Fault::LostUndone(k),
            Fault::LostDone(k),
        ] {
            let stops = program(vec![with_fault(step, fault)]);
            let mut run = |at: usize, program: &Program| {
                let step = &run_program(program).steps[0];
                listed[at] += step.listed + step.not_sure;
            };
            if k == 5 {
                run(0, &stops);
            }
            run(1, &carrying_on(stops));
        }
    }
    assert!(listed[0] == 0 && listed[1] > 4, "listed: {listed:?}");
}

#[test]
fn a_copy_meets_a_drives_and_a_servers_trouble_at_any_moment() {
    trouble(twins, transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip));
}

#[test]
fn a_merging_move_meets_a_drives_and_a_servers_trouble_at_any_moment() {
    trouble(twins, transfer(Move, (A, ALBUM, 0b1000), (B, ROOT), Overwrite));
}

#[test]
fn a_staged_move_meets_a_drives_and_a_servers_trouble_at_any_moment() {
    if links_keep_their_text() {
        trouble(led_nowhere, transfer(Move, (B, 11, 0b11), (A, 1), Skip));
    }
}

/// Six steps, a move rolled back last: what `judge_tests.rs` shrinks.
pub(super) fn long() -> Program {
    let copy = transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Rename);
    let cancelled_move = cancelled(
        transfer(Move, (B, NOTES, 0b11), (A, 3), Overwrite),
        Cancel::RollBack(29),
    );
    on(
        Layout::Deep,
        9,
        true,
        vec![copy, undo(3), copy, touch(B, 7), copy, cancelled_move],
    )
}

/// The two programs `judge_tests.rs` replays twice over.
pub(super) fn rolled_back() -> Program {
    let copy = transfer(Copy, (A, ALBUM, 0b1000), (B, INBOX), Skip);
    twins(vec![cancelled(copy, Cancel::RollBack(20))])
}

pub(super) fn undone() -> Program {
    linked(vec![transfer(Move, (B, 1, 0b1000), (A, INBOX), Rename), undo(0)])
}

/// #2547, as the hunt found it: a link and a file, each left in both places. That takes macOS, where the
/// eleventh look comes after the first original went. Elsewhere it comes before, so the rollback is already whole and
/// nothing is left to undo.
#[test]
fn a_staged_move_stopped_while_it_removes_its_originals_undoes_whole() {
    let undone = if cfg!(target_os = "macos") {
        "undone"
    } else {
        "undo refused"
    };
    replay(&Program::from_hex("203982d14813010b0200100100"), &["cancelled", undone]);
}
