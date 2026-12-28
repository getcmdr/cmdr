//! Where things land, place by place: each cell is damage that another copy of
//! the same bytes, or a clause that only asks "somewhere", would have covered
//! up, beside the lawful end of the same step. One disk, so a move inside it
//! brings two folders' items together.

use cmdr_operation_log::types::OperationId;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::super::super::snapshot::{Node, Snapshot};
use super::super::messages::*;
use super::super::{Leniency, Outcome, StepAct, Transfer, assert_step_was_safe};
use crate::types::{
    CancelRollback, CancelRollbackOutcome, ConflictResolution, TopLevelSkipped, WriteCancelledEvent,
    WriteCompleteEvent, WriteOperationType,
};
use ConflictResolution::{Overwrite, OverwriteSmaller, Rename, Skip, Stop};

const DISK: &str = "disk";

type Entries<'a> = &'a [(&'a str, &'a str)];

/// A disk holding `entries`: a path and its bytes, or a folder for a path that ends in `/`.
fn disk(entries: Entries<'_>) -> Snapshot {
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

/// `entries`, and `more`.
fn also<'a>(entries: Entries<'a>, more: Entries<'a>) -> Vec<(&'a str, &'a str)> {
    [entries, more].concat()
}

/// How the step ended.
#[derive(Clone, Copy)]
enum End {
    /// Finished, saying it skipped this many.
    Done(usize),
    Stopped,
    RolledBack,
}

/// One transfer into `/to`.
#[derive(Clone, Copy)]
struct Case<'a> {
    is_move: bool,
    sources: &'a [&'a str],
    to: &'a str,
    policy: ConflictResolution,
    before: Entries<'a>,
}

impl Case<'_> {
    fn verdict(&self, end: End, after: Entries<'_>) -> Option<String> {
        let act = StepAct::Transfer(Transfer {
            is_move: self.is_move,
            source_volume: DISK.to_owned(),
            sources: self.sources.iter().map(|&source| source.to_owned()).collect(),
            dest_volume: DISK.to_owned(),
            dest_folder: self.to.to_owned(),
            policy: self.policy,
            answer: OverwriteSmaller,
            rewrites: None,
            skips_folder_merges: false,
            carries_on: false,
        });
        let operation_type = if self.is_move {
            WriteOperationType::Move
        } else {
            WriteOperationType::Copy
        };
        let mut done = WriteCompleteEvent::counted(&OperationId::from_wire("op"), operation_type, 0, 0, 0);
        done.top_level_skipped = Some(TopLevelSkipped::default());
        if let End::Done(skipped) = end {
            done.files_skipped = skipped;
        }
        let mut rollback = CancelRollback::none();
        if matches!(end, End::RolledBack) {
            rollback.outcome = CancelRollbackOutcome::RolledBack;
        }
        let stopped = WriteCancelledEvent {
            operation_id: "op".to_owned(),
            operation_type,
            not_transferred: None,
            files_processed: 0,
            rollback,
        };
        let outcome = match end {
            End::Done(_) => Outcome::Complete(&done),
            End::Stopped | End::RolledBack => Outcome::Cancelled(&stopped),
        };
        let (before, after) = (disk(self.before), disk(after));
        let judge = || assert_step_was_safe(&before, &after, &act, outcome, &Leniency::default());
        let panic = catch_unwind(AssertUnwindSafe(judge)).err()?;
        Some(panic.downcast_ref::<String>().expect("a clause's message").clone())
    }

    #[track_caller]
    fn passes(&self, end: End, after: Entries<'_>) {
        assert_eq!(self.verdict(end, after), None);
    }

    #[track_caller]
    fn trips(&self, clause: &str, end: End, after: Entries<'_>) {
        let verdict = self.verdict(end, after).expect("a clause should have tripped");
        assert!(verdict.starts_with(clause), "expected {clause:?}, got {verdict}");
    }
}

/// `x.txt` into `/to`, where the same bytes already stand in a folder of their own.
const COPIED_BEFORE: Case<'_> = Case {
    is_move: true,
    sources: &["/from/x.txt"],
    to: "/to",
    policy: Stop,
    before: &[
        ("/from/", ""),
        ("/from/x.txt", "x"),
        ("/to/", ""),
        ("/to/old/", ""),
        ("/to/old/x.txt", "x"),
    ],
};

