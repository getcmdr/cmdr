//! Tests for `cleanup.rs`: the three ways this directory is allowed to remove
//! something, and the two that must never take more than one node.
//!
//! Rollback and the single-node prunes come first, `remove_tree` (the one that
//! recurses) last.
//!
//! A `#[path]` child of `cleanup`, so `super::` here is `cleanup` and
//! `super::super::` is `volume` (the one-level-shallower rule every `*_tests.rs`
//! in this directory follows).

use super::super::held_volume::{HeldVolume, busy_error};
use super::super::stats_through_links::StatsThroughLinks;
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::in_flight_temps::{self, Ledger, VolumeHome};
use crate::outage_slot::{CleanupPolicy, OutagePolicy};
use crate::reversal_test_support::WaitWatcher;
use crate::testing::TestOperations;
use crate::transfer::outage_volume_test_support::OutageVolume;
use crate::types::{CancelRollback, CancelRollbackOutcome, StagedLeftoverFate, StagedLeftovers};
use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppName, PathArithmetic, PathFlavor};
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::InMemoryVolume;
use std::path::Path;
use std::path::PathBuf;

/// A stop's background cleanup at a test's pace: a dial that gives up fast, and
/// a wait long enough for a cell to bring the share back inside it.
const QUICK_CLEANUP: CleanupPolicy = CleanupPolicy {
    inline_budget: Duration::from_secs(5),
    wait: Duration::from_secs(10),
    retry_after: Duration::from_millis(20),
    late_landing_recheck: Duration::from_millis(20),
};
const QUICK_OUTAGE: OutagePolicy = OutagePolicy {
    budget: Duration::from_secs(30),
    cadence: &[Duration::from_millis(10)],
    poll_every: Duration::from_millis(5),
    attempt_timeout: Duration::from_millis(200),
};
const WAIT: Duration = Duration::from_secs(5);

fn make_state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(
        engine
            .new_operation_state(Duration::from_millis(50))
            .with_cleanup_policy(QUICK_CLEANUP),
    )
}

/// A stopped operation writing to `volume_id`, recording into `ledger`, whose
/// stop has `temp` left in flight: what a task the drain's deadline dropped
/// mid-write leaves.
fn stopped_with_a_temp_on(
    engine: &TestOperations,
    ledger: &Ledger,
    volume_id: &str,
    temp: &AppPath,
) -> Arc<WriteOperationState> {
    let state = Arc::new(
        engine
            .new_operation_state(Duration::from_millis(50))
            .with_journal_volumes(test_volume_id("cleanup-test-source"), test_volume_id(volume_id))
            .with_in_flight_ledger(ledger.clone())
            .with_outage_policy(QUICK_OUTAGE)
            .with_cleanup_policy(QUICK_CLEANUP),
    );
    in_flight_temps::track_temp(&state, Some(VolumeHome::new(&test_volume_id(volume_id))), temp);
    state
}

/// A NAS behind an [`OutageVolume`], named the way the leftover line names it.
fn nas(lane: &str) -> (Arc<InMemoryVolume>, Arc<OutageVolume>, Arc<dyn Volume>) {
    let inner = Arc::new(InMemoryVolume::new("Testnas"));
    let nas = OutageVolume::wrap(Arc::clone(&inner), lane);
    let volume: Arc<dyn Volume> = Arc::clone(&nas) as Arc<dyn Volume>;
    (inner, nas, volume)
}

fn leftover(fate: StagedLeftoverFate, example_name: &str, volume_name: &str) -> StagedLeftovers {
    StagedLeftovers {
        fate,
        count: 1,
        example_name: example_name.to_string(),
        volume_name: volume_name.to_string(),
    }
}

/// Runs a rollback over the given ledger of complete volume files, and reports
/// what it managed.
///
/// Each entry is recorded with the size the backend reports right now, which is
/// what a copy that just wrote the file would have recorded — so the reversal's
/// recheck sees an undisturbed destination.
async fn roll_back(
    engine: &TestOperations,
    volume: &Arc<dyn Volume>,
    copied_paths: &[PathBuf],
    created_dirs: &[PathBuf],
) -> CancelRollback {
    let mut ledger: Vec<WrittenFile<AppPathBuf>> = Vec::new();
    for path in copied_paths {
        let path = crate::testing::app_path_of(path);
        let size = volume.get_metadata(&path).await.ok().and_then(|e| e.size).unwrap_or(0);
        ledger.push(WrittenFile::volume_at(path, size));
    }
    let created_dirs: Vec<AppPathBuf> = created_dirs
        .iter()
        .map(|dir| crate::testing::app_path_of(dir))
        .collect();
    roll_back_ledger(engine, volume, ledger, &created_dirs).await
}

/// [`roll_back`] over a ledger the cell built.
async fn roll_back_ledger(
    engine: &TestOperations,
    volume: &Arc<dyn Volume>,
    ledger: Vec<WrittenFile<AppPathBuf>>,
    created_dirs: &[AppPathBuf],
) -> CancelRollback {
    let (state, events) = (make_state(engine), CollectorEventSink::new());
    roll_back_telling(&state, &events, volume, ledger, created_dirs).await
}

/// [`roll_back_ledger`] for the operation behind `state`, telling `events`.
async fn roll_back_telling(
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    volume: &Arc<dyn Volume>,
    mut ledger: Vec<WrittenFile<AppPathBuf>>,
    created_dirs: &[AppPathBuf],
) -> CancelRollback {
    volume_rollback_with_progress(
        volume,
        &mut ledger,
        created_dirs,
        events,
        &OperationId::from_wire("cleanup-tests-op"),
        &WindDown::of(state),
        1,
        1,
        1,
        1,
    )
    .await
    .into_cancel_rollback()
}

