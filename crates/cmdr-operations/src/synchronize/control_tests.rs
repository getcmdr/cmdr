//! Pause, cancel, and an answer on a running synchronize run: a click on the run's id
//! reaches whichever part is running, and the run stops or parks between items.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::staging::MAX_SCRATCH_NAME_BYTES;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::store::{open_read_connection, read_operation_items};
use cmdr_operation_log::types::{Initiator, ItemOutcome, OperationId, SkipReason};

use super::SyncSide::{Left, Right};
use super::test_support::{Rig, WAIT, in_memory, reasons, settled, verdict_for};
use super::{SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::{ConflictId, ConflictResolution, ConflictResolutionOutcome, SourceItemOutcome};

const ITEMS: usize = 6;

/// A run of `ITEMS` copies, each in a folder of its own (so each is its own
/// batch) from a left volume whose every read takes a while.
async fn slow_rig() -> (Rig, Vec<SyncStep>) {
    let rig = Rig::with(
        in_memory("Left").with_read_chunk_delay(Duration::from_millis(150)),
        in_memory("Right"),
    )
    .await;
    let mut steps = Vec::new();
    for i in 0..ITEMS {
        let rel = format!("f{i}/item.txt");
        rig.file(Left, &rel, b"bytes").await;
        steps.push(rig.copy(Left, &rel, false).await);
    }
    (rig, steps)
}

fn done_count(events: &CollectorEventSink) -> usize {
    events
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .filter(|e| e.outcome == SourceItemOutcome::Done)
        .count()
}

async fn copied(rig: &Rig) -> usize {
    let mut n = 0;
    for i in 0..ITEMS {
        if rig.read(Right, &format!("f{i}/item.txt")).await.is_some() {
            n += 1;
        }
    }
    n
}

/// A cancel mid-run stops before the next item, keeps what's done, and ends on
/// one `write-cancelled` and one `write-settled`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_mid_run_stops_before_the_next_item() {
    let (rig, steps) = slow_rig().await;
    let (events, started) = rig.start(steps).await;
    wait_until_async(WAIT, "the first item to land", || done_count(&events) >= 1).await;

    rig.engine
        .cancel_write_operation(&OperationId::from_wire(started.operation_id.clone()), false);
    settled(&events).await;

    assert_eq!(events.cancelled.lock_ignore_poison().len(), 1, "one write-cancelled");
    assert!(events.complete.lock_ignore_poison().is_empty());
    assert!(events.errors.lock_ignore_poison().is_empty());
    assert_eq!(events.settled.lock_ignore_poison().len(), 1);
    let landed = copied(&rig).await;
    assert!(
        (1..ITEMS).contains(&landed),
        "stopped partway, kept what landed: {landed}"
    );
    assert_eq!(done_count(&events), landed, "every landed item was reported done");
}

/// A pause parks the run between items (nothing new lands while paused), and a
/// resume finishes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_parks_the_run_and_a_resume_finishes_it() {
    let (rig, steps) = slow_rig().await;
    let (events, started) = rig.start(steps).await;
    let id = OperationId::from_wire(started.operation_id.clone());
    wait_until_async(WAIT, "the first item to land", || done_count(&events) >= 1).await;

    rig.engine.pause_operation(&id);
    // Whatever was mid-copy finishes its chunk and parks.
    // allowed-test-sleep: the pause's settle window is the subject; nothing to wait on
    tokio::time::sleep(Duration::from_millis(400)).await;
    let parked_at = copied(&rig).await;
    // allowed-test-sleep: proving nothing lands during a stretch of pause IS the subject
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(copied(&rig).await, parked_at, "nothing lands while paused");
    assert!(parked_at < ITEMS, "paused before the end");
    assert!(events.settled.lock_ignore_poison().is_empty());

    rig.engine.resume_operation(&id);
    settled(&events).await;

    assert_eq!(events.complete.lock_ignore_poison().len(), 1);
    assert_eq!(copied(&rig).await, ITEMS);
    assert_eq!(done_count(&events), ITEMS);
}

