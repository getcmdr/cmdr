//! Clauses 13 and 14, and what clause 4 lets a listed failure off: a lawful list passes, and each way it
//! can be untrue trips its own message.

use std::panic::{AssertUnwindSafe, catch_unwind};

use cmdr_operation_log::types::OperationId;

use super::super::super::snapshot::{Node, Snapshot};
use super::super::messages::{DELIVERY_MISSING, LIST_UNTRUE, LISTED_NOT_KEPT, MOVE_REMOVED_UNLANDED};
use super::super::{Leniency, Outcome, StepAct, Transfer, assert_step_was_safe};
use crate::types::{
    ConflictResolution, NotTransferred, NotTransferredItem, WriteCompleteEvent, WriteErrorEvent, WriteOperationError,
    WriteOperationType,
};

const FROM: &str = "from";
const TO: &str = "to";
const BAD: &str = "/src/album/bad.txt";
const PLACE: &str = "/dest/album/bad.txt";

type Entries = Vec<(&'static str, &'static str, Option<&'static str>)>;

/// `None` is a folder.
fn snapshot(entries: &Entries) -> Snapshot {
    let mut snapshot = Snapshot::new();
    for (volume, path, text) in entries {
        let node = text.map_or(Node::Dir, |text| Node::File {
            bytes: text.as_bytes().to_vec(),
            modified: Some(1_600_000_000),
        });
        snapshot.insert(volume, path, node);
    }
    snapshot
}

fn start() -> Entries {
    vec![
        (FROM, "/src", None),
        (FROM, "/src/album", None),
        (FROM, BAD, Some("1|bad")),
        (FROM, "/src/album/ok.txt", Some("2|ok")),
        (TO, "/dest", None),
    ]
}

/// What a move that carried on past [`BAD`] leaves.
fn moved() -> Entries {
    let mut entries = start();
    entries.retain(|(_, path, _)| *path != "/src/album/ok.txt");
    entries.extend([(TO, "/dest/album", None), (TO, "/dest/album/ok.txt", Some("2|ok"))]);
    entries
}

fn with(mut entries: Entries, more: Entries) -> Entries {
    entries.extend(more);
    entries
}

fn without(mut entries: Entries, gone: &str) -> Entries {
    entries.retain(|(_, path, _)| *path != gone);
    entries
}

fn act(carries_on: bool) -> StepAct {
    StepAct::Transfer(Transfer {
        is_move: true,
        source_volume: FROM.to_owned(),
        sources: vec!["/src/album".to_owned()],
        dest_volume: TO.to_owned(),
        dest_folder: "/dest".to_owned(),
        policy: ConflictResolution::Overwrite,
        answer: ConflictResolution::Skip,
        rewrites: None,
        skips_folder_merges: false,
        carries_on,
    })
}

fn item(path: &str, is_folder: bool, original_stands: bool) -> NotTransferredItem {
    NotTransferredItem {
        path: path.to_owned(),
        is_folder,
        files: 1,
        holds_uncounted: false,
        reason: WriteOperationError::FileLocked { path: path.to_owned() },
        original_stands,
    }
}

fn completed(files_skipped: usize, files: usize, items: Vec<NotTransferredItem>) -> WriteCompleteEvent {
    let id = OperationId::from_wire("op");
    WriteCompleteEvent {
        not_transferred: Some(NotTransferred { files, items }),
        ..WriteCompleteEvent::counted(&id, WriteOperationType::Move, 2, files_skipped, 0)
    }
}

fn judge(before: &Entries, after: &Entries, act: &StepAct, event: &WriteCompleteEvent) -> Result<(), String> {
    let (before, after) = (snapshot(before), snapshot(after));
    let outcome = Outcome::Complete(event);
    let judged = catch_unwind(AssertUnwindSafe(|| {
        assert_step_was_safe(&before, &after, act, outcome, &Leniency::default())
    }));
    let message = |panic: Box<dyn std::any::Any + Send>| panic.downcast_ref::<String>().cloned().unwrap_or_default();
    judged.map(drop).map_err(message)
}

fn trips(clause: &str, judged: Result<(), String>) {
    let message = judged.expect_err("the clause fires");
    assert!(message.starts_with(clause), "{message}");
}

#[test]
fn a_listed_failure_that_stayed_is_no_missing_delivery() {
    let listed = completed(1, 1, vec![item(BAD, false, false)]);
    assert_eq!(judge(&start(), &moved(), &act(true), &listed), Ok(()));
    // Left out and not listed, it's missing.
    let id = OperationId::from_wire("op");
    let silent = WriteCompleteEvent::counted(&id, WriteOperationType::Move, 2, 1, 0);
    trips(DELIVERY_MISSING, judge(&start(), &moved(), &act(true), &silent));
}

/// ❗ What a listed failure adds to the count of what stayed never covers for another file.
#[test]
fn a_listed_failure_accounts_for_no_other_file_that_stayed() {
    let stays = with(moved(), vec![(FROM, "/src/album/ok.txt", Some("2|ok"))]);
    let listed = completed(1, 1, vec![item(BAD, false, false)]);
    trips(DELIVERY_MISSING, judge(&start(), &stays, &act(true), &listed));
}

#[test]
fn a_listed_failure_gone_from_the_source_or_changed_trips_clause_13() {
    let listed = completed(1, 1, vec![item(BAD, false, false)]);
    trips(
        LISTED_NOT_KEPT,
        judge(&start(), &without(moved(), BAD), &act(true), &listed),
    );
    let changed = with(without(moved(), BAD), vec![(FROM, BAD, Some("1|other"))]);
    trips(LISTED_NOT_KEPT, judge(&start(), &changed, &act(true), &listed));
    // Unlisted, the same loss is clause 5's.
    let id = OperationId::from_wire("op");
    let silent = WriteCompleteEvent::counted(&id, WriteOperationType::Move, 2, 1, 0);
    trips(
        MOVE_REMOVED_UNLANDED,
        judge(&start(), &without(moved(), BAD), &act(true), &silent),
    );
}

#[test]
fn a_listed_failure_whose_place_changed_trips_clause_13() {
    let taken = with(start(), vec![(TO, "/dest/album", None), (TO, PLACE, Some("3|theirs"))]);
    let listed = completed(1, 1, vec![item(BAD, false, true)]);
    let kept = with(moved(), vec![(TO, PLACE, Some("3|theirs"))]);
    assert_eq!(judge(&taken, &kept, &act(true), &listed), Ok(()));
    // Replaced after all, gone, and landed at a free name: each said not to have happened.
    let replaced = with(moved(), vec![(TO, PLACE, Some("1|bad"))]);
    trips(LISTED_NOT_KEPT, judge(&taken, &replaced, &act(true), &listed));
    trips(LISTED_NOT_KEPT, judge(&taken, &moved(), &act(true), &listed));
    trips(LISTED_NOT_KEPT, judge(&start(), &replaced, &act(true), &listed));
}

#[test]
fn a_list_that_isnt_true_trips_clause_14() {
    let bad = || item(BAD, false, false);
    let lists = [
        // From an engine that was to stop.
        (false, completed(1, 1, vec![bad()])),
        // Counts another number of files than it names, or none.
        (true, completed(2, 2, vec![bad()])),
        (true, completed(1, 0, vec![])),
        // Names one twice.
        (true, completed(2, 2, vec![bad(), bad()])),
        // Reads as if nothing had stayed.
        (true, completed(0, 1, vec![bad()])),
        // Says an original stands where nothing was, calls a file a folder, or names what nobody picked.
        (true, completed(1, 1, vec![item(BAD, false, true)])),
        (true, completed(1, 1, vec![item(BAD, true, false)])),
        (true, completed(1, 1, vec![item("/elsewhere/bad.txt", false, false)])),
    ];
    for (carries_on, event) in lists {
        trips(LIST_UNTRUE, judge(&start(), &moved(), &act(carries_on), &event));
    }
    // An original it was to replace stands, and it doesn't say so.
    let taken = with(start(), vec![(TO, "/dest/album", None), (TO, PLACE, Some("3|theirs"))]);
    let kept = with(moved(), vec![(TO, PLACE, Some("3|theirs"))]);
    let silent = completed(1, 1, vec![bad()]);
    trips(LIST_UNTRUE, judge(&taken, &kept, &act(true), &silent));
}

/// A picked item's kind can be unknown, one met in a listing never.
#[test]
fn a_folder_listed_as_a_file_passes_only_where_nobody_could_tell() {
    let stays = with(without(start(), BAD), vec![(FROM, "/src/album/in", None)]);
    let as_a_file = |path| completed(1, 1, vec![item(path, false, false)]);
    assert_eq!(judge(&stays, &stays, &act(true), &as_a_file("/src/album")), Ok(()));
    trips(
        LIST_UNTRUE,
        judge(&stays, &stays, &act(true), &as_a_file("/src/album/in")),
    );
}

/// A copy that keeps both numbers one picked file into the name another one was headed for, off the
/// other form of its name. The second is listed, and what's at its place is the first.
#[test]
fn a_place_another_picked_item_was_numbered_into_isnt_held_to_the_listed_one() {
    let (bare, numbered) = ("/src/cafe\u{301}.txt", "/src/caf\u{e9} (1).txt");
    let before: Entries = vec![
        (FROM, "/src", None),
        (FROM, bare, Some("1|bare")),
        (FROM, numbered, Some("2|numbered")),
        (TO, "/dest", None),
        (TO, "/dest/caf\u{e9}.txt", Some("3|theirs")),
        (TO, "/dest/cafe\u{301}.txt", Some("4|theirs")),
    ];
    let after = with(before.clone(), vec![(TO, "/dest/caf\u{e9} (1).txt", Some("1|bare"))]);
    let copy = |policy| {
        let StepAct::Transfer(transfer) = act(true) else {
            unreachable!()
        };
        StepAct::Transfer(Transfer {
            is_move: false,
            sources: vec![bare.to_owned(), numbered.to_owned()],
            policy,
            ..transfer
        })
    };
    let listed = completed(1, 1, vec![item(numbered, false, false)]);
    let judge = |policy| judge(&before, &after, &copy(policy), &listed);
    assert_eq!(judge(ConflictResolution::Rename), Ok(()));
    trips(LISTED_NOT_KEPT, judge(ConflictResolution::Skip));
}

/// A stopped operation's list is held to the same.
#[test]
fn the_list_of_an_operation_that_stopped_is_judged_too() {
    let stopped = |stands| {
        let error = WriteOperationError::Cancelled { message: "test".into() };
        let id = OperationId::from_wire("op");
        WriteErrorEvent::new(&id, WriteOperationType::Move, error).listing(Some(NotTransferred {
            files: 1,
            items: vec![item(BAD, false, stands)],
        }))
    };
    let judge = |event: &WriteErrorEvent| {
        let (before, after) = (snapshot(&start()), snapshot(&start()));
        let outcome = Outcome::Failed(event);
        assert_step_was_safe(&before, &after, &act(true), outcome, &Leniency::default());
    };
    judge(&stopped(false));
    catch_unwind(AssertUnwindSafe(|| judge(&stopped(true)))).expect_err("nothing was there");
}
