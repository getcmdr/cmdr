//! Where a `MustScanSubDirs` anchor goes: the shallow/deep split between the
//! visible scanner and the throttled reconcile drain, escalation when the
//! parent chain is missing, and the queue that drains itself.

use super::*;
use crate::indexing::hold::{self, HoldKind};
use crate::indexing::paths::app_text::native_text;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{VolumeId, root_volume_id};

#[tokio::test]
async fn must_scan_sub_dirs_queued() {
    let mut reconciler = EventReconciler::new();
    reconciler.switch_to_live();

    let (writer, dir, _conn) = setup_test_writer();
    // A path the test owns and never creates: the settle delay holds back an anchor
    // whose directory EXISTS and is young, so an absolute `/test/dir` made this test
    // depend on whatever else on the machine had just created one (it failed that way
    // once in a root-run Linux CI container, 2026-10-20).
    let anchor = dir.path().join("never-created");
    // The walk of a missing anchor ends in under a millisecond and re-queues the
    // ancestor its escalation resolves (`/private` on a Mac) into `pending_rescans`.
    // Read straight after the enqueue, that raced the walk (#732), so the gate holds
    // the started walk before its first read while the test looks.
    let gate = rescan::gate::GateHandle::arm(&anchor);
    reconciler.queue_must_scan_sub_dirs(anchor, &writer);
    assert!(
        gate.wait_until_held(Duration::from_secs(10)),
        "the rescan thread reaches its walk"
    );

    // Should not have any pending rescans after starting one
    // (it was popped from the set and started)
    assert!(reconciler.pending_rescans.lock().unwrap().is_empty());
    assert!(reconciler.rescan_active.load(Ordering::Relaxed));

    writer.shutdown();
}

#[tokio::test]
async fn must_scan_sub_dirs_deduplication() {
    let mut reconciler = EventReconciler::new();
    reconciler.switch_to_live();

    // Mark rescan as active so new ones get queued
    reconciler.rescan_active.store(true, Ordering::Relaxed);

    let (writer, _dir, _conn) = setup_test_writer();
    reconciler.queue_must_scan_sub_dirs(PathBuf::from("/test/dir"), &writer);
    reconciler.queue_must_scan_sub_dirs(PathBuf::from("/test/dir"), &writer);
    reconciler.queue_must_scan_sub_dirs(PathBuf::from("/test/other"), &writer);

    // Deduplication: only 2 unique paths should be queued
    assert_eq!(reconciler.pending_rescans.lock().unwrap().len(), 2);

    writer.shutdown();
}

// ── Depth-split MustScanSubDirs routing (churn resilience, Fix 1) ─

fn must_scan_dir_flags() -> FsEventFlags {
    FsEventFlags {
        must_scan_sub_dirs: true,
        item_is_dir: true,
        ..Default::default()
    }
}