/// Clause 5: an earlier copy of the moved file isn't where it landed.
#[test]
fn clause_5_an_earlier_copy_is_no_landing() {
    let lost: Entries<'_> = &[("/from/", ""), ("/to/", ""), ("/to/old/", ""), ("/to/old/x.txt", "x")];
    COPIED_BEFORE.trips(MOVE_REMOVED_UNLANDED, End::Stopped, lost);
    let landed: Entries<'_> = &[
        ("/from/", ""),
        ("/to/", ""),
        ("/to/x.txt", "x"),
        ("/to/old/", ""),
        ("/to/old/x.txt", "x"),
    ];
    COPIED_BEFORE.passes(End::Stopped, landed);
}

/// Clause 5: a moved folder is at the destination, an empty one too.
#[test]
fn clause_5_an_empty_folder_a_move_took_has_to_arrive() {
    let case = Case {
        sources: &["/from/album"],
        before: &[
            ("/from/", ""),
            ("/from/album/", ""),
            ("/from/album/empty/", ""),
            ("/to/", ""),
            ("/to/album/", ""),
        ],
        ..COPIED_BEFORE
    };
    for end in [End::Done(0), End::Stopped] {
        case.trips(
            MOVE_REMOVED_UNLANDED,
            end,
            &[("/from/", ""), ("/to/", ""), ("/to/album/", "")],
        );
        case.passes(
            end,
            &[
                ("/from/", ""),
                ("/to/", ""),
                ("/to/album/", ""),
                ("/to/album/empty/", ""),
            ],
        );
    }
}

/// Clause 5: what a Skip leaves stays; under another name it's a move nobody asked for.
#[test]
fn clause_5_a_skipped_file_is_never_moved_under_another_name() {
    let case = Case {
        policy: Skip,
        before: &[
            ("/from/", ""),
            ("/from/x.txt", "x"),
            ("/to/", ""),
            ("/to/x.txt", "theirs"),
        ],
        ..COPIED_BEFORE
    };
    let renamed: Entries<'_> = &[
        ("/from/", ""),
        ("/to/", ""),
        ("/to/x.txt", "theirs"),
        ("/to/x (1).txt", "x"),
    ];
    case.trips(MOVE_REMOVED_UNLANDED, End::Done(1), renamed);
    case.passes(End::Done(1), case.before);
    Case { policy: Rename, ..case }.passes(End::Done(0), renamed);
}

/// Clause 4: a skip the person isn't told of reads as a copy that's there.
#[test]
fn clause_4_a_skip_has_to_be_told() {
    for is_move in [true, false] {
        let case = Case {
            is_move,
            policy: Skip,
            before: &[
                ("/from/", ""),
                ("/from/x.txt", "x"),
                ("/to/", ""),
                ("/to/x.txt", "theirs"),
            ],
            ..COPIED_BEFORE
        };
        case.trips(DELIVERY_MISSING, End::Done(0), case.before);
        case.passes(End::Done(1), case.before);
    }
}

/// Clause 4: an empty folder is a delivery too.
#[test]
fn clause_4_a_copied_folder_has_to_be_there() {
    let case = Case {
        is_move: false,
        sources: &["/from/empty"],
        before: &[("/from/", ""), ("/from/empty/", ""), ("/to/", "")],
        ..COPIED_BEFORE
    };
    case.trips(DELIVERY_MISSING, End::Done(0), case.before);
    case.passes(
        End::Done(0),
        &[("/from/", ""), ("/from/empty/", ""), ("/to/", ""), ("/to/empty/", "")],
    );
}

/// Clause 4: Keep both numbers the name it had.
#[test]
fn clause_4_keep_both_lands_under_a_number_of_its_own_name() {
    let case = Case {
        is_move: false,
        policy: Rename,
        before: &[
            ("/from/", ""),
            ("/from/x.txt", "x"),
            ("/to/", ""),
            ("/to/x.txt", "theirs"),
        ],
        ..COPIED_BEFORE
    };
    let named = |name: &str, clause: Option<&str>| {
        let after = [case.before, &[(name, "x")]].concat();
        match clause {
            Some(clause) => case.trips(clause, End::Done(0), &after),
            None => case.passes(End::Done(0), &after),
        }
    };
    named("/to/x (1).txt", None);
    named("/to/other.txt", Some(DELIVERY_MISSING));
    named("/to/x.txt (1)", Some(DELIVERY_MISSING));
}

