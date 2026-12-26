use super::reservation::try_reserve_initializing_phase_on;
use super::*;
use crate::NoopEventSink;
use crate::indexing::lifecycle::freshness::{Freshness, FreshnessEvent};
use crate::indexing::lifecycle::signals::apply_freshness_event_on;
use crate::indexing::read::enrichment::{ReadPool, get_read_pool_for, uninstall_read_pool};
use crate::indexing::read::pending_sizes::{PendingSizes, uninstall_pending_sizes};
use crate::indexing::volume::ROOT_VOLUME_ID;
use crate::volume_files::Removal;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::VolumeId;
use std::sync::Arc;
use std::time::Duration;

/// The read path's skip-vs-route gate is "does `get_read_pool_for` return a
/// pool?". An unregistered volume must return `None` (so its listings skip
/// before any DB work, exactly like the old `should_exclude` early-return); a
/// reserved one returns its own pool. Reserving installs the pool, so the gate
/// flips on; teardown withdraws it.
#[test]
fn read_pool_routing_tracks_registration() {
    let root_id = test_volume_id("root");
    let smb_nas = test_volume_id("smb-nas");
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    let indexed = |vid: &VolumeId| get_read_pool_for(vid).is_some();

    assert!(!indexed(&root_id), "no pool => not indexed");
    assert!(!indexed(&smb_nas), "absent key => not indexed");

    // Reserve root and a non-root volume; reservation installs each one's pool,
    // so both must then route.
    let dir = tempfile::tempdir().expect("temp dir");
    let reserve = |name: &str| {
        let db_path = dir.path().join(format!("{name}.db"));
        let store = IndexStore::open(&db_path).expect("open store");
        let pool = Arc::new(ReadPool::new(db_path.clone()).expect("pool"));
        let pending = Arc::new(PendingSizes::new());
        assert!(
            try_reserve_initializing_phase(
                &test_volume_id(name),
                StartRequest::for_test(IndexVolumeKind::Local),
                store,
                pool,
                pending,
                VolumeSignals::new(fresh(None), NoopEventSink::shared()),
            )
            .is_ok(),
            "reserve {name} must succeed"
        );
    };
    reserve(ROOT_VOLUME_ID);
    reserve("smb-nas");

    assert!(indexed(&root_id), "reserved root => indexed");
    assert!(indexed(&smb_nas), "reserved non-root => indexed");
    assert!(
        !indexed(&test_volume_id("mtp-phone")),
        "unreserved volume still not indexed"
    );
    // Routing is per-volume: root's pool and the non-root pool are distinct Arcs.
    assert!(
        !Arc::ptr_eq(
            &get_read_pool_for(&root_id).unwrap(),
            &get_read_pool_for(&smb_nas).unwrap()
        ),
        "each volume must route to its own pool, never another's"
    );

    clear_registry_and_pools();
    assert!(!indexed(&root_id), "cleared root => not indexed");
    assert!(!indexed(&smb_nas), "cleared non-root => not indexed");
}

/// Two distinct non-root volume ids reserve and release independently:
/// reserving one must not block or affect the other, and removing one leaves
/// the other intact. This is the per-volume isolation the registry buys — the
/// `start/stop` two-volumes-don't-corrupt-each-other proof at the lock layer
/// (the full lifecycle needs an `AppHandle`, kept under integration/E2E).
#[test]
fn reservations_are_independent_across_volumes() {
    let vol_a = test_volume_id("vol-a");
    let vol_b = test_volume_id("vol-b");
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    let dir = tempfile::tempdir().expect("temp dir");
    let reserve = |id: &VolumeId| {
        let db_path = dir.path().join(format!("{id}.db"));
        let store = IndexStore::open(&db_path).expect("store");
        let pool = Arc::new(ReadPool::new(db_path.clone()).expect("pool"));
        let pending = Arc::new(PendingSizes::new());
        let signals = VolumeSignals::new(fresh(None), NoopEventSink::shared());
        let start = StartRequest::for_test(IndexVolumeKind::Local);
        try_reserve_initializing_phase(id, start, store, pool, pending, signals).is_ok()
    };

    assert!(reserve(&vol_a));
    assert!(reserve(&vol_b));
    assert!(is_active(&vol_a));
    assert!(is_active(&vol_b));
    // Each volume routes to ITS OWN pool, never the other's (no cross-talk).
    assert!(get_read_pool_for(&vol_a).is_some() && get_read_pool_for(&vol_b).is_some());

    // A second reservation for vol-a must fail (would spawn a second writer
    // on the same DB) while vol-b is untouched.
    assert!(!reserve(&vol_a), "double-start of the same volume must be rejected");
    assert!(is_active(&vol_b), "vol-b unaffected by vol-a's rejected start");

    // Stop vol-a through the real teardown path; vol-b survives.
    stop_indexing(&vol_a).expect("stop vol-a");
    assert!(!is_active(&vol_a));
    assert!(
        get_read_pool_for(&vol_a).is_none(),
        "stopping vol-a withdrew its pool, so reads skip"
    );
    assert!(is_active(&vol_b), "removing vol-a must not disturb vol-b");
    assert!(get_read_pool_for(&vol_b).is_some(), "vol-b still routable");

    clear_registry_and_pools();
}