/// A root-scale `MustScanSubDirs` must take the VISIBLE scanner path, not the
/// invisible reconcile hold. Pre-fix, `process_live_event` queued `/` onto the
/// reconcile drain, which holds the per-dir hourglass for the whole ~20-min walk
/// (`reconcile/reconciler/rescan.rs`) and — under continuous root churn — never releases it
/// (the stuck-hourglass bug). Post-fix, a shallow anchor routes to the scanner: no
/// hold, nothing queued on the drain.
#[tokio::test]
async fn root_scale_must_scan_routes_to_scanner_without_a_stuck_hold() {
    // A private per-volume instance (see `setup_private_writer`): the hold routes
    // to a PRIVATE tracker, so a fresh volume id also gives the shallow anchor a
    // clean sweep window without touching the process-global `SHALLOW_SWEEPS`.
    let volume_id = test_volume_id("smb://reconciler-test-root-scale");
    let (writer, _dir, conn, instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    reconciler.switch_to_live();
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    // Drive a real root-scale MustScanSubDirs event through the live path.
    let mut pending = HashSet::new();
    reconciler.process_live_event(&make_event("/", 1, must_scan_dir_flags()), &conn, &writer, &mut pending);

    // Routed to the visible scanner...
    assert_eq!(
        sink.lock().unwrap().len(),
        1,
        "a shallow (root-scale) anchor routes to the scanner"
    );
    // The trigger names the reason, never the anchor: it rides into later log lines as plain
    // text, and the routing line already logs the anchor marked.
    assert_eq!(sink.lock().unwrap()[0], "shallow MustScanSubDirs");
    // ...and took NO reconcile hourglass hold, and queued nothing on the drain.
    assert!(
        !instance.tracker.is_pending("/"),
        "the scanner path must NOT hold the per-dir hourglass (the stuck-hold bug)"
    );
    assert!(
        reconciler.pending_rescans_snapshot().is_empty(),
        "nothing is queued on the reconcile drain"
    );
    assert!(!reconciler.is_rescan_active_for_test(), "no reconcile was spawned");

    writer.shutdown();
}

/// End to end through the live path: the SECOND root-scale `MustScanSubDirs`
/// must not reach the scanner, and must not fall back onto the reconcile drain
/// either.
///
/// Scope, deliberately stated: this pins that the live path CONSULTS the window
/// and that a coalesced anchor goes nowhere. It does NOT pin the window's length
/// — it fires both events in the same second, which the old 45 s cooldown would
/// have coalesced too. The length is pinned by `rescan::route`'s unit tests, which
/// inject the clock; `route_to_visible_sweep` reads the wall clock directly, so
/// a day-long window can't be exercised here without injecting a clock through
/// the live path.
#[tokio::test]
async fn a_second_root_scale_must_scan_does_not_reach_the_scanner() {
    // Private per-volume instance; a fresh volume id starts with a clean sweep
    // window, so the first `/` sweeps and the second coalesces.
    let volume_id = test_volume_id("smb://reconciler-test-second-root-scale");
    let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    reconciler.switch_to_live();
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    let mut pending = HashSet::new();
    // Two root-scale anchors, exactly the shape production sees: `/` twice.
    reconciler.process_live_event(&make_event("/", 1, must_scan_dir_flags()), &conn, &writer, &mut pending);
    reconciler.process_live_event(&make_event("/", 2, must_scan_dir_flags()), &conn, &writer, &mut pending);

    assert_eq!(
        sink.lock().unwrap().len(),
        1,
        "only the leading-edge anchor sweeps; the second is coalesced for the day"
    );
    // And the coalesced one still didn't fall back onto the reconcile drain.
    assert!(
        reconciler.pending_rescans_snapshot().is_empty(),
        "a coalesced shallow anchor must not queue an invisible reconcile instead"
    );

    writer.shutdown();
}

/// The counterpart: a deep/narrow `MustScanSubDirs` anchor keeps the throttled
/// reconcile drain (holds the hourglass, queues the anchor). Routing splits by
/// depth, so the deep path must NOT reach the scanner.
#[tokio::test]
async fn deep_must_scan_keeps_the_reconcile_drain() {
    // Private per-volume instance: the deep anchor's hourglass hold routes to this
    // volume's PRIVATE tracker, so the `is_pending` assertion below is immune to a
    // foreign root writer clearing the shared root tracker mid-assertion (this was
    // the root-cause flake — its panic poisoned `PENDING_SIZES_TEST_MUTEX` and
    // cascaded into every other holder).
    let volume_id = test_volume_id("smb://reconciler-test-deep");
    let (writer, _dir, conn, instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    reconciler.switch_to_live();
    // Keep the queued anchor visible (no spawn), so we assert on the queue directly.
    reconciler.rescan_active.store(true, Ordering::Relaxed);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    // Depth 5: well past the shallow threshold, so it reconciles in place.
    let deep = "/aaa/bbb/ccc/ddd/target";
    let mut pending = HashSet::new();
    reconciler.process_live_event(
        &make_event(deep, 1, must_scan_dir_flags()),
        &conn,
        &writer,
        &mut pending,
    );

    assert!(
        sink.lock().unwrap().is_empty(),
        "a deep anchor must NOT route to the scanner"
    );
    assert_eq!(
        reconciler.pending_rescans_snapshot(),
        vec![PathBuf::from(deep)],
        "the deep anchor is queued on the reconcile drain"
    );
    assert!(
        instance.tracker.is_pending(deep),
        "the reconcile drain holds the per-dir hourglass for a deep anchor"
    );

    writer.shutdown();
}

// ── Missing-parent escalation (Leak B) ──────────────────────────

/// A live creation whose parent chain is absent must NOT be dropped: it escalates
/// to a rescan of the HIGHEST missing dir (the child of the deepest existing
/// dir), so `reconcile_subtree` anchors at an existing parent and discovers the
/// whole missing chain. Pre-fix this silently dropped the credit.
#[tokio::test(flavor = "multi_thread")]
async fn missing_parent_creation_escalates_to_highest_missing_dir() {
    let (writer, _dir, conn) = setup_test_writer();
    let db_path = writer.db_path();
    let space = IndexPathSpace::root();

    // On disk: <base>/mid/leaf/file.txt exists; only <base> and up is indexed.
    let base = non_excluded_tempdir();
    let deep = base.path().join("mid").join("leaf");
    std::fs::create_dir_all(&deep).expect("create deep dirs");
    let file = deep.join("file.txt");
    std::fs::write(&file, b"hi").expect("write file");

    let base_abs = space.absolute(&native_text(base.path()));
    ensure_path_in_db(&db_path, &base_abs, &writer);

    let mut reconciler = EventReconciler::new();
    reconciler.switch_to_live();
    // Keep the queued anchor visible in the set (don't spawn a rescan).
    reconciler.rescan_active.store(true, Ordering::Relaxed);

    let file_abs = space.absolute(&native_text(&file));
    let event = make_event(&file_abs, 1, created_file_flags());
    let mut pending = HashSet::new();
    reconciler.process_live_event(&event, &conn, &writer, &mut pending);

    let queued: Vec<PathBuf> = reconciler.pending_rescans.lock().unwrap().iter().cloned().collect();
    let expected = PathBuf::from(format!("{base_abs}/mid"));
    assert_eq!(
        queued,
        vec![expected],
        "escalates to the highest missing dir (child of the deepest existing dir)"
    );

    writer.shutdown();
}

/// `reconcile_subtree` on a root whose parent chain is missing escalates via its
/// `ReconcileSummary.escalation` (the caller re-queues an anchor closer to the
/// volume root), instead of dropping the whole subtree's credit.
#[test]
fn reconcile_subtree_missing_chain_escalates() {
    let (writer, _dir, conn) = setup_test_writer();
    let db_path = writer.db_path();
    let space = IndexPathSpace::root();

    let base = non_excluded_tempdir();
    let deep = base.path().join("mid").join("leaf");
    std::fs::create_dir_all(&deep).expect("create deep dirs");
    let base_abs = space.absolute(&native_text(base.path()));
    ensure_path_in_db(&db_path, &base_abs, &writer);

    let work = VolumeWork::for_test(&root_volume_id());
    let leaf_abs = space.absolute(&native_text(&deep));
    let summary = reconcile_subtree(Path::new(&leaf_abs), &space, &conn, &writer, &work, None).expect("reconcile ok");
    assert_eq!(
        summary.escalation,
        Some(PathBuf::from(format!("{base_abs}/mid"))),
        "escalates to the highest missing dir"
    );

    writer.shutdown();
}

/// A parent component that resolves to a FILE row (a stale file→dir type change)
/// counts as MISSING: the anchor re-lists the deepest existing DIR so the diff
/// deletes the stale file row and inserts the dir — never parenting under a file.
#[test]
fn escalation_anchor_stops_at_a_file_parent() {
    let (writer, _dir, conn) = setup_test_writer();
    let db_path = writer.db_path();
    let space = IndexPathSpace::root();

    let base = non_excluded_tempdir();
    let base_abs = space.absolute(&native_text(base.path()));
    ensure_path_in_db(&db_path, &base_abs, &writer);
    // Insert "mid" as a FILE under base.
    {
        let wconn = IndexStore::open_write_connection(&db_path).unwrap();
        let base_id = store::resolve_path(&wconn, &base_abs).unwrap().unwrap();
        IndexStore::insert_entry_v2(&wconn, base_id, "mid", false, false, Some(1), Some(1), None, None).unwrap();
    }

    let target = format!("{base_abs}/mid/leaf/x.txt");
    let anchor = resolve_escalation_anchor(&space, &conn, &target);
    assert_eq!(
        anchor,
        Some(PathBuf::from(&base_abs)),
        "a file parent forces re-listing the deepest existing dir"
    );

    writer.shutdown();
}

/// A finished rescan starts the next queued one itself: the completion handler
/// drains `pending_rescans`, so a path queued behind an active walk runs without
/// waiting for another `must_scan_sub_dirs` event to happen along.
///
/// The throttle is off because both walks escalate to the ancestor their missing
/// roots share: when the first got through it before the second asked, that ancestor
/// rested for a minute, and here no sweep tick comes to pick it up (#2273).
#[tokio::test]
async fn queued_rescans_start_after_active_completes() {
    let mut reconciler = EventReconciler::new();
    reconciler.disable_rescan_throttle_for_test();
    reconciler.switch_to_live();

    let (writer, _dir, _conn) = setup_test_writer();

    // Held at its start, so the second one is sure to queue behind it.
    let first = PathBuf::from("/nonexistent_cmdr_test/first");
    let second = PathBuf::from("/nonexistent_cmdr_test/second");
    let gate = rescan::gate::GateHandle::arm(&first);
    reconciler.queue_must_scan_sub_dirs(first, &writer);
    assert!(
        gate.wait_until_held(Duration::from_secs(5)),
        "the first rescan reaches its walk"
    );
    reconciler.queue_must_scan_sub_dirs(second.clone(), &writer);
    assert_eq!(reconciler.pending_rescans_snapshot(), [second]);
    gate.open();

    // Poll to quiescence, never sleep a fixed span: the completion handler clears
    // `rescan_active` BEFORE it drains, and each escalation is a walk of its own.
    cmdr_fs::testing::wait_until_async(
        Duration::from_secs(5),
        "the rescan queue to drain after each active rescan completes",
        || !reconciler.is_rescan_active_for_test() && reconciler.pending_rescans_snapshot().is_empty(),
    )
    .await;

    writer.shutdown();
}

/// A subtree rescan runs on a thread of its own that nothing joins, so it holds its
/// volume from the moment it's spawned until its walk is done, whether or not the
/// loop that queued it is still there.
#[tokio::test]
async fn a_subtree_rescan_holds_its_volume_until_its_walk_is_done() {
    let volume_id = test_volume_id("reconciler-test-rescan-holds");
    let (writer, dir, _conn) = setup_test_writer();
    // A real, tiny tree the index already holds, so the walk has something to read and
    // no reason to escalate to an ancestor.
    let tree = tempfile::Builder::new()
        .prefix("cmdr-rescan-holds-")
        .tempdir_in(std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .expect("temp tree");
    let anchor = tree.path().join("anchor");
    std::fs::create_dir_all(anchor.join("inner")).expect("dirs");
    ensure_path_in_db(&dir.path().join("test-reconciler.db"), &native_text(&anchor), &writer);
    let gate = rescan::gate::GateHandle::arm(&anchor);
    let volume = VolumeWork::for_test(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        volume.child(HoldKind::LiveLoop),
    );
    reconciler.disable_rescan_throttle_for_test();
    reconciler.switch_to_live();

    reconciler.queue_must_scan_sub_dirs(anchor.clone(), &writer);
    assert!(
        gate.wait_until_held(Duration::from_secs(10)),
        "the rescan thread reaches its walk"
    );
    drop(reconciler);
    drop(volume);
    assert_eq!(
        hold::wait_until_released(&volume_id, Duration::ZERO),
        hold::Release::StillHeld(vec![(HoldKind::SubtreeRescan, 1)]),
        "the rescan thread still holds the volume, and the loop that queued it doesn't"
    );

    gate.open();
    assert_eq!(
        hold::wait_until_released(&volume_id, Duration::from_secs(10)),
        hold::Release::Released,
        "and it lets go once its walk is done"
    );
    writer.shutdown();
}

/// A file row right under `/` (a top-level symlink, say) never turns an event below it
/// into a walk of the whole boot disk. An external drive's root still heals that way.
#[test]
fn a_top_level_file_row_never_escalates_to_the_whole_boot_disk() {
    let (writer, _dir, conn) = setup_test_writer();
    IndexStore::insert_entry_v2(&conn, ROOT_ID, "home", false, true, None, None, None, None).unwrap();
    let boot = resolve_escalation_anchor(&IndexPathSpace::root(), &conn, "/home/someone/file.txt");
    assert_eq!(boot, None);
    let drive = IndexPathSpace::mount_rooted("/Volumes/X".to_string());
    let external = resolve_escalation_anchor(&drive, &conn, "/Volumes/X/home/someone/file.txt");
    assert_eq!(external, Some(PathBuf::from("/Volumes/X")));
    writer.shutdown();
}

/// A volume's own root takes the visible sweep however it gets to the queue: on the
/// drain, every removal on the volume is under it, and each one queues it again (#2020).
/// Linux mounts drives deep enough (`/run/media/me/X`) to read as a narrow anchor.
#[tokio::test]
async fn a_volumes_root_never_rests_on_the_drain() {
    for (name, space, root) in [
        ("boot", IndexPathSpace::root(), "/"),
        (
            "drive",
            IndexPathSpace::mount_rooted("/run/media/me/X"),
            "/run/media/me/X",
        ),
    ] {
        for by_event in [true, false] {
            let volume_id = test_volume_id(&format!("smb://reconciler-test-root-{name}-{by_event}"));
            let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
            let mut reconciler =
                EventReconciler::new_for(volume_id.clone(), space.clone(), VolumeWork::for_test(&volume_id));
            reconciler.switch_to_live();
            reconciler.rescan_active.store(true, Ordering::Relaxed);
            let sink = Arc::new(Mutex::new(Vec::<String>::new()));
            reconciler.set_recording_scan_trigger(Arc::clone(&sink));

            if by_event {
                let event = make_event(root, 1, must_scan_dir_flags());
                reconciler.process_live_event(&event, &conn, &writer, &mut HashSet::new());
            } else {
                // An escalation, or a branch whose buffer overflowed during its walk.
                let root = local_path(root).unwrap();
                reconciler.queue_must_scan_sub_dirs(root.into_owned(), &writer);
            }

            assert_eq!(reconciler.rescan_scopes(), Vec::<PathBuf>::new(), "{name}, {by_event}");
            assert_eq!(sink.lock().unwrap().len(), 1, "{name}, {by_event}: one visible sweep");
            writer.shutdown();
        }
    }
}

/// A walk that finds a file row where a folder should be asks for its parent's listing.
/// When that's the drive's root, the drain leaves it: the ground stays owed instead.
#[tokio::test]
async fn a_walks_own_escalation_never_puts_a_drives_root_on_the_drain() {
    let volume_id = test_volume_id("smb://reconciler-test-drain-escalation");
    let (writer, _dir, conn) = setup_test_writer();
    let drive = non_excluded_tempdir();
    IndexStore::insert_entry_v2(&conn, ROOT_ID, "home", false, false, None, None, None, None).unwrap();
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::mount_rooted(native_text(drive.path()).into_owned()),
        VolumeWork::for_test(&volume_id),
    );
    reconciler.within(crate::indexing::watch::branches::WatchScope::WholeVolume(
        crate::indexing::watch::branches::live_for(&volume_id),
    ));
    reconciler.switch_to_live();
    // Holds a walk of the root, should one start.
    let _gate = rescan::gate::GateHandle::arm(drive.path());
    let anchor = drive.path().join("home/project");
    reconciler.queue_must_scan_sub_dirs(anchor.clone(), &writer);
    cmdr_fs::testing::wait_until_async(Duration::from_secs(10), "the walk to end", || {
        !reconciler.rescan_scopes().contains(&anchor)
    })
    .await;

    // An escalation is queued before the walk's own slot empties, so it would show here.
    assert_eq!(reconciler.rescan_scopes(), Vec::<PathBuf>::new());
    assert_eq!(rescans_due(&volume_id), [native_text(&anchor).into_owned()]);
    writer.shutdown();
}

/// Windows' system drive is mount-rooted (`C:/`) and still the disk the folder-by-folder
/// first index covers whole, so it isn't confined either.
#[tokio::test]
async fn a_windows_system_drive_covered_branch_by_branch_is_a_whole_volume() {
    use crate::indexing::watch::branches::{AfterWalk, WatchScope, live_for};
    for (name, boot_root, sweeps) in [("system", "C:/", 1), ("external", "D:/", 0)] {
        let volume_id = test_volume_id(&format!("reconciler-test-covered-{name}"));
        let (writer, _dir, conn) = setup_test_writer();
        let mut reconciler = EventReconciler::new_for(
            volume_id.clone(),
            IndexPathSpace::mount_rooted("C:/"),
            VolumeWork::for_test(&volume_id),
        );
        reconciler.set_boot_root(boot_root);
        reconciler.switch_to_live();
        reconciler.rescan_active.store(true, Ordering::Relaxed);
        let sink = Arc::new(Mutex::new(Vec::<String>::new()));
        reconciler.set_recording_scan_trigger(Arc::clone(&sink));
        let watch = live_for(&volume_id);
        let covered = vec!["C:/".to_string()];
        watch.begin_covering(&covered);
        watch.finish_covering(&covered, AfterWalk::Watch);
        reconciler.within(WatchScope::Branches(watch));

        let event = make_event("C:/", 1, must_scan_dir_flags());
        reconciler.process_live_event(&event, &conn, &writer, &mut HashSet::new());
        assert_eq!(sink.lock().unwrap().len(), sweeps, "{volume_id}");
        assert_eq!(reconciler.rescan_scopes().len(), 1 - sweeps, "{volume_id}");
        writer.shutdown();
    }
}

/// Windows' system drive is mount-rooted (`C:/`) and gets the boot disk's day between
/// scans all the same (#2500). Any other drive is scanned as soon as it loses events.
#[tokio::test]
async fn lost_events_scan_a_windows_system_drive_once_a_day_and_an_external_drive_at_once() {
    const HOUR: u64 = 60 * 60;
    for (name, root, hours_since_scan, scans, counted) in [
        ("system-unscanned", "C:/", None, 1, 2),
        ("system-hour", "C:/", Some(1), 0, 3),
        ("system-day", "C:/", Some(25), 1, 2),
        ("external-hour", "D:/", Some(1), 1, 2),
    ] {
        let volume_id = test_volume_id(&format!("smb://reconciler-test-lost-events-{name}"));
        let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
        let mut reconciler = EventReconciler::new_for(
            volume_id.clone(),
            IndexPathSpace::mount_rooted(root),
            VolumeWork::for_test(&volume_id),
        );
        reconciler.set_boot_root("C:/");
        reconciler.switch_to_live();
        let sink = Arc::new(Mutex::new(Vec::<String>::new()));
        reconciler.set_recording_scan_trigger(Arc::clone(&sink));
        if let Some(hours) = hours_since_scan {
            record_sweep_completed(&volume_id, now_unix() - hours * HOUR);
        }

        for id in 1..=3 {
            let event = make_event(root, id, must_scan_dir_flags());
            reconciler.process_live_event(&event, &conn, &writer, &mut HashSet::new());
        }

        assert_eq!(sink.lock().unwrap().len(), scans, "{name}: scans started");
        assert_eq!(
            sweep_record(&volume_id).coalesced_since_sweep,
            counted,
            "{name}: signals counted for the badge"
        );
        writer.shutdown();
    }
}

/// A boot disk whose branch set covers `/` is a whole volume, so a lost-events signal at
/// `/` meets the once-a-day sweep and never the drain (#2020).
///
/// That's every index the folder-by-folder first scan built, until the next launch.
/// On the drain, one signal walked the whole disk, rested half an hour with `/` queued,
/// and was queued again by every removal the live loop dropped under it.
#[tokio::test]
async fn a_boot_disk_covered_branch_by_branch_sweeps_once_a_day_like_any_other() {
    let volume_id = test_volume_id("smb://reconciler-test-covered-boot-disk");
    let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&volume_id),
    );
    reconciler.switch_to_live();
    reconciler.rescan_active.store(true, Ordering::Relaxed);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    let watch = crate::indexing::watch::branches::live_for(&volume_id);
    let covered = vec!["/".to_string()];
    watch.begin_covering(&covered);
    watch.finish_covering(&covered, crate::indexing::watch::branches::AfterWalk::Watch);
    reconciler.within(crate::indexing::watch::branches::WatchScope::Branches(watch));
    // The first index just finished, which starts the day.
    record_sweep_completed(&volume_id, now_unix());

    let mut pending = HashSet::new();
    for (id, anchor) in ["/", "/Users"].into_iter().enumerate() {
        let event = make_event(anchor, id as u64 + 1, must_scan_dir_flags());
        reconciler.process_live_event(&event, &conn, &writer, &mut pending);
    }

    assert_eq!(
        reconciler.rescan_scopes(),
        Vec::<PathBuf>::new(),
        "nothing root-scale on the drain"
    );
    assert_eq!(sink.lock().unwrap().len(), 0, "and no second scan inside the day");
    assert_eq!(
        sweep_record(&volume_id).coalesced_since_sweep,
        2,
        "both signals are counted"
    );
    crate::indexing::watch::branches::forget(&volume_id);
    writer.shutdown();
}