/// Puts an empty `side` in the rig that refuses to land a name too long for an encrypted
/// share (a fixture still gets one).
async fn refuse_long_names(rig: &mut Rig, side: SyncSide) {
    let (id, name) = match side {
        Left => ("left", "Left"),
        Right => ("right", "Right"),
    };
    let share: Arc<dyn Volume> = FaultyVolume::wrapping(Arc::new(in_memory(name)))
        .refusing_names_longer_than(MAX_SCRATCH_NAME_BYTES)
        .arc();
    rig.engine.volumes().register(id, Arc::clone(&share));
    match side {
        Left => rig.left = share,
        Right => rig.right = share,
    }
    rig.mkdir(side, "").await;
}

/// A name over what an encrypted share stores, starting with `tag`.
fn too_long(tag: &str) -> String {
    format!("{tag}{}.flac", "a long title ".repeat(12))
}

/// A run copying one file whose name the destination refuses, once its question is up.
async fn asking_about_a_refused_name() -> (Rig, Arc<CollectorEventSink>, OperationId, ConflictId) {
    let mut rig = Rig::mem_mem().await;
    refuse_long_names(&mut rig, Right).await;
    let long = too_long("");
    rig.file(Left, &long, b"bytes").await;
    let steps = vec![rig.copy(Left, &long, false).await];

    let (events, started) = rig.start(steps).await;
    wait_until_async(WAIT, "the refused-name question", || {
        !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    let asked = events.conflicts.lock_ignore_poison()[0].conflict_id;
    (rig, events, OperationId::from_wire(started.operation_id), asked)
}

/// A name the destination refuses is asked about in a run too, by a PART of it: the
/// answer names the run, and has to reach the part waiting on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_about_a_refused_name_reaches_the_part_that_asked() {
    let (rig, events, id, asked) = asking_about_a_refused_name().await;

    let outcome = rig
        .engine
        .resolve_write_conflict(&id, asked, ConflictResolution::Skip, false);

    assert_eq!(outcome, ConflictResolutionOutcome::Resolved);
    settled(&events).await;
    assert_eq!(
        events.complete.lock_ignore_poison().len(),
        1,
        "the run goes on without it"
    );
    assert_eq!(done_count(&events), 0);
    left_out_for_its_name(&events, &rig, Left, &too_long(""));
}

/// The run reported `rel` skipped because its destination can't store the name, ❌ never
/// because something there changed.
fn left_out_for_its_name(events: &CollectorEventSink, rig: &Rig, from: SyncSide, rel: &str) {
    assert_eq!(
        verdict_for(events, &rig.path(from, rel)),
        Some((SourceItemOutcome::Skipped, Some(SkipReason::NameRefused))),
        "from {from:?}: {rel}"
    );
}

/// And so does a cancel, or the run waits for good and holds both drives' lanes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_ends_a_run_asking_about_a_refused_name() {
    let (rig, events, id, _) = asking_about_a_refused_name().await;

    rig.engine.cancel_write_operation(&id, false);

    settled(&events).await;
    assert_eq!(events.cancelled.lock_ignore_poison().len(), 1);
    assert!(events.complete.lock_ignore_poison().is_empty());
}

/// Two parts of one run, each with a name its destination refuses: one copy to the right,
/// then one to the left.
async fn refused_both_ways() -> (Rig, Vec<SyncStep>) {
    let mut rig = Rig::mem_mem().await;
    refuse_long_names(&mut rig, Left).await;
    refuse_long_names(&mut rig, Right).await;
    rig.file(Left, &too_long("left "), b"bytes").await;
    rig.file(Right, &too_long("right "), b"bytes").await;
    let steps = vec![
        rig.copy(Left, &too_long("left "), false).await,
        rig.copy(Right, &too_long("right "), false).await,
    ];
    (rig, steps)
}