/// REGRESSION (QA-frozen-app self-deadlock): the scan-start freshness firing
/// must NOT re-lock `INDEX_REGISTRY`, so a caller that already holds the
/// registry lock (the real `force_scan` → `mgr.start_scan` → fire-`ScanStarted`
/// chain) can fire it without self-deadlocking on the non-recursive mutex.
///
/// We reproduce the cycle's exact shape WITHOUT standing up a full
/// `IndexManager`: acquire the global `INDEX_REGISTRY` lock (as `force_scan`
/// does), then — still holding it — fire the scan-start transition through the
/// `Arc`-direct seam (`apply_freshness_event_on`), exactly as the manager now
/// does via `self.freshness`. The whole thing runs on a watchdog thread; if
/// the firing re-locked the registry (the pre-fix `apply_freshness_event`
/// path), this would hang forever and the watchdog would fire. It returns
/// promptly, and the transition still lands (Stale → Scanning).
///
/// Pre-fix, swapping the body to `apply_freshness_event(vid, ScanStarted)`
/// under the held lock deadlocks (the watchdog trips) — a genuine red→green.
#[test]
fn scan_start_freshness_firing_does_not_relock_the_registry() {
    use std::sync::mpsc;

    let volume_id = test_volume_id("deadlock-test");
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();
    INDEX_REGISTRY.lock().unwrap().remove("deadlock-test");

    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("index-deadlock-test.db");
    let store = IndexStore::open(&db_path).expect("open store");
    let pool = Arc::new(ReadPool::new(db_path.clone()).expect("pool"));
    let pending = Arc::new(PendingSizes::new());
    let freshness = fresh(Some(Freshness::Stale));
    assert!(
        try_reserve_initializing_phase(
            &volume_id,
            StartRequest::for_test(IndexVolumeKind::Local),
            store,
            pool,
            pending,
            VolumeSignals::new(Arc::clone(&freshness), NoopEventSink::shared()),
        )
        .is_ok(),
        "reserve must succeed"
    );

    // Run the held-lock firing on a watchdog thread so a deadlock can't wedge
    // the test runner forever — it surfaces as a timeout instead.
    let (done_tx, done_rx) = mpsc::channel();
    let started = volume_id.clone();
    let worker = std::thread::spawn(move || {
        // Hold the registry lock, exactly as `force_scan` does across
        // `mgr.start_scan`.
        let _reg = INDEX_REGISTRY.lock().expect("registry lock");
        // Fire the scan-start transition through the Arc-direct seam — the
        // manager's `self.freshness` path. This must NOT touch the registry.
        apply_freshness_event_on(&freshness, &NoopEventSink, &started, FreshnessEvent::ScanStarted);
        let _ = done_tx.send(());
        // Drop `_reg` here, after signalling: the assertion below proves we
        // got this far without blocking on the lock we already hold.
    });

    // Before the fix, the firing re-locks `INDEX_REGISTRY` and hangs forever;
    // the watchdog would never receive the signal. 5 s is generous for a pure
    // in-memory transition.
    assert!(
        done_rx.recv_timeout(Duration::from_secs(5)).is_ok(),
        "scan-start freshness firing deadlocked while the registry lock was held \
         (it must NOT re-lock INDEX_REGISTRY)"
    );
    worker.join().expect("watchdog thread must not panic");

    // The transition still landed: Stale → Scanning.
    assert_eq!(
        get_freshness(&volume_id),
        Some(Freshness::Scanning),
        "the scan-start firing must still flip Stale → Scanning"
    );

    INDEX_REGISTRY.lock().unwrap().remove("deadlock-test");
    clear_registry_and_pools();
}

/// Freshness rides the registry instance and transitions through the pure
/// state machine via `apply_freshness_event`. This pins the registry-level
/// wiring (the path the live watcher uses): a volume reserved Stale (the
/// load-as-Stale-on-launch case) goes Stale → Scanning → Fresh, and the
/// watcher-died event flips Fresh → Stale. The pure transitions
/// themselves are pinned in `freshness::tests`; this proves the registry
/// stores and threads them.
#[test]
fn freshness_transitions_through_the_registry() {
    let smb_fresh_test = test_volume_id("smb-fresh-test");
    let never_registered = test_volume_id("never-registered");
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();
    INDEX_REGISTRY.lock().unwrap().remove("smb-fresh-test");

    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("smb-fresh-test.db");
    let store = IndexStore::open(&db_path).expect("open store");
    let pool = Arc::new(ReadPool::new(db_path.clone()).expect("pool"));
    let pending = Arc::new(PendingSizes::new());

    // Reserve as Stale — the load-as-Stale-on-launch case for a persisted
    // SMB index.
    assert!(
        try_reserve_initializing_phase(
            &smb_fresh_test,
            StartRequest::for_test(IndexVolumeKind::Smb),
            store,
            pool,
            pending,
            VolumeSignals::new(fresh(Some(Freshness::Stale)), NoopEventSink::shared()),
        )
        .is_ok(),
        "reserve must succeed"
    );
    assert_eq!(get_freshness(&smb_fresh_test), Some(Freshness::Stale), "loads Stale");

    // A rescan begins ⇒ Scanning.
    apply_freshness_event(&smb_fresh_test, FreshnessEvent::ScanStarted);
    assert_eq!(get_freshness(&smb_fresh_test), Some(Freshness::Scanning));

    // Clean completion ⇒ Fresh.
    apply_freshness_event(&smb_fresh_test, FreshnessEvent::ScanCompleted);
    assert_eq!(get_freshness(&smb_fresh_test), Some(Freshness::Fresh));

    // Live-watch path: a watcher death flips Fresh ⇒ Stale.
    apply_freshness_event(&smb_fresh_test, FreshnessEvent::WatcherDied);
    assert_eq!(get_freshness(&smb_fresh_test), Some(Freshness::Stale));

    // An absent volume has no freshness, and events on it are no-ops.
    assert_eq!(get_freshness(&never_registered), None);
    apply_freshness_event(&never_registered, FreshnessEvent::ScanCompleted);
    assert_eq!(get_freshness(&never_registered), None);

    INDEX_REGISTRY.lock().unwrap().remove("smb-fresh-test");
    clear_registry_and_pools();
}

