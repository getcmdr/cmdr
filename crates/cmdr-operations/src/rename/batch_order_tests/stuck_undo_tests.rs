//! ❗ Undoing a batch whose names depend on each other when one item in the middle can't go
//! back: something holds it, or it was edited since. Every item has to end up under its old
//! name or its new one, never under a rotation's private name and never mixed into another,
//! and a held one goes home with "Roll back the rest" once it's let go.

use cmdr_fs::testing::test_volume_id;
use cmdr_operation_log::query::{RollbackSelection, SelectionBase, SelectionToggle};
use cmdr_operation_log::rollback::{execute_rollback, execute_rollback_with_selection, reconcile_rolling_back_on_open};
use cmdr_operation_log::store::read_typed_rollback_units;
use cmdr_operation_log::types::{OperationId, SkipReason};

use super::dying_drive::DyingDrive;
use super::*;
use crate::reversal_test_support::wait_lines;
use crate::rollback::UndoReport;
use crate::transfer::volume::held_volume::HeldVolume;

impl Ran {
    /// [`Ran::undo`] with its whole report, from any state that can be undone.
    async fn undo_what_goes(&self) -> UndoReport {
        self.undo_telling(Arc::new(CollectorEventSink::new())).await
    }

    /// [`Ran::undo_what_goes`], reporting to `sink`.
    async fn undo_telling(&self, sink: Arc<dyn OperationEventSink>) -> UndoReport {
        self.log.writer().flush_blocking().expect("the journal drains");
        self.engine
            .undo_operations(&[OperationId::from_wire(&self.operation)], Initiator::User, sink)
            .await
    }
}

/// Every item of `batch` sits under its old or its new name, whole and apart from the others.
pub(super) fn assert_each_is_findable(batch: &Batch, held: &[String], what: &str) {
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
        *stop.lock_ignore_poison() = Some((**ran.engine).clone());
        drive.hold_for_good(refused);

        let stopped = ran.undo_what_goes().await;

        assert_each_is_findable(batch, &holds(&volume).await, &format!("stopped at {refused}"));
        *stop.lock_ignore_poison() = None;
        drive.let_go(refused);
        let again = ran.undo_what_goes().await;
        assert_eq!(
            holds(&volume).await,
            before,
            "stopped at {refused} ({stopped:?}), undone again: {again:?}"
        );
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

/// The hops `ran`'s batch journaled, as `(from, to)` paths in the order they ran.
fn hops_of(ran: &Ran) -> Vec<(AppPathBuf, AppPathBuf)> {
    ran.log.writer().flush_blocking().expect("the journal drains");
    let conn = open_read_connection(ran.log.db()).expect("a read connection");
    let mut units = read_typed_rollback_units(&conn, &OperationId::from_wire(&ran.operation), i64::MAX, 100)
        .expect("the rows read");
    units.sort_by_key(|unit| unit.seq);
    units
        .into_iter()
        .map(|unit| (unit.source_path, unit.dest_path.expect("a rename has two ends")))
        .collect()
}

/// ❗ The app dies at any rename of an undo, right before it or right after: the next undo
/// brings every item home, and ❌ never swaps two folders that were home already, which their
/// rows couldn't tell. With one item held, so the undo was on its way back: the same, once
/// it's let go. In parts, since the whole of it outlasts the time limit on Windows.
async fn undoes_what_died(batches: &'static [Batch], made: bool) {
    let mut cells = tokio::task::JoinSet::new();
    for batch in batches {
        for held in std::iter::once(None).chain(files_after(batch).map(Some)) {
            cells.spawn(die_at_every_rename(batch, held, made));
        }
    }
    let mut deaths = 0;
    while let Some(cell) = cells.join_next().await {
        deaths += cell.expect("a cell");
    }
    // An undo with nothing held makes at least the batch's own number of renames, and dies at each.
    // On Linux a change of case is one rename, where macOS and Windows take two.
    let fewest: usize = batches.iter().map(|batch| batch.renames.len()).sum();
    assert!(
        deaths >= fewest,
        "too few deaths to prove much: {deaths}, expected {fewest} or more"
    );
}

/// Which of the names in `batch.after` are files: an edit holds only those.
fn files_after(batch: &'static Batch) -> impl Iterator<Item = usize> {
    let is_file = |entry: &str| batch.before.contains(&entry.split_once('=').expect("name=was").1);
    (0..batch.after.len()).filter(move |index| is_file(batch.after[*index]))
}

/// The batches in which names only follow each other, before the ones that rotate.
fn chains() -> &'static [Batch] {
    &BATCHES[..2]
}

