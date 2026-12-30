//! One move door: the local engine runs every local move, whichever start the caller
//! reached it through (typed-core plan TC2a, `docs/specs/typed-core-plan.md`).
//!
//! The window's move used to have two starts, `move_files_start` (the same-`root` local
//! engine) and `start_volume_move` (the router), and the frontend picked. These cells
//! run one fixture through BOTH and demand the two agree on the disk, the events, and
//! the journal, so the router can be the only public door. What may differ is named
//! where it's asserted.
#![cfg(unix)] // The local POSIX disk the starts run on.

use cmdr_fs::volume::{VolumeId, root_volume_id};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_operation_log::store::{open_read_connection, read_operation, read_operation_items};
use cmdr_operation_log::types::{
    EntryType, ExecutionStatus, Initiator, ItemOutcome, OpKind, OperationId, RollbackState, RowRole,
};

use super::conflict_slot::ArmedConflict;
use super::event_sinks::OperationEventSink;
use super::testing::{TestOperationLog, TestOperations, app_path_of, app_paths_of};
use super::types::{
    ConflictInfo, DryRunResult, ReadOnlySide, ScanProgressEvent, TransferLeaves, VolumeCopyConfig, WriteCancelledEvent,
    WriteCompleteEvent, WriteConflictResolvedEvent, WriteErrorEvent, WriteOperationConfig, WriteOperationError,
    WriteOperationStartResult, WriteProgressEvent, WriteSettledEvent, WriteSourceItemDoneEvent,
};

const WAIT: Duration = Duration::from_secs(3);

/// The two starts a window move reached the engine through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Door {
    /// `move_files_start`: the same-`root` local engine, no router.
    Local,
    /// `start_volume_move`: the router, with `root` on both ends.
    Router,
}

const DOORS: [Door; 2] = [Door::Local, Door::Router];

/// An ordered account of what an operation told its listeners, with the noise that
/// legitimately varies run to run (progress frames) left out and repeats collapsed.
#[derive(Default)]
struct TraceSink {
    events: Mutex<Vec<String>>,
    /// The engine whose `retain_failure` the app's terminal side effects call when a
    /// `write-error` goes out; unset for a sink that doesn't keep failures.
    retaining_into: std::sync::OnceLock<crate::Operations>,
}

impl TraceSink {
    fn note(&self, what: impl Into<String>) {
        let what = what.into();
        let mut events = self.events.lock_ignore_poison();
        // `item-done×3`: a run of one kind is one entry with its count.
        if let Some(last) = events.last_mut() {
            let (kind, count) = last.split_once('×').map_or((last.as_str(), 1), |(kind, count)| {
                (kind, count.parse::<usize>().unwrap_or(1))
            });
            if kind == what {
                *last = format!("{kind}×{}", count + 1);
                return;
            }
        }
        events.push(what);
    }

    fn trace(&self) -> Vec<String> {
        self.events.lock_ignore_poison().clone()
    }

    fn has(&self, kind: &str) -> bool {
        self.events
            .lock_ignore_poison()
            .iter()
            .any(|event| event.split('×').next() == Some(kind))
    }

    fn errors(&self) -> Vec<String> {
        self.events
            .lock_ignore_poison()
            .iter()
            .filter(|event| event.starts_with("error"))
            .cloned()
            .collect()
    }
}

impl OperationEventSink for TraceSink {
    fn emit_progress(&self, _event: WriteProgressEvent) {}
    fn emit_complete(&self, event: WriteCompleteEvent) {
        self.note(format!(
            "complete(files={}, skipped={})",
            event.files_processed, event.files_skipped
        ));
    }
    fn emit_cancelled(&self, _event: WriteCancelledEvent) {
        self.note("cancelled");
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        self.note(format!("error({:?})", event.error));
        if let Some(engine) = self.retaining_into.get() {
            engine.retain_unfinished(
                &OperationId::from_wire(event.operation_id.as_str()),
                event.operation_type,
                Some(&event.error),
                event.not_transferred.as_ref(),
            );
        }
    }
    fn emit_conflict(&self, _event: ArmedConflict) {
        self.note("conflict");
    }
    fn emit_conflict_resolved(&self, _event: WriteConflictResolvedEvent) {
        self.note("conflict-resolved");
    }
    fn emit_source_item_done(&self, _event: WriteSourceItemDoneEvent) {
        self.note("item-done");
    }
    fn emit_scan_progress(&self, _event: ScanProgressEvent) {}
    fn emit_scan_conflict(&self, _conflict: ConflictInfo) {}
    fn emit_dry_run_complete(&self, _result: DryRunResult) {}
    fn emit_settled(&self, _event: WriteSettledEvent) {
        self.note("settled");
    }
}