/// A volume watched branch by branch never routes an anchor to the visible
/// scanner, whatever its depth.
///
/// That route rescans the WHOLE volume (`perform_registry_rescan`), which on a
/// search-built index is the full drive walk `Activation::WriterOnly` exists to
/// not do — and on a drive whose owner turned indexing off, work both switches
/// exist to stop. The throttled drain walks the anchor and nothing above it.
#[tokio::test]
async fn a_branch_watched_volume_never_routes_an_anchor_to_the_whole_volume_scanner() {
    let volume_id = test_volume_id("smb://reconciler-test-branch-confined");
    let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    reconciler.switch_to_live();
    // Keep the queued anchor visible (no spawn): a spawned rescan of `/covered`, which
    // the DB doesn't hold, finishes at once and empties `rescan_scopes`, so on a busy
    // machine it could win the race to the assertion below.
    reconciler.rescan_active.store(true, Ordering::Relaxed);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    let watch = crate::indexing::watch::branches::live_for(&volume_id);
    let covered = vec!["/covered".to_string()];
    watch.begin_covering(&covered);
    watch.finish_covering(&covered, crate::indexing::watch::branches::AfterWalk::Watch);
    reconciler.within(crate::indexing::watch::branches::WatchScope::Branches(watch));

    let mut pending = HashSet::new();
    // Shallow enough that a whole-volume loop would hand it to the scanner.
    reconciler.process_live_event(
        &make_event("/covered", 1, must_scan_dir_flags()),
        &conn,
        &writer,
        &mut pending,
    );

    assert!(
        sink.lock().unwrap().is_empty(),
        "no whole-volume rescan: the covered branch is all this volume answers for"
    );
    assert_eq!(
        reconciler.rescan_scopes(),
        vec![PathBuf::from("/covered")],
        "the anchor walks on the throttled drain instead"
    );

    // And an anchor outside every branch is left to the next search, which is
    // where growing coverage belongs.
    reconciler.queue_must_scan_sub_dirs(PathBuf::from("/elsewhere"), &writer);
    assert_eq!(
        reconciler.rescan_scopes(),
        vec![PathBuf::from("/covered")],
        "the watcher never indexes ground nobody asked it to walk"
    );

    crate::indexing::watch::branches::forget(&volume_id);
    writer.shutdown();
}