/// A directory that reaches `copied_paths` by mistake costs a leftover, never the
/// user's files: the rollback loop removes one file node per entry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rollback_leaves_a_directory_in_copied_paths_alone() {
    let engine = TestOperations::new();
    let vol = Arc::new(InMemoryVolume::new("Dest"));
    vol.create_directory(app_path!("/album")).await.unwrap();
    vol.create_file(app_path!("/album/keep-me.jpg"), b"the user's own file")
        .await
        .unwrap();
    let volume: Arc<dyn Volume> = vol.clone();

    let report = roll_back(&engine, &volume, &[PathBuf::from("/album")], &[]).await;

    assert_eq!(
        report.outcome,
        CancelRollbackOutcome::PartiallyRolledBack,
        "rollback runs to the end even when a path refuses, and says so"
    );
    assert!(
        vol.exists(app_path!("/album/keep-me.jpg")).await,
        "rollback must delete the files this op wrote, never a directory's contents"
    );
}

/// A file the copy wrote still goes, and one that's already gone is not a
/// failure worth logging: the sweep's job is "make sure this isn't there".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rollback_removes_the_files_the_copy_wrote() {
    let engine = TestOperations::new();
    let vol = Arc::new(InMemoryVolume::new("Dest"));
    vol.create_directory(app_path!("/album")).await.unwrap();
    vol.create_file(app_path!("/album/ours.jpg"), b"we wrote this")
        .await
        .unwrap();
    vol.create_file(app_path!("/album/keep-me.jpg"), b"the user's own file")
        .await
        .unwrap();
    let volume: Arc<dyn Volume> = vol.clone();

    roll_back(
        &engine,
        &volume,
        &[
            PathBuf::from("/album/ours.jpg"),
            PathBuf::from("/album/never-landed.jpg"),
        ],
        &[],
    )
    .await;

    assert!(!vol.exists(app_path!("/album/ours.jpg")).await);
    assert!(vol.exists(app_path!("/album/keep-me.jpg")).await);
}

/// A destination the backend now reports at a different size is left where it
/// is, while its unchanged neighbour still goes. On a volume the size IS the
/// identity: no backend but the local filesystem offers a node id.
///
/// The wrong size comes from `InMemoryVolume::set_reported_size`, the named
/// fixture for exactly this, ❌ never a hand-rolled forwarder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rollback_leaves_a_file_the_backend_now_reports_at_another_size() {
    let engine = TestOperations::new();
    let vol = Arc::new(InMemoryVolume::new("Dest"));
    vol.create_directory(app_path!("/album")).await.unwrap();
    vol.create_file(app_path!("/album/ours.jpg"), b"we wrote this")
        .await
        .unwrap();
    vol.create_file(app_path!("/album/theirs.jpg"), b"we wrote this too")
        .await
        .unwrap();
    let volume: Arc<dyn Volume> = vol.clone();

    // The ledger as the copy left it: each file with the size it landed with.
    let mut ledger = Vec::new();
    for name in ["ours.jpg", "theirs.jpg"] {
        let path = PathBuf::from(format!("/album/{name}"));
        let size = volume
            .get_metadata(&crate::testing::app_path_of(&path))
            .await
            .unwrap()
            .size
            .unwrap();
        ledger.push(WrittenFile::volume_at(crate::testing::app_path_of(&path), size));
    }
    // Something else changes one of them while the copy was running.
    vol.set_reported_size(Path::new("/album/theirs.jpg"), 4096);

    let events = CollectorEventSink::new();
    let state = make_state(&engine);
    let report = volume_rollback_with_progress(
        &volume,
        &mut ledger,
        &[],
        &events,
        &OperationId::from_wire("cleanup-tests-op"),
        &WindDown::of(&state),
        2,
        30,
        2,
        30,
    )
    .await
    .into_cancel_rollback();

    assert!(
        vol.exists(app_path!("/album/theirs.jpg")).await,
        "a file the backend reports differently must survive the reversal"
    );
    assert!(
        !vol.exists(app_path!("/album/ours.jpg")).await,
        "one changed file must not stop the reversal removing its neighbours"
    );
    assert_eq!(report.outcome, CancelRollbackOutcome::PartiallyRolledBack);
    assert_eq!(report.reversed, 1);
    assert_eq!(report.skips.len(), 1);
    assert_eq!(report.skips[0].reason, SkipReason::Drift);
    assert_eq!(report.skips[0].example_name, "theirs.jpg");
}

/// **The second destructive one, against a backend that lies.** The created-dirs
/// prune has to establish emptiness ITSELF.
///
/// Every shipping backend refuses to delete a non-empty directory, and a
/// conformance assertion keeps them honest — but a guard that survives only
/// because a promise held breaks the day someone writes a new `Volume`. The
/// user's file here got into a created dir through the one window that allows
/// it (a TOCTOU race against another writer), and it must survive regardless of
/// what `delete` would have done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn created_dir_prune_checks_emptiness_itself_even_on_a_recursive_backend() {
    use super::super::cleanup_test_support::RecursiveDeleteVolume;

    let engine = TestOperations::new();

    let inner = Arc::new(InMemoryVolume::new("Dest"));
    inner.create_directory(app_path!("/album")).await.unwrap();
    inner
        .create_file(app_path!("/album/keep-me.jpg"), b"the user's own file")
        .await
        .unwrap();
    let volume: Arc<dyn Volume> = RecursiveDeleteVolume::wrapping(Arc::clone(&inner));

    roll_back(&engine, &volume, &[], &[PathBuf::from("/album")]).await;

    assert!(
        inner.exists(app_path!("/album/keep-me.jpg")).await,
        "the prune must list the directory before deleting it, not trust the backend to refuse"
    );
}

/// A created dir that really is empty still goes, on that same lying backend:
/// the emptiness check must not overshoot into "never prune anything".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn created_dir_prune_still_removes_an_empty_directory() {
    use super::super::cleanup_test_support::RecursiveDeleteVolume;

    let engine = TestOperations::new();

    let inner = Arc::new(InMemoryVolume::new("Dest"));
    inner.create_directory(app_path!("/album")).await.unwrap();
    inner.create_directory(app_path!("/album/raw")).await.unwrap();
    let volume: Arc<dyn Volume> = RecursiveDeleteVolume::wrapping(Arc::clone(&inner));

    // Creation order is shallowest-first; the prune walks it in reverse, so the
    // leaf empties before its parent is tried.
    roll_back(
        &engine,
        &volume,
        &[],
        &[PathBuf::from("/album"), PathBuf::from("/album/raw")],
    )
    .await;

    assert!(!inner.exists(app_path!("/album/raw")).await);
    assert!(!inner.exists(app_path!("/album")).await);
}