/// `src/` holding `a.txt`, `b.txt`, and a folder `d/` with a file and a nested folder, and
/// a `dest/` folder beside it.
struct Fixture {
    dir: TestDir,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let dir = TestDir::new(label);
        std::fs::create_dir_all(dir.join("src/d/sub")).expect("fixture folders");
        std::fs::create_dir_all(dir.join("dest")).expect("dest");
        std::fs::write(dir.join("src/a.txt"), b"aaa").expect("a");
        std::fs::write(dir.join("src/b.txt"), b"bbbb").expect("b");
        std::fs::write(dir.join("src/d/inner.txt"), b"inner").expect("inner");
        std::fs::write(dir.join("src/d/sub/deep.txt"), b"deep").expect("deep");
        Self { dir }
    }

    fn sources(&self) -> Vec<PathBuf> {
        ["a.txt", "b.txt", "d"]
            .iter()
            .map(|name| self.dir.join("src").join(name))
            .collect()
    }

    fn dest(&self) -> PathBuf {
        self.dir.join("dest")
    }

    /// Every file under `root`, relative and sorted, with its bytes; folders as empty entries.
    fn tree(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        fn walk(dir: &Path, root: &Path, into: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
            let Ok(entries) = cmdr_fs::dir_read::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let relative = path.strip_prefix(root).expect("under the root").to_path_buf();
                if path.is_dir() {
                    into.push((relative, None));
                    walk(&path, root, into);
                } else {
                    into.push((relative, std::fs::read(&path).ok()));
                }
            }
        }
        let mut tree = Vec::new();
        walk(root, root, &mut tree);
        tree.sort();
        tree
    }
}

/// What the operation log kept, without the ids and times that differ per run.
#[derive(Debug, PartialEq)]
struct JournalShape {
    kind: OpKind,
    initiator: Initiator,
    status: ExecutionStatus,
    rollback_state: RollbackState,
    source_volume_id: Option<VolumeId>,
    dest_volume_id: Option<VolumeId>,
    item_count: u64,
    items: Vec<(EntryType, RowRole, String, Option<String>, ItemOutcome)>,
}

/// An engine journaling into a scratch log, with `root` registered as the app does.
fn engine() -> (TestOperations, TestOperationLog) {
    let log = TestOperationLog::new("one_move_door_log");
    let engine = TestOperations::journaling_into(&log);
    engine.register_local_root();
    (engine, log)
}

/// Starts one move through `door`, with the destination as a box would send it.
async fn start_through(
    door: Door,
    engine: &TestOperations,
    events: Arc<TraceSink>,
    sources: &[PathBuf],
    dest: &Path,
    leaves: Option<TransferLeaves>,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    let events: Arc<dyn OperationEventSink> = events;
    match door {
        Door::Local => {
            let config = WriteOperationConfig {
                leaves: leaves.unwrap_or_default(),
                ..WriteOperationConfig::default()
            };
            engine
                .move_files_start(
                    events,
                    app_paths_of(sources),
                    app_path_of(dest),
                    config,
                    vec![],
                    None,
                    Initiator::User,
                    None,
                    None,
                )
                .await
        }
        Door::Router => {
            let config = VolumeCopyConfig {
                leaves: leaves.unwrap_or_default(),
                ..VolumeCopyConfig::default()
            };
            engine
                .start_volume_move(
                    events,
                    root_volume_id(),
                    app_paths_of(sources),
                    root_volume_id(),
                    dest.to_string_lossy().into_owned(),
                    config,
                    Initiator::User,
                    None,
                )
                .await
        }
    }
}

async fn settled(trace: &TraceSink) {
    let waiting = wait_until_async(WAIT, "the move to settle", || trace.has("settled"));
    // A run that never settles says what it did say, rather than only that it timed out.
    if tokio::time::timeout(WAIT + Duration::from_secs(1), waiting)
        .await
        .is_err()
    {
        panic!("the move never settled; it told its listeners {:?}", trace.trace());
    }
}