/// Waits for the run's `count`th question.
async fn question(events: &CollectorEventSink, count: usize) -> ConflictId {
    wait_until_async(WAIT, "the refused-name question", || {
        events.conflicts.lock_ignore_poison().len() >= count
    })
    .await;
    events.conflicts.lock_ignore_poison()[count - 1].conflict_id
}

/// The run is one operation to the person, whatever parts it's made of, so their "Skip all"
/// holds for the parts still to come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skip_all_about_a_refused_name_holds_for_the_whole_run() {
    let (rig, steps) = refused_both_ways().await;
    let (events, started) = rig.start(steps).await;
    let id = OperationId::from_wire(started.operation_id);
    let asked = question(&events, 1).await;

    let outcome = rig
        .engine
        .resolve_write_conflict(&id, asked, ConflictResolution::Skip, true);

    assert_eq!(outcome, ConflictResolutionOutcome::Resolved);
    settled(&events).await;
    assert_eq!(events.conflicts.lock_ignore_poison().len(), 1, "asked once");
    assert_eq!(events.complete.lock_ignore_poison().len(), 1);
    left_out_for_its_name(&events, &rig, Left, &too_long("left "));
    left_out_for_its_name(&events, &rig, Right, &too_long("right "));
}

/// A real server refuses the name before anything is copied, when the run looks at the landing
/// one last time. Nothing can be there under a name it can't hold, so the run asks as ever,
/// ❌ never skips the file without a word.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_refused_on_the_last_look_is_asked_about_too() {
    let mut rig = Rig::mem_mem().await;
    rig.file(Left, &too_long(""), b"bytes").await;
    let step = rig.copy(Left, &too_long(""), false).await;
    let share: Arc<dyn Volume> = FaultyVolume::wrapping(Arc::new(in_memory("Right")))
        .refusing_names_longer_than(MAX_SCRATCH_NAME_BYTES)
        .refusing_them_on_lookup()
        .arc();
    rig.engine.volumes().register("right", Arc::clone(&share));
    rig.right = share;
    rig.mkdir(Right, "").await;

    let (events, started) = rig.start(vec![step]).await;
    let asked = question(&events, 1).await;
    rig.engine.resolve_write_conflict(
        &OperationId::from_wire(started.operation_id),
        asked,
        ConflictResolution::Skip,
        false,
    );

    settled(&events).await;
    left_out_for_its_name(&events, &rig, Left, &too_long(""));
}

/// The two reasons stay apart in one batch: a refused name says so, and an item whose
/// destination changed since the review still says that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_target_beside_a_refused_name_still_says_it_changed() {
    let mut rig = Rig::mem_mem().await;
    refuse_long_names(&mut rig, Right).await;
    let mut steps = Vec::new();
    for rel in [&*too_long("one "), &*too_long("two "), "changed.txt", "fine.txt"] {
        rig.file(Left, rel, b"bytes").await;
        steps.push(rig.copy(Left, rel, false).await);
    }
    rig.file(Right, "changed.txt", b"appeared since the review").await;
    let (events, started) = rig.start(steps).await;
    let id = OperationId::from_wire(started.operation_id);
    let asked = question(&events, 1).await;

    rig.engine
        .resolve_write_conflict(&id, asked, ConflictResolution::Skip, true);

    settled(&events).await;
    left_out_for_its_name(&events, &rig, Left, &too_long("one "));
    left_out_for_its_name(&events, &rig, Left, &too_long("two "));
    assert_eq!(
        verdict_for(&events, &rig.path(Left, "changed.txt")),
        Some((SourceItemOutcome::Skipped, Some(SkipReason::TargetChanged)))
    );
    assert_eq!(
        verdict_for(&events, &rig.path(Left, "fine.txt")),
        Some((SourceItemOutcome::Done, None))
    );
    let mut counted = reasons(&events);
    counted.sort_by_key(|(_, count)| *count);
    assert_eq!(counted, [(SkipReason::TargetChanged, 1), (SkipReason::NameRefused, 2)]);
}

