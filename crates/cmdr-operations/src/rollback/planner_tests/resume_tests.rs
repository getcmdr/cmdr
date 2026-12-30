//! Finishing a partial rollback: a second run over a `partially_rolled_back` op
//! re-attempts what the first run held back, with a fresh recheck, and never claims
//! the whole op came back on a pass that proved nothing.

use cmdr_fs::app_path;
use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;

use super::test_support::*;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::{
    ExecutionStatus, Initiator, ItemOutcome, OpKind, OperationId, RollbackState, SkipReason,
};
use cmdr_operation_log::writer::{JournalItem, OpenOperation};

/// A rename row the operation itself skipped (its destination was taken), with no
/// rollback verdict: a log entry, never something to reverse.
fn skipped_by_the_operation(seq: i64, from: &str, to: &str) -> JournalItem {
    JournalItem {
        outcome: ItemOutcome::Skipped,
        ..file_unit(seq, "v", from, "v", to, 4)
    }
}

/// A rename of `/old.txt` to `/new.txt` whose undo finds `/old.txt` taken, next to a
/// row the rename itself skipped. The first rollback leaves the op partial.
async fn partially_rolled_back_rename() -> (Rig, Arc<InMemoryVolume>) {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    put(&v, "/new.txt", b"data").await;
    put(&v, "/old.txt", b"someone-elses").await;
    put(&v, "/taken.txt", b"was-already-here").await;
    rig.register("v", v.clone());
    rig.seed(
        "op",
        OpKind::Rename,
        "v",
        Some("v"),
        RollbackState::Rollbackable,
        vec![
            file_unit(0, "v", "/old.txt", "v", "/new.txt", 4),
            skipped_by_the_operation(1, "/never-moved.txt", "/taken.txt"),
        ],
    );

    let first = rig.rollback_as("op", "inv-1").await;
    assert_eq!(
        first.skipped, 1,
        "the occupied restore target holds the item back: {first:?}"
    );
    assert_eq!(first.final_state, RollbackState::PartiallyRolledBack);
    assert_eq!(rig.read_op("op").rollback_state, RollbackState::PartiallyRolledBack);
    (rig, v)
}

#[tokio::test]
async fn finishing_a_partial_rollback_reverses_the_item_a_cleared_blocker_held_back() {
    let (rig, v) = partially_rolled_back_rename().await;
    v.delete(app_path!("/old.txt")).await.expect("clear the blocker");

    let second = rig.rollback_as("op", "inv-2").await;

    assert_eq!(second.reversed, 1, "the held-back item is re-attempted: {second:?}");
    assert_eq!(
        second.skipped, 0,
        "the operation's own skip is never retried: {second:?}"
    );
    assert_eq!(second.final_state, RollbackState::RolledBack);
    assert_eq!(rig.read_op("op").rollback_state, RollbackState::RolledBack);
    assert_eq!(
        read(&v, "/old.txt").await,
        b"data",
        "the file is back under its old name"
    );
    assert!(!exists(&v, "/new.txt").await);
    assert_eq!(
        read(&v, "/taken.txt").await,
        b"was-already-here",
        "the row the rename skipped moves nothing"
    );

    let items = rig.read_items("op");
    assert_eq!(items[0].outcome, ItemOutcome::RolledBack, "history says it came back");
    assert_eq!(items[0].rollback_skip_reason, None, "and no longer explains a skip");
    assert_eq!(
        items[1].outcome,
        ItemOutcome::Skipped,
        "the operation's own skip stays a log entry"
    );
    assert_eq!(items[1].rollback_skip_reason, None);
}

#[tokio::test]
async fn finishing_a_partial_rollback_whose_blocker_remains_stays_partial() {
    let (rig, v) = partially_rolled_back_rename().await;

    let second = rig.rollback_as("op", "inv-2").await;

    assert_eq!(second.reversed, 0, "{second:?}");
    assert_eq!(
        second.skipped, 1,
        "the item is rechecked and held back again: {second:?}"
    );
    assert_eq!(second.final_state, RollbackState::PartiallyRolledBack);
    assert_eq!(rig.read_op("op").rollback_state, RollbackState::PartiallyRolledBack);
    assert_eq!(
        read(&v, "/old.txt").await,
        b"someone-elses",
        "the blocker is never overwritten"
    );
    let items = rig.read_items("op");
    assert_eq!(items[0].outcome, ItemOutcome::Skipped);
    assert_eq!(items[0].rollback_skip_reason, Some(SkipReason::RestoreTargetOccupied));
}