async fn journal_of(log: &TestOperationLog, op_id: &str) -> JournalShape {
    wait_until_async(WAIT, "the journal row to finish", || {
        open_read_connection(log.db())
            .ok()
            .and_then(|conn| read_operation(&conn, &OperationId::from_wire(op_id)).ok().flatten())
            .is_some_and(|row| row.ended_at.is_some())
    })
    .await;
    let conn = open_read_connection(log.db()).expect("a read connection");
    let row = read_operation(&conn, &OperationId::from_wire(op_id))
        .expect("read")
        .expect("the op row");
    let mut items: Vec<_> = read_operation_items(&conn, &OperationId::from_wire(op_id), 1000)
        .expect("items")
        .into_iter()
        .map(|item| {
            (
                item.entry_type,
                item.row_role,
                item.source_name,
                item.dest_name,
                item.outcome,
            )
        })
        .collect();
    items.sort_by(|a, b| a.2.cmp(&b.2));
    JournalShape {
        kind: row.kind,
        initiator: row.initiator,
        status: row.execution_status,
        rollback_state: row.rollback_state,
        source_volume_id: row.source_volume_id,
        dest_volume_id: row.dest_volume_id,
        item_count: row.item_count,
        items,
    }
}

/// What one whole run left behind.
#[derive(Debug, PartialEq)]
struct Run {
    src_tree: Vec<(PathBuf, Option<Vec<u8>>)>,
    dest_tree: Vec<(PathBuf, Option<Vec<u8>>)>,
    trace: Vec<String>,
    journal: JournalShape,
}

async fn run_plain_move(door: Door, label: &str, dest_name: &str) -> Run {
    let fixture = Fixture::new(label);
    let dest = fixture.dest().join(dest_name);
    let (engine, log) = engine();
    let trace = Arc::new(TraceSink::default());
    let started = start_through(door, &engine, Arc::clone(&trace), &fixture.sources(), &dest, None)
        .await
        .expect("the move starts");
    settled(&trace).await;
    Run {
        src_tree: Fixture::tree(&fixture.dir.join("src")),
        dest_tree: Fixture::tree(&dest),
        trace: trace.trace(),
        journal: journal_of(&log, &started.operation_id).await,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_local_move_lands_the_same_through_both_doors() {
    let local = run_plain_move(Door::Local, "one_door_plain_local", "").await;
    let router = run_plain_move(Door::Router, "one_door_plain_router", "").await;

    assert!(local.src_tree.is_empty(), "everything moved: {:?}", local.src_tree);
    assert_eq!(local.dest_tree.len(), 6, "{:?}", local.dest_tree);
    assert_eq!(local.dest_tree, router.dest_tree, "the disk");
    assert_eq!(local.src_tree, router.src_tree, "the sources");
    assert_eq!(local.trace, router.trace, "the events, in order");
    assert_eq!(local.journal, router.journal, "the journal rows");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_into_a_folder_that_does_not_exist_yet_creates_it_through_both_doors() {
    let local = run_plain_move(Door::Local, "one_door_new_folder_local", "fresh/inside").await;
    let router = run_plain_move(Door::Router, "one_door_new_folder_router", "fresh/inside").await;

    assert_eq!(local.dest_tree.len(), 6, "{:?}", local.dest_tree);
    assert_eq!(local.dest_tree, router.dest_tree);
    assert_eq!(local.trace, router.trace);
    assert_eq!(local.journal, router.journal);
}

/// The default conflict policy is `Stop` on both entries: a name already at the
/// destination asks the person, and nothing is replaced while it waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_default_conflict_policy_asks_through_both_doors() {
    for door in DOORS {
        let fixture = Fixture::new("one_door_conflict_default");
        std::fs::write(fixture.dest().join("a.txt"), b"already here").expect("clash");
        let (engine, _log) = engine();
        let trace = Arc::new(TraceSink::default());
        let started = start_through(
            door,
            &engine,
            Arc::clone(&trace),
            &fixture.sources(),
            &fixture.dest(),
            None,
        )
        .await
        .expect("the move starts");
        wait_until_async(WAIT, "the conflict question", || trace.has("conflict")).await;
        assert_eq!(
            std::fs::read(fixture.dest().join("a.txt")).expect("the clash"),
            b"already here",
            "{door:?}: nothing is replaced while the question waits"
        );
        engine.cancel_write_operation(&OperationId::from_wire(started.operation_id), false);
        settled(&trace).await;
    }
}

/// A new name for the landing rides the config on both entries, and a list that can't be
/// named one-to-one is refused before anything moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leaf_name_for_three_sources_is_refused_before_anything_moves_through_both_doors() {
    let mut refusals = Vec::new();
    for door in DOORS {
        let fixture = Fixture::new("one_door_leaf_refusal");
        let (engine, _log) = engine();
        let trace = Arc::new(TraceSink::default());
        let refused = start_through(
            door,
            &engine,
            Arc::clone(&trace),
            &fixture.sources(),
            &fixture.dest(),
            Some(TransferLeaves::single("renamed.txt")),
        )
        .await;
        assert!(refused.is_err(), "{door:?}: {refused:?}");
        assert_eq!(
            fixture.sources().iter().filter(|s| s.exists()).count(),
            3,
            "{door:?}: nothing moved"
        );
        refusals.push(std::mem::discriminant(&refused.unwrap_err()));
    }
    assert_eq!(refusals[0], refusals[1], "the same refusal kind");
}

/// A single source can take a new name on both entries.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leaf_name_for_one_source_lands_through_both_doors() {
    for door in DOORS {
        let fixture = Fixture::new("one_door_leaf_ok");
        let (engine, _log) = engine();
        let trace = Arc::new(TraceSink::default());
        let sources = vec![fixture.dir.join("src/a.txt")];
        start_through(
            door,
            &engine,
            Arc::clone(&trace),
            &sources,
            &fixture.dest(),
            Some(TransferLeaves::single("renamed.txt")),
        )
        .await
        .expect("the move starts");
        settled(&trace).await;
        assert_eq!(
            std::fs::read(fixture.dest().join("renamed.txt")).expect("landed under the new name"),
            b"aaa",
            "{door:?}"
        );
        assert!(!fixture.dir.join("src/a.txt").exists(), "{door:?}");
    }
}

