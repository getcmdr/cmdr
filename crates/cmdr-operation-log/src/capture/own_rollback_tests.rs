//! What an op's own rollback leaves in the history (`OperationJournal::record_own_rollback`): each
//! row by where its item had landed, the state, and a tree summary that still adds up.

use std::collections::HashMap;

use super::retract_tests::{done, open_move, staged, temp_writer};
use super::*;
use crate::store::{open_read_connection, read_operation, read_operation_items};
use crate::tree::summary::{aggregate_op, read_tree_dirs};
use crate::types::{ItemOutcome, SkipReason, test_op_id};

/// A row's outcome, with the reason its item was left.
type Ended = (ItemOutcome, Option<SkipReason>);

const BACK: Ended = (ItemOutcome::RolledBack, None);

/// A rollback that `left` the op so, having decided `items` (each a folder and a name).
fn rollback(left: RollbackState, items: &[(&str, &str, Ended)]) -> OwnRollback {
    let mut folders: HashMap<String, HashMap<_, _>> = HashMap::new();
    for (folder, name, outcome) in items {
        let names = folders.entry(folder.to_string()).or_default();
        names.insert(name.to_string(), *outcome);
    }
    OwnRollback {
        left,
        items: HashMap::from([("root".to_string(), folders)]),
    }
}

/// Rows sent early and rows still waiting are both found, and by where the item LANDED: the folder
/// a source came from and another volume's folder of the same path say nothing.
#[test]
fn every_row_a_rollback_decided_says_so_whenever_it_was_sent() {
    let (_dir, writer, path) = temp_writer();
    let journal = WriterJournal::stepped(writer);
    let op = OperationId::from_wire("op");
    open_move(&journal, "op");
    journal.record_items(&op, vec![staged(0, "/src", "early.txt", "/dst/album")]);
    journal.flush_by_timer();
    journal.record_items(
        &op,
        vec![
            staged(0, "/src", "left.txt", "/dst/album"),
            staged(0, "/src", "late.txt", "/dst"),
            staged(0, "/dst", "early.txt", "/elsewhere"),
        ],
    );

    let mut own = rollback(
        RollbackState::PartiallyRolledBack,
        &[
            ("/dst/album", "early.txt", BACK),
            (
                "/dst/album",
                "left.txt",
                (ItemOutcome::Skipped, Some(SkipReason::Drift)),
            ),
            ("/dst", "late.txt", BACK),
            ("/dst", "never recorded", BACK),
        ],
    );
    let elsewhere = HashMap::from([(
        "/elsewhere".to_string(),
        HashMap::from([("early.txt".to_string(), BACK)]),
    )]);
    own.items.insert("usb".to_string(), elsewhere);
    journal.record_own_rollback(&op, own);
    journal.finalize(&op, done());

    let conn = open_read_connection(&path).expect("read");
    let rows = read_operation_items(&conn, &test_op_id("op"), 100).expect("items");
    let ends: Vec<_> = rows.iter().map(|row| (row.outcome, row.rollback_skip_reason)).collect();
    assert_eq!(
        ends,
        [
            BACK,
            (ItemOutcome::Skipped, Some(SkipReason::Drift)),
            BACK,
            (ItemOutcome::Done, None)
        ]
    );
    let row = read_operation(&conn, &test_op_id("op")).expect("read").expect("row");
    assert_eq!(
        (row.rollback_state, row.not_rollbackable_reason),
        (RollbackState::PartiallyRolledBack, None)
    );
    assert_eq!(
        read_tree_dirs(&conn, &test_op_id("op")).expect("tree"),
        aggregate_op(&conn, &test_op_id("op")).expect("aggregate"),
        "the summary moved with the rows"
    );
}

/// A reason against an undo still stands after a rollback: what was replaced isn't back.
#[test]
fn a_noted_reason_and_a_lost_row_both_outrank_the_rollback() {
    for (label, note, lost, reason) in [
        (
            "noted",
            Some(NotRollbackableReason::DirectoryMerge),
            false,
            NotRollbackableReason::DirectoryMerge,
        ),
        ("lost", None, true, NotRollbackableReason::JournalIncomplete),
    ] {
        let (_dir, writer, path) = temp_writer();
        let journal = WriterJournal::new(writer);
        let op = OperationId::from_wire("op");
        open_move(&journal, "op");
        if lost {
            journal.arm_drop_next_rollback_row();
        }
        journal.record_items(
            &op,
            vec![staged(0, "/src", "a", "/dst"), staged(0, "/src", "b", "/dst")],
        );
        if let Some(note) = note {
            journal.note_not_rollbackable(&op, note);
        }
        let own = rollback(RollbackState::RolledBack, &[("/dst", "a", BACK), ("/dst", "b", BACK)]);
        journal.record_own_rollback(&op, own);
        journal.finalize(&op, done());

        let conn = open_read_connection(&path).expect("read");
        let row = read_operation(&conn, &test_op_id("op")).expect("read").expect("row");
        assert_eq!(
            (row.rollback_state, row.not_rollbackable_reason),
            (RollbackState::NotRollbackable, Some(reason)),
            "{label}"
        );
    }
}
