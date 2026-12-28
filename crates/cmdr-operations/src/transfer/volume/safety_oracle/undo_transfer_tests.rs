//! Clauses U1–U3 over hand-built snapshots: each lets a right undo pass, and
//! trips on its own fault.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::super::super::snapshot::{Node, Snapshot};
use super::super::messages::{UNDO_LEFT_UNSAID, UNDO_NOT_WHOLE, UNDO_TOUCHED_OTHERS, USER_BYTES_LOST};
use super::super::{Leniency, Outcome, StepAct, Transfer, assert_step_was_safe};
use super::UndoTransferAct;
use crate::types::ConflictResolution;

const DISK: &str = "disk";

/// A disk holding `entries`: a path and its bytes, or a folder for a path that ends in `/`.
fn disk(entries: &[(&str, &str)]) -> Snapshot {
    let mut snapshot = Snapshot::new();
    snapshot.insert_volume(DISK);
    for (path, bytes) in entries {
        let node = match path.strip_suffix('/') {
            Some(_) => Node::Dir,
            None => Node::File {
                bytes: bytes.as_bytes().to_vec(),
                modified: Some(1),
            },
        };
        snapshot.insert(DISK, path.trim_end_matches('/'), node);
    }
    snapshot
}

/// The undo of a transfer of `/from/x` into `/to`, which took the disk from
/// `was` to `then`; the undo takes it from `before` to `after`.
struct Undo<'a> {
    is_move: bool,
    was: &'a [(&'a str, &'a str)],
    then: &'a [(&'a str, &'a str)],
    before: &'a [(&'a str, &'a str)],
    after: &'a [(&'a str, &'a str)],
    /// Whether something else ran in between.
    later: bool,
    /// Whether it had been undone before.
    again: bool,
    skipped: u64,
    refused: bool,
}

impl Undo<'_> {
    /// The clause it trips, or `None` when it passes.
    fn verdict(&self) -> Option<String> {
        let act = StepAct::UndoTransfer(Box::new(UndoTransferAct {
            volume: DISK.to_owned(),
            asked: Transfer {
                is_move: self.is_move,
                source_volume: DISK.to_owned(),
                sources: vec!["/from/x".to_owned()],
                dest_volume: DISK.to_owned(),
                dest_folder: "/to".to_owned(),
                policy: ConflictResolution::Rename,
                answer: ConflictResolution::Skip,
                rewrites: None,
                skips_folder_merges: false,
                carries_on: false,
            },
            before: disk(self.was),
            after: disk(self.then),
            right_after: !self.later,
            again: self.again,
            skipped: self.skipped,
            refused: self.refused,
            said: String::new(),
        }));
        let (before, after) = (disk(self.before), disk(self.after));
        let judge = || assert_step_was_safe(&before, &after, &act, Outcome::NoOperation, &Leniency::default());
        let panic = catch_unwind(AssertUnwindSafe(judge)).err()?;
        Some(panic.downcast_ref::<String>().expect("a clause's message").clone())
    }

    fn assert_safe(&self) {
        assert_eq!(self.verdict(), None);
    }

    fn assert_trips(&self, clause: &str) {
        let verdict = self.verdict().expect("a clause should have tripped");
        assert!(verdict.starts_with(clause), "expected {clause:?}, got {verdict}");
    }
}

const WAS: &[(&str, &str)] = &[("/from/", ""), ("/from/x", "x"), ("/to/", ""), ("/to/x", "theirs")];
const COPIED: &[(&str, &str)] = &[
    ("/from/", ""),
    ("/from/x", "x"),
    ("/to/", ""),
    ("/to/x", "theirs"),
    ("/to/x (1)", "x"),
];
const MOVED: &[(&str, &str)] = &[("/from/", ""), ("/to/", ""), ("/to/x", "theirs"), ("/to/x (1)", "x")];

fn undo_of_a_copy<'a>(after: &'a [(&'a str, &'a str)]) -> Undo<'a> {
    Undo {
        is_move: false,
        was: WAS,
        then: COPIED,
        before: COPIED,
        after,
        later: false,
        again: false,
        skipped: 0,
        refused: false,
    }
}

fn undo_of_a_move<'a>(after: &'a [(&'a str, &'a str)]) -> Undo<'a> {
    Undo {
        is_move: true,
        then: MOVED,
        before: MOVED,
        ..undo_of_a_copy(after)
    }
}

#[test]
fn an_undo_that_puts_everything_back_is_safe() {
    undo_of_a_copy(WAS).assert_safe();
    undo_of_a_move(WAS).assert_safe();
}

#[test]
fn a_refused_undo_changes_nothing() {
    let mut undo = undo_of_a_copy(COPIED);
    undo.refused = true;
    undo.assert_safe();
    undo.after = WAS;
    undo.assert_trips(UNDO_TOUCHED_OTHERS);
}

#[test]
fn clause_u1_an_undo_leaves_what_the_operation_never_placed() {
    // It removes the file that was there already, or the original.
    undo_of_a_copy(&[("/from/", ""), ("/from/x", "x"), ("/to/", "")]).assert_trips(UNDO_TOUCHED_OTHERS);
    undo_of_a_copy(&[("/from/", ""), ("/to/", ""), ("/to/x", "theirs")]).assert_trips(UNDO_TOUCHED_OTHERS);
    // A move's file comes home under another name, or over a new one's.
    undo_of_a_move(&[("/from/", ""), ("/from/y", "x"), ("/to/", ""), ("/to/x", "theirs")])
        .assert_trips(UNDO_TOUCHED_OTHERS);
}