// ── Something else holds an item ───────────────────────────────────────────

/// `/album` with `held.jpg` and `free.jpg`, five bytes each.
async fn held_album() -> Arc<InMemoryVolume> {
    let inner = Arc::new(InMemoryVolume::new("Dest"));
    inner.create_directory(app_path!("/album")).await.unwrap();
    for path in [app_path!("/album/free.jpg"), app_path!("/album/held.jpg")] {
        inner.create_file(path, b"photo").await.unwrap();
    }
    inner
}

fn five_bytes_at(path: &AppPath) -> WrittenFile<AppPathBuf> {
    WrittenFile::volume_at(path.to_owned(), 5)
}

/// Reverses [`held_album`] through `volume`; `held.jpg` is newest, so it's tried first.
async fn reverse_held_album(engine: &TestOperations, volume: Arc<HeldVolume>) -> CancelRollback {
    let volume: Arc<dyn Volume> = volume;
    let ledger = [app_path!("/album/free.jpg"), app_path!("/album/held.jpg")].map(five_bytes_at);
    roll_back_ledger(engine, &volume, ledger.to_vec(), &[app_path!("/album").to_owned()]).await
}

/// A file held past the half second is named until the wait is over, and a shorter hold says
/// nothing.
#[tokio::test(start_paused = true)]
async fn a_volume_file_in_use_for_longer_is_named_until_the_wait_is_over() {
    let engine = TestOperations::new();
    for (tries, lines) in [(1, vec![]), (3, vec![]), (4, vec!["held.jpg", "-"])] {
        let inner = held_album().await;
        let volume: Arc<dyn Volume> =
            Arc::new(HeldVolume::over(&inner).holding("/album/held.jpg", tries, busy_error()));
        let ledger = [app_path!("/album/free.jpg"), app_path!("/album/held.jpg")].map(five_bytes_at);
        let (state, events) = (make_state(&engine), WaitWatcher::new(|| {}));

        roll_back_telling(&state, &events, &volume, ledger.to_vec(), &[]).await;

        assert_eq!(events.lines(), lines, "tries it was held for: {tries}");
    }
}

/// Cancel, pressed the moment the line shows: the undo stops there and then, not when the
/// wait would have been over.
#[tokio::test(start_paused = true)]
async fn cancel_works_while_a_volume_file_in_use_is_named() {
    let engine = TestOperations::new();
    let inner = held_album().await;
    let held = Arc::new(HeldVolume::over(&inner).holding_for_good("/album/held.jpg"));
    let volume = Arc::clone(&held) as Arc<dyn Volume>;
    let ledger = [app_path!("/album/free.jpg"), app_path!("/album/held.jpg")].map(five_bytes_at);
    let state = make_state(&engine);
    let pressed_at = std::sync::Mutex::new(None);
    let events = WaitWatcher::new(|| {
        pressed_at
            .lock_ignore_poison()
            .get_or_insert_with(tokio::time::Instant::now);
        state
            .intent()
            .set_for_test(crate::operation_intent::OperationIntent::Stopped);
    });

    let report = roll_back_telling(&state, &events, &volume, ledger.to_vec(), &[]).await;

    let pressed_at = pressed_at.lock_ignore_poison().expect("the line came up");
    assert!(pressed_at.elapsed() <= Duration::from_millis(25), "stopped at once");
    assert_eq!(events.lines(), ["held.jpg", "-"]);
    assert_eq!(held.tries_at("/album/held.jpg"), 4, "no last try after the stop");
    assert_eq!(report.outcome, CancelRollbackOutcome::PartiallyRolledBack);
}