/// Clause 4: an item copied beside itself is there whole, under one new name.
#[test]
fn clause_4_a_duplicate_is_whole() {
    let case = Case {
        is_move: false,
        sources: &["/to/album"],
        policy: Skip,
        before: &[
            ("/to/", ""),
            ("/to/album/", ""),
            ("/to/album/one", "1"),
            ("/to/album/two", "2"),
        ],
        ..COPIED_BEFORE
    };
    let with = |more| also(case.before, more);
    case.passes(
        End::Done(0),
        &with(&[
            ("/to/album (1)/", ""),
            ("/to/album (1)/one", "1"),
            ("/to/album (1)/two", "2"),
        ]),
    );
    case.trips(
        DELIVERY_MISSING,
        End::Done(0),
        &with(&[("/to/album (1)/", ""), ("/to/album (1)/one", "1")]),
    );
    case.trips(DELIVERY_MISSING, End::Done(0), case.before);
}

/// Clauses 1 and 4: "Overwrite smaller" is no leave to replace a folder with a
/// file, even answered at that very question (`conflict.rs::resolution_for_clash`).
#[test]
fn a_conditional_answer_never_replaces_the_other_kind() {
    let case = Case {
        is_move: false,
        sources: &["/from/a"],
        before: &[
            ("/from/", ""),
            ("/from/a", "a file"),
            ("/to/", ""),
            ("/to/a/", ""),
            ("/to/a/mine", "mine"),
        ],
        ..COPIED_BEFORE
    };
    case.passes(End::Done(1), case.before);
    let replaced: Entries<'_> = &[("/from/", ""), ("/from/a", "a file"), ("/to/", ""), ("/to/a", "a file")];
    case.trips(DELIVERY_MISSING, End::Done(0), replaced);
    case.trips(USER_BYTES_LOST, End::Stopped, replaced);
}

/// Clause 2: what's neither picked nor at the destination is nobody's to touch,
/// also where another copy of it stands.
#[test]
fn clause_2_a_bystander_stays_wherever_it_is() {
    let with = |more: Entries<'static>| [COPIED_BEFORE.before, &[("/away/", "")], more].concat();
    let before = with(&[("/away/x.txt", "x"), ("/away/empty/", "")]);
    let case = Case {
        before: &before,
        ..COPIED_BEFORE
    };
    case.passes(End::Stopped, &before);
    case.trips(DEST_ONLY_CHANGED, End::Stopped, &with(&[("/away/empty/", "")]));
    case.trips(DEST_ONLY_CHANGED, End::Stopped, &with(&[("/away/x.txt", "x")]));
}

/// Clause 11: a stopped copy leaves whole files, each under a name it was headed for.
#[test]
fn clause_11_only_whole_picked_items_are_new_however_it_ended() {
    let case = Case {
        is_move: false,
        policy: Rename,
        before: &[
            ("/from/", ""),
            ("/from/x.txt", "whole"),
            ("/to/", ""),
            ("/to/x.txt", "theirs"),
        ],
        ..COPIED_BEFORE
    };
    let with = |name: &'static str, bytes: &'static str| [case.before, &[(name, bytes)]].concat();
    case.passes(End::Stopped, &with("/to/x (1).txt", "whole"));
    case.trips(LANDED_UNASKED, End::Stopped, &with("/to/x (1).txt", "who"));
    case.trips(LANDED_UNASKED, End::Stopped, &with("/to/x (1).txt", ""));
    case.trips(LANDED_UNASKED, End::Stopped, &with("/to/other.txt", "whole"));
    case.trips(LANDED_UNASKED, End::Stopped, &with("/from/x (1).txt", "whole"));
    case.trips(LANDED_UNASKED, End::Stopped, &with("/to/new/", ""));
}