// ── Anchor-cardinality routing ──────────────────────────────────

/// Fire `count` distinct deep `MustScanSubDirs` anchors through the live path.
/// Depth 4 and up, so the shallow/deep split sends every one of them to the drain
/// unless cardinality routing takes over.
fn storm_of_distinct_deep_anchors(
    reconciler: &mut EventReconciler,
    conn: &Connection,
    writer: &IndexWriter,
    prefix: &str,
    count: usize,
) {
    let mut pending = HashSet::new();
    for i in 0..count {
        reconciler.process_live_event(
            &make_event(
                &format!("{prefix}/aaa/bbb/ccc/anchor-{i}"),
                i as u64 + 1,
                must_scan_dir_flags(),
            ),
            conn,
            writer,
            &mut pending,
        );
    }
}

/// The arrival-rate bound. The per-subtree throttle caps how often ONE anchor
/// re-walks and does nothing about how many DISTINCT anchors show up, because it
/// is eligible-on-first-sight by design. So a storm of one-shot anchors (a
/// compiler's fingerprint dirs, an updater's staging dirs) used to mean one
/// subtree walk each, forever, at whatever rate the machine produced them.
///
/// Past a window's worth of distinct deep anchors the volume takes the visible
/// once-a-day sweep instead, exactly where a root-scale anchor goes: ONE sweep,
/// and every anchor after it counted rather than walked.
#[tokio::test]
async fn a_storm_of_distinct_deep_anchors_routes_to_the_visible_sweep() {
    let volume_id = test_volume_id("smb://reconciler-test-anchor-cardinality");
    let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    reconciler.switch_to_live();
    // Keep the queue visible (no spawn), so the drain's share is assertable.
    reconciler.rescan_active.store(true, Ordering::Relaxed);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    let over = 50;
    storm_of_distinct_deep_anchors(&mut reconciler, &conn, &writer, "", HIGH_CARDINALITY_ANCHORS + over);

    assert_eq!(
        sink.lock().unwrap().len(),
        1,
        "the storm turns into ONE visible sweep, however long it runs: the once-a-day \
         window governs it the same way it governs a root-scale anchor"
    );
    assert_eq!(
        reconciler.pending_rescans_snapshot().len(),
        HIGH_CARDINALITY_ANCHORS - 1,
        "everything up to the threshold still walked on the drain; nothing after it did"
    );
    assert_eq!(
        sweep_record(&volume_id).coalesced_since_sweep,
        over as u32,
        "and every anchor past the sweep is COUNTED, so the tooltip can say how many \
         change signals macOS lost since the last full check"
    );

    writer.shutdown();
}