/// Every way a volume says "in use", freed by the next try or only by the last one, after
/// every other file: the file goes, and its folder with it.
#[tokio::test(start_paused = true)]
async fn a_volume_file_in_use_for_a_moment_still_goes_and_its_folder_with_it() {
    let engine = TestOperations::new();
    for error in [
        busy_error(),
        VolumeError::FileInUse("/album/held.jpg".to_string()),
        VolumeError::DeletePending("/album/held.jpg".to_string()),
    ] {
        for tries in [1, 4] {
            let inner = held_album().await;
            let volume = Arc::new(HeldVolume::over(&inner).holding("/album/held.jpg", tries, error.clone()));

            let report = reverse_held_album(&engine, Arc::clone(&volume)).await;

            assert_eq!(volume.tries_at("/album/held.jpg"), tries + 1);
            assert_eq!(report.outcome, CancelRollbackOutcome::RolledBack, "{:?}", report.skips);
            assert!(!inner.exists(app_path!("/album")).await);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_volume_file_in_use_throughout_is_named_as_in_use() {
    let engine = TestOperations::new();
    let inner = held_album().await;
    let volume = Arc::new(HeldVolume::over(&inner).holding_for_good("/album/held.jpg"));

    let report = reverse_held_album(&engine, Arc::clone(&volume)).await;

    assert_eq!(
        volume.tries_at("/album/held.jpg"),
        5,
        "four on the spot, one at the end"
    );
    let held = report.skips.iter().find(|s| s.reason == SkipReason::InUse).unwrap();
    assert_eq!((held.count, held.example_name.as_str()), (1, "held.jpg"));
    assert!(report.skips.iter().all(|s| s.reason != SkipReason::Failed));
    assert!(!inner.exists(app_path!("/album/free.jpg")).await);
}

#[tokio::test(start_paused = true)]
async fn a_volume_folder_in_use_is_tried_again_then_named() {
    let engine = TestOperations::new();
    let inner = held_album().await;
    let volume = Arc::new(HeldVolume::over(&inner).holding("/album", 1, busy_error()));
    let report = reverse_held_album(&engine, volume).await;
    assert_eq!(report.outcome, CancelRollbackOutcome::RolledBack);

    let inner = held_album().await;
    let report = reverse_held_album(&engine, Arc::new(HeldVolume::over(&inner).holding_for_good("/album"))).await;
    assert_eq!(report.skips.len(), 1);
    assert_eq!(report.skips[0].reason, SkipReason::InUse);
    assert_eq!(report.skips[0].example_name, "album");
}

/// Saved over before it was let go: it's checked again before every try, the last one
/// included, so it stays.
#[tokio::test(start_paused = true)]
async fn a_volume_file_replaced_between_tries_stays() {
    let engine = TestOperations::new();
    for replaced_at in [1, 4] {
        let inner = held_album().await;
        let volume = HeldVolume::over(&inner)
            .holding("/album/held.jpg", replaced_at, busy_error())
            .on_refusal(move |inner, refused| {
                if refused == replaced_at {
                    inner.replace_file_from_outside(app_path!("/album/held.jpg"), b"edited since".to_vec(), 1);
                }
            });

        let report = reverse_held_album(&engine, Arc::new(volume)).await;

        assert!(
            report.skips.iter().any(|s| s.reason == SkipReason::Drift),
            "{:?}",
            report.skips
        );
        assert!(inner.exists(app_path!("/album/held.jpg")).await);
    }
}

/// Saved over at the same size on a server that dates nothing: the save can't show, so the file
/// stays once something held it, while one that nothing held goes by its size as always.
#[tokio::test(start_paused = true)]
async fn an_undated_volume_file_that_was_held_stays() {
    let engine = TestOperations::new();
    let inner = held_album().await;
    for path in [app_path!("/album/held.jpg"), app_path!("/album/free.jpg")] {
        inner.set_modified_at(path, None);
    }
    let volume = HeldVolume::over(&inner)
        .holding("/album/held.jpg", 1, busy_error())
        .on_refusal(|inner, _| {
            inner.replace_file_from_outside(app_path!("/album/held.jpg"), b"saved".to_vec(), 1);
            inner.set_modified_at(app_path!("/album/held.jpg"), None);
        });

    let report = reverse_held_album(&engine, Arc::new(volume)).await;

    assert!(inner.exists(app_path!("/album/held.jpg")).await, "{:?}", report.skips);
    assert!(!inner.exists(app_path!("/album/free.jpg")).await);
    assert!(
        report
            .skips
            .iter()
            .any(|s| s.reason == SkipReason::UnverifiablePrecondition),
        "{:?}",
        report.skips
    );
}

/// Saved over at the SAME size before it was let go. The ledger knows a volume file by its
/// size alone, so only what the earlier try saw can tell.
#[tokio::test(start_paused = true)]
async fn a_volume_file_saved_over_at_the_same_size_between_tries_stays() {
    let engine = TestOperations::new();
    for replaced_at in [1, 4] {
        let inner = held_album().await;
        let volume = HeldVolume::over(&inner)
            .holding("/album/held.jpg", replaced_at, busy_error())
            .on_refusal(move |inner, refused| {
                if refused == replaced_at {
                    inner.replace_file_from_outside(app_path!("/album/held.jpg"), b"mine!".to_vec(), 1);
                }
            });

        let report = reverse_held_album(&engine, Arc::new(volume)).await;

        let drifted = report.skips.iter().any(|s| s.reason == SkipReason::Drift);
        assert!(drifted, "{replaced_at}: {:?}", report.skips);
        assert!(inner.exists(app_path!("/album/held.jpg")).await);
    }
}

/// The copy's folder was deleted while one file was held, and linked to the originals: what
/// answers at the copy's path is now an original, at the same size and date.
#[tokio::test(start_paused = true)]
async fn a_volume_folder_linked_to_the_originals_between_tries_spares_them() {
    let engine = TestOperations::new();
    let album = [app_path!("/album").to_owned()];
    // The copy made the folder, or it was there before.
    for (linked_at, made_here) in [(1, &album[..]), (4, &album), (4, &[])] {
        let inner = Arc::new(InMemoryVolume::new("NAS"));
        for folder in ["/originals", "/album"] {
            let folder = AppPath::from_normalized(folder).unwrap();
            inner.create_directory(folder).await.unwrap();
            let file = folder.join(AppName::from_app_spelling("held.jpg").unwrap()).unwrap();
            inner.create_file(&file, b"photo").await.unwrap();
            inner.set_modified_at(&file, Some(1));
        }
        let held = HeldVolume::over(&inner)
            .holding("/album/held.jpg", linked_at, busy_error())
            .on_refusal(move |inner, refused| {
                if refused == linked_at {
                    inner.plant_symlink(Path::new("/album"), Path::new("/originals"));
                }
            });
        let volume = StatsThroughLinks::deleting_through(&inner, Arc::new(held));
        let ledger = vec![five_bytes_at(app_path!("/album/held.jpg"))];

        let report = roll_back_ledger(&engine, &volume, ledger, made_here).await;

        let drifted = report.skips.iter().any(|s| s.reason == SkipReason::Drift);
        assert!(drifted, "{linked_at}, {made_here:?}: {:?}", report.skips);
        assert!(inner.exists(app_path!("/originals/held.jpg")).await);
    }
}

/// Thousands of held files wait out one allowance between them, never one each.
#[tokio::test(start_paused = true)]
async fn a_folder_full_of_held_files_waits_a_few_seconds_in_all() {
    let engine = TestOperations::new();
    let inner = Arc::new(InMemoryVolume::new("Dest"));
    let mut volume = HeldVolume::over(&inner);
    let mut ledger = Vec::new();
    for i in 0..2_000 {
        let name = format!("/f{i}.jpg");
        let path = AppPathBuf::parse(&name, PathFlavor::Posix).unwrap();
        inner.create_file(&path, b"photo").await.unwrap();
        volume = volume.holding_for_good(&name);
        ledger.push(five_bytes_at(&path));
    }
    let volume: Arc<dyn Volume> = Arc::new(volume);
    let started = crate::rt::time::now();

    let report = roll_back_ledger(&engine, &volume, ledger, &[]).await;

    assert_eq!(report.skips[0].count, 2_000);
    let took = crate::rt::time::now() - started;
    assert!(took <= Duration::from_secs(5), "waited {took:?}");
}

// ── A stopped reversal ─────────────────────────────────────────────────────

/// The volume ledger is a stack too: a reversal the user stops halfway leaves it
/// claiming exactly what's still on the volume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_volume_reversal_leaves_the_ledger_claiming_what_is_still_there() {
    let engine = TestOperations::new();
    let vol = Arc::new(InMemoryVolume::new("Dest"));
    vol.create_directory(app_path!("/album")).await.unwrap();
    let mut ledger = Vec::new();
    for i in 0..4 {
        let path = PathBuf::from(format!("/album/file{i}.bin"));
        vol.create_file(&crate::testing::app_path_of(&path), b"payload")
            .await
            .unwrap();
        ledger.push(WrittenFile::volume_at(crate::testing::app_path_of(&path), 7));
    }
    let volume: Arc<dyn Volume> = vol.clone();

    let state = make_state(&engine);
    let guard = engine.register_state("volume-ledger-stop", Arc::clone(&state));
    // Rolling back, and the user stops the reversal before it starts deleting.
    engine.cancel_write_operation(guard.id(), true);
    engine.cancel_write_operation(guard.id(), false);
    let events = CollectorEventSink::new();
    let report = volume_rollback_with_progress(
        &volume,
        &mut ledger,
        &[],
        &events,
        guard.id(),
        &WindDown::of(&state),
        4,
        28,
        4,
        28,
    )
    .await
    .into_cancel_rollback();

    assert_eq!(
        report.outcome,
        CancelRollbackOutcome::NotRolledBack,
        "the user stopped it before it reached an item"
    );
    assert_eq!(ledger.len(), 4, "nothing was reversed, so nothing left the ledger");
    for entry in &ledger {
        assert!(
            vol.exists(&entry.path).await,
            "{} is still claimed, so it must still be on the volume",
            entry.path.wire()
        );
    }
}

// ── remove_tree ───────────────────────────────────────────────────
//
// Regression coverage for the move-between-volumes recursive-delete fix.
// `Volume::delete` is contractually for files or *empty* directories
// (LocalPosix uses `std::fs::remove_dir`); cross-volume moves rely on
// this helper to clear out the source tree depth-first, which is why it
// carries a `TreeRemoval` naming who authorized the recursion.

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remove_tree_removes_nonempty_directory() {
    let vol = Arc::new(InMemoryVolume::new("V"));
    vol.create_directory(app_path!("/photos")).await.unwrap();
    vol.create_file(app_path!("/photos/a.jpg"), b"a").await.unwrap();
    vol.create_file(app_path!("/photos/b.jpg"), b"b").await.unwrap();
    vol.create_directory(app_path!("/photos/sub")).await.unwrap();
    vol.create_file(app_path!("/photos/sub/c.jpg"), b"c").await.unwrap();

    let result: Arc<dyn Volume> = vol.clone();
    remove_tree(
        &result,
        app_path!("/photos"),
        TreeRemoval::UserChoseOverwriteAcrossTypes,
    )
    .await
    .unwrap();

    assert!(!vol.exists(app_path!("/photos")).await);
    assert!(!vol.exists(app_path!("/photos/a.jpg")).await);
    assert!(!vol.exists(app_path!("/photos/sub/c.jpg")).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remove_tree_removes_single_file() {
    let vol = Arc::new(InMemoryVolume::new("V"));
    vol.create_file(app_path!("/file.txt"), b"hi").await.unwrap();

    let result: Arc<dyn Volume> = vol.clone();
    remove_tree(
        &result,
        app_path!("/file.txt"),
        TreeRemoval::UserChoseOverwriteAcrossTypes,
    )
    .await
    .unwrap();

    assert!(!vol.exists(app_path!("/file.txt")).await);
}

/// The whole tree can't come down because ONE leaf refuses. What comes back is
/// that leaf, not the root's own "directory not empty" — which names the folder
/// the user selected and tells them nothing they can act on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remove_tree_reports_the_leaf_that_refused() {
    use super::super::cleanup_test_support::UndeletableSource;

    let vol = UndeletableSource::new(
        "doomed.txt",
        VolumeError::IoError {
            message: "Resource busy".into(),
            raw_os_error: None,
        },
    );
    let volume: Arc<dyn Volume> = Arc::clone(&vol) as Arc<dyn Volume>;
    volume.create_directory(app_path!("/tree")).await.unwrap();
    volume.create_directory(app_path!("/tree/nested")).await.unwrap();
    volume.create_file(app_path!("/tree/fine.txt"), b"fine").await.unwrap();
    volume
        .create_file(app_path!("/tree/nested/doomed.txt"), b"doomed")
        .await
        .unwrap();

    let failure = remove_tree(&volume, app_path!("/tree"), TreeRemoval::UserChoseOverwriteAcrossTypes)
        .await
        .expect_err("the leaf never deletes, so the sweep can't finish");
    assert_eq!(
        failure.path,
        *app_path!("/tree/nested/doomed.txt"),
        "the failure must carry the leaf that refused, not the tree root"
    );

    // Best-effort still applies: everything that COULD go, went.
    assert!(!volume.exists(app_path!("/tree/fine.txt")).await);
    assert!(volume.exists(app_path!("/tree/nested/doomed.txt")).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remove_tree_missing_path_is_ok() {
    // Used during move cleanup where the path may already be gone (cancelled mid-op,
    // partial state). No error.
    let vol = Arc::new(InMemoryVolume::new("V"));
    let result: Arc<dyn Volume> = vol.clone();
    let r = remove_tree(
        &result,
        app_path!("/never-existed"),
        TreeRemoval::UserChoseOverwriteAcrossTypes,
    )
    .await;
    assert!(r.is_ok(), "expected Ok, got {r:?}");
}

/// The volume can't say what sits at the root (an I/O error, a full disk): the
/// tree is still there, so the sweep fails with that answer, ❌ never reads it
/// as already gone. Read as gone, a cross-type Overwrite's discard retired the
/// aside's record while the user's old folder stayed under its scratch name
/// (the generated-sequences sweep's finding, getcmdr/cmdr#881).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remove_tree_fails_when_the_volume_cant_say_what_the_root_is() {
    use super::super::faulty_volume::{FaultyOp, FaultyVolume};

    let inner = Arc::new(InMemoryVolume::new("V"));
    inner.create_directory(app_path!("/tree")).await.unwrap();
    inner.create_file(app_path!("/tree/kept.txt"), b"kept").await.unwrap();
    let faulty = FaultyVolume::wrapping(Arc::clone(&inner))
        .failing_call(
            FaultyOp::GetMetadata,
            1,
            VolumeError::StorageFull {
                message: "the volume is full".into(),
            },
        )
        .arc();
    let volume: Arc<dyn Volume> = Arc::clone(&faulty) as Arc<dyn Volume>;

    let failure = remove_tree(&volume, app_path!("/tree"), TreeRemoval::UserChoseOverwriteAcrossTypes)
        .await
        .expect_err("a root nobody could classify wasn't removed");

    assert!(faulty.fault_fired(FaultyOp::GetMetadata));
    assert!(matches!(failure.error, VolumeError::StorageFull { .. }), "{failure:?}");
    assert!(inner.exists(app_path!("/tree/kept.txt")).await);
}

/// A staged partial the destination refuses to remove **comes back from the
/// sweep**, typed as refused, so the summary the user reads can account for it.
///
/// This is the honesty half of the abandoned-write path. A dropped write task
/// can leave its SMB2 handle open, the server answers the delete with a sharing
/// violation for as long as that session lives, and a user who chose Rollback
/// was being told the destination was clear while gigabytes of scratch sat on
/// their NAS.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_staged_partial_the_destination_keeps_comes_back_from_the_sweep() {
    let engine = TestOperations::new();
    let vol = Arc::new(InMemoryVolume::new("Dest").with_delete_failing());
    let volume: Arc<dyn Volume> = vol.clone();
    let state = make_state(&engine);
    state
        .in_flight_volume_temps
        .lock_ignore_poison()
        .push(app_path!("/album/holiday.jpg.cmdr-tmp-4d1f9c").to_owned());

    let leftovers = clean_abandoned_staged_writes(&volume, &state, None).await;

    assert_eq!(
        leftovers,
        vec![leftover(
            StagedLeftoverFate::Refused,
            "holiday.jpg.cmdr-tmp-4d1f9c",
            "Dest"
        )],
        "a temp the destination wouldn't take back has to reach the caller, named by what it's called there, \
         which is what the user would look for"
    );
    assert_eq!(
        CancelRollback::none()
            .with_staged_leftovers(leftovers.clone())
            .staged_leftovers,
        leftovers,
        "and the summary carries it"
    );
}

/// A sweep that got everything reports nothing, so the ordinary cancel stays
/// silent about scratch nobody has to think about. A temp that had already gone
/// counts as removed rather than sending the user hunting for a file that isn't
/// there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_that_cleared_the_destination_reports_no_leftovers() {
    let engine = TestOperations::new();
    let vol = Arc::new(InMemoryVolume::new("Dest"));
    vol.create_directory(app_path!("/album")).await.unwrap();
    let present = app_path!("/album/holiday.jpg.cmdr-tmp-4d1f9c");
    vol.create_file(present, b"half a photo").await.unwrap();
    let volume: Arc<dyn Volume> = vol.clone();
    let state = make_state(&engine);
    state.in_flight_volume_temps.lock_ignore_poison().extend([
        present.to_owned(),
        app_path!("/album/already-landed.jpg.cmdr-tmp-77aa10").to_owned(),
    ]);

    let leftovers = clean_abandoned_staged_writes(&volume, &state, None).await;

    assert!(leftovers.is_empty(), "nothing was left, so there is nothing to report");
    assert!(!vol.exists(present).await, "the staged partial itself still goes");
}

/// ❗ **A stop never waits on a share that's out** (the lead's decision: a
/// Cancel is reported the moment it happens, and a failure takes the same
/// shape). The cleanup returns at once, while the background pass's one dial is
/// still hanging, and says the temp goes once the share is back; then it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_with_the_destination_out_reports_at_once_and_the_temp_goes_once_the_share_is_back() {
    let engine = TestOperations::new();
    let ledger = Ledger::for_test();
    let (inner, nas, volume) = nas("cleanup-test-out-at-stop");
    let temp = cmdr_fs::app_path!("/holiday.jpg.cmdr-tmp-5d2e").to_owned();
    inner.create_file(&temp, b"half a photo").await.unwrap();
    let state = stopped_with_a_temp_on(&engine, &ledger, "cleanup-test-nas-out", &temp);
    nas.go_away();
    nas.hang_reconnects();

    let leftovers = tokio::time::timeout(
        Duration::from_secs(2),
        clean_abandoned_staged_writes(&volume, &state, None),
    )
    .await
    .expect("the stop's cleanup never waits on a share that's out");

    assert_eq!(
        leftovers,
        vec![leftover(
            StagedLeftoverFate::RemovedWhenBack,
            "holiday.jpg.cmdr-tmp-5d2e",
            "Testnas"
        )]
    );
    wait_until_async(WAIT, "the background pass to dial the share", || {
        nas.reconnect_attempts() >= 1
    })
    .await;
    assert!(inner.exists(&temp).await, "nothing is deleted while the share is out");

    nas.reconnected_elsewhere();
    engine.leftover_cleanups_settled().await;

    assert!(
        !inner.exists(&temp).await,
        "the pass removes the temp once the share is back"
    );
    assert!(
        !ledger.live_paths().contains(&crate::testing::std_view(&temp)),
        "and retires its record"
    );
}

/// A temp the destination keeps refusing (smb2#24's handle, held until the
/// session ends) is asked again by the background pass, and then waits in
/// the ledger's pending set for that volume's next arrival or reconnect, by
/// which time the session that held it is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_temp_the_destination_still_refuses_waits_in_the_ledger_for_its_next_reconnect() {
    let engine = TestOperations::new();
    let ledger = Ledger::for_test();
    let vol = Arc::new(InMemoryVolume::new("Testnas").with_delete_failing());
    let temp = cmdr_fs::app_path!("/holiday.jpg.cmdr-tmp-6e3f").to_owned();
    vol.create_file(&temp, b"half a photo").await.unwrap();
    let volume: Arc<dyn Volume> = vol.clone();
    let state = stopped_with_a_temp_on(&engine, &ledger, "cleanup-test-nas-refuses", &temp);

    let leftovers = clean_abandoned_staged_writes(&volume, &state, None).await;
    engine.leftover_cleanups_settled().await;

    assert_eq!(
        leftovers,
        vec![leftover(
            StagedLeftoverFate::Refused,
            "holiday.jpg.cmdr-tmp-6e3f",
            "Testnas"
        )]
    );
    assert!(vol.exists(&temp).await, "a refused temp stays where it is");
    assert_eq!(
        ledger.pending_paths(),
        vec![crate::testing::std_view(&temp)],
        "and waits in the ledger for the volume's next arrival or reconnect"
    );
}