/// Finish retries ONLY what an earlier pass held back. A row it already reversed is
/// `rolled_back` and never streams again, so a file the person later put at that
/// path, identical in size and date to the removed copy, survives the second pass.
#[tokio::test]
async fn finishing_never_touches_a_row_an_earlier_pass_reversed() {
    let rig = Rig::new();
    let src = Arc::new(InMemoryVolume::new("Src"));
    let dst = Arc::new(InMemoryVolume::new("Dst"));
    put(&dst, "/a.txt", b"aaa").await;
    put(&dst, "/b.txt", b"bb").await;
    // `b.txt`'s original is missing, so the first pass holds its copy back.
    put(&src, "/a.txt", b"aaa").await;
    rig.register("src", src.clone());
    rig.register("dst", dst.clone());
    rig.seed(
        "op",
        OpKind::Copy,
        "src",
        Some("dst"),
        RollbackState::Rollbackable,
        vec![
            file_unit(0, "src", "/a.txt", "dst", "/a.txt", 3),
            file_unit(1, "src", "/b.txt", "dst", "/b.txt", 2),
        ],
    );
    let first = rig.rollback_as("op", "inv-1").await;
    assert_eq!((first.reversed, first.skipped), (1, 1), "{first:?}");
    assert!(!exists(&dst, "/a.txt").await);

    // The person puts a new `a.txt` where the copy was, and `b.txt`'s original back.
    put(&dst, "/a.txt", b"aaa").await;
    put(&src, "/b.txt", b"bb").await;

    let second = rig.rollback_as("op", "inv-2").await;

    assert_eq!(
        (second.reversed, second.skipped),
        (1, 0),
        "only the held-back row is retried: {second:?}"
    );
    assert_eq!(second.final_state, RollbackState::RolledBack);
    assert!(!exists(&dst, "/b.txt").await, "the held-back copy goes now");
    assert_eq!(read(&dst, "/a.txt").await, b"aaa", "the new file stays");
}

/// A partial op whose held-back rows the run can't see (a skip recorded before the
/// journal kept a reason reads like the operation's own skip) gives the run nothing to
/// do. An empty pass proves nothing came back, so the op stays partial.
#[tokio::test]
async fn an_empty_pass_over_a_partial_rollback_stays_partial() {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    put(&v, "/a.txt", b"data").await;
    put(&v, "/held-back.txt", b"data").await;
    rig.register("v", v.clone());
    rig.seed(
        "op",
        OpKind::Rename,
        "v",
        Some("v"),
        RollbackState::PartiallyRolledBack,
        vec![
            JournalItem {
                outcome: ItemOutcome::RolledBack,
                ..file_unit(0, "v", "/a.txt", "v", "/b.txt", 4)
            },
            skipped_by_the_operation(1, "/c.txt", "/held-back.txt"),
        ],
    );

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (0, 0), "{report:?}");
    assert_eq!(report.final_state, RollbackState::PartiallyRolledBack);
    assert_eq!(rig.read_op("op").rollback_state, RollbackState::PartiallyRolledBack);
}

// ── What a partial state says when nothing came back (#2264) ─────────────────

/// Two copies on `/dst`, each kept or not by `edited`: an edited copy is one an undo skips.
async fn two_copies(edited: [bool; 2]) -> (Rig, Arc<InMemoryVolume>) {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    rig.register("v", v.clone());
    let mut rows = Vec::new();
    for (seq, (name, edited)) in ["a.txt", "b.txt"].into_iter().zip(edited).enumerate() {
        let (from, to) = (format!("/src/{name}"), format!("/dst/{name}"));
        put(&v, &to, if edited { b"edited since" } else { b"data" }).await;
        rows.push(file_unit(seq as i64, "v", &from, "v", &to, 4));
    }
    rig.seed("op", OpKind::Copy, "v", Some("v"), RollbackState::Rollbackable, rows);
    rig.put_originals("op").await;
    (rig, v)
}

/// The operation's state, and whether its row says nothing came back.
fn said(rig: &Rig) -> (RollbackState, bool) {
    let row = rig.read_op("op");
    (row.rollback_state, row.nothing_rolled_back)
}

#[tokio::test]
async fn an_undo_that_skipped_everything_says_nothing_came_back_until_a_second_try_does_better() {
    let (rig, v) = two_copies([true, true]).await;
    assert_eq!(said(&rig), (RollbackState::Rollbackable, false), "nobody has tried yet");

    rig.rollback_as("op", "inv-1").await;
    assert_eq!(said(&rig), (RollbackState::PartiallyRolledBack, true));

    v.delete(app_path!("/dst/a.txt")).await.expect("drop the edited copy");
    put(&v, "/dst/a.txt", b"data").await;
    rig.rollback_as("op", "inv-2").await;
    assert_eq!(said(&rig), (RollbackState::PartiallyRolledBack, false));
}

