//! ❗ Undoing a batch whose names depend on each other when one item in the middle can't go
//! back: something holds it, or it was edited since. Every item has to end up under its old
//! name or its new one, never under a rotation's private name and never mixed into another,
//! and a held one goes home with "Roll back the rest" once it's let go.

use cmdr_operation_log::types::SkipReason;

use super::*;
use crate::rollback::UndoReport;
use crate::transfer::volume::held_volume::HeldVolume;

impl Ran {
    /// [`Ran::undo`] with its whole report, from any state that can be undone.
    async fn undo_what_goes(&self) -> UndoReport {
        self.log.writer().flush_blocking().expect("the journal drains");
        let sink: Arc<dyn OperationEventSink> = Arc::new(CollectorEventSink::new());
        self.engine
            .undo_operations(&[OperationId::from_wire(&self.operation)], Initiator::User, sink)
            .await
    }
}

/// Every item of `batch` sits under its old or its new name, whole and apart from the others.
fn assert_each_is_findable(batch: &Batch, held: &[String], what: &str) {
    assert_eq!(held.len(), batch.before.len(), "{what}: {held:?}");
    for name in batch.before {
        let own = name.trim_end_matches('/');
        let new = batch
            .renames
            .iter()
            .find(|(from, _)| *from == own)
            .map_or(own, |(_, to)| *to);
        assert!(
            held.contains(&format!("{own}={own}")) || held.contains(&format!("{new}={own}")),
            "{what}: {own} is under neither {own} nor {new}: {held:?}"
        );
    }
}

/// Each item of each batch held in turn, on a volume that renames in one call. (One that
/// copies keeps the copy it made at home beside the held one, as any refused move does.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_item_strands_none_of_the_others_and_goes_home_once_let_go() {
    // Side by side: each cell spends about a second waiting for its held item.
    let mut cells = tokio::task::JoinSet::new();
    for batch in BATCHES {
        for stuck in 0..batch.after.len() {
            cells.spawn(undo_with_one_held(batch, stuck));
        }
    }
    while let Some(cell) = cells.join_next().await {
        cell.expect("a cell");
    }
}

/// Runs `batch`, holds the item at `stuck` in what it left, undoes, lets go, and undoes again.
async fn undo_with_one_held(batch: &'static Batch, stuck: usize) {
    let volume = seeded(Renames::InOneCall, batch.before).await;
    let before = holds(&volume).await;
    let drive = Arc::new(HeldVolume::over(&volume));
    let ran = run(Arc::clone(&drive) as Arc<dyn Volume>, batch.renames).await;
    let landed = holds(&volume).await;
    let (name, was) = landed[stuck].split_once('=').expect("name=was");
    let path = format!("/d/{name}");
    let what = format!("{}, {path} held", batch.label);
    drive.hold_for_good(&path);

    let report = ran.undo_what_goes().await;

    assert_each_is_findable(batch, &holds(&volume).await, &what);
    if name != was {
        let skips = &report.operations[0].skips;
        assert!(
            skips
                .iter()
                .any(|skip| skip.reason == SkipReason::InUse && skip.example_name == name),
            "{what}: {skips:?}"
        );
        assert!(
            skips.iter().all(|skip| !skip.example_name.starts_with(".cmdr-")),
            "{what}: a private name in the report: {skips:?}"
        );
    }

    drive.let_go(&path);
    ran.undo_what_goes().await;
    assert_eq!(holds(&volume).await, before, "{what}: after it was let go");
}

/// The undo is stopped right after a hop of a three-way cycle: nothing stays under the
/// private name, and undoing again finishes the job.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_stopped_inside_a_cycle_leaves_every_item_findable() {
    let batch = BATCHES.last().expect("the cycle");
    for refused in ["/d/b", "/d/c", "/d/a"] {
        let volume = seeded(Renames::InOneCall, batch.before).await;
        let before = holds(&volume).await;
        let stop: Arc<std::sync::Mutex<Option<crate::Operations>>> = Arc::default();
        let stopping = Arc::clone(&stop);
        let drive = Arc::new(HeldVolume::over(&volume).on_refusal(move |_, _| {
            if let Some(engine) = &*stopping.lock_ignore_poison() {
                engine.cancel_all_write_operations();
            }
        }));
        let ran = run(Arc::clone(&drive) as Arc<dyn Volume>, batch.renames).await;
        *stop.lock_ignore_poison() = Some((*ran.engine).clone());
        drive.hold_for_good(refused);

        ran.undo_what_goes().await;

        assert_each_is_findable(batch, &holds(&volume).await, &format!("stopped at {refused}"));
        *stop.lock_ignore_poison() = None;
        drive.let_go(refused);
        ran.undo_what_goes().await;
        assert_eq!(holds(&volume).await, before, "stopped at {refused}, undone again");
    }
}

/// Two files swapped names, then one was edited. Undo can't take the edited one back, so the
/// other has to stay where it is too, still visible under its new name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_swap_with_one_file_edited_since_stays_swapped() {
    for edited in ["a", "b"] {
        let volume = seeded(Renames::InOneCall, &["a", "b"]).await;
        let ran = run(Arc::clone(&volume) as Arc<dyn Volume>, &[("a", "b"), ("b", "a")]).await;
        assert_eq!(holds(&volume).await, ["a=b", "b=a"]);
        volume.replace_file_from_outside(&at(&format!("/d/{edited}")), b"edited".to_vec(), 2_000_000_000);
        let left = holds(&volume).await;

        let report = ran.undo_what_goes().await;

        assert_eq!(holds(&volume).await, left, "{edited} edited: {report:?}");
        let skips = &report.operations[0].skips;
        assert!(
            skips
                .iter()
                .any(|skip| skip.reason == SkipReason::Drift && skip.example_name == edited),
            "{edited} edited: {skips:?}"
        );
        assert_eq!(
            (report.restored, report.skipped),
            (0, 2),
            "two files, two lines: {skips:?}"
        );
    }
}
