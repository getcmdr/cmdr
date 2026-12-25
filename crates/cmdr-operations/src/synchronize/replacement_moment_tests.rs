//! Every moment of a type replacement (#2350): the same run is stopped at its first call to the old
//! entry's drive, its second, and so on to its last, by a crash or a Cancel after each that changes
//! something, or by the drive turning any of them down. ❗ After each, the old entry or its full replacement is under its name, nothing the
//! person had is gone without the whole replacement being there, nothing wears a scratch name, and
//! Cmdr named every other place something ended up (but for the run's own copies, when a crash
//! comes right after they moved out of the way).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::types::OperationId;
use futures_util::StreamExt;

use super::replacement_test_support::{PLACE, Shape, Swap, World};
use super::test_support::settled;
use crate::event_sinks::CollectorEventSink;
use crate::in_flight_temps::Ledger;
use crate::testing::{TestOperationLog, TestOperations};
use crate::transfer::volume::Firing;
use crate::types::{KeptLeftover, WriteOperationError};

/// How many runs go at once: each waits more than it works.
const AT_ONCE: usize = 8;

/// What happens at the chosen call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// The process dies once the call is through.
    Crash,
    /// The person cancelled as the replacement's last file was on its way, and the process dies
    /// once the call is through: counted from the Cancel on, while everything goes back.
    CrashAfterACancel,
    /// The person cancels once the call is through.
    Cancel,
    /// The drive turns the call down, and takes every later one.
    Refusal,
}

type Act = Box<dyn Fn() + Send + Sync>;

/// The old entry's drive, which counts the calls it gets.
struct Counting {
    inner: Arc<dyn Volume>,
    calls: AtomicUsize,
    at: usize,
    stop: Stop,
    /// What a crash or a Cancel is to this run, once the run is on its way.
    act: Arc<OnceLock<Act>>,
    dead: Arc<AtomicBool>,
}

impl Counting {
    fn count(&self, method: &'static str, _paths: Vec<AppPathBuf>, fallible: bool) -> Firing {
        // A process that died makes no more calls; what's still running of it here gets nowhere.
        if self.dead.load(Ordering::SeqCst) {
            return Firing {
                fail: Some(refusal()),
                after: None,
            };
        }
        // What comes before the run's first read touches nothing.
        if self.act.get().is_none() {
            return Firing::default();
        }
        // A crash or a Cancel after a call that only reads is one after the last that didn't.
        if self.stop != Stop::Refusal && !changes_something(method) {
            return Firing::default();
        }
        if self.calls.fetch_add(1, Ordering::SeqCst) + 1 != self.at {
            return Firing::default();
        }
        if self.stop == Stop::Refusal {
            return Firing {
                fail: fallible.then(refusal),
                after: None,
            };
        }
        let act = Arc::clone(&self.act);
        Firing {
            fail: None,
            after: Some(Box::pin(async move { act.get().expect("just seen")() })),
        }
    }
}

fn changes_something(method: &str) -> bool {
    ["create", "write", "delete", "copy", "set_"]
        .iter()
        .any(|verb| method.starts_with(verb))
        || method == "rename"
}

fn refusal() -> VolumeError {
    VolumeError::IoError {
        message: "turned down".into(),
        raw_os_error: None,
    }
}

crate::forward_volume_methods!(impl Volume for Counting, inner => every_other_method; traced by count {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
});

/// Every place an ended run names beside the old entry's own.
fn named_by(events: &CollectorEventSink) -> Vec<String> {
    let complete = events.complete.lock_ignore_poison();
    let cancelled = events.cancelled.lock_ignore_poison();
    let errors = events.errors.lock_ignore_poison();
    let of_errors = errors.iter().filter_map(|event| match &event.error {
        WriteOperationError::OriginalsKeptAside { recovered, .. } => Some(recovered),
        _ => None,
    });
    complete
        .iter()
        .map(|event| &event.kept_aside)
        .chain(cancelled.iter().map(|event| &event.rollback.recovered))
        .chain(of_errors)
        .flatten()
        .map(|kept| kept.kept_at.rsplit('/').next().unwrap_or_default().to_string())
        .collect()
}