/// Never the person's own home folder (`home_folder.rs`), on both entries.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_home_folder_is_refused_through_both_doors() {
    for door in DOORS {
        let root = TestDir::new("one_door_home");
        let home = root.join("Users/me");
        std::fs::create_dir_all(&home).expect("home");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("destination");
        let home_for_engine = home.clone();
        let engine = TestOperations::with(|builder| builder.home_folder(home_for_engine));
        engine.register_local_root();
        let trace = Arc::new(TraceSink::default());
        let refused = start_through(door, &engine, trace, std::slice::from_ref(&home), &elsewhere, None).await;
        assert!(
            matches!(refused, Err(WriteOperationError::HomeFolder { .. })),
            "{door:?}: {refused:?}"
        );
        assert!(home.exists(), "{door:?}: nothing moved");
    }
}

/// A move that failed, with a way to start again: `a.txt` in `src/` and `c.txt` in a folder
/// the rename can't leave until it's unlocked, in the order `locked_first` says (the engine
/// moves in the order it's given). Returns the fixture, the engine, the sink, and the failed
/// operation's id, with the folder unlocked again and the failure retained as the app's
/// terminal side effects do.
async fn failed_router_move(locked_first: bool) -> (Fixture, TestOperations, Arc<TraceSink>, String) {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("one_door_retry");
    let locked = fixture.dir.join("locked");
    std::fs::create_dir_all(&locked).expect("locked folder");
    std::fs::write(locked.join("c.txt"), b"ccc").expect("c");
    let (a, c) = (fixture.dir.join("src/a.txt"), locked.join("c.txt"));
    let sources = if locked_first { vec![c, a] } else { vec![a, c] };
    // A source's folder that refuses the rename: that item fails.
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).expect("lock");
    let (engine, _log) = engine();
    let trace = Arc::new(TraceSink::default());
    let _ = trace.retaining_into.set((*engine).clone());
    let started = start_through(
        Door::Router,
        &engine,
        Arc::clone(&trace),
        &sources,
        &fixture.dest(),
        None,
    )
    .await
    .expect("the move starts");
    settled(&trace).await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).expect("unlock");
    assert_eq!(trace.errors().len(), 1, "the locked item fails: {:?}", trace.trace());
    (fixture, engine, trace, started.operation_id)
}