/// The disconnect-vs-cancel completion split, at the registry level (the
/// full `start_volume_scan` completion handler needs an `AppHandle`, so it
/// stays under integration; this pins the two state actions it dispatches):
///
/// - DISCONNECT keeps the instance and marks it Stale (so the honest partial
///   is still served), via `apply_freshness_event(WatcherDied)` — NOT a
///   reset. The instance stays active and routable.
/// - USER CANCEL discards via `reset_to_not_indexed`, which removes the
///   instance ⇒ gray.
///
/// `bump_current_epoch_for` is a safe no-op on a non-`Running` (here
/// `Initializing`) or absent volume — the scan-start funnel bumps via its own
/// flushed writer send, and the disconnect branch runs while `Running`.
#[test]
fn disconnect_keeps_instance_stale_user_cancel_resets_to_gray() {
    let smb_disco_test = test_volume_id("smb-disco-test");
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();
    INDEX_REGISTRY.lock().unwrap().remove("smb-disco-test");

    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("index-smb-disco-test.db");
    let store = IndexStore::open(&db_path).expect("open store");
    let pool = Arc::new(ReadPool::new(db_path.clone()).expect("pool"));
    let pending = Arc::new(PendingSizes::new());

    // Reserve, then drive to Fresh as if a scan just completed.
    assert!(
        try_reserve_initializing_phase(
            &smb_disco_test,
            StartRequest::for_test(IndexVolumeKind::Smb),
            store,
            pool,
            pending,
            VolumeSignals::new(fresh(Some(Freshness::Stale)), NoopEventSink::shared()),
        )
        .is_ok()
    );
    apply_freshness_event(&smb_disco_test, FreshnessEvent::ScanStarted);
    apply_freshness_event(&smb_disco_test, FreshnessEvent::ScanCompleted);
    assert_eq!(get_freshness(&smb_disco_test), Some(Freshness::Fresh));

    // A non-`Running` / absent volume's epoch bump must not panic.
    bump_current_epoch_for(&smb_disco_test); // Initializing ⇒ no-op
    bump_current_epoch_for(&test_volume_id("never-registered")); // absent ⇒ no-op

    // DISCONNECT branch: keep the instance, mark Stale.
    apply_freshness_event(&smb_disco_test, FreshnessEvent::WatcherDied);
    assert_eq!(
        get_freshness(&smb_disco_test),
        Some(Freshness::Stale),
        "a disconnect keeps the instance and marks it Stale (honest partial still served)"
    );
    assert!(
        is_active(&smb_disco_test),
        "the disconnect branch must NOT remove the instance"
    );
    assert!(
        get_read_pool_for(&smb_disco_test).is_some(),
        "the ReadPool stays installed so sizes are still served"
    );

    // USER CANCEL branch: reset to gray (instance gone).
    reset_to_not_indexed(&smb_disco_test);
    assert_eq!(
        get_freshness(&smb_disco_test),
        None,
        "user cancel resets to gray (no instance ⇒ no freshness)"
    );
    assert!(!is_active(&smb_disco_test), "reset_to_not_indexed removes the instance");

    clear_registry_and_pools();
}

/// Forgetting (`clear_index`) a Stale external index must transition the
/// volume to gray/disabled, not leave a dangling Stale
/// badge, AND delete the DB from disk. The badge goes gray because removal
/// drops the registry instance, so `get_freshness` returns `None` (the
/// absence-of-instance = gray model). Exercises the `Initializing`-phase
/// `clear_index` path (a re-enabled-but-still-scanning Stale index): pre-fix,
/// that path early-returned, leaving the instance AND the DB behind.
#[test]
fn forget_stale_index_transitions_to_gray_and_deletes_db() {
    let volume_id = test_volume_id("smb-forget-test");
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();
    INDEX_REGISTRY.lock().unwrap().remove("smb-forget-test");

    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("index-smb-forget-test.db");
    let store = IndexStore::open(&db_path).expect("open store");
    let pool = Arc::new(ReadPool::new(db_path.clone()).expect("pool"));
    let pending = Arc::new(PendingSizes::new());

    // Reserve as Stale (the load-as-Stale-on-launch case, then re-enabled so
    // it's mid-scan / Initializing).
    assert!(
        try_reserve_initializing_phase(
            &volume_id,
            StartRequest::for_test(IndexVolumeKind::Smb),
            store,
            pool,
            pending,
            VolumeSignals::new(fresh(Some(Freshness::Stale)), NoopEventSink::shared()),
        )
        .is_ok(),
        "reserve must succeed"
    );
    assert_eq!(get_freshness(&volume_id), Some(Freshness::Stale), "loads Stale");
    assert!(db_path.exists(), "DB file exists before forget");
    assert!(
        get_read_pool_for(&volume_id).is_some(),
        "a reserved volume routes to its pool"
    );

    // Forget it.
    clear_index(&volume_id, Removal::Forgotten).expect("clear_index must succeed");

    // Badge goes gray (no instance ⇒ no freshness), and the DB is gone.
    assert_eq!(
        get_freshness(&volume_id),
        None,
        "forgetting a Stale index must transition it to gray, not a dangling Stale"
    );
    assert!(!is_active(&volume_id), "the instance must be removed");
    assert!(!db_path.exists(), "forget must delete the index DB from disk");
    // The withdraw-before-delete ordering, observed from the read side: by the time
    // the file is gone the volume routes nothing, so no reader can still be opening
    // a connection to it.
    assert!(
        get_read_pool_for(&volume_id).is_none(),
        "clear_index must withdraw the read pool, not just delete the DB"
    );

    clear_registry_and_pools();
}

/// Disconnect-storm resilience: rapidly connect/scan/disconnect/forget
/// two external volumes many times must never crash, wedge the registry, or
/// leave a dangling instance/freshness. Mirrors `tests/stress_tests_lifecycle.rs`'s
/// repeated-cycle philosophy at the registry-lifecycle level (the seam where
/// SMB/MTP churn actually lives: reserve → ScanStarted → ScanCompleted →
/// WatcherDied(disconnect) → forget/disable).
///
/// Each round alternates the teardown between `clear_index` (forget: delete
/// DB) and `stop_indexing` (disable: keep DB), and alternates which of the
/// two volume ids leads, so an interleave can't hide. After every round both
/// volumes must be fully gray (no instance, no freshness); after the storm
/// the registry must be empty of these ids and re-reservable (not wedged).
#[test]
fn disconnect_storm_two_volumes_never_wedges_the_registry() {
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();
    for vid in ["smb-storm", "mtp-storm:65537"] {
        INDEX_REGISTRY.lock().unwrap().remove(vid);
    }

    let dir = tempfile::tempdir().expect("temp dir");
    // Reserve a volume freshly as Stale (the load-as-Stale-on-launch case),
    // re-opening its DB each round (forget deletes it between rounds).
    let reserve_stale = |vid: &VolumeId| {
        let db_path = dir.path().join(format!("index-{vid}.db"));
        let store = IndexStore::open(&db_path).expect("open store");
        let pool = Arc::new(ReadPool::new(db_path.clone()).expect("pool"));
        let pending = Arc::new(PendingSizes::new());
        assert!(
            try_reserve_initializing_phase(
                vid,
                StartRequest::for_test(IndexVolumeKind::Smb),
                store,
                pool,
                pending,
                VolumeSignals::new(fresh(Some(Freshness::Stale)), NoopEventSink::shared()),
            )
            .is_ok(),
            "reserve {vid} must succeed (registry not wedged)"
        );
    };

    const ROUNDS: usize = 20;
    let vids = ["smb-storm", "mtp-storm:65537"].map(test_volume_id);
    for round in 0..ROUNDS {
        // Alternate which volume leads, so connect/disconnect ordering varies.
        let ordered: Vec<&VolumeId> = if round % 2 == 0 {
            vids.iter().collect()
        } else {
            vids.iter().rev().collect()
        };

        for &vid in &ordered {
            reserve_stale(vid);
            // A rescan begins and completes: Stale → Scanning → Fresh.
            apply_freshness_event(vid, FreshnessEvent::ScanStarted);
            assert_eq!(get_freshness(vid), Some(Freshness::Scanning), "round {round}: scanning");
            apply_freshness_event(vid, FreshnessEvent::ScanCompleted);
            assert_eq!(get_freshness(vid), Some(Freshness::Fresh), "round {round}: fresh");
            // The device disconnects / SMB session drops: Fresh → Stale.
            apply_freshness_event(vid, FreshnessEvent::WatcherDied);
            assert_eq!(
                get_freshness(vid),
                Some(Freshness::Stale),
                "round {round}: stale on disconnect"
            );
        }

        // Tear both down. Alternate forget (clear_index, deletes DB) vs.
        // disable (stop_indexing, keeps DB) so both teardown drains churn.
        for &vid in &ordered {
            if round % 2 == 0 {
                clear_index(vid, Removal::Forgotten).expect("clear_index must not fail under churn");
            } else {
                stop_indexing(vid).expect("stop_indexing must not fail under churn");
            }
            // Either way the badge must be gray: no instance ⇒ no freshness.
            assert_eq!(
                get_freshness(vid),
                None,
                "round {round}: {vid} must be gray after teardown"
            );
            assert!(!is_active(vid), "round {round}: {vid} instance must be gone");
        }
    }

    // The registry isn't wedged: both ids are absent and re-reservable.
    {
        let reg = INDEX_REGISTRY.lock().unwrap();
        for vid in vids {
            assert!(!reg.contains_key(&vid), "{vid} must not linger in the registry");
        }
    }
    reserve_stale(&test_volume_id("smb-storm"));
    assert!(
        is_active(&test_volume_id("smb-storm")),
        "registry still accepts a fresh reservation after the storm"
    );

    clear_registry_and_pools();
}