/// A new folder copies whole, so when its every file is left out for its name, that's
/// the folder's reason too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_whose_every_file_has_a_refused_name_says_so() {
    let mut rig = Rig::mem_mem().await;
    refuse_long_names(&mut rig, Right).await;
    rig.file(Left, &format!("album/{}", too_long("")), b"bytes").await;
    let steps = vec![rig.copy(Left, "album", false).await];
    let (events, started) = rig.start(steps).await;
    let id = OperationId::from_wire(started.operation_id);
    let asked = question(&events, 1).await;

    rig.engine
        .resolve_write_conflict(&id, asked, ConflictResolution::Skip, false);

    settled(&events).await;
    left_out_for_its_name(&events, &rig, Left, "album");
}

/// What a run left out has no row in the stored log, so a new reason never reaches a log an
/// older Cmdr opens: it reads an unknown reason as damage. What landed still undoes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_name_leaves_no_row_in_the_stored_log() {
    let mut rig = Rig::mem_mem().await;
    refuse_long_names(&mut rig, Right).await;
    rig.file(Left, &format!("album/{}", too_long("")), b"bytes").await;
    rig.file(Left, "album/fine.txt", b"bytes").await;
    rig.file(Left, &too_long("one "), b"bytes").await;
    let steps = vec![
        rig.copy(Left, "album", false).await,
        rig.copy(Left, &too_long("one "), false).await,
    ];
    let (events, started) = rig.start(steps).await;
    let id = OperationId::from_wire(started.operation_id);
    let asked = question(&events, 1).await;
    rig.engine
        .resolve_write_conflict(&id, asked, ConflictResolution::Skip, true);
    settled(&events).await;

    rig.log.writer().flush_blocking().expect("the journal flushes");
    let conn = open_read_connection(rig.log.db()).expect("journal");
    let part = &started.part_operation_ids[0];
    let rows = read_operation_items(&conn, &OperationId::from_wire(part), 100).expect("rows");
    assert!(
        rows.iter()
            .all(|row| row.outcome == ItemOutcome::Done && row.rollback_skip_reason.is_none()),
        "{rows:?}"
    );
    let undone = rig
        .engine
        .undo_operations(
            &[OperationId::from_wire(part.as_str())],
            Initiator::User,
            Arc::new(CollectorEventSink::new()) as _,
        )
        .await;
    assert_eq!(undone.skipped, 0, "{undone:?}");
    assert_eq!(rig.read(Right, "album/fine.txt").await, None);
}

/// Puts an empty left side in the rig where `rel` is a link with no contents to copy (one
/// in a backup, say, that the other side can't hold).
async fn no_contents_at(rig: &mut Rig, rel: &str) {
    let link = rig.path(Left, rel);
    let backup: Arc<dyn Volume> = FaultyVolume::wrapping(Arc::new(in_memory("Left")))
        .failing_call_at(
            FaultyOp::OpenReadStream,
            link.as_str(),
            1,
            VolumeError::NoContent(link.as_str().to_string()),
        )
        .arc();
    rig.engine.volumes().register("left", Arc::clone(&backup));
    rig.left = backup;
    rig.mkdir(Left, "").await;
}

/// A link with no contents to copy says so, alone or as all there is in a new folder:
/// ❌ never "changed since the review".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_with_no_contents_to_copy_says_so() {
    for (link, step) in [("link", "link"), ("links/link", "links")] {
        let mut rig = Rig::mem_mem().await;
        no_contents_at(&mut rig, link).await;
        rig.file(Left, link, b"").await;

        let (events, _) = rig.run(vec![rig.copy(Left, step, false).await]).await;

        assert_eq!(
            verdict_for(&events, &rig.path(Left, step)),
            Some((SourceItemOutcome::Skipped, Some(SkipReason::NoContent))),
            "{step}"
        );
    }
}