async fn retry_and_wait(engine: &TestOperations, trace: &TraceSink, operation_id: String) {
    let retried = engine
        .retry_failed_operation(&OperationId::from_wire(operation_id))
        .await
        .expect("a router move keeps a way to start again");
    assert!(
        matches!(retried, crate::RetryOutcome::Started { .. }),
        "the failed move offers Retry: {retried:?}"
    );
    wait_until_async(WAIT, "the retry to end", || {
        trace.trace().iter().filter(|event| event.as_str() == "settled").count() == 2
    })
    .await;
}

/// A failed move keeps a way to start again on the router (the queue's Retry); the local
/// door never had one. A move that failed before it moved anything finishes in full.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_router_move_that_moved_nothing_retries_in_full() {
    if cmdr_fs::testing::is_root() {
        return; // Root ignores the locked folder's 0o500, so nothing fails and there's no retry to test.
    }
    let (fixture, engine, trace, operation_id) = failed_router_move(true).await;
    assert!(
        !fixture.dest().join("a.txt").exists(),
        "nothing moved: {:?}",
        trace.trace()
    );

    retry_and_wait(&engine, &trace, operation_id).await;

    assert_eq!(
        trace.errors().len(),
        1,
        "the retry itself ends clean: {:?}",
        trace.trace()
    );
    assert_eq!(std::fs::read(fixture.dest().join("a.txt")).expect("a landed"), b"aaa");
    assert_eq!(std::fs::read(fixture.dest().join("c.txt")).expect("c landed"), b"ccc");
}

/// A retry is a NEW start, over the sources the original left: one that failed after moving
/// some finds those gone and moves only the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_router_move_that_moved_some_retries_only_what_is_left() {
    if cmdr_fs::testing::is_root() {
        return; // Root ignores the locked folder's 0o500, so nothing fails and there's no retry to test.
    }
    let (fixture, engine, trace, operation_id) = failed_router_move(false).await;
    assert!(
        fixture.dest().join("a.txt").exists(),
        "the first item moved: {:?}",
        trace.trace()
    );

    retry_and_wait(&engine, &trace, operation_id).await;

    assert_eq!(
        trace.errors().len(),
        1,
        "the retry itself ends clean: {:?}",
        trace.trace()
    );
    assert_eq!(std::fs::read(fixture.dest().join("a.txt")).expect("a stays"), b"aaa");
    assert_eq!(std::fs::read(fixture.dest().join("c.txt")).expect("c landed"), b"ccc");
}

/// A retry with nothing left to move refuses typed, and the failed row keeps its Retry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_with_every_source_gone_refuses_typed() {
    if cmdr_fs::testing::is_root() {
        return; // Root ignores the locked folder's 0o500, so nothing fails and there's no retry to test.
    }
    let (fixture, engine, _trace, operation_id) = failed_router_move(false).await;
    std::fs::remove_file(fixture.dir.join("locked/c.txt")).expect("c is gone");
    std::fs::remove_file(fixture.dest().join("a.txt")).expect("a is gone from where the retry looks");
    // a.txt left its source when it moved, so every source is now missing.
    let refused = engine
        .retry_failed_operation(&OperationId::from_wire(operation_id))
        .await;
    assert!(
        matches!(refused, Err(WriteOperationError::SourceNotFound { .. })),
        "{refused:?}"
    );
}

/// A local move and a boot-disk delete share the disk's one lane: a delete started while a
/// move holds it waits Queued, and the move's own lane is the boot volume's real
/// `Volume::lane_key()`, the key a copy takes too. (Before, a plain move reserved lane `root`
/// and a boot-disk delete `root` too; moving the move to `/` without moving the delete let
/// "trash X/a, then move X" run at once.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_boot_disk_delete_waits_behind_a_running_local_move() {
    use crate::types::LifecycleStatus;
    let fixture = Fixture::new("one_door_lane");
    std::fs::write(fixture.dest().join("a.txt"), b"already here").expect("clash");
    let (engine, _log) = engine();
    // The move parks on its clash under the default `Stop`, holding its lanes.
    let trace = Arc::new(TraceSink::default());
    let moving = start_through(
        Door::Router,
        &engine,
        Arc::clone(&trace),
        &fixture.sources(),
        &fixture.dest(),
        None,
    )
    .await
    .expect("the move starts");
    wait_until_async(WAIT, "the move to ask", || trace.has("conflict")).await;

    let deleting_trace = Arc::new(TraceSink::default());
    let deleting = engine
        .delete_files_start(
            Arc::clone(&deleting_trace) as Arc<dyn OperationEventSink>,
            app_paths_of(&[fixture.dir.join("src/zzz-unrelated.txt")]),
            WriteOperationConfig::default(),
            None,
            Initiator::User,
            None,
        )
        .await
        .expect("the delete starts");
    assert_eq!(
        engine
            .manager()
            .lifecycle_status(&OperationId::from_wire(deleting.operation_id.clone())),
        Some(LifecycleStatus::Queued),
        "the delete waits for the disk the move holds"
    );
    assert!(!deleting_trace.has("settled"));

    engine.cancel_write_operation(&OperationId::from_wire(moving.operation_id), false);
    settled(&trace).await;
    engine.cancel_write_operation(&OperationId::from_wire(deleting.operation_id), false);
}