/// The startup-sweep source (the importance scheduler's `start` sweeps this):
/// a volume that loaded `Fresh` at launch — from its persisted
/// `scan_completed_at`, WITHOUT re-firing a `ScanCompleted` event — must still
/// be surfaced by `ready_volumes_with_kind`, or a bus-only scheduler would never
/// score it (the common restart case, plan Decision 4). A `Scanning`/`Stale`
/// volume is excluded (a `Scanning` one fires the bus when it finishes).
#[test]
fn ready_volumes_with_kind_surfaces_a_fresh_at_launch_volume() {
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();
    for vid in ["sweep-fresh", "sweep-stale", "sweep-scanning"] {
        INDEX_REGISTRY.lock().unwrap().remove(vid);
    }

    let dir = tempfile::tempdir().expect("temp dir");
    let reserve = |vid: &VolumeId, initial: Freshness| {
        let db_path = dir.path().join(format!("index-{vid}.db"));
        let store = IndexStore::open(&db_path).expect("open store");
        let pool = Arc::new(ReadPool::new(db_path.clone()).expect("pool"));
        let pending = Arc::new(PendingSizes::new());
        assert!(
            try_reserve_initializing_phase(
                vid,
                StartRequest::for_test(IndexVolumeKind::Local),
                store,
                pool,
                pending,
                VolumeSignals::new(fresh(Some(initial)), NoopEventSink::shared()),
            )
            .is_ok()
        );
    };

    // A Fresh-at-launch volume (loaded from a persisted completed scan), plus a
    // Stale and a Scanning one that must NOT be swept.
    reserve(&test_volume_id("sweep-fresh"), Freshness::Fresh);
    reserve(&test_volume_id("sweep-stale"), Freshness::Stale);
    reserve(&test_volume_id("sweep-scanning"), Freshness::Scanning);

    let ready: Vec<VolumeId> = ready_volumes_with_kind().into_iter().map(|(vid, _)| vid).collect();
    assert!(
        ready.iter().any(|v| v.as_str() == "sweep-fresh"),
        "a Fresh-at-launch volume must be swept (it never re-fires ScanCompleted)"
    );
    assert!(
        !ready.iter().any(|v| v.as_str() == "sweep-stale"),
        "a Stale volume has no authoritative scan to score yet"
    );
    assert!(
        !ready.iter().any(|v| v.as_str() == "sweep-scanning"),
        "a Scanning volume will fire ScanCompleted on the bus when it finishes"
    );

    clear_registry_and_pools();
}

/// The scan-completion chokepoint publishes on the lifecycle bus: firing
/// `ScanCompleted` through `apply_freshness_event_on` (both the local and
/// network paths funnel here) must advance the bus so the importance scheduler
/// sees it — even for a late subscriber (the `watch` retains the last value).
#[test]
fn scan_completed_publishes_on_the_lifecycle_bus() {
    use super::super::lifecycle_bus::{ScanState, subscribe};

    let freshness = fresh(Some(Freshness::Scanning));
    // Fire completion through the neutral chokepoint (no registry needed — the
    // publish keys off the volume id directly).
    apply_freshness_event_on(
        &freshness,
        &NoopEventSink,
        &test_volume_id("bus-chokepoint-test"),
        FreshnessEvent::ScanCompleted,
    );

    // A subscriber created AFTER the publish still sees the completion (the
    // late-subscriber replay the scheduler relies on).
    let rx = subscribe(&test_volume_id("bus-chokepoint-test"));
    assert!(
        matches!(*rx.borrow(), ScanState::Completed { .. }),
        "ScanCompleted through the chokepoint must publish on the bus"
    );
}

/// Wrap an initial freshness in the `Arc<Mutex<…>>` the reservation now
/// takes (the manager and the registry share this same handle in
/// production).
fn fresh(initial: Option<Freshness>) -> Arc<std::sync::Mutex<Option<Freshness>>> {
    Arc::new(std::sync::Mutex::new(initial))
}

