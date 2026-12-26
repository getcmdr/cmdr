//! A Change attributes walk cut off by a crash, wherever in a chunk of writes it lands: the undo puts
//! back exactly what the walk changed. And the walk around the chunk: a cancel in it, a refusal, a
//! change by someone else, a volume that leaves, and a history that takes no rows. `DETAILS.md`
//! § "Recorded a chunk ahead".

use std::path::Path;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::BitChange;
use cmdr_fs::volume::{AttributeWriteLie, VolumeError};
use cmdr_operation_log::query;
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ItemOutcome, NotRollbackableReason, OperationId, RollbackState};

use super::test_support::*;
use crate::journal::INTENDED_CHUNK;

/// `g+w` on a 644 file.
const CHANGED: u32 = 0o664;
const AS_IT_WAS: u32 = 0o644;
const SOMEONE_ELSES: u32 = 0o600;

fn name(n: usize) -> String {
    format!("/{n:04}.txt")
}

/// `count` files at [`AS_IT_WAS`], and their names.
async fn files(rig: &Rig, count: usize) -> Vec<String> {
    let names: Vec<String> = (1..=count).map(name).collect();
    for path in &names {
        rig.file(path, AS_IT_WAS).await;
    }
    names
}

/// Starts `g+w` on `names` and waits until it stands at the write a gate holds.
async fn start_and_hold(rig: &Rig, names: &[String]) -> OperationId {
    let sources: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_events, id) = rig
        .start(&sources, config(mode_change(0o020, BitChange::On), None))
        .await
        .expect("starts");
    rig.volume.write_held().await;
    id
}

async fn modes(rig: &Rig, names: &[String]) -> Vec<u32> {
    let mut modes = Vec::new();
    for path in names {
        modes.push(rig.mode(path).await);
    }
    modes
}

fn outcomes(rig: &Rig, id: &OperationId) -> Vec<ItemOutcome> {
    rig.rows(id).iter().map(|row| row.outcome).collect()
}

/// What the history shows of the operation: how many items.
fn shown(rig: &Rig, id: &OperationId) -> u32 {
    let conn = open_read_connection(rig.log.db()).expect("read conn");
    let detail = query::get_operation(&conn, &id, 10, 0).expect("read");
    detail.expect("the operation").total_items
}

/// How many items the history says the undo of `id` put back.
fn undone_in_the_history(rig: &Rig, id: &OperationId) -> u64 {
    let conn = open_read_connection(rig.log.db()).expect("read conn");
    let op = |id: &str| {
        read_operation(&conn, &OperationId::from_wire(id))
            .expect("read")
            .expect("the operation")
    };
    let undo = op(&op(id.as_str()).inverse_op_id.expect("its undo"));
    assert_eq!(undo.items_done, undo.item_count, "nothing was skipped");
    undo.items_done
}

/// The crash comes before the first write: nothing changed, so the undo has nothing to put back and
/// nothing to tell.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_before_the_first_write_leaves_nothing_to_undo() {
    let rig = Rig::new();
    let names = files(&rig, 3).await;
    rig.volume.hold_write(1);
    let id = start_and_hold(&rig, &names).await;

    let next = rig.relaunched_after_a_crash();

    assert_eq!(outcomes(&next, &id), [ItemOutcome::Pending; 3]);
    assert_eq!(shown(&next, &id), 0, "nothing happened, as far as anyone knows");
    let undo = next.undo(&id).await;
    assert_eq!((undo.restored, undo.skipped), (0, 0), "{undo:?}");
    assert_eq!(modes(&next, &names).await, [AS_IT_WAS; 3]);
    assert_eq!(outcomes(&next, &id), []);
}

/// The crash comes between two files of a chunk. Someone changed two of them since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_between_two_files_undoes_the_ones_before_it() {
    let rig = Rig::new();
    let names = files(&rig, 5).await;
    rig.volume.hold_write(4);
    let id = start_and_hold(&rig, &names).await;
    assert_eq!(
        modes(&rig, &names).await,
        [CHANGED, CHANGED, CHANGED, AS_IT_WAS, AS_IT_WAS]
    );

    let next = rig.relaunched_after_a_crash();
    next.set_mode(&names[1], SOMEONE_ELSES).await;
    next.set_mode(&names[4], SOMEONE_ELSES).await;
    let undo = next.undo(&id).await;

    assert_eq!((undo.restored, undo.skipped), (2, 2), "{undo:?}");
    assert_eq!(
        modes(&next, &names).await,
        [AS_IT_WAS, SOMEONE_ELSES, AS_IT_WAS, AS_IT_WAS, SOMEONE_ELSES]
    );
}

/// The crash comes when every file is written and no row says so yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_after_the_last_write_undoes_them_all() {
    let rig = Rig::new();
    let names = files(&rig, 3).await;
    rig.volume.hold_landed_write(3);
    let id = start_and_hold(&rig, &names).await;
    assert_eq!(modes(&rig, &names).await, [CHANGED; 3]);

    let next = rig.relaunched_after_a_crash();

    assert_eq!(outcomes(&next, &id), [ItemOutcome::Pending; 3]);
    let undo = next.undo(&id).await;
    assert_eq!((undo.restored, undo.skipped), (3, 0), "{undo:?}");
    assert_eq!(modes(&next, &names).await, [AS_IT_WAS; 3]);
}