pub(super) fn case_changes() -> &'static [Batch] {
    &BATCHES[2..4]
}

pub(super) fn swaps() -> &'static [Batch] {
    &BATCHES[4..6]
}

pub(super) fn cycles() -> &'static [Batch] {
    &BATCHES[6..]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_of_a_chain_that_died_before_a_rename_is_finished_by_the_next_one() {
    undoes_what_died(chains(), false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_of_a_chain_that_died_after_a_rename_is_finished_by_the_next_one() {
    undoes_what_died(chains(), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_of_a_case_change_that_died_before_a_rename_is_finished_by_the_next_one() {
    undoes_what_died(case_changes(), false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_of_a_case_change_that_died_after_a_rename_is_finished_by_the_next_one() {
    undoes_what_died(case_changes(), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_of_a_swap_that_died_before_a_rename_is_finished_by_the_next_one() {
    undoes_what_died(swaps(), false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_of_a_swap_that_died_after_a_rename_is_finished_by_the_next_one() {
    undoes_what_died(swaps(), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_of_a_cycle_that_died_before_a_rename_is_finished_by_the_next_one() {
    undoes_what_died(cycles(), false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_of_a_cycle_that_died_after_a_rename_is_finished_by_the_next_one() {
    undoes_what_died(cycles(), true).await;
}

/// Runs `batch`, then undoes it on a drive that dies at its first rename, on a fresh one that
/// dies at its second, and so on, until an undo outlives its drive. How often it died. `held`:
/// which of `batch.after`, a file, is edited in between.
async fn die_at_every_rename(batch: &'static Batch, held: Option<usize>, made: bool) -> usize {
    let desk = Desk::new();
    for at_rename in 1.. {
        let volume = seeded(Renames::InOneCall, batch.before).await;
        let before = holds(&volume).await;
        let drive = Arc::new(DyingDrive::over(&volume));
        let ran = desk.run(Arc::clone(&drive) as Arc<dyn Volume>, batch.renames).await;
        let landed = holds(&volume).await;
        assert_eq!(landed, batch.after, "{}", batch.label);
        // Held by an edit: like a holder, it never goes back, but it costs no wait.
        let edited = held.map(|index| landed[index].split_once('=').expect("name=was").0);
        let path = edited.map(|name| at(&format!("/d/{name}")));
        let was = match &path {
            Some(path) => volume.get_metadata(path).await.expect("a stat").modified_at,
            None => None,
        };
        let content = edited.map(|name| {
            let entry = landed.iter().find(|entry| entry.starts_with(&format!("{name}=")));
            entry
                .expect("landed")
                .split_once('=')
                .expect("name=was")
                .1
                .as_bytes()
                .to_vec()
        });
        if let (Some(path), Some(content)) = (&path, &content) {
            volume.replace_file_from_outside(path, content.clone(), 2_000_000_000);
        }
        let what = format!(
            "{}, {edited:?} edited, died at rename {at_rename} (made: {made})",
            batch.label
        );

        ran.log.writer().flush_blocking().expect("the journal drains");
        let conn = open_read_connection(ran.log.db()).expect("a read connection");
        let row = read_operation(&conn, &OperationId::from_wire(&ran.operation))
            .expect("read")
            .expect("a row");
        let writer = ran.log.writer();
        let id = OperationId::from_wire(&ran.operation);
        writer
            .set_rollback_state(&id, RollbackState::RollingBack)
            .expect("rolling back");
        let runner = crate::rollback::Reversal::on(&ran.engine, "dying");
        drive.dies_at(at_rename, made);
        let inverse = cmdr_operation_log::new_operation_id();
        let outlived = tokio::select! {
            _ = execute_rollback(&**ran.engine.volumes(), writer, &row, &inverse, Initiator::User, runner.runner()) => true,
            () = drive.died() => false,
        };
        if outlived {
            return at_rename - 1;
        }
        drive.lives_on();
        // The next launch.
        writer.flush_blocking().expect("the journal drains");
        reconcile_rolling_back_on_open(writer);

        let report = ran.undo_what_goes().await;
        assert_each_is_findable(batch, &holds(&volume).await, &what);
        if let (Some(path), Some(content), Some(was)) = (&path, content, was) {
            // Wherever it is by now, the edit is taken back.
            assert!(
                volume.get_metadata(path).await.is_ok(),
                "{what}: the edited one never moves"
            );
            volume.replace_file_from_outside(path, content, was);
            ran.undo_what_goes().await;
        }
        assert_eq!(holds(&volume).await, before, "{what}: {report:?}");
    }
    unreachable!("an undo has an end")
}

/// ❗ One item of a swap or a cycle was deleted since. Whoever can go home does, and
/// "Roll back the rest" never carries one off to another's name: a folder's row has no date
/// or size to tell them apart by.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_item_keeps_none_of_the_others_from_going_home() {
    let desk = Desk::new();
    for (before, renames) in [
        (&["a/", "b/"][..], &[("a", "b"), ("b", "a")][..]),
        (&["a/", "b/", "c/"], &[("a", "b"), ("b", "c"), ("c", "a")]),
        (&["a", "b", "c"], &[("a", "b"), ("b", "c"), ("c", "a")]),
        (&["a/", "b/", "c/"], &[("a", "b"), ("b", "c"), ("c", "e")]),
    ] {
        for (own, now) in renames {
            let what = format!("{renames:?}, {own} deleted");
            let volume = seeded(Renames::InOneCall, before).await;
            let ran = desk.run(Arc::clone(&volume) as Arc<dyn Volume>, renames).await;
            let gone = at(&format!("/d/{now}"));
            if volume.is_directory(&gone).await.expect("a kind") {
                let inner = at(&format!("/d/{now}/was {own}"));
                volume.delete(&inner).await.expect("delete");
            }
            volume.delete(&gone).await.expect("delete");
            let home: Vec<String> = before
                .iter()
                .map(|name| name.trim_end_matches('/'))
                .filter(|name| name != own)
                .map(|name| format!("{name}={name}"))
                .collect();

            let report = ran.undo_what_goes().await;
            assert_eq!(holds(&volume).await, home, "{what}: {report:?}");
            assert_eq!(
                (report.restored as usize, report.skipped),
                (home.len(), 1),
                "{what}: {report:?}"
            );
            assert_eq!(report.operations[0].skips[0].reason, SkipReason::Vanished, "{what}");

            let again = ran.undo_what_goes().await;
            assert_eq!(holds(&volume).await, home, "{what}, the rest too: {again:?}");
        }
    }
}

/// ❗ One item is held and another was deleted: the deleted one is reported as gone, ❌ never
/// as back because the held one sits under its old name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deleted_item_isnt_called_home_when_another_holds_its_old_name() {
    for renames in [
        &[("a", "b"), ("b", "c"), ("c", "a")][..],
        // A chain, whose rows aren't a rotation's.
        &[("a", "b"), ("b", "c"), ("c", "e")],
    ] {
        let volume = seeded(Renames::InOneCall, &["a", "b", "c"]).await;
        let before = holds(&volume).await;
        let drive = Arc::new(HeldVolume::over(&volume));
        let ran = run(Arc::clone(&drive) as Arc<dyn Volume>, renames).await;
        // `a`'s item, now `b`, is held; `b`'s, now `c`, is deleted.
        drive.hold_for_good("/d/b");
        volume.delete(&at("/d/c")).await.expect("delete");

        let report = ran.undo_what_goes().await;

        let reason_of = |name: &str| {
            let skips = &report.operations[0].skips;
            skips
                .iter()
                .find(|skip| skip.example_name == name)
                .map(|skip| skip.reason)
        };
        assert_eq!(reason_of("b"), Some(SkipReason::InUse), "{report:?}");
        assert_eq!(reason_of("c"), Some(SkipReason::Vanished), "{report:?}");
        assert_eq!(report.restored, 1, "only c went home: {report:?}");

        drive.let_go("/d/b");
        ran.undo_what_goes().await;
        let home: Vec<_> = before.into_iter().filter(|entry| entry != "b=b").collect();
        assert_eq!(holds(&volume).await, home, "{renames:?}: after it was let go");
    }
}

/// ❗ Stopped while something briefly holds the item that has to step off the private name
/// again: the way back waits for it like any undo does, or the stop would leave it hidden.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_still_waits_out_whoever_briefly_holds_the_hidden_item() {
    let volume = seeded(Renames::InOneCall, &["a", "b"]).await;
    let stop: Arc<std::sync::Mutex<Option<crate::Operations>>> = Arc::default();
    let stopping = Arc::clone(&stop);
    let drive = Arc::new(HeldVolume::over(&volume).on_refusal(move |_, _| {
        if let Some(engine) = &*stopping.lock_ignore_poison() {
            engine.cancel_all_write_operations();
        }
    }));
    let ran = run(Arc::clone(&drive) as Arc<dyn Volume>, &[("a", "b"), ("b", "a")]).await;
    let landed = holds(&volume).await;
    *stop.lock_ignore_poison() = Some((**ran.engine).clone());
    let (_, private) = hops_of(&ran).remove(0);
    drive.hold_for_good("/d/a");
    drive.hold_times(&private.wire(), 2);

    ran.undo_what_goes().await;

    assert_eq!(holds(&volume).await, landed);
}

/// While something holds the item on the private name, the undo says it waits for the item by a
/// name the person knows, ❌ never by the private one: on its last step home, and on the way back
/// when the other item can't go. The other item uses up the half second nothing is said in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_for_the_hidden_item_never_names_its_private_name() {
    for (other_held, known_as) in [(3, "a"), (usize::MAX, "b")] {
        let volume = seeded(Renames::InOneCall, &["a", "b"]).await;
        let drive = Arc::new(HeldVolume::over(&volume));
        let ran = run(Arc::clone(&drive) as Arc<dyn Volume>, &[("a", "b"), ("b", "a")]).await;
        let (hidden, private) = hops_of(&ran).remove(0);
        assert_eq!(hidden.wire(), "/d/a", "test setup: whose name is private meanwhile");
        drive.hold_times("/d/a", other_held);
        drive.hold_times(&private.wire(), 2);
        let sink = Arc::new(CollectorEventSink::new());

        ran.undo_telling(Arc::clone(&sink) as Arc<dyn OperationEventSink>).await;

        let lines = wait_lines(&sink.progress.lock_ignore_poison());
        assert_eq!(lines, [known_as, "-", known_as, "-"], "other_held = {other_held}");
    }
}

/// ❗ The one case the way back can't help: the item in the middle can't go home, and then
/// something holds the hidden one too. It gets its name the moment its folder is opened after
/// that, the person hears it, and undoing again takes both home.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_the_undo_had_to_leave_hidden_gets_its_name_once_let_go() {
    let volume = seeded(Renames::InOneCall, &["a", "b"]).await;
    let before = holds(&volume).await;
    let drive = Arc::new(HeldVolume::over(&volume));
    let ran = run(Arc::clone(&drive) as Arc<dyn Volume>, &[("a", "b"), ("b", "a")]).await;
    let landed = holds(&volume).await;
    let (_, private) = hops_of(&ran).remove(0);
    drive.hold_for_good("/d/a");
    drive.hold_for_good(&private.wire());
    ran.undo_what_goes().await;
    assert!(holds(&volume).await[0].starts_with(".cmdr-bulk-rename-"), "it's hidden");

    drive.let_go(&private.wire());
    // The try right after the undo may still be under way, and opening the folder is the next.
    wait_until_async(WAIT, "the item to have its name", || {
        ran.engine.volumes().listed(&test_volume_id(DRIVE), &at("/d"));
        !ran.engine.events().renamed_items_back.lock_ignore_poison().is_empty()
    })
    .await;
    assert_eq!(holds(&volume).await, landed);

    drive.let_go("/d/a");
    ran.undo_what_goes().await;
    assert_eq!(holds(&volume).await, before);
}

/// ❗ Paused while an item sits on the private name, with the next one briefly held: the undo
/// finishes the swap before it parks, or the pause would hide the item for as long as it lasts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_never_keeps_an_item_hidden() {
    let volume = seeded(Renames::InOneCall, &["a", "b"]).await;
    let before = holds(&volume).await;
    let undo: Arc<std::sync::Mutex<Option<crate::Operations>>> = Arc::default();
    let pausing = Arc::clone(&undo);
    let paused = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let was_paused = Arc::clone(&paused);
    let drive = Arc::new(HeldVolume::over(&volume).on_refusal(move |_, _| {
        if let Some(engine) = &*pausing.lock_ignore_poison() {
            let running = engine.list_operations();
            let undo = OperationId::from_wire(&running[0].operation_id);
            was_paused.store(engine.pause_write_operation(&undo), std::sync::atomic::Ordering::SeqCst);
        }
    }));
    let ran = run(Arc::clone(&drive) as Arc<dyn Volume>, &[("a", "b"), ("b", "a")]).await;
    *undo.lock_ignore_poison() = Some((**ran.engine).clone());
    drive.hold_times("/d/a", 1);

    // Nobody lets it go on: with the swap undone there's nothing left to park before.
    let report = tokio::time::timeout(WAIT, ran.undo_what_goes()).await.expect("it ends");

    assert!(paused.load(std::sync::atomic::Ordering::SeqCst), "the pause took");
    assert_eq!(holds(&volume).await, before, "{report:?}");
}

const SWAP: Batch = Batch {
    label: "a swap",
    before: &["a", "b"],
    renames: &[("a", "b"), ("b", "a")],
    after: &["a=b", "b=a"],
    swapped: 2,
};
const CYCLE: Batch = Batch {
    label: "a cycle",
    before: &["a", "b", "c"],
    renames: &[("a", "b"), ("b", "c"), ("c", "a")],
    after: &["a=c", "b=a", "c=b"],
    swapped: 3,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn any_part_of_a_swap_rolled_back_strands_no_item() {
    roll_back_every_choice(&SWAP, 0, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn any_part_of_a_cycle_rolled_back_strands_no_item() {
    roll_back_every_choice(&CYCLE, 0, 2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn any_part_of_a_cycle_with_its_first_row_rolled_back_strands_no_item() {
    roll_back_every_choice(&CYCLE, 1, 2).await;
}

/// ❗ Any choice of a swap's or a cycle's rows, which the log lists one per hop: every item
/// stays findable, no row is called done that isn't, and "Roll back the rest" brings all home.
/// Every `parts`th choice, from `part`: all at once outlast the time limit on Windows.
async fn roll_back_every_choice(batch: &'static Batch, part: u32, parts: usize) {
    let desk = Desk::new();
    let hops = batch.renames.len() + 1;
    for chosen in (part..1u32 << hops).step_by(parts) {
        let what = format!("{}, rows {chosen:0hops$b}", batch.label);
        let volume = seeded(Renames::InOneCall, batch.before).await;
        let before = holds(&volume).await;
        let ran = desk.run(Arc::clone(&volume) as Arc<dyn Volume>, batch.renames).await;
        assert_eq!(hops_of(&ran).len(), hops);
        let writer = ran.log.writer();
        let conn = open_read_connection(ran.log.db()).expect("a read connection");
        let row = read_operation(&conn, &OperationId::from_wire(&ran.operation))
            .expect("read")
            .expect("a row");
        writer
            .set_rollback_state(&OperationId::from_wire(&ran.operation), RollbackState::RollingBack)
            .expect("rolling back");
        let selection = RollbackSelection {
            base: SelectionBase::Nothing,
            toggles: (0..hops)
                .filter(|hop| chosen & (1 << hop) != 0)
                .map(|hop| SelectionToggle::Item {
                    seq: hop as i64,
                    on: true,
                })
                .collect(),
        };
        let runner = crate::rollback::Reversal::on(&ran.engine, "part");

        let report = execute_rollback_with_selection(
            &**ran.engine.volumes(),
            writer,
            &row,
            &cmdr_operation_log::new_operation_id(),
            Initiator::User,
            Some(&selection),
            runner.runner(),
        )
        .await;

        let left = holds(&volume).await;
        assert_each_is_findable(batch, &left, &format!("{what}: {report:?}"));
        assert_eq!(
            report.final_state == RollbackState::RolledBack,
            left == before,
            "{what}: {left:?}, {report:?}"
        );
        if left != before {
            ran.undo_what_goes().await;
        }
        assert_eq!(holds(&volume).await, before, "{what}, then the rest");
    }
}

/// A name someone took since: the whole rotation stays, and goes home once it's free.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_case_change_whose_old_name_is_taken_stays_visible() {
    // This volume's names are exact, so `Note` is free for another file.
    let volume = seeded(Renames::InOneCall, &["Note"]).await;
    let ran = run(Arc::clone(&volume) as Arc<dyn Volume>, &[("Note", "NOTE")]).await;
    volume.create_file(&at("/d/Note"), b"new").await.expect("a newcomer");

    let report = ran.undo_what_goes().await;

    assert_eq!(holds(&volume).await, ["NOTE=Note", "Note=new"], "{report:?}");
    assert_eq!((report.restored, report.skipped), (0, 1), "{report:?}");
    volume.delete(&at("/d/Note")).await.expect("the newcomer goes");
    ran.undo_what_goes().await;
    assert_eq!(holds(&volume).await, ["Note=Note"]);
}

/// A clean undo counts items, ❌ never hops: a swap of two files took three renames.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_swap_undone_counts_two_items() {
    let volume = seeded(Renames::InOneCall, &["a", "b"]).await;
    let ran = run(Arc::clone(&volume) as Arc<dyn Volume>, &[("a", "b"), ("b", "a")]).await;
    let report = ran.undo_what_goes().await;
    assert_eq!((report.restored, report.skipped), (2, 0), "{report:?}");
}

/// ❗ A swap that changes case too, on a disk that folds it: `b → A` takes the name `a → B`
/// frees, though the two spell it differently.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_swap_that_changes_case_too_is_undone_on_the_disk() {
    let dir = TestDir::new("swap_and_case");
    std::fs::write(dir.join("a"), "a").expect("seed");
    std::fs::write(dir.join("b"), "b").expect("seed");
    let rows = [("a", "B"), ("b", "A")]
        .iter()
        .enumerate()
        .map(|(index, (from, to))| BulkRenameRow {
            row_id: index.to_string(),
            expected_fingerprint: crate::SourceFingerprint::capture_local(&dir.join(from)).expect("a fingerprint"),
            source: app_path_of(&dir.join(from)),
            destination: app_path_of(&dir.join(to)),
        })
        .collect();
    let log = TestOperationLog::opened("swap-and-case");
    let engine = TestOperations::journaling_into(&log);
    engine.register_local_root();
    let events = Arc::new(CollectorEventSink::new());
    let started = engine
        .start_renames(
            events.clone(),
            cmdr_fs::volume::root_volume_id(),
            rows,
            Initiator::User,
            None,
        )
        .await
        .expect("the batch starts");
    settled(&events).await;
    assert_eq!(held_on_disk(&dir), ["A=b", "B=a"]);
    let ran = Ran {
        engine: Arc::new(engine),
        log: Arc::new(log),
        events,
        operation: started.operation.operation_id,
        swaps_left_out: 0,
    };

    let report = ran.undo_what_goes().await;

    assert_eq!(held_on_disk(&dir), ["a=a", "b=b"], "{report:?}");
}