/// A copy parked on its clash holds the boot volume's own lane. A second move waits behind it;
/// a delete (which reserves `root` alone) runs at once, as a trash of one file shouldn't wait
/// for a long copy. And a move holds BOTH lanes, so it waits for copies and for deletes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_boot_disk_move_waits_behind_a_copy_but_a_delete_does_not() {
    use crate::types::LifecycleStatus;
    let fixture = Fixture::new("one_door_copy_lane");
    std::fs::write(fixture.dest().join("a.txt"), b"already here").expect("clash");
    std::fs::write(fixture.dir.join("src/gone.txt"), b"to delete").expect("file to delete");
    let (engine, _log) = engine();
    let copy_trace = Arc::new(TraceSink::default());
    let copying = engine
        .start_volume_copy(
            Arc::clone(&copy_trace) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            app_paths_of(fixture.sources()),
            root_volume_id(),
            fixture.dest().to_string_lossy().into_owned(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("the copy starts");
    wait_until_async(WAIT, "the copy to ask", || copy_trace.has("conflict")).await;

    // A delete shares no lane with a copy: it runs to its end while the copy waits on its answer.
    let delete_trace = Arc::new(TraceSink::default());
    engine
        .delete_files_start(
            Arc::clone(&delete_trace) as Arc<dyn OperationEventSink>,
            app_paths_of(&[fixture.dir.join("src/gone.txt")]),
            WriteOperationConfig::default(),
            None,
            Initiator::User,
            None,
        )
        .await
        .expect("the delete starts");
    settled(&delete_trace).await;
    assert!(
        !fixture.dir.join("src/gone.txt").exists(),
        "the delete ran during the copy"
    );

    // A move holds the copy's lane too, so it waits.
    let move_trace = Arc::new(TraceSink::default());
    let moving = start_through(
        Door::Router,
        &engine,
        Arc::clone(&move_trace),
        &[fixture.dir.join("src/b.txt")],
        &fixture.dir.join("elsewhere"),
        None,
    )
    .await
    .expect("the move starts");
    assert_eq!(
        engine
            .manager()
            .lifecycle_status(&OperationId::from_wire(moving.operation_id.clone())),
        Some(LifecycleStatus::Queued),
        "the move waits behind the copy"
    );

    // The waiting move first: once the copy lets the lane go, the move could start and make
    // `elsewhere` again after the fixture's folder is removed.
    engine.cancel_write_operation(&OperationId::from_wire(moving.operation_id), false);
    engine.cancel_write_operation(&OperationId::from_wire(copying.operation_id), false);
    settled(&copy_trace).await;
}

/// A source the volume can't tell about (a folder it may not enter) is `Unknown`, not gone:
/// the retry keeps it for its own start to answer, rather than dropping it and finishing "clean".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_keeps_a_source_it_cannot_tell_about() {
    if cmdr_fs::testing::is_root() {
        return; // Root ignores the locked folder's 0o500, so nothing fails and there's no retry to test.
    }
    use std::os::unix::fs::PermissionsExt;
    let (fixture, engine, trace, operation_id) = failed_router_move(true).await;
    let locked = fixture.dir.join("locked");
    // Only the locked source remains in the recipe after `a.txt` is removed from the picture.
    std::fs::remove_file(fixture.dir.join("src/a.txt")).ok();
    std::fs::remove_file(fixture.dest().join("a.txt")).ok();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("close the folder");
    let retried = engine
        .retry_failed_operation(&OperationId::from_wire(operation_id))
        .await;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).expect("reopen");
    assert!(
        matches!(retried, Ok(crate::RetryOutcome::Started { .. })),
        "kept, so the retry starts and says why it can't: {retried:?} {:?}",
        trace.trace()
    );
}