/// The no-behavior-change case, and the one that matters most: an ordinary
/// machine's handful of deep anchors keeps the throttled drain, which walks the
/// anchor and nothing above it. Cardinality routing costs up to a day of
/// whole-volume staleness, so it must never trip on normal use.
#[tokio::test]
async fn an_ordinary_machines_deep_anchors_keep_the_reconcile_drain() {
    let volume_id = test_volume_id("smb://reconciler-test-ordinary-cardinality");
    let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    reconciler.switch_to_live();
    reconciler.rescan_active.store(true, Ordering::Relaxed);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    let ordinary = HIGH_CARDINALITY_ANCHORS - 1;
    storm_of_distinct_deep_anchors(&mut reconciler, &conn, &writer, "", ordinary);

    assert!(
        sink.lock().unwrap().is_empty(),
        "a machine under the threshold never routes, so nothing about it changes"
    );
    assert_eq!(
        reconciler.pending_rescans_snapshot().len(),
        ordinary,
        "every anchor is still walked in place by the throttled drain"
    );
    assert_eq!(
        sweep_record(&volume_id).coalesced_since_sweep,
        0,
        "and nothing was skipped, so the tooltip stays silent"
    );

    writer.shutdown();
}

/// Cardinality routing is BOOT-DISK ONLY. An external volume's sweep window is
/// 45 s (`EXTERNAL_SHALLOW_RESCAN_MIN_INTERVAL`, which is a debounce rather than a
/// schedule), so routing there would turn high cardinality into a whole-volume
/// walk every 45 seconds — strictly worse than the drain it replaced. The other
/// half of the reason is the one already written down for the shallow window: the
/// per-navigation verifier is root-scoped, so an external drive has the least
/// cover between sweeps of any volume kind.
#[tokio::test]
async fn an_external_volume_keeps_the_drain_however_many_anchors_arrive() {
    let volume_id = test_volume_id("smb://reconciler-test-external-cardinality");
    let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::mount_rooted("/Volumes/reconciler-test-external"),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    reconciler.switch_to_live();
    reconciler.rescan_active.store(true, Ordering::Relaxed);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    let burst = HIGH_CARDINALITY_ANCHORS + 50;
    storm_of_distinct_deep_anchors(&mut reconciler, &conn, &writer, "", burst);

    assert!(
        sink.lock().unwrap().is_empty(),
        "a mount-rooted volume never routes on cardinality, whatever arrives"
    );
    assert_eq!(
        reconciler.pending_rescans_snapshot().len(),
        burst,
        "every anchor stays on the drain, which walks it and nothing above it"
    );

    writer.shutdown();
}