/// Reset every registry-backed test global: remove ONLY the volume ids these
/// tests reserve, from the registry AND from the read-handle tables (which are
/// keyed separately, so a registry removal alone leaves a routable pool behind).
///
/// ❌ Never `INDEX_REGISTRY.clear()` here. The registry is a process-global shared
/// with EVERY other test module, and under bare `cargo test` (threads in one
/// process) concurrent tests register private per-volume instances into it
/// (`stress_test_helpers::TestInstanceGuard`). A blanket clear wipes those
/// mid-assertion, an isolation flake (a routed `hold_rescan` then finds no tracker
/// and silently no-ops). So remove exactly the ids reserved in this file; keep
/// this list in sync with them.
fn clear_registry_and_pools() {
    const STATE_TEST_VIDS: &[&str] = &[
        ROOT_VOLUME_ID,
        "smb-nas",
        "vol-a",
        "vol-b",
        "deadlock-test",
        "smb-fresh-test",
        "smb-disco-test",
        "smb-forget-test",
        "smb-storm",
        "mtp-storm:65537",
        "sweep-fresh",
        "sweep-stale",
        "sweep-scanning",
        "awaits-first-scan",
        "removable-initializing",
    ];
    let mut reg = INDEX_REGISTRY.lock().unwrap();
    for vid in STATE_TEST_VIDS {
        reg.remove(*vid);
    }
    drop(reg);
    for vid in STATE_TEST_VIDS {
        let vid = test_volume_id(vid);
        uninstall_read_pool(&vid);
        uninstall_pending_sizes(&vid);
    }
}

/// "Has this volume ever actually been walked?" is not "is it active?", and
/// `Index::start_volume` branches on the difference — a search-driven walk
/// registers an instance nothing has ever scanned, and an enable that treated it
/// as indexed would leave the drive unindexed forever.
///
/// A volume nobody registered, and one whose own start is still in flight, both
/// answer NO: there is nothing to scan, and a start already running needs no
/// second one.
#[test]
fn awaiting_a_first_scan_is_not_the_same_as_being_active() {
    let volume_id = test_volume_id("awaits-first-scan");
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    assert!(
        !awaits_its_first_scan(&volume_id),
        "an unregistered volume has no index to scan into"
    );

    let _dir = reserve_initializing_index_for_test(&volume_id, IndexVolumeKind::Local);
    assert!(is_active(&volume_id), "reserved ⇒ active");
    assert!(
        !awaits_its_first_scan(&volume_id),
        "a start already in flight owns the first scan"
    );

    clear_registry_and_pools();
}

/// A removable stop that meets a start still standing its manager up frees the
/// slot at once, but the drive isn't let go until that start has shut its
/// half-built manager down. Once the key is gone the registry has nothing left to
/// ask, so the start's hold is the only thing that can say so.
#[test]
fn a_removable_stop_waits_for_the_start_it_cancelled() {
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    let volume_id = test_volume_id("removable-initializing");
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("removable-initializing.db");
    // The start in flight: its reservation won, and it's somewhere inside
    // `resume_or_scan` with the hold it will hand its manager.
    let start = try_reserve_initializing_phase(
        &volume_id,
        StartRequest::for_test(IndexVolumeKind::LocalExternal),
        IndexStore::open(&db_path).expect("store"),
        Arc::new(ReadPool::new(db_path.clone()).expect("pool")),
        Arc::new(PendingSizes::new()),
        VolumeSignals::new(fresh(None), NoopEventSink::shared()),
    )
    .unwrap_or_else(|_| panic!("reserve {volume_id} must succeed from absent"));

    assert_eq!(
        stop_removable_volume(&volume_id, Duration::ZERO),
        RemovableStop::StillReleasing,
        "the start is still standing its manager up, so the drive isn't let go"
    );
    assert!(
        !is_active(&volume_id),
        "the slot is freed all the same, so nothing new starts over the cancelled start"
    );

    // The start sees its token cancelled at its re-lock and shuts its half-built
    // manager down, which is where the hold drops.
    drop(start);
    assert_eq!(
        stop_removable_volume(&volume_id, Duration::ZERO),
        RemovableStop::NothingToStop,
        "once the start is gone, nothing is left working on the drive"
    );
}

/// Reserve `volume_id` as a local external drive mounted at `root`, the way a start
/// does: the reservation reads the root's mount identity from whatever host is
/// installed.
/// A drive's mount point on this host: `/Volumes/<name>` on macOS and Linux, a folder on
/// `D:` on Windows, whose app paths start at a drive.
fn host_mount(name: &str) -> String {
    if cmdr_fs::app_path::PathFlavor::HOST == cmdr_fs::app_path::PathFlavor::Windows {
        format!("D:/Volumes/{name}")
    } else {
        format!("/Volumes/{name}")
    }
}

fn reserve_a_drive(dir: &std::path::Path, volume_id: &VolumeId, root: &str, life: &str) -> VolumeWork {
    let db_path = dir.join(format!("{life}.db"));
    try_reserve_initializing_phase(
        volume_id,
        StartRequest::for_test_at(
            IndexVolumeKind::LocalExternal,
            cmdr_fs::app_path::AppPathBuf::parse(root, cmdr_fs::app_path::PathFlavor::HOST).expect("an app path"),
        ),
        IndexStore::open(&db_path).expect("store"),
        Arc::new(ReadPool::new(db_path.clone()).expect("pool")),
        Arc::new(PendingSizes::new()),
        VolumeSignals::new(fresh(None), NoopEventSink::shared()),
    )
    .unwrap_or_else(|_| panic!("reserve {volume_id} must succeed from absent"))
}

/// A drive pulled while a start on it was stuck: the stop finds its filesystem mounted
/// nowhere, so it answers "released" at once rather than waiting on work that can
/// never let go. When the drive comes back under the same id, the stuck share of its
/// last life still never holds up a stop of the new one.
#[test]
fn a_removable_stop_never_waits_on_a_drive_that_already_left() {
    use crate::indexing::host::volumes::{FakeVolumeProvider, MountIdentity, install_for_test};

    let _lock = crate::indexing::handle::test_lock();
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();
    let volumes = FakeVolumeProvider::shared();
    let _host = install_for_test(volumes.clone());
    let dir = tempfile::tempdir().expect("temp dir");
    let (volume_id, root) = ("removable-vanished", host_mount("RemovableVanished"));
    let root = root.as_str();

    volumes.mount(root, MountIdentity::from_raw(41));
    let stuck = reserve_a_drive(dir.path(), &test_volume_id(volume_id), root, "first-life");
    volumes.mark_unmounted(root);
    assert_eq!(
        stop_removable_volume(&test_volume_id(volume_id), Duration::ZERO),
        RemovableStop::Released,
        "nothing this stop does can let go of a drive that's gone"
    );

    // The drive is back, and a new start reserves it under the same id.
    volumes.mount(root, MountIdentity::from_raw(42));
    let next_life = reserve_a_drive(dir.path(), &test_volume_id(volume_id), root, "next-life");
    assert_eq!(
        stop_removable_volume(&test_volume_id(volume_id), Duration::ZERO),
        RemovableStop::StillReleasing,
        "the new life's own start still counts"
    );
    drop(next_life);
    assert_eq!(
        stop_removable_volume(&test_volume_id(volume_id), Duration::ZERO),
        RemovableStop::NothingToStop,
        "and the stuck share of the drive's last life never does"
    );
    drop(stuck);
}