/// A refusal that clears a moment later (a dropped write's CLOSE going out late,
/// with no credit on hand) is taken by the background pass's first retry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_temp_refused_once_goes_on_the_background_retry() {
    use super::super::faulty_volume::{FaultyOp, FaultyVolume};

    let engine = TestOperations::new();
    let ledger = Ledger::for_test();
    let inner = Arc::new(InMemoryVolume::new("Testnas"));
    let temp = cmdr_fs::app_path!("/holiday.jpg.cmdr-tmp-7f40").to_owned();
    inner.create_file(&temp, b"half a photo").await.unwrap();
    let faulty = FaultyVolume::wrapping(Arc::clone(&inner))
        .failing_call(
            FaultyOp::Delete,
            1,
            VolumeError::IoError {
                message: "sharing violation".into(),
                raw_os_error: None,
            },
        )
        .arc();
    let volume: Arc<dyn Volume> = Arc::clone(&faulty) as Arc<dyn Volume>;
    let state = stopped_with_a_temp_on(&engine, &ledger, "cleanup-test-nas-refuses-once", &temp);

    let leftovers = clean_abandoned_staged_writes(&volume, &state, None).await;
    engine.leftover_cleanups_settled().await;

    assert!(faulty.fault_fired(FaultyOp::Delete), "the first delete was refused");
    assert_eq!(leftovers.len(), 1, "reported as refused at the stop: {leftovers:?}");
    assert!(!inner.exists(&temp).await, "and gone after the retry");
    assert!(
        !ledger.live_paths().contains(&crate::testing::std_view(&temp)),
        "its record retired"
    );
}