/// A route that serves a path read-only (a `.git` view, a restic snapshot, an archive inside
/// one, an archive inside an archive) refuses a move OUT of it by its source and INTO it by
/// its destination, naming the route's own volume, before anything starts. Nothing moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_only_route_refuses_a_move_by_the_side_it_touches() {
    use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume};

    for kind in [
        RoutedKind::GitPortal,
        RoutedKind::Restic,
        RoutedKind::ArchiveInSnapshot,
        RoutedKind::NestedArchive,
    ] {
        for side in [ReadOnlySide::Source, ReadOnlySide::Destination] {
            let fixture = Fixture::new("one_door_read_only_route");
            let view = fixture.dir.join("view");
            let (engine, _log) = engine();
            let routed: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Read-only view"));
            engine.volumes().route(&app_path_of(&view), kind, routed);
            let (sources, dest) = match side {
                ReadOnlySide::Source => (vec![view.join("x.txt")], fixture.dest()),
                ReadOnlySide::Destination => (vec![fixture.dir.join("src/a.txt")], view.join("inside")),
            };

            let refused = start_through(
                Door::Router,
                &engine,
                Arc::new(TraceSink::default()),
                &sources,
                &dest,
                None,
            )
            .await;

            match refused {
                Err(WriteOperationError::ReadOnlyDevice {
                    side: refused_side,
                    device_name,
                    ..
                }) => {
                    assert_eq!(refused_side, side, "{kind:?}");
                    assert_eq!(device_name.as_deref(), Some("Read-only view"), "{kind:?}/{side:?}");
                }
                other => panic!("{kind:?}/{side:?}: expected the read-only refusal, got {other:?}"),
            }
            assert!(
                fixture.dir.join("src/a.txt").exists(),
                "{kind:?}/{side:?}: nothing moved"
            );
            assert!(
                !view.exists(),
                "{kind:?}/{side:?}: nothing was written into the view's place"
            );
        }
    }
}

/// A restic repo whose folder the route can't decide on (its listing failed or outran its
/// deadline) reads as the drive for a read, but a move INTO it refuses: a write there could put a
/// real `Browse snapshots` folder inside someone's repo. A move OUT of a view it can't confirm
/// finds no such file on the drive, so nothing moves. (The window's old check, which read the
/// folder with I/O, passed an undecided folder; the router now refuses it.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_into_an_undecided_restic_view_refuses() {
    use cmdr_fs::volume::RoutedKind;
    let fixture = Fixture::new("one_door_restic_undecided");
    let view = fixture.dir.join("repo/Browse snapshots");
    let (engine, _log) = engine();
    engine
        .volumes()
        .undecided_route(&app_path_of(&view), RoutedKind::Restic);
    let refused = start_through(
        Door::Router,
        &engine,
        Arc::new(TraceSink::default()),
        &[fixture.dir.join("src/a.txt")],
        &view.join("latest"),
        None,
    )
    .await;
    assert!(
        matches!(
            &refused,
            Err(WriteOperationError::ReadOnlyDevice { side: ReadOnlySide::Destination, device_name: None, path })
                if path.ends_with("Browse snapshots/latest")
        ),
        "names the folder the person typed and no device, so the boot disk isn't called read-only: {refused:?}"
    );
    assert!(fixture.dir.join("src/a.txt").exists(), "nothing moved");
    assert!(!view.exists(), "nothing was created inside the repo");
}

/// The same for an archive nobody could confirm (the server dropped the question, or a share
/// outran its deadline): nothing may be put beside or into what may be an archive, neither at
/// its root nor inside it. It says the connection is why, since the folder itself is fine and
/// trying again is what helps.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_into_an_undecided_archive_refuses() {
    use cmdr_fs::volume::RoutedKind;
    for inner in ["", "docs"] {
        let fixture = Fixture::new("one_door_archive_undecided");
        let archive = fixture.dir.join("photos.zip");
        let (engine, _log) = engine();
        engine
            .volumes()
            .undecided_route(&app_path_of(&archive), RoutedKind::Archive);
        let refused = start_through(
            Door::Router,
            &engine,
            Arc::new(TraceSink::default()),
            &[fixture.dir.join("src/a.txt")],
            &if inner.is_empty() {
                archive.clone()
            } else {
                archive.join(inner)
            },
            None,
        )
        .await;
        assert!(
            matches!(&refused, Err(WriteOperationError::ConnectionInterrupted { path }) if path.contains("photos.zip")),
            "{inner:?}: {refused:?}"
        );
        assert!(fixture.dir.join("src/a.txt").exists(), "{inner:?}: nothing moved");
        assert!(!archive.exists(), "{inner:?}: nothing was created in its place");
    }
}