/// A drive renamed while mounted moves to a new mount point without ever leaving the
/// mount table. Its work still counts: a stop that read the old root's absence as
/// "gone" would answer "released" over work still reading a mounted drive, which is
/// the wedge an eject must never meet. Pulled at its new name, it's gone all the same.
#[test]
fn a_removable_stop_still_waits_on_a_drive_renamed_while_mounted() {
    use crate::indexing::host::volumes::{FakeVolumeProvider, MountIdentity, install_for_test};

    let _lock = crate::indexing::handle::test_lock();
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();
    let volumes = FakeVolumeProvider::shared();
    let _host = install_for_test(volumes.clone());
    let dir = tempfile::tempdir().expect("temp dir");
    let volume_id = test_volume_id("removable-renamed");
    let (old_name, new_name) = (host_mount("RemovableOldName"), host_mount("RemovableNewName"));

    volumes.mount(&old_name, MountIdentity::from_raw(43));
    let stuck = reserve_a_drive(dir.path(), &volume_id, &old_name, "renamed");
    volumes.rename_mount(&old_name, &new_name);
    assert_eq!(
        stop_removable_volume(&volume_id, Duration::ZERO),
        RemovableStop::StillReleasing,
        "the drive is still mounted, so the start working on it still holds it"
    );

    volumes.mark_unmounted(&new_name);
    assert_eq!(
        stop_removable_volume(&volume_id, Duration::ZERO),
        RemovableStop::NothingToStop,
        "pulled at its new name, its stuck start holds nothing up"
    );
    drop(stuck);
}

/// Tests that mutate `INDEX_REGISTRY` serialize on this guard (mirrors
/// `tests/integration_tests.rs`'s `INDEXING_TEST_GUARD`).
static INDEX_REGISTRY_TEST_GUARD: LazyLock<std::sync::Mutex<()>> = LazyLock::new(|| std::sync::Mutex::new(()));

/// Clearing has to reach a database no volume has an instance for. That's the
/// ordinary shape once a search can walk: the walk stands a writer up, the app
/// restarts, and with drive indexing off nothing ever registers that volume
/// again — so the registry lookup that used to answer "not indexed, nothing to
/// do" was leaving real disk behind with no way for anyone to reclaim it.
#[test]
fn clearing_reaches_a_database_no_volume_is_registered_for() {
    let _lock = crate::indexing::handle::test_lock();
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    let dir = tempfile::tempdir().expect("temp dir");
    let _config = crate::indexing::host::config::install_data_dir_for_test(dir.path());
    let db_path = dir.path().join("index-smb-walked-only.db");
    std::fs::write(&db_path, vec![0u8; 64]).expect("write db");
    std::fs::write(dir.path().join("index-smb-walked-only.db-wal"), vec![0u8; 8]).expect("write wal");

    assert!(
        !is_active(&test_volume_id("smb-walked-only")),
        "test setup: nothing is registered"
    );
    clear_index(&test_volume_id("smb-walked-only"), Removal::Forgotten)
        .expect("clearing an unregistered index must succeed");

    assert!(!db_path.exists(), "the database must be gone");
    assert!(
        !dir.path().join("index-smb-walked-only.db-wal").exists(),
        "its WAL sidecar must go with it"
    );
}

/// "Clear index" in settings means the whole index, not the boot disk's: a
/// search walks whichever drive it's pointed at, so the disk it accumulates can
/// belong to a share nobody ever turned indexing on for. The sweep therefore
/// takes the union of what's registered and what's on disk.
#[test]
fn clearing_everything_takes_the_registered_and_the_forgotten_alike() {
    let _lock = crate::indexing::handle::test_lock();
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    let dir = tempfile::tempdir().expect("temp dir");
    let _config = crate::indexing::host::config::install_data_dir_for_test(dir.path());

    // One volume with a live instance, one database with nobody behind it.
    let live_db = dir.path().join("index-smb-nas.db");
    let store = IndexStore::open(&live_db).expect("open store");
    let pool = Arc::new(ReadPool::new(live_db.clone()).expect("pool"));
    assert!(
        try_reserve_initializing_phase(
            &test_volume_id("smb-nas"),
            StartRequest::for_test(IndexVolumeKind::Smb),
            store,
            pool,
            Arc::new(PendingSizes::new()),
            VolumeSignals::new(fresh(Some(Freshness::Stale)), NoopEventSink::shared()),
        )
        .is_ok(),
        "reserve must succeed"
    );
    let orphan_db = dir.path().join("index-mtp-old-phone.db");
    std::fs::write(&orphan_db, vec![0u8; 64]).expect("write orphan db");

    clear_every_index().expect("the sweep must succeed");

    assert!(!live_db.exists(), "the registered volume's database must go");
    assert!(!orphan_db.exists(), "so must the one nothing registered");
    assert!(!is_active(&test_volume_id("smb-nas")), "and the instance with it");
    assert_eq!(
        crate::indexing::resources::retention::total_index_db_bytes(),
        0,
        "nothing is left to report"
    );
}

/// Stand in for a share's folder-importance database: the main file and the two
/// sidecars a live writer leaves beside it, all named after the volume id.
fn write_importance_files(data_dir: &std::path::Path, volume_id: &VolumeId) -> [PathBuf; 3] {
    let files = ["db", "db-wal", "db-shm"].map(|ext| data_dir.join(format!("importance-{volume_id}.{ext}")));
    for file in &files {
        std::fs::write(file, vec![0u8; 32]).expect("write an importance file");
    }
    files
}