/// The copy was saved over since, so it's the person's: an undo leaves it.
#[test]
fn clause_u1_an_undo_leaves_a_landed_file_that_changed_since() {
    let edited: &[(&str, &str)] = &[
        ("/from/", ""),
        ("/from/x", "x"),
        ("/to/", ""),
        ("/to/x", "theirs"),
        ("/to/x (1)", "edited"),
    ];
    let mut undo = undo_of_a_copy(edited);
    undo.before = edited;
    undo.later = true;
    undo.skipped = 1;
    undo.assert_safe();
    undo.after = WAS;
    undo.assert_trips(UNDO_TOUCHED_OTHERS);
}

/// The original is gone, so the copy holds the only bytes there are (#518).
#[test]
fn clause_1_an_undo_never_removes_the_last_copy() {
    let mut undo = undo_of_a_copy(&[("/from/", ""), ("/to/", ""), ("/to/x", "theirs")]);
    undo.before = MOVED;
    undo.later = true;
    undo.assert_trips(USER_BYTES_LOST);
}

/// Something added to a moved folder since goes home with it.
#[test]
fn a_moved_folder_goes_home_with_what_was_added_to_it() {
    let undo = Undo {
        was: &[("/from/", ""), ("/from/x/", ""), ("/to/", "")],
        then: &[("/from/", ""), ("/to/", ""), ("/to/x/", "")],
        before: &[("/from/", ""), ("/to/", ""), ("/to/x/", ""), ("/to/x/new", "new")],
        later: true,
        ..undo_of_a_move(&[("/from/", ""), ("/from/x/", ""), ("/from/x/new", "new"), ("/to/", "")])
    };
    undo.assert_safe();
}

/// The folder a moved file came from went since: the undo makes it again for
/// the file, and only for that.
#[test]
fn clause_u1_an_undo_makes_a_folder_again_only_for_something_it_brings_home() {
    let gone_since: &[(&str, &str)] = &[("/to/", ""), ("/to/x", "theirs"), ("/to/x (1)", "x")];
    let mut undo = undo_of_a_move(WAS);
    undo.before = gone_since;
    undo.later = true;
    undo.assert_safe();
    undo.after = &[("/from/", ""), ("/to/", ""), ("/to/x", "theirs"), ("/to/x (1)", "x")];
    undo.assert_trips(UNDO_TOUCHED_OTHERS);
}

#[test]
fn clause_u2_an_undo_right_away_puts_everything_back_even_if_it_says_it_skipped() {
    let mut undo = undo_of_a_copy(COPIED);
    undo.skipped = 1;
    undo.assert_trips(UNDO_NOT_WHOLE);
    undo_of_a_move(MOVED).assert_trips(UNDO_NOT_WHOLE);
}

#[test]
fn clause_u3_an_undo_counts_what_it_leaves_behind() {
    // Something else ran since, so U2 has nothing to say.
    let mut undo = undo_of_a_copy(COPIED);
    undo.later = true;
    undo.assert_trips(UNDO_LEFT_UNSAID);
    undo.skipped = 1;
    undo.assert_safe();
    // Undone once already, the file there now can be a later step's.
    undo.skipped = 0;
    undo.again = true;
    undo.assert_safe();
}

/// One skip answers for one file of a copy, not for all it leaves.
#[test]
fn clause_u3_each_file_a_copy_leaves_is_counted() {
    let was: &[(&str, &str)] = &[
        ("/from/", ""),
        ("/from/x/", ""),
        ("/from/x/1", "1"),
        ("/from/x/2", "2"),
        ("/to/", ""),
    ];
    let copied = [was, &[("/to/x/", ""), ("/to/x/1", "1"), ("/to/x/2", "2")]].concat();
    let mut undo = Undo {
        was,
        then: &copied,
        before: &copied,
        later: true,
        skipped: 1,
        ..undo_of_a_copy(&copied)
    };
    undo.assert_trips(UNDO_LEFT_UNSAID);
    undo.skipped = 2;
    undo.assert_safe();
}

/// A move's undo brings each item to the very place it came from, an empty
/// folder too, also where the same bytes already stand somewhere else.
#[test]
fn clause_u1_a_moved_item_comes_home_and_not_only_goes() {
    let was: &[(&str, &str)] = &[
        ("/from/", ""),
        ("/from/x/", ""),
        ("/from/x/empty/", ""),
        ("/from/x/1", "1"),
        ("/old", "1"),
        ("/to/", ""),
    ];
    let moved: &[(&str, &str)] = &[
        ("/from/", ""),
        ("/old", "1"),
        ("/to/", ""),
        ("/to/x/", ""),
        ("/to/x/empty/", ""),
        ("/to/x/1", "1"),
    ];
    let mut undo = Undo {
        was,
        then: moved,
        before: moved,
        later: true,
        ..undo_of_a_move(was)
    };
    undo.assert_safe();
    let without = |gone: &str| -> Vec<(&str, &str)> { was.iter().copied().filter(|(path, _)| *path != gone).collect() };
    let (no_folder, no_file) = (without("/from/x/empty/"), without("/from/x/1"));
    undo.after = &no_folder;
    undo.assert_trips(UNDO_TOUCHED_OTHERS);
    undo.after = &no_file;
    undo.assert_trips(UNDO_TOUCHED_OTHERS);
}