// ── A watcher queue overflow, end to end (the `notify` backend) ──

/// An inotify queue overflow schedules ONE rescan of the volume, and the
/// overflows after it are counted instead of rescanned (#1105).
///
/// Driven from what the `notify` backend really puts on the channel, so the pin
/// covers the seam that was broken: the backend dropped the overflow event, and
/// nothing downstream ever heard that events were lost.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_watcher_queue_overflow_schedules_one_rescan_and_the_repeats_are_counted() {
    use crate::indexing::watch::watcher::overflow_events_for_test;

    let volume_id = test_volume_id("smb://reconciler-test-queue-overflow");
    let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    reconciler.switch_to_live();
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    // A whole-volume watch has one root, and a busy tree overflows again and again.
    let mut pending = HashSet::new();
    for _overflow in 0..3 {
        for event in overflow_events_for_test(&[PathBuf::from("/")]) {
            reconciler.process_live_event(&event, &conn, &writer, &mut pending);
        }
    }

    assert_eq!(
        *sink.lock().unwrap(),
        vec!["shallow MustScanSubDirs".to_string()],
        "the first overflow schedules the rescan, and the next two don't schedule more"
    );
    assert_eq!(
        sweep_record(&volume_id).coalesced_since_sweep,
        2,
        "the repeats are counted, so the drive's status says changes were lost"
    );
    assert!(
        reconciler.pending_rescans_snapshot().is_empty(),
        "and none of them fell onto the drain as an invisible walk of the volume"
    );

    writer.shutdown();
}