/// A new archive is a write too, so it lands inside nothing the routes couldn't decide on. The
/// undecided archive's own path is the file it replaces, on its drive, and stays allowed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compress_into_an_undecided_place_refuses() {
    use cmdr_fs::volume::RoutedKind;
    for (kind, place, new_archive, refused) in [
        (
            RoutedKind::Restic,
            "repo/Browse snapshots",
            "repo/Browse snapshots/new.zip",
            true,
        ),
        (RoutedKind::Archive, "photos.zip", "photos.zip/new.zip", true),
        (RoutedKind::Archive, "photos.zip", "photos.zip", false),
    ] {
        let fixture = Fixture::new("one_door_compress_undecided");
        let place = fixture.dir.join(place);
        let (engine, _log) = engine();
        engine.volumes().undecided_route(&app_path_of(&place), kind);
        let started = engine
            .start_volume_compress(
                Arc::new(TraceSink::default()),
                root_volume_id(),
                vec![app_path_of(&fixture.dir.join("src/a.txt"))],
                root_volume_id(),
                app_path_of(&fixture.dir.join(new_archive)).wire().into_owned(),
                VolumeCopyConfig::default(),
                None,
                Initiator::User,
            )
            .await;
        assert_eq!(started.is_err(), refused, "{kind:?} at {new_archive}: {started:?}");
        assert!(!refused || !place.exists(), "{kind:?}: nothing was created there");
    }
}

/// A move across a real filesystem boundary under one root. Needs a real second
/// filesystem, so it attaches an HFS+ image: `#[ignore]`d like the other disk-image
/// cells (`transfer/real_image.rs`), run by hand with
/// `cargo nextest run -p cmdr-operations --run-ignored only -E 'test(one_move_door_tests::across_a_real_filesystem)'`.
#[cfg(target_os = "macos")]
mod across_a_real_filesystem {
    use super::*;
    use cmdr_fs::testing::disk_images::{DiskImage, DiskImageSession, ImageSpec};

    async fn move_onto_the_image(door: Door) -> (Result<(), WriteOperationError>, Vec<String>, bool) {
        let session = DiskImageSession::acquire();
        let image = DiskImage::attach(&session, ImageSpec::Hfs).expect("attach an HFS+ image");
        let landing = image.volumes()[0].mount_point.join("incoming");
        let fixture = Fixture::new("one_door_cross_fs");
        let (engine, _log) = engine();
        let trace = Arc::new(TraceSink::default());
        let started = start_through(door, &engine, Arc::clone(&trace), &fixture.sources(), &landing, None).await;
        let outcome = match started {
            Ok(_) => {
                settled(&trace).await;
                if trace.errors().is_empty() {
                    Ok(())
                } else {
                    Err(WriteOperationError::IoError {
                        path: landing.to_string_lossy().into_owned(),
                        message: trace.errors().join("; ").into(),
                    })
                }
            }
            Err(error) => Err(error),
        };
        let landed = landing.join("a.txt").exists() && landing.join("d/sub/deep.txt").exists();
        let source_left = fixture.dir.join("src/a.txt").exists();
        assert!(!(landed && source_left), "a move never leaves both copies");
        (outcome, trace.trace(), landed)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "attaches a real HFS+ disk image via hdiutil; run with --run-ignored"]
    async fn the_local_door_copies_and_deletes() {
        let (outcome, trace, landed) = move_onto_the_image(Door::Local).await;
        assert!(outcome.is_ok(), "{outcome:?} {trace:?}");
        assert!(landed);
    }

    /// The agent's approved move, and any other caller of the router, across two
    /// filesystems under one root: it copies, as the person's move does.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "attaches a real HFS+ disk image via hdiutil; run with --run-ignored"]
    async fn the_router_door_copies_and_deletes_too() {
        let (outcome, trace, landed) = move_onto_the_image(Door::Router).await;
        assert!(outcome.is_ok(), "{outcome:?} {trace:?}");
        assert!(landed, "the files landed on the other filesystem");
    }
}