/// Clause 12: "rolled back" says every picked item is home and no replaced file
/// still holds the new version. The replaced one itself may be gone.
#[test]
fn clause_12_a_full_rollback_brings_everything_home() {
    let copy = Case {
        is_move: false,
        policy: Overwrite,
        before: &[
            ("/from/", ""),
            ("/from/x.txt", "x"),
            ("/to/", ""),
            ("/to/x.txt", "theirs"),
        ],
        ..COPIED_BEFORE
    };
    copy.passes(End::RolledBack, copy.before);
    copy.passes(End::RolledBack, &[("/from/", ""), ("/from/x.txt", "x"), ("/to/", "")]);
    let replaced: Entries<'_> = &[("/from/", ""), ("/from/x.txt", "x"), ("/to/", ""), ("/to/x.txt", "x")];
    copy.trips(ROLLBACK_NOT_HOME, End::RolledBack, replaced);
    copy.passes(End::Stopped, replaced);

    let merge = Case {
        sources: &["/from/empty"],
        before: &[("/from/", ""), ("/from/empty/", ""), ("/to/", ""), ("/to/empty/", "")],
        ..COPIED_BEFORE
    };
    merge.passes(End::RolledBack, merge.before);
    merge.trips(
        ROLLBACK_NOT_HOME,
        End::RolledBack,
        &[("/from/", ""), ("/to/", ""), ("/to/empty/", "")],
    );
}

/// Clause 4's exception: what a clash kept is a picked file that leaves on its
/// own account. Only if it did: here another copy of it stands at the
/// destination already, so its bytes alone would answer for it.
#[test]
fn clause_4_a_kept_item_moves_on_only_where_it_was_headed() {
    // Move `/a/a` (which holds `x`) and `/a/x` up to `/`: the inner `x` meets the outer one.
    let case = Case {
        sources: &["/a/a", "/a/x"],
        to: "/",
        policy: Skip,
        before: &[
            ("/a/", ""),
            ("/a/a/", ""),
            ("/a/a/x", "inner"),
            ("/a/x", "outer"),
            ("/old/", ""),
            ("/old/x", "outer"),
        ],
        ..COPIED_BEFORE
    };
    let ended = |more: Entries<'static>| [&[("/a/", ""), ("/old/", ""), ("/old/x", "outer")], more].concat();
    // The inner one stayed, and the outer one moved on.
    case.passes(
        End::Done(1),
        &ended(&[("/a/a/", ""), ("/a/a/x", "inner"), ("/x", "outer")]),
    );
    // The outer one went first, so the inner one's place was free.
    case.passes(End::Done(0), &ended(&[("/a/x", "inner"), ("/x", "outer")]));
    // It's gone, or the inner one took its place.
    case.trips(
        MOVE_REMOVED_UNLANDED,
        End::Done(1),
        &ended(&[("/a/a/", ""), ("/a/a/x", "inner")]),
    );
    case.trips(MOVE_REMOVED_UNLANDED, End::Done(1), &ended(&[("/a/x", "inner")]));
}

/// A move inside one volume can bring an item into a folder that's picked too,
/// which takes it along; or to the name another picked item left just before.
#[test]
fn a_picked_item_can_carry_another_one_on_or_leave_it_its_name() {
    let into_a_picked_folder = Case {
        sources: &["/a/a", "/a/sub"],
        to: "/",
        policy: Stop,
        before: &[
            ("/a/", ""),
            ("/a/a/", ""),
            ("/a/a/sub/", ""),
            ("/a/a/sub/x", "x"),
            ("/a/sub/", ""),
        ],
        ..COPIED_BEFORE
    };
    into_a_picked_folder.passes(End::Done(0), &[("/a/", ""), ("/sub/", ""), ("/sub/x", "x")]);
    into_a_picked_folder.trips(MOVE_REMOVED_UNLANDED, End::Done(0), &[("/a/", ""), ("/sub/", "")]);

    let onto_a_name_just_left = Case {
        sources: &["/a/x", "/a/a"],
        before: &[("/a/", ""), ("/a/x", "twin"), ("/a/a/", ""), ("/a/a/x", "twin")],
        ..into_a_picked_folder
    };
    onto_a_name_just_left.passes(End::Done(0), &[("/a/", ""), ("/a/x", "twin"), ("/x", "twin")]);
    // Only one of the two is there.
    onto_a_name_just_left.trips(DELIVERY_MISSING, End::Done(0), &[("/a/", ""), ("/a/x", "twin")]);
}