/// On a volume watched branch by branch, an overflow rescans the watched branches
/// and nothing above them, once each however often the queue overflows.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_watcher_queue_overflow_on_a_branch_watched_volume_rescans_its_branches_only() {
    use crate::indexing::watch::watcher::overflow_events_for_test;

    let volume_id = test_volume_id("smb://reconciler-test-queue-overflow-branches");
    let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    reconciler.switch_to_live();
    // Keep the queued anchors visible (no spawn).
    reconciler.rescan_active.store(true, Ordering::Relaxed);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    let watch = crate::indexing::watch::branches::live_for(&volume_id);
    let covered = vec!["/covered".to_string(), "/also-covered".to_string()];
    watch.begin_covering(&covered);
    watch.finish_covering(&covered, crate::indexing::watch::branches::AfterWalk::Watch);
    reconciler.within(crate::indexing::watch::branches::WatchScope::Branches(watch));

    let roots = [PathBuf::from("/covered"), PathBuf::from("/also-covered")];
    let mut pending = HashSet::new();
    for _overflow in 0..3 {
        for event in overflow_events_for_test(&roots) {
            reconciler.process_live_event(&event, &conn, &writer, &mut pending);
        }
    }

    assert!(
        sink.lock().unwrap().is_empty(),
        "no whole-volume rescan: the branches are all this volume answers for"
    );
    let mut queued = reconciler.rescan_scopes();
    queued.sort();
    assert_eq!(
        queued,
        vec![PathBuf::from("/also-covered"), PathBuf::from("/covered")],
        "each watched branch is queued once, on the throttled single-flight drain"
    );

    crate::indexing::watch::branches::forget(&volume_id);
    writer.shutdown();
}

// ── A `MustScanSubDirs` that lands while a scan is running ──────

/// A lost-events signal that arrives DURING a scan still gets its rescan.
///
/// The scan may already have read the directories the lost events were about, so
/// its rows can't answer for them. The post-scan replay used to hand the anchor to
/// the per-event path, which stats the one directory and re-lists nothing: the
/// signal vanished and the index drifted silently. On Linux a scan is the
/// likeliest moment for an inotify queue overflow (#1105).
///
/// Nothing starts mid-replay (a walk would read rows the replay hasn't
/// committed); the anchor waits for the loop to go live. Two signals for one
/// anchor are one rescan.
#[tokio::test]
async fn a_must_scan_buffered_during_a_scan_reaches_the_scanner_once_the_loop_is_live() {
    let volume_id = test_volume_id("smb://reconciler-test-buffered-root-scale");
    let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    reconciler.buffer_event(make_event("/", 5, must_scan_dir_flags()));
    reconciler.buffer_event(make_event("/", 6, must_scan_dir_flags()));
    let last = reconciler.replay(0, &conn, &writer, &mut |_| {}).unwrap();
    assert_eq!(
        last, 6,
        "the anchors count as processed, so the position moves past them"
    );
    assert!(sink.lock().unwrap().is_empty(), "nothing starts mid-replay");

    reconciler.switch_to_live();
    reconciler.kick_pending_rescans(&writer);
    assert_eq!(
        *sink.lock().unwrap(),
        vec!["shallow MustScanSubDirs".to_string()],
        "the buffered anchor takes the same route a live one does, once"
    );

    // The sweep tick kicks again every second: the anchor was handed over, not kept.
    reconciler.kick_pending_rescans(&writer);
    assert_eq!(sink.lock().unwrap().len(), 1, "a handed-over anchor isn't routed twice");

    writer.shutdown();
}