#[tokio::test]
async fn an_undo_that_skipped_some_is_partly_rolled_back() {
    let (rig, _v) = two_copies([true, false]).await;
    rig.rollback_as("op", "inv-1").await;
    assert_eq!(said(&rig), (RollbackState::PartiallyRolledBack, false));
}

#[tokio::test]
async fn an_undo_cancelled_before_it_touched_anything_leaves_the_state_it_found() {
    let (rig, _v) = two_copies([true, true]).await;
    let stopped = rig.reversal("stopped-at-once");
    stopped.stop();
    rig.rollback_driven_by("op", "inv-1", &stopped).await;
    assert_eq!(said(&rig), (RollbackState::Rollbackable, false));

    // And one cancelled over an operation where an earlier try skipped everything.
    rig.rollback_as("op", "inv-2").await;
    rig.rollback_driven_by("op", "inv-3", &stopped).await;
    assert_eq!(said(&rig), (RollbackState::PartiallyRolledBack, true));
}

/// A crash between the two halves of a page leaves what came back only in the inverse's own
/// rows, with no count: the row must not claim nothing did.
#[tokio::test]
async fn an_undo_a_crash_cut_off_after_it_removed_something_never_says_nothing_came_back() {
    let (rig, _v) = two_copies([false, false]).await;
    let op_id = OperationId::from_wire("op");
    let inverse = OperationId::from_wire("inv-1");
    rig.writer
        .set_rollback_state(&op_id, RollbackState::RollingBack)
        .expect("claim");
    rig.writer
        .open_operation(OpenOperation {
            op_id: inverse.clone(),
            kind: OpKind::Delete,
            archive_subkind: None,
            initiator: Initiator::User,
            source_volume_id: Some(test_volume_id("v")),
            dest_volume_id: Some(test_volume_id("v")),
            item_count: 2,
            started_at: 300,
            rolls_back_op_id: Some(op_id),
            execution_status: ExecutionStatus::Running,
        })
        .expect("open the inverse");
    rig.writer
        .record_items(&inverse, vec![file_unit(0, "v", "/dst/a.txt", "v", "/dst/a.txt", 4)])
        .expect("record");
    rig.writer.flush_blocking().expect("flush");

    let rig = rig.relaunched();

    assert_eq!(said(&rig), (RollbackState::PartiallyRolledBack, false));
}

/// A copied folder whose files the undo all keeps, beside an empty one it sweeps away:
/// something the operation made is gone, so the row can't say nothing was rolled back.
async fn a_swept_folder_beside_a_kept_file(built: bool) -> (RollbackState, bool) {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    rig.register("v", v.clone());
    mkdir(&v, "/dst/empty").await;
    put(&v, "/dst/a.txt", b"edited since").await;
    let rows = vec![
        file_unit(0, "v", "/src/a.txt", "v", "/dst/a.txt", 4),
        dir_unit(1, "v", "/dst/empty"),
    ];
    rig.seed("op", OpKind::Copy, "v", Some("v"), RollbackState::Rollbackable, rows);
    rig.put_originals("op").await;
    let conn = cmdr_fs::sqlite_util::open(rig.writer.db_path()).expect("write connection");
    // As a real copy counts: the file, never the folder around it.
    conn.execute_batch("UPDATE operations SET items_done = 1, item_count = 1;")
        .expect("the copy's own count");
    if !built {
        conn.execute_batch("UPDATE operations SET tree_summary = NULL; DELETE FROM operation_tree_dirs;")
            .expect("an operation from before the item tree");
    }
    drop(conn);
    let report = rig.rollback_as("op", "inv-1").await;
    assert_eq!(
        (report.reversed, report.skipped),
        (1, 1),
        "the folder went, the file stayed"
    );
    assert!(!exists(&v, "/dst/empty").await);
    said(&rig)
}

#[tokio::test]
async fn an_undo_that_swept_a_folder_away_never_says_nothing_came_back() {
    assert_eq!(
        a_swept_folder_beside_a_kept_file(true).await,
        (RollbackState::PartiallyRolledBack, false)
    );
}

#[tokio::test]
async fn an_undo_of_an_older_operation_that_swept_a_folder_away_never_says_nothing_came_back() {
    assert_eq!(
        a_swept_folder_beside_a_kept_file(false).await,
        (RollbackState::PartiallyRolledBack, false)
    );
}