/// Two chunks: the first is settled when the crash comes in the second, and `seq` is the order of
/// writing through both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_in_the_second_chunk_keeps_the_first_one_whole() {
    let rig = Rig::new();
    let names = files(&rig, INTENDED_CHUNK + 3).await;
    rig.volume.hold_write(INTENDED_CHUNK + 2);
    let id = start_and_hold(&rig, &names).await;

    let next = rig.relaunched_after_a_crash();

    let rows = next.rows(&id);
    let order: Vec<_> = rows
        .iter()
        .map(|row| (row.seq, format!("/{}", row.source_name)))
        .collect();
    let expected: Vec<_> = (0..).zip(names.iter().cloned()).collect();
    assert_eq!(order, expected, "`seq` is the order of writing");
    let (first, second) = rows.split_at(INTENDED_CHUNK);
    assert!(first.iter().all(|row| row.outcome == ItemOutcome::Done));
    assert!(second.iter().all(|row| row.outcome == ItemOutcome::Pending));
    assert_eq!(shown(&next, &id) as usize, INTENDED_CHUNK);

    let undo = next.undo(&id).await;
    assert_eq!((undo.restored, undo.skipped), (INTENDED_CHUNK as u64 + 1, 0));
    assert!(modes(&next, &names).await.iter().all(|&mode| mode == AS_IT_WAS));
}

/// A cancel in the middle of a chunk: what was written is in the history, what wasn't never was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_in_a_chunk_leaves_no_row_in_doubt() {
    let rig = Rig::new();
    let names = files(&rig, 5).await;
    rig.volume.hold_write(2);
    let sources: Vec<&str> = names.iter().map(String::as_str).collect();
    let (events, id) = rig
        .start(&sources, config(mode_change(0o020, BitChange::On), None))
        .await
        .expect("starts");
    rig.volume.write_held().await;
    rig.engine.cancel_operation(&id);
    rig.volume.release();
    settled(&events).await;

    assert_eq!(
        rig.mode_rows(&id),
        [
            (names[0].clone(), AS_IT_WAS, CHANGED),
            (names[1].clone(), AS_IT_WAS, CHANGED),
        ]
    );
    assert_eq!(outcomes(&rig, &id), [ItemOutcome::Done; 2]);
}

/// Someone changes a file between the moment its write was recorded and the write. The write starts
/// from what the file holds by then, and so does its undo.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_by_someone_else_in_the_middle_of_a_chunk_is_not_lost() {
    let rig = Rig::new();
    let names = files(&rig, 3).await;
    rig.volume.hold_write(1);
    let sources: Vec<&str> = names.iter().map(String::as_str).collect();
    let (events, id) = rig
        .start(&sources, config(mode_change(0o020, BitChange::On), None))
        .await
        .expect("starts");
    rig.volume.write_held().await;
    rig.set_mode(&names[1], 0o600).await;
    // This one needs no write any more.
    rig.set_mode(&names[2], CHANGED).await;
    rig.volume.release();
    settled(&events).await;

    assert_eq!(
        rig.mode_rows(&id),
        [(names[0].clone(), AS_IT_WAS, CHANGED), (names[1].clone(), 0o600, 0o620),]
    );
    let undo = rig.undo(&id).await;
    assert_eq!((undo.restored, undo.skipped), (2, 0), "{undo:?}");
    assert_eq!(modes(&rig, &names).await, [AS_IT_WAS, 0o600, CHANGED]);
}

/// The drive leaves in the middle of a write, and nobody can say whether it landed. The undo finds
/// out, once the drive is back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_whose_answer_never_came_is_left_for_the_undo() {
    for landed in [true, false] {
        let rig = Rig::new();
        let names = files(&rig, 3).await;
        rig.store.set_attribute_write_lie(
            Path::new(&names[1]),
            AttributeWriteLie::Refuse(VolumeError::DeviceDisconnected("gone".into())),
        );
        let sources: Vec<&str> = names.iter().map(String::as_str).collect();
        let ran = rig.run(&sources, config(mode_change(0o020, BitChange::On), None)).await;
        assert_eq!(ran.events.errors.lock_ignore_poison().len(), 1, "the operation stops");
        assert_eq!(outcomes(&rig, &ran.id), [ItemOutcome::Done, ItemOutcome::Pending]);
        assert_eq!(shown(&rig, &ran.id), 1);

        // Back, and honest: no bit is dropped.
        rig.store
            .set_attribute_write_lie(Path::new(&names[1]), AttributeWriteLie::DropsModeBits(0));
        if landed {
            rig.set_mode(&names[1], CHANGED).await;
        }
        let undo = rig.undo(&ran.id).await;

        assert_eq!((undo.restored, undo.skipped), (1 + u64::from(landed), 0), "{undo:?}");
        assert_eq!(modes(&rig, &names).await, [AS_IT_WAS; 3]);
        assert_eq!(
            undone_in_the_history(&rig, &ran.id),
            1 + u64::from(landed),
            "the undo's own entry counts the file nobody had counted"
        );
    }
}

/// A history file that takes no row: every file changes all the same, and the operation says it
/// can't be undone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_history_that_takes_no_rows_does_not_stop_the_change() {
    let rig = Rig::new();
    let names = files(&rig, 3).await;
    cmdr_fs::sqlite_util::open(rig.log.db())
        .expect("another connection")
        .execute_batch("CREATE TRIGGER no_rows BEFORE INSERT ON operation_items BEGIN SELECT RAISE(ABORT, 'no'); END;")
        .expect("the file refuses rows");
    let sources: Vec<&str> = names.iter().map(String::as_str).collect();

    let ran = rig.run(&sources, config(mode_change(0o020, BitChange::On), None)).await;

    assert_eq!(ran.complete().files_processed, 3);
    assert_eq!(modes(&rig, &names).await, [CHANGED; 3]);
    let conn = open_read_connection(rig.log.db()).expect("read conn");
    let op = read_operation(&conn, &ran.id).expect("read").expect("the operation");
    assert_eq!(
        (op.rollback_state, op.not_rollbackable_reason),
        (
            RollbackState::NotRollbackable,
            Some(NotRollbackableReason::JournalIncomplete)
        )
    );
}