/// A new folder left out for two different reasons has no one reason to give, and nothing
/// at its landing changed either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_left_out_for_several_reasons_never_says_it_changed() {
    let mut rig = Rig::mem_mem().await;
    refuse_long_names(&mut rig, Right).await;
    no_contents_at(&mut rig, "album/link").await;
    rig.file(Left, "album/link", b"").await;
    rig.file(Left, &format!("album/{}", too_long("")), b"bytes").await;
    let steps = vec![rig.copy(Left, "album", false).await];
    let (events, started) = rig.start(steps).await;
    let id = OperationId::from_wire(started.operation_id);
    let asked = question(&events, 1).await;

    rig.engine
        .resolve_write_conflict(&id, asked, ConflictResolution::Skip, false);

    settled(&events).await;
    assert_eq!(
        verdict_for(&events, &rig.path(Left, "album")),
        Some((SourceItemOutcome::Skipped, None))
    );
    // The folder has no one reason, and what's in it still counts under its own.
    let mut counted = reasons(&events);
    counted.sort_by_key(|(reason, _)| *reason == SkipReason::NoContent);
    assert_eq!(counted, [(SkipReason::NameRefused, 1), (SkipReason::NoContent, 1)]);
    assert_eq!(events.complete.lock_ignore_poison()[0].files_skipped, 2);
}

/// But a folder that met something new inside its landing still says it changed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_something_appeared_in_says_it_changed() {
    let mut rig = Rig::mem_mem().await;
    refuse_long_names(&mut rig, Right).await;
    // Two items run one after the other, so the question about the first holds the second up
    // past its re-check.
    rig.file(Left, &format!("a/{}", too_long("")), b"bytes").await;
    rig.file(Left, "album/song.flac", b"bytes").await;
    let steps = vec![rig.copy(Left, "a", false).await, rig.copy(Left, "album", false).await];
    let (events, started) = rig.start(steps).await;
    let id = OperationId::from_wire(started.operation_id);
    let asked = question(&events, 1).await;
    rig.file(Right, "album/song.flac", b"appeared since the review").await;

    rig.engine
        .resolve_write_conflict(&id, asked, ConflictResolution::Skip, false);

    settled(&events).await;
    assert_eq!(
        verdict_for(&events, &rig.path(Left, "album")),
        Some((SourceItemOutcome::Skipped, Some(SkipReason::TargetChanged)))
    );
    assert_eq!(
        reasons(&events),
        [(SkipReason::NameRefused, 1), (SkipReason::TargetChanged, 1)]
    );
}

/// Two parts' questions are two questions: a second click on the first one, landing once
/// the next part asks its own, decides nothing there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_answer_to_one_part_never_decides_the_next_parts_question() {
    let (rig, steps) = refused_both_ways().await;
    let (events, started) = rig.start(steps).await;
    let id = OperationId::from_wire(started.operation_id);
    let skip = |asked| {
        rig.engine
            .resolve_write_conflict(&id, asked, ConflictResolution::Skip, false)
    };
    let first = question(&events, 1).await;
    assert_eq!(skip(first), ConflictResolutionOutcome::Resolved);
    let second = question(&events, 2).await;

    assert_eq!(skip(first), ConflictResolutionOutcome::StaleAnswer);

    let pending = rig.engine.pending_write_conflict(&id).expect("still asking");
    assert_eq!(pending.conflict_id, second);
    assert_eq!(pending.operation_id, id.to_string(), "it names the run");
    assert_eq!(skip(second), ConflictResolutionOutcome::Resolved);
    settled(&events).await;
    let answered: Vec<ConflictId> = events
        .conflicts_resolved
        .lock_ignore_poison()
        .iter()
        .map(|e| e.conflict_id)
        .collect();
    assert_eq!(answered, [first, second], "each taken down once");
    assert_eq!(events.complete.lock_ignore_poison().len(), 1);
}