/// ❗ Tier 2 (the quit deadline) ends the background pass where it is: nothing
/// goes back through the connection, and the record stays registered and on
/// disk for the startup sweep, ❌ not handed to the reconnect sweep.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tier_two_during_the_background_pass_leaves_the_record_for_the_startup_sweep() {
    let engine = TestOperations::new();
    let ledger = Ledger::for_test();
    let (inner, nas, volume) = nas("cleanup-test-tier-two");
    let temp = cmdr_fs::app_path!("/holiday.jpg.cmdr-tmp-8a51").to_owned();
    inner.create_file(&temp, b"half a photo").await.unwrap();
    let state = stopped_with_a_temp_on(&engine, &ledger, "cleanup-test-nas-tier-two", &temp);
    nas.go_away();
    nas.hang_reconnects();

    clean_abandoned_staged_writes(&volume, &state, None).await;
    wait_until_async(WAIT, "the background pass to dial the share", || {
        nas.reconnect_attempts() >= 1
    })
    .await;
    engine.abort_all_write_operations();
    engine.leftover_cleanups_settled().await;

    assert!(inner.exists(&temp).await, "nothing is deleted after tier 2");
    assert!(
        ledger.live_paths().contains(&crate::testing::std_view(&temp)),
        "the record stays for the startup sweep"
    );
    assert!(
        ledger.pending_paths().is_empty(),
        "and isn't handed to the reconnect sweep"
    );
}