/// The no-storm half: a signal lost during a scan that then COMPLETED doesn't
/// start a second scan on its heels.
///
/// The completed walk restarts the sweep window (`scan_completion`'s stamp, which
/// runs before the replay), so the anchor is coalesced and COUNTED: the drive's
/// tooltip says changes were lost. Without the window, a tree busy enough to
/// overflow during every scan would rescan back to back for as long as it stayed
/// busy.
#[tokio::test]
async fn a_must_scan_buffered_during_a_completed_scan_is_counted_and_starts_no_second_scan() {
    let volume_id = test_volume_id("smb://reconciler-test-buffered-coalesced");
    let (writer, _dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    reconciler.buffer_event(make_event("/", 5, must_scan_dir_flags()));
    // What a completed walk does before its replay.
    record_sweep_completed(&volume_id, now_unix());
    reconciler.replay(0, &conn, &writer, &mut |_| {}).unwrap();
    reconciler.switch_to_live();
    reconciler.kick_pending_rescans(&writer);

    assert!(
        sink.lock().unwrap().is_empty(),
        "the walk that just finished is the sweep; the signal doesn't start another"
    );
    assert_eq!(
        sweep_record(&volume_id).coalesced_since_sweep,
        1,
        "and it's counted, so the drive's status can say changes were lost"
    );

    writer.shutdown();
}

/// A DEEP anchor buffered during a scan walks on the throttled drain, like a
/// live one: only its own subtree, single-flight.
#[tokio::test]
async fn a_deep_must_scan_buffered_during_a_scan_walks_on_the_drain() {
    let volume_id = test_volume_id("smb://reconciler-test-buffered-deep");
    let (writer, dir, conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    // Keep the queued anchor visible (no spawn), as the branch-confined test does.
    reconciler.rescan_active.store(true, Ordering::Relaxed);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    // Never created, so the settle delay has no young directory to hold back.
    let anchor = dir.path().join("never-created");
    reconciler.buffer_event(make_event(&native_text(&anchor), 5, must_scan_dir_flags()));
    reconciler.replay(0, &conn, &writer, &mut |_| {}).unwrap();
    assert!(reconciler.rescan_scopes().is_empty(), "nothing is queued mid-replay");

    reconciler.switch_to_live();
    reconciler.kick_pending_rescans(&writer);

    assert!(
        sink.lock().unwrap().is_empty(),
        "a deep anchor never rescans the whole volume"
    );
    // The path the loop works in: firmlink-normalized on a Mac (`/private/var/…`).
    let queued = PathBuf::from(IndexPathSpace::root().absolute(&native_text(&anchor)));
    assert_eq!(reconciler.rescan_scopes(), vec![queued], "it walks on the drain");

    writer.shutdown();
}

// ── What a reader outside the loop hears is still owed (`rescan/due.rs`) ─

/// A reconciler behind a live loop, so `rescans_due` answers from its queue.
fn live_reconciler(volume_id: &VolumeId) -> EventReconciler {
    let mut reconciler = EventReconciler::new_for(
        volume_id.clone(),
        IndexPathSpace::root(),
        VolumeWork::for_test(&test_volume_id("reconciler-test")),
    );
    reconciler.within(crate::indexing::watch::branches::WatchScope::WholeVolume(
        crate::indexing::watch::branches::live_for(volume_id),
    ));
    reconciler.switch_to_live();
    reconciler
}

/// A walk only QUEUES its writes, and a busy writer takes a while to reach them, so the anchor
/// stays owed until they're in the database: a read before that still sees the old rows.
#[tokio::test]
async fn a_finished_walk_is_owed_until_its_writes_have_landed() {
    let volume_id = test_volume_id("smb://reconciler-test-owed-until-landed");
    let (writer, dir, conn, _instance) = setup_private_writer(&volume_id);
    let anchor = dir.path().join("anchor");
    std::fs::create_dir(&anchor).expect("the folder");
    let anchor_text = IndexPathSpace::root().absolute(&native_text(&anchor));
    // The index still lists a folder that's gone from the disk.
    let gone = format!("{anchor_text}/gone");
    ensure_path_in_db(&dir.path().join("test-reconciler.db"), &gone, &writer);
    let still_listed = || {
        IndexPathSpace::root()
            .resolve_abs(&conn, &gone)
            .expect("a read")
            .is_some()
    };
    let mut reconciler = live_reconciler(&volume_id);
    reconciler.disable_rescan_throttle_for_test();

    // Another connection holds the write lock, so the writer can commit nothing.
    writer.flush().await.expect("the setup's writes land");
    conn.execute_batch("BEGIN IMMEDIATE").expect("the write lock");
    reconciler.queue_must_scan_sub_dirs(PathBuf::from(&anchor_text), &writer);
    cmdr_fs::testing::wait_until_async(Duration::from_secs(4), "the walk to finish", || {
        !reconciler.is_rescan_active_for_test()
    })
    .await;
    assert!(still_listed(), "the delete hasn't landed");
    assert_eq!(
        rescans_due(&volume_id),
        std::slice::from_ref(&anchor_text),
        "so the folder is still owed"
    );

    conn.execute_batch("ROLLBACK").expect("the write lock goes back");
    writer.flush().await.expect("the walk's writes land");
    assert!(!still_listed(), "the rescan caught up");
    assert!(rescans_due(&volume_id).is_empty(), "and nothing is owed");
    writer.shutdown();
}

/// A walk that couldn't read the index re-read nothing, so its ground is as doubtful as before.
#[tokio::test]
async fn a_walk_that_failed_leaves_its_ground_owed() {
    let volume_id = test_volume_id("smb://reconciler-test-owed-after-failure");
    let (writer, dir, conn, _instance) = setup_private_writer(&volume_id);
    let anchor = IndexPathSpace::root().absolute(&native_text(&dir.path().join("anchor")));
    let mut reconciler = live_reconciler(&volume_id);
    reconciler.disable_rescan_throttle_for_test();
    conn.execute_batch("ALTER TABLE entries RENAME TO entries_away")
        .expect("no entries to read");

    reconciler.queue_must_scan_sub_dirs(PathBuf::from(&anchor), &writer);
    cmdr_fs::testing::wait_until_async(Duration::from_secs(5), "the walk to fail", || {
        !reconciler.is_rescan_active_for_test()
    })
    .await;
    writer.flush().await.expect("whatever it sent lands");
    assert_eq!(rescans_due(&volume_id), [anchor]);
    writer.shutdown();
}

/// The signal that starts the daily sweep isn't counted, and the sweep takes a moment to start (or
/// never does), so the signal's own ground is owed until the scan hands over to its new loop.
#[tokio::test]
async fn the_signal_that_starts_a_sweep_is_owed_until_the_scan_hands_over() {
    let volume_id = test_volume_id("smb://reconciler-test-owed-sweep");
    let (writer, _dir, _conn, _instance) = setup_private_writer(&volume_id);
    let mut reconciler = live_reconciler(&volume_id);
    let sink = Arc::new(Mutex::new(Vec::<String>::new()));
    reconciler.set_recording_scan_trigger(Arc::clone(&sink));

    reconciler.route_must_scan_sub_dirs(PathBuf::from("/"), &writer);
    assert_eq!(sink.lock().unwrap().len(), 1, "the sweep is asked for");
    assert_eq!(sweep_record(&volume_id).coalesced_since_sweep, 0, "and not counted");
    assert_eq!(rescans_due(&volume_id), ["/"]);

    // The scan retires the loop, and starts a new one when it's done.
    drop(reconciler);
    assert_eq!(rescans_due(&volume_id), ["/"], "the scan hasn't read anything yet");
    let _next = live_reconciler(&volume_id);
    assert!(rescans_due(&volume_id).is_empty(), "the scan re-read it all");
    writer.shutdown();
}