/// Forgetting a share takes everything the index kept for it, and the index
/// database is only one of those things. The folder-importance database is named
/// after the same volume id and scores folders of an index that no longer exists,
/// so it goes too. Pre-fix it stayed: a production data dir held three
/// `importance-smb-*.db` (34 MB, 20 MB, 20 KB) with no `index-smb-*.db` left
/// beside any of them, and nothing would ever have collected them.
#[test]
fn forgetting_a_share_leaves_none_of_its_databases_behind() {
    const VOLUME_ID: &str = "smb-forget-siblings";
    let volume_id = test_volume_id(VOLUME_ID);
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join(format!("index-{VOLUME_ID}.db"));
    let store = IndexStore::open(&db_path).expect("open store");
    let pool = Arc::new(ReadPool::new(db_path.clone()).expect("pool"));
    assert!(
        try_reserve_initializing_phase(
            &volume_id,
            StartRequest::for_test(IndexVolumeKind::Smb),
            store,
            pool,
            Arc::new(PendingSizes::new()),
            VolumeSignals::new(fresh(Some(Freshness::Stale)), NoopEventSink::shared()),
        )
        .is_ok(),
        "reserve must succeed"
    );
    let importance = write_importance_files(dir.path(), &volume_id);

    clear_index(&volume_id, Removal::Forgotten).expect("forgetting the share must succeed");

    assert!(!db_path.exists(), "the index database goes");
    for file in &importance {
        assert!(!file.exists(), "{} must go with it", file.display());
    }
    clear_registry_and_pools();
}

/// A share that stops (disconnected, turned off, the watchdog) keeps its files,
/// and the threads that read it let go of the connections they cached to BOTH of
/// its databases. Pre-fix nothing asked them to: a production run with no share
/// indexed at all still held 8 and 6 connections on two shares' importance
/// databases, in blocking threads that had read them hours earlier.
///
/// The open counter is the observable. A cached connection is reused, so a read
/// that has to open again proves the cached one was closed.
#[test]
fn stopping_a_share_retires_the_read_connections_cached_to_its_databases() {
    use crate::importance::store::{ImportanceStore, importance_db_path};
    use crate::importance::{ImportanceIndex, SignalSet};
    use cmdr_fs::sqlite_util::open_count_for;

    const VOLUME_ID: &str = "smb-stop-retires-readers";
    let volume_id = test_volume_id(VOLUME_ID);
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join(format!("index-{VOLUME_ID}.db"));
    let store = IndexStore::open(&db_path).expect("open store");
    let pool = Arc::new(ReadPool::new(db_path.clone()).expect("pool"));
    assert!(
        try_reserve_initializing_phase(
            &volume_id,
            StartRequest::for_test(IndexVolumeKind::Smb),
            store,
            Arc::clone(&pool),
            Arc::new(PendingSizes::new()),
            VolumeSignals::new(fresh(Some(Freshness::Stale)), NoopEventSink::shared()),
        )
        .is_ok(),
        "reserve must succeed"
    );
    let importance_db = importance_db_path(dir.path(), &volume_id);
    drop(ImportanceStore::open(&importance_db).expect("create the importance database"));
    let importance = ImportanceIndex::open(dir.path(), &volume_id, SignalSet::listing_only());

    // This thread reads both databases, so it caches a connection to each.
    pool.with_conn(|_| ()).expect("read the index");
    assert_eq!(importance.scored_folder_count().expect("read importance"), 0);
    let (index_opens, importance_opens) = (open_count_for(&db_path), open_count_for(&importance_db));
    assert_eq!(importance.scored_folder_count().expect("read importance"), 0);
    assert_eq!(
        open_count_for(&importance_db),
        importance_opens,
        "test setup: a second read reuses the cached connection"
    );

    stop_indexing(&volume_id).expect("stop");

    assert!(db_path.exists() && importance_db.exists(), "a stop keeps the files");
    // The files are still there, so both reads answer, each by opening again.
    assert_eq!(importance.scored_folder_count().expect("read importance"), 0);
    assert_eq!(
        open_count_for(&importance_db),
        importance_opens + 1,
        "the importance connection cached before the stop was closed"
    );
    pool.with_conn(|_| ()).expect("read the index");
    assert_eq!(open_count_for(&db_path), index_opens + 1, "and so was the index's");
    clear_registry_and_pools();
}

/// The same, for a share nothing is registered for: the shape a forgotten drive
/// has after a restart, and the one "Clear index" in settings sweeps.
#[test]
fn forgetting_a_share_nothing_is_registered_for_takes_its_importance_database_too() {
    const VOLUME_ID: &str = "smb-forget-offline-siblings";
    let _lock = crate::indexing::handle::test_lock();
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    let dir = tempfile::tempdir().expect("temp dir");
    let _config = crate::indexing::host::config::install_data_dir_for_test(dir.path());
    let db_path = dir.path().join(format!("index-{VOLUME_ID}.db"));
    std::fs::write(&db_path, vec![0u8; 64]).expect("write db");
    let importance = write_importance_files(dir.path(), &test_volume_id(VOLUME_ID));

    clear_index(&test_volume_id(VOLUME_ID), Removal::Forgotten).expect("forgetting the share must succeed");

    assert!(!db_path.exists(), "the index database goes");
    for file in &importance {
        assert!(!file.exists(), "{} must go with it", file.display());
    }
}

/// Clearing the index, for one drive or all of them, never costs a person the record of
/// which folders they opened: that's theirs, and an index is a cache. Before the visits
/// had a store of their own, both of these deleted them.
#[test]
fn no_way_of_clearing_an_index_takes_what_a_person_visited() {
    let _lock = crate::indexing::handle::test_lock();
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    let dir = tempfile::tempdir().expect("temp dir");
    let _config = crate::indexing::host::config::install_data_dir_for_test(dir.path());
    let ids = ["root", "smb-cleared-share"];
    let write_indexes = || {
        for id in ids {
            std::fs::write(dir.path().join(format!("index-{id}.db")), [0u8; 64]).expect("write db");
            write_importance_files(dir.path(), &test_volume_id(id));
        }
    };
    let visits = ids.map(|id| dir.path().join(format!("visits-{id}.db")));
    for file in &visits {
        std::fs::write(file, b"where the person went").expect("visits");
    }

    write_indexes();
    clear_every_index().expect("clear everything");
    write_indexes();
    for id in ids {
        clear_index(&test_volume_id(id), Removal::Forgotten).expect("clear one");
    }

    for id in ids {
        assert!(!dir.path().join(format!("index-{id}.db")).exists(), "the index went");
        assert!(!dir.path().join(format!("importance-{id}.db")).exists());
    }
    for file in &visits {
        assert_eq!(std::fs::read(file).expect("kept"), b"where the person went");
    }
    assert_eq!(
        crate::indexing::resources::retention::total_index_db_bytes(),
        0,
        "and they don't count as the index's disk use"
    );
}