/// A landing a stop left recorded (a complete file whose way may have been
/// cleared) is named by the file it's on its way to, as one that gets its name
/// once the share is back: ❌ never as scratch to remove.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_landing_is_reported_as_a_file_that_lands_once_the_share_is_back() {
    let engine = TestOperations::new();
    let (_inner, nas, volume) = nas("cleanup-test-kept-landing");
    nas.go_away();
    let state = make_state(&engine);
    state
        .kept_landings
        .lock_ignore_poison()
        .push(cmdr_fs::app_path!("/album/holiday.jpg").to_owned());

    let leftovers = clean_abandoned_staged_writes(&volume, &state, None).await;

    assert_eq!(
        leftovers,
        vec![leftover(StagedLeftoverFate::LandsWhenBack, "holiday.jpg", "Testnas")]
    );
}

/// Invariant 9: a rollback removes the Locked copy it made and the Locked folder
/// it made, though both refuse a plain removal, unlocking each only after
/// verifying it (`unblocked_removal.rs`). The file inside the Locked folder
/// needs the folder opened for its own removal.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rollback_removes_a_locked_copy_and_a_locked_folder_it_made() {
    use cmdr_fs::testing::metadata_fixture::{LOCKED_FLAG, MetadataFixture, set_flags};

    let engine = TestOperations::new();

    let fixture = MetadataFixture::new("cleanup_locked_rollback");
    std::fs::write(fixture.join("loose.txt"), b"locked copy").unwrap();
    std::fs::create_dir(fixture.join("album")).unwrap();
    std::fs::write(fixture.join("album/photo.jpg"), b"inside a locked folder").unwrap();
    set_flags(&fixture.join("loose.txt"), LOCKED_FLAG);
    set_flags(&fixture.join("album"), LOCKED_FLAG);
    let volume: Arc<dyn Volume> = Arc::new(cmdr_local::LocalPosixVolume::local_folder(
        "Local",
        &*fixture,
        crate::host::testing::pane_order_host(),
    ));

    roll_back(
        &engine,
        &volume,
        &[fixture.join("loose.txt"), fixture.join("album/photo.jpg")],
        &[fixture.join("album")],
    )
    .await;

    for name in ["loose.txt", "album/photo.jpg", "album"] {
        assert!(
            !fixture.join(name).exists(),
            "{name}: the rollback removes what the copy made, Locked or not"
        );
    }
}