/// Every place the next launch names.
fn named_by_the_launch(engine: &TestOperations) -> Vec<String> {
    let notices = engine.events().leftovers_kept.lock_ignore_poison().clone();
    let name = |kept| match kept {
        KeptLeftover::StagingFolder { folder_name } => folder_name,
        KeptLeftover::UnfinishedLanding { kept_name, .. }
        | KeptLeftover::ReplacementUndone { kept_name, .. }
        | KeptLeftover::OriginalKept { kept_name, .. } => kept_name,
    };
    notices.into_iter().map(|notice| name(notice.kept)).collect()
}

/// Files as an entry holds them: each name in it (none for the entry itself), and its bytes.
type Files = &'static [(&'static str, &'static [u8])];

/// Whether every file of `files` is there, whole, under `name`.
async fn holds(swap: &Swap, name: &str, files: Files) -> bool {
    for (rel, bytes) in files {
        let path = if rel.is_empty() {
            name.to_string()
        } else {
            format!("{name}/{rel}")
        };
        if swap.rig.read(swap.to, &path).await.as_deref() != Some(*bytes) {
            return false;
        }
    }
    true
}

/// One run stopped at its call number `at`, looked at once everything settled. Answers whether the
/// run got that far.
async fn stopped_at(world: World, shape: Shape, stop: Stop, at: usize, log: Arc<TestOperationLog>) -> bool {
    let what = format!("{world:?}, {shape:?}, {stop:?} at call {at}");
    let mut swap = Swap::with_log(world, shape, log).await;
    let ledger = swap.rig.engine.stores().ledger().clone();
    // Only a next launch reads the records.
    let data_dir = matches!(stop, Stop::Crash | Stop::CrashAfterACancel).then(|| {
        let data_dir = TestDir::new("synchronize_moments");
        let _ = ledger.launch_in(&data_dir, &swap.rig.engine).wait();
        data_dir
    });
    let inner = Arc::clone(&swap.rig.right);
    let act = Arc::new(OnceLock::new());
    let dead = Arc::new(AtomicBool::new(false));
    let counting = Arc::new(Counting {
        inner: Arc::clone(&inner),
        calls: AtomicUsize::new(0),
        at,
        stop,
        act: Arc::clone(&act),
        dead: Arc::clone(&dead),
    });
    swap.rig.right = Arc::clone(&counting) as Arc<dyn Volume>;
    swap.rig.engine.volumes().register("right", Arc::clone(&swap.rig.right));
    // The run stands still at its first read, before it touches the old entry, until there's
    // something to stop.
    let first = match (stop, shape) {
        (Stop::CrashAfterACancel, _) => swap.last_file(),
        (_, Shape::FolderForAFile) => ("photos/a.jpg", 1),
        (_, Shape::FileForAFolder) => (PLACE, 1),
    };
    let held = swap.stage(swap.from, |staged, swap| {
        staged.holding_open(swap.rig.path(swap.from, first.0), first.1)
    });
    let (events, started) = swap.rig.start(swap.steps.clone()).await;
    held.reached().await;
    let id = OperationId::from_wire(started.operation_id);
    let engine = crate::Operations::clone(&swap.rig.engine);
    if stop == Stop::CrashAfterACancel {
        engine.cancel_write_operation(&id, false);
    }
    let _ = act.set(match stop {
        Stop::Crash | Stop::CrashAfterACancel => Box::new({
            let dead = Arc::clone(&dead);
            move || {
                dead.store(true, Ordering::SeqCst);
                ledger.clone().die();
            }
        }) as Act,
        _ => Box::new(move || engine.cancel_write_operation(&id, false)) as Act,
    });
    held.release();
    settled(&events).await;
    let reached = counting.calls.load(Ordering::SeqCst) >= at;
    swap.rig.right = Arc::clone(&inner);

    let mut named = Vec::new();
    if let Some(data_dir) = &data_dir {
        let next = TestOperations::new();
        next.volumes().register("left", Arc::clone(&swap.rig.left));
        next.volumes().register("right", inner);
        let _ = Ledger::for_test().launch_in(data_dir, &next).wait();
        named = named_by_the_launch(&next);
    } else {
        named.extend(named_by(&events));
    }

    let (old, new): (Files, Files) = match shape {
        Shape::FolderForAFile => (
            &[("", b"the old file")],
            &[("a.jpg", b"new a"), ("deep/b.jpg", b"new b")],
        ),
        Shape::FileForAFolder => (
            &[("one.jpg", b"old one"), ("deep/two.jpg", b"old two")],
            &[("", b"the new file")],
        ),
    };
    let names = swap.names().await;
    let old_is_there = holds(&swap, PLACE, old).await;
    let new_is_there = holds(&swap, PLACE, new).await;
    assert!(
        old_is_there || new_is_there,
        "{what}: neither entry is whole under its name: {names:?}"
    );
    for name in names.iter().filter(|name| *name != PLACE) {
        assert!(!name.contains(".cmdr-"), "{what}: a scratch name stayed: {names:?}");
        // The run's own copies, already out of the way when the process died: no record says so.
        let copies = stop == Stop::CrashAfterACancel && name.contains("(unfinished)");
        assert!(
            copies || named.contains(name),
            "{what}: nobody is told of {name}: {named:?}"
        );
    }
    for name in &named {
        assert!(
            names.contains(name),
            "{what}: {name} is named, and isn't there: {names:?}"
        );
    }
    reached
}