/// "Clear index" reaches an importance database whose index is ALREADY gone: the
/// leftovers of every share forgotten before the two were removed together. It
/// is the one way a person reclaims them, so the sweep reads every store's files
/// and not just the index's.
#[test]
fn clearing_everything_reclaims_an_importance_database_whose_index_is_already_gone() {
    let _lock = crate::indexing::handle::test_lock();
    let _guard = INDEX_REGISTRY_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    clear_registry_and_pools();

    let dir = tempfile::tempdir().expect("temp dir");
    let _config = crate::indexing::host::config::install_data_dir_for_test(dir.path());
    let leftover = write_importance_files(dir.path(), &test_volume_id("smb-forgotten-long-ago"));
    assert_eq!(
        crate::indexing::resources::retention::total_index_db_bytes(),
        96,
        "what a clear would reclaim is what the settings screen reports"
    );

    clear_every_index().expect("the sweep must succeed");

    for file in &leftover {
        assert!(!file.exists(), "{} must be reclaimed", file.display());
    }
}

/// **Every phase a start can meet, and what it does about each.** The bug this
/// pins existed because one of the five was never considered: the reservation
/// asked `contains_key`, which conflates "already live, correctly refuse" with "on
/// its way out, must not refuse".
///
/// Driven against a registry of its own, so the phases can be placed rather than
/// raced. Three of the five need no manager and are placed here; the two that do
/// are pinned end-to-end next door in `cover::cold_drive_tests`:
/// - `Running` — `activation::turning_indexing_on_after_a_walk_covers_the_drive_without_truncating_it`
///   ("an indexed drive is left alone": a start on a live volume walks nothing again).
/// - `Detached`, both shapes — `toggles::a_start_on_a_detached_drive_lets_its_manager_come_back`
///   and `toggles::two_teardowns_and_a_start_in_one_window_end_with_a_rebuilt_index`.
#[test]
fn a_start_answers_every_phase_it_can_meet() {
    let phase_table = test_volume_id("phase-table");
    let phase_table_absent = test_volume_id("phase-table-absent");
    let dir = tempfile::tempdir().expect("temp dir");
    let mut nth = 0;
    // A registry holding one volume in `phase`, plus a reservation attempt against
    // it. Answers what the reservation returned and what the phase became.
    let mut reserve_over = |phase: IndexPhase| {
        nth += 1;
        let registry: Registry = std::sync::Mutex::new(HashMap::new());
        registry.lock_ignore_poison().insert(
            phase_table.clone(),
            IndexInstance {
                phase,
                started_as: StartRequest::for_test(IndexVolumeKind::Local),
                signals: VolumeSignals::new(fresh(None), NoopEventSink::shared()),
                work: VolumeWork::for_test(&phase_table),
            },
        );
        let db_path = dir.path().join(format!("phase-table-{nth}.db"));
        let store = IndexStore::open(&db_path).expect("store");
        let refused = try_reserve_initializing_phase_on(
            &registry,
            &phase_table,
            StartRequest::for_test(IndexVolumeKind::Local),
            store,
            Arc::new(ReadPool::new(db_path.clone()).expect("pool")),
            Arc::new(PendingSizes::new()),
            VolumeSignals::new(fresh(None), NoopEventSink::shared()),
        )
        .is_err();
        let recorded = matches!(
            registry.lock_ignore_poison().get("phase-table").map(|i| &i.phase),
            Some(IndexPhase::ShuttingDown { restart: Some(_), .. })
        );
        // The pool went into the process-wide table under a name no other test uses.
        uninstall_read_pool(&phase_table);
        uninstall_pending_sizes(&phase_table);
        (refused, recorded)
    };

    // ABSENT: the only legitimate start. Proven by the reservations above; here we
    // only need it to not be one of the refusals below.
    let absent: Registry = std::sync::Mutex::new(HashMap::new());
    let db_path = dir.path().join("phase-table-absent.db");
    assert!(
        try_reserve_initializing_phase_on(
            &absent,
            &phase_table_absent,
            StartRequest::for_test(IndexVolumeKind::Local),
            IndexStore::open(&db_path).expect("store"),
            Arc::new(ReadPool::new(db_path.clone()).expect("pool")),
            Arc::new(PendingSizes::new()),
            VolumeSignals::new(fresh(None), NoopEventSink::shared()),
        )
        .is_ok(),
        "an absent key is the one shape a start may take",
    );
    uninstall_read_pool(&phase_table_absent);
    uninstall_pending_sizes(&phase_table_absent);

    // INITIALIZING: a start for this volume is already in flight and will land
    // `Running`. Refusing is idempotence, and there is nothing to record — the
    // volume the caller wants is on its way.
    let init_store = IndexStore::open(&dir.path().join("phase-table-init.db")).expect("store");
    assert_eq!(
        reserve_over(IndexPhase::Initializing { store: init_store }),
        (true, false),
        "a start already in flight needs no second one",
    );

    // SHUTTING DOWN: the volume is on its way OUT, so the start is RECORDED and the
    // drain carries it out. ❗ This is the whole bug: refusing here silently drops
    // what the user asked for, and the disable's veto then lands on top of it.
    assert_eq!(
        reserve_over(IndexPhase::ShuttingDown {
            restart: None,
            then_clear: None,
            paused_for: None,
        }),
        (true, true),
        "a start meeting a drain has to be recorded, never bounced",
    );

    // FAILED: refused here, and rightly — `start_indexing_for` clears a dead index
    // out of the way BEFORE it ever reserves, so a start only reaches this arm if
    // the volume re-failed in the window. Recording a restart on an instance
    // nothing is draining would strand it.
    assert_eq!(
        reserve_over(IndexPhase::Failed {
            reason: IndexFailure {
                code: 10,
                extended_code: 778,
            },
            db_path: dir.path().join("dead.db"),
        }),
        (true, false),
        "a dead index is cleared by the choke point, not recorded against",
    );

    // PAUSED: nothing runs on it, and the database is fine. The start TAKES the
    // slot over (no refusal, nothing recorded), so the volume's reads swap pools in
    // one step instead of going dark between a teardown and a reservation.
    assert_eq!(
        reserve_over(IndexPhase::Paused {
            db_path: dir.path().join("paused.db"),
            why: SpaceStop::BelowThreshold,
        }),
        (false, false),
        "a start takes a paused slot over",
    );
}