/// ❗ Every staged temp wears the SOURCE's dates, so one holding committed data
/// (a landing a give-up or a crash ended after the way was cleared) reads as an
/// hour old the moment it's written. The reap goes by name and age, so the
/// ledger is what tells it apart: a path the ledger records, as a temp or a
/// landing, is a live write or committed data, and stays. An unrecorded one of
/// the same age is still reaped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_stale_temp_reap_skips_what_the_ledger_records_however_old_it_looks() {
    use crate::in_flight_temps::{self, Ledger, VolumeHome};
    const VOLUME_ID: &str = "cleanup-test-reap-nas";
    let engine = TestOperations::new();
    let state = Arc::new(
        engine
            .new_operation_state(Duration::from_millis(50))
            .with_journal_volumes(test_volume_id("cleanup-test-source"), test_volume_id(VOLUME_ID))
            .with_in_flight_ledger(Ledger::for_test()),
    );
    let volume = Arc::new(InMemoryVolume::new("nas"));
    let streaming = PathBuf::from("/streaming.mov.cmdr-tmp-1111");
    let landing = PathBuf::from("/landing.mov.cmdr-tmp-2222");
    let orphan = PathBuf::from("/orphan.mov.cmdr-tmp-3333");
    for temp in [&streaming, &landing, &orphan] {
        volume
            .create_file(&crate::testing::app_path_of(temp), b"bytes")
            .await
            .unwrap();
        // A year before the reap runs, the way a source's stamped date reads.
        volume.set_modified_at(temp, Some(1));
    }
    in_flight_temps::track_temp(
        &state,
        Some(VolumeHome::new(&test_volume_id(VOLUME_ID))),
        &crate::testing::app_path_of(&streaming),
    );
    in_flight_temps::track_temp(
        &state,
        Some(VolumeHome::new(&test_volume_id(VOLUME_ID))),
        &crate::testing::app_path_of(&landing),
    );
    in_flight_temps::hold_for_landing(
        &state,
        Some(VolumeHome::new(&test_volume_id(VOLUME_ID))),
        &crate::testing::app_path_of(&landing),
        &crate::testing::app_path_of(Path::new("/landing.mov")),
        5,
    )
    .await
    .expect("a ledger that keeps nothing on disk holds the landing in memory");
    let dest: Arc<dyn Volume> = Arc::clone(&volume) as Arc<dyn Volume>;

    let listing = reap_stale_transfer_temps(&state, &dest, cmdr_fs::app_path!("/"))
        .await
        .expect("the listing answers");

    assert!(
        volume.exists(&crate::testing::app_path_of(&streaming)).await,
        "a recorded temp is a live write, ❌ never reaped"
    );
    assert!(
        volume.exists(&crate::testing::app_path_of(&landing)).await,
        "a recorded landing may be the only copy, ❌ never reaped"
    );
    assert!(
        !volume.exists(&crate::testing::app_path_of(&orphan)).await,
        "an unrecorded temp that old is still a leftover, and goes"
    );
    let names: Vec<std::borrow::Cow<'_, str>> = listing.iter().map(|entry| entry.name.wire()).collect();
    assert!(
        names.contains(&"streaming.mov.cmdr-tmp-1111".into()) && names.contains(&"landing.mov.cmdr-tmp-2222".into()),
        "and what the reap kept is still in the listing it hands back: {names:?}"
    );
}

/// A destination whose listing also names a stale-looking temp that isn't one plain name
/// (only a hostile or broken server lists one), and that records every delete it's asked for.
struct HostileTempListing {
    inner: Arc<InMemoryVolume>,
    deletes: std::sync::Mutex<Vec<String>>,
}

impl Volume for HostileTempListing {
    cmdr_fs::plain_volume_answers!(plain => delete_directory);
    crate::forward_volume_methods!(inner => name, root, get_metadata, exists, is_directory, resolved_path, backend_kind,
        links_land_last, listings_end_early, node_identity, reached_node, supports_local_fs_access, tells_links_apart,
        undecided_folder, unlisted_files, create_directory_errors_on_existing_dir, flush_writes, unknown_length_files);

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(cmdr_fs::volume::ListingProgress) + Sync)>,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let entries = self.inner.list_directory(path, on_progress).await?;
            // Re-pinned at the row door: a typed row can't hold a name that isn't one plain
            // name, so a backend skips (and counts) this one and the reap never meets it. The
            // reap's own plain-name check stays as defense in depth.
            let name = "photo.jpg.cmdr-tmp-1111/../../victim.txt";
            let refused = FileEntry::from_listed_text(name, &format!("/album/{name}"), false, false);
            assert!(matches!(refused, Err(cmdr_fs::entry::NotARow::Name(_))), "{refused:?}");
            Ok(entries)
        })
    }

    fn delete<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        self.deletes.lock_ignore_poison().push(path.as_str().to_owned());
        self.inner.delete(path)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_stale_temp_reap_never_deletes_a_listed_name_that_isnt_one_plain_name() {
    // Joined onto the folder, `<temp>/../../victim.txt` names a file outside it, and a
    // server resolves the `..`: the reap leaves it alone and still reaps the real leftover.
    let engine = TestOperations::new();
    let inner = Arc::new(InMemoryVolume::new("nas"));
    inner.create_directory(app_path!("/album")).await.unwrap();
    inner
        .create_file(app_path!("/album/orphan.mov.cmdr-tmp-3333"), b"bytes")
        .await
        .unwrap();
    inner.set_modified_at(Path::new("/album/orphan.mov.cmdr-tmp-3333"), Some(1));
    let volume = Arc::new(HostileTempListing {
        inner,
        deletes: std::sync::Mutex::new(Vec::new()),
    });
    let dest: Arc<dyn Volume> = Arc::clone(&volume) as Arc<dyn Volume>;

    reap_stale_transfer_temps(&make_state(&engine), &dest, cmdr_fs::app_path!("/album")).await;

    let deletes = volume.deletes.lock_ignore_poison().clone();
    assert_eq!(
        deletes,
        vec!["/album/orphan.mov.cmdr-tmp-3333".to_owned()],
        "only the real leftover goes, ❌ never a path outside the folder"
    );
}