/// Stops the run at every call there is.
async fn at_every_call(world: World, shape: Shape, stop: Stop) {
    let log = Arc::new(TestOperationLog::opened("synchronize_moments"));
    let mut first = 1;
    let mut reached_in_all = 0;
    loop {
        let runs = (first..first + AT_ONCE).map(|at| stopped_at(world, shape, stop, at, Arc::clone(&log)));
        let reached: Vec<bool> = futures_util::stream::iter(runs)
            .buffer_unordered(AT_ONCE)
            .collect()
            .await;
        reached_in_all += reached.iter().filter(|reached| **reached).count();
        if reached.contains(&false) {
            break;
        }
        first += AT_ONCE;
    }
    // Even an old folder's way back is one rename, and a whole run is several calls.
    let fewest = if stop == Stop::CrashAfterACancel { 1 } else { 4 };
    assert!(reached_in_all >= fewest, "too few calls to stop at: {reached_in_all}");
}

macro_rules! moments {
    ($($name:ident: $world:ident, $shape:ident, $stop:ident;)+) => { $(
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn $name() {
            at_every_call(World::$world, Shape::$shape, Stop::$stop).await;
        }
    )+ };
}

moments! {
    a_crash_on_a_server_with_a_folder_for_a_file: Server, FolderForAFile, Crash;
    a_crash_on_a_server_with_a_file_for_a_folder: Server, FileForAFolder, Crash;
    a_crash_on_an_object_store_with_a_folder_for_a_file: ObjectStore, FolderForAFile, Crash;
    a_crash_on_an_object_store_with_a_file_for_a_folder: ObjectStore, FileForAFolder, Crash;
    a_crash_after_a_cancel_on_a_server_with_a_folder_for_a_file: Server, FolderForAFile, CrashAfterACancel;
    a_crash_after_a_cancel_on_a_server_with_a_file_for_a_folder: Server, FileForAFolder, CrashAfterACancel;
    a_crash_after_a_cancel_on_an_object_store_with_a_folder_for_a_file: ObjectStore, FolderForAFile, CrashAfterACancel;
    a_crash_after_a_cancel_on_an_object_store_with_a_file_for_a_folder: ObjectStore, FileForAFolder, CrashAfterACancel;
    a_cancel_on_a_server_with_a_folder_for_a_file: Server, FolderForAFile, Cancel;
    a_cancel_on_a_server_with_a_file_for_a_folder: Server, FileForAFolder, Cancel;
    a_cancel_on_an_object_store_with_a_folder_for_a_file: ObjectStore, FolderForAFile, Cancel;
    a_cancel_on_an_object_store_with_a_file_for_a_folder: ObjectStore, FileForAFolder, Cancel;
    a_refusal_on_a_server_with_a_folder_for_a_file: Server, FolderForAFile, Refusal;
    a_refusal_on_a_server_with_a_file_for_a_folder: Server, FileForAFolder, Refusal;
    a_refusal_on_an_object_store_with_a_folder_for_a_file: ObjectStore, FolderForAFile, Refusal;
    a_refusal_on_an_object_store_with_a_file_for_a_folder: ObjectStore, FileForAFolder, Refusal;
}
