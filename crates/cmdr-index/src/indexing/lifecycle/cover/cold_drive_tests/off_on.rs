//! Turning a drive's indexing off and back on while the walk the stop cancelled still
//! holds the drive (#2085). A stop doesn't wait for a walk, so the next start can meet
//! one: it keeps the drive's index registered and owed its walk, and the old walk's
//! ending runs it.
//!
//! `finish_gate` holds the old walk open, so every one of these is the interleaving and
//! never a race for it.

use std::time::Duration;

use cmdr_fs::testing::test_volume_id;

use super::toggles::{an_indexed_drive, indexed, turn_off, turn_on};
use super::*;
use crate::indexing::events::{ActivityPhase, IndexEvent, IndexEventKind};
use crate::indexing::lifecycle::freshness::Freshness;
use crate::indexing::lifecycle::state;

/// How long a walk that was let go gets to land. Only a broken path waits it out.
const LANDS_WITHIN: Duration = Duration::from_secs(6);

/// Start a full rescan of an indexed drive and hold it open right before it lets the
/// drive go.
fn hold_a_rescan_open(drive: &ColdDrive) -> finish_gate::FinishGate {
    let gate = finish_gate::arm(&drive.volume_id);
    assert_eq!(
        state::force_scan(&drive.volume_id),
        Ok(RescanOutcome::Started),
        "precondition: the rescan runs"
    );
    gate.wait_until_parked();
    gate
}

/// The pipeline phases this drive reported, in order.
fn phases(drive: &ColdDrive) -> Vec<ActivityPhase> {
    drive
        .events
        .events()
        .into_iter()
        .filter_map(|event| match event {
            IndexEvent::PhaseChanged { volume_id, phase } if volume_id == drive.volume_id => Some(phase),
            _ => None,
        })
        .collect()
}

/// Wait for the drive's walk number `scans` to have started and finished cleanly.
fn wait_for_a_finished_walk(drive: &ColdDrive, scans: usize) {
    cmdr_fs::testing::wait_until(LANDS_WITHIN, "the drive to get its walk and finish it", || {
        drive.scans_started() == scans && state::get_freshness(&drive.volume_id) == Some(Freshness::Fresh)
    });
}

/// **The headline case.** Off and back on while the old walk still holds the drive: the
/// drive is indexed again without a restart, by a walk the old one's ending starts.
#[test]
fn a_drive_turned_off_and_on_during_a_walk_gets_a_new_walk_when_the_old_one_ends() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-headline-test"));
    let gate = hold_a_rescan_open(&drive);
    let scans = drive.scans_started();

    turn_off(&drive);
    turn_on(&drive);

    assert!(
        state::is_active(&drive.volume_id),
        "the setting says on, so an index is registered behind it"
    );
    assert_ne!(
        state::get_freshness(&drive.volume_id),
        Some(Freshness::Fresh),
        "nothing watches the drive yet, so nothing may call its sizes current"
    );
    assert_eq!(drive.scans_started(), scans, "and nothing walks it under the old walk");

    gate.release();
    wait_for_a_finished_walk(&drive, scans + 1);
    assert!(
        drive.is_indexed(&drive.path("scope/found.txt")),
        "with every row it held"
    );
}

/// The master switch, the way onboarding flips it.
#[test]
fn the_master_switch_off_and_on_during_a_walk_ends_with_a_walk() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-master-test"));
    let gate = hold_a_rescan_open(&drive);
    let scans = drive.scans_started();

    drive.index.set_indexing_enabled(false);
    assert!(!state::is_active(&drive.volume_id), "off stops the drive");
    drive.index.set_indexing_enabled(true);
    assert!(
        drive.index.drives_to_resume().contains(&drive.volume_id),
        "and on names it to resume"
    );
    turn_on(&drive);
    assert!(state::is_active(&drive.volume_id), "so it is indexed again");

    gate.release();
    wait_for_a_finished_walk(&drive, scans + 1);
}

/// Off, on, off: the stop drops the walk the start was waiting for, so the old walk's
/// ending starts nothing.
#[test]
fn a_stop_while_the_walk_waits_drops_it() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-off-test"));
    let gate = hold_a_rescan_open(&drive);
    let scans = drive.scans_started();

    turn_off(&drive);
    turn_on(&drive);
    turn_off(&drive);
    assert!(!state::is_active(&drive.volume_id), "the last word is off");
    assert!(!take_rescan(&drive.volume_id), "and the drive is owed nothing");

    gate.release();
    cmdr_fs::testing::wait_until(LANDS_WITHIN, "the old walk to let the drive go", || {
        !crate::indexing::hold::is_held(&drive.volume_id)
    });
    assert_eq!(drive.scans_started(), scans, "nothing walked a drive that's off");
    assert!(!state::is_active(&drive.volume_id));
}

/// However the toggles and "Rescan now" mix while the old walk holds the drive, the last
/// word holds and the drive walks once.
#[test]
fn any_mix_of_toggles_and_rescans_ends_with_one_walk() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-mix-test"));
    let gate = hold_a_rescan_open(&drive);
    let scans = drive.scans_started();

    turn_off(&drive);
    turn_on(&drive);
    assert_eq!(
        state::force_scan(&drive.volume_id),
        Ok(RescanOutcome::DeferredUntilScanEnds),
        "a rescan asked for while the walk waits is told the truth"
    );
    turn_off(&drive);
    turn_on(&drive);
    turn_on(&drive);

    gate.release();
    wait_for_a_finished_walk(&drive, scans + 1);
    assert!(
        !take_rescan(&drive.volume_id),
        "and nothing is left over to walk it again"
    );
}

/// A search's walk in the way is the same wait: a start needs the whole drive, and that
/// walk holds part of it.
#[test]
fn a_start_that_meets_a_search_walk_gets_its_walk_when_the_search_ends() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-search-test"));
    let scans = drive.scans_started();
    let searching = Claim::take(
        &drive.volume_id,
        vec![drive.path("scope")],
        Holder::a_walk(CancellationToken::new(), WalkFor::TheUser),
    );

    turn_off(&drive);
    turn_on(&drive);
    assert!(
        state::is_active(&drive.volume_id),
        "the drive stays registered while it waits"
    );
    assert_eq!(drive.scans_started(), scans);

    release_ground(
        &drive.volume_id,
        &crate::indexing::watch::branches::live_for(&drive.volume_id),
        searching,
    );
    wait_for_a_finished_walk(&drive, scans + 1);
}

/// A drive with a journal loads as fresh, which is only true once the journal replays. One
/// that waits for a walk instead reads as stale, in the badge and in its rows.
#[test]
fn a_journaled_drive_waiting_for_its_walk_reads_as_stale() {
    let drive = ColdDrive::new(test_volume_id("cover-off-on-journaled-test"));
    drop(IndexStore::open(&drive.db_path()).expect("open store"));
    drive.mark_scan_completed();
    let epoch = drive.current_epoch();
    let _walking = Claim::take(
        &drive.volume_id,
        vec![native_text(drive.tree.path()).into_owned()],
        Holder::Rewriting,
    );

    state::start_indexing_for(
        &drive.volume_id,
        cmdr_fs::app_path::AppPathBuf::from_native(drive.tree.path()).expect("a Unicode tempdir"),
        IndexVolumeKind::Local,
        true,
        state::Activation::IndexTheVolume,
    )
    .expect("a start that waits isn't a failure");

    assert_eq!(state::get_freshness(&drive.volume_id), Some(Freshness::Stale));
    cmdr_fs::testing::wait_until(LANDS_WITHIN, "the held rows to read as stale too", || {
        drive.current_epoch() > epoch
    });
}

/// A stopped walk says nothing more about its drive (#2085). It used to report its last
/// steps after the stop's own "idle", so the popover showed "Catch up on recent changes"
/// for the rest of the session: nothing was left to report that step done.
#[test]
fn a_stopped_walk_reports_nothing_after_the_stop() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-silence-test"));
    let gate = hold_a_rescan_open(&drive);

    turn_off(&drive);
    let reported = drive.events.kinds_for(&drive.volume_id).len();
    assert_eq!(phases(&drive).last(), Some(&ActivityPhase::Idle), "a stop ends on idle");

    gate.release();
    cmdr_fs::testing::wait_until(LANDS_WITHIN, "the old walk to let the drive go", || {
        !crate::indexing::hold::is_held(&drive.volume_id)
    });
    let kinds = drive.events.kinds_for(&drive.volume_id);
    assert_eq!(kinds[reported..], [] as [IndexEventKind; 0], "nothing after the stop");
}

/// And a drive waiting for its walk shows no step at all, since none is running.
#[test]
fn a_drive_waiting_for_its_walk_reports_no_running_step() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-idle-test"));
    let _gate = hold_a_rescan_open(&drive);

    turn_off(&drive);
    turn_on(&drive);

    assert_eq!(phases(&drive).last(), Some(&ActivityPhase::Idle));
    assert!(
        !drive.index.status(&drive.volume_id).expect("a status").scanning,
        "and the status agrees"
    );
}

/// A FIRST index is covered in pieces, and the pieces an old walk still holds are left to
/// it. Its ending picks them up; ❌ not the retry ladder, whose first step is a minute.
#[test]
fn a_first_index_whose_ground_was_held_carries_on_when_it_comes_free() {
    let drive = ColdDrive::new(test_volume_id("cover-off-on-first-index-test"));
    std::fs::create_dir_all(drive.tree.path().join("scope")).expect("dirs");
    let ended = crate::indexing::lifecycle::phases::exits::count(&drive.volume_id);
    let walking = Claim::take(
        &drive.volume_id,
        vec![native_text(drive.tree.path()).into_owned()],
        Holder::a_background_walk(),
    );

    turn_on(&drive);
    cmdr_fs::testing::wait_until(LANDS_WITHIN, "the machine to run out of free ground", || {
        crate::indexing::lifecycle::phases::exits::count(&drive.volume_id) > ended
    });
    assert!(
        !drive.has_completed(),
        "precondition: the held ground is still uncovered"
    );

    release_ground(
        &drive.volume_id,
        &crate::indexing::watch::branches::live_for(&drive.volume_id),
        walking,
    );
    cmdr_fs::testing::wait_until(LANDS_WITHIN, "the first index to finish", || drive.has_completed());
}

/// The same for a rescan that rebuilds the drive from scratch: it drops the completion
/// marker before it walks, so turned off and on under it the drive starts over as a first
/// index, and what holds its ground is a whole-volume rewrite rather than a walk.
#[test]
fn a_drive_turned_off_and_on_during_a_rebuild_carries_on_when_the_rebuild_ends() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-rebuild-test"));
    let gate = hold_a_rescan_open(&drive);
    let ended = crate::indexing::lifecycle::phases::exits::count(&drive.volume_id);

    turn_off(&drive);
    // What the rebuild's truncating start leaves behind.
    let conn = IndexStore::open_write_connection(&drive.db_path()).expect("write conn");
    conn.execute("DELETE FROM meta WHERE key = 'scan_completed_at'", [])
        .expect("drop the completion marker");
    // A folder it hadn't listed yet, so the drive has ground left to cover.
    conn.execute("UPDATE entries SET listed_epoch = 0 WHERE is_directory = 1", [])
        .expect("unlist the folders");
    drop(conn);
    turn_on(&drive);
    cmdr_fs::testing::wait_until(LANDS_WITHIN, "the machine to run out of free ground", || {
        crate::indexing::lifecycle::phases::exits::count(&drive.volume_id) > ended
    });
    assert!(
        !drive.has_completed(),
        "precondition: the rebuild still holds the drive"
    );

    gate.release();
    cmdr_fs::testing::wait_until(LANDS_WITHIN, "the first index to finish", || drive.has_completed());
    assert!(drive.is_indexed(&drive.path("scope/found.txt")));
}

/// A walk that comes due while the drive's manager is out for something else waits for it
/// to come back, instead of finding nobody and being dropped.
#[test]
fn an_owed_walk_survives_meeting_a_detached_manager() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-detached-test"));
    let scans = drive.scans_started();

    state::while_detached_for_test(&drive.volume_id, || {
        remember_rescan(&drive.volume_id);
        crate::indexing::lifecycle::rescan_request::run_owed_now(&drive.volume_id);
    });

    wait_for_a_finished_walk(&drive, scans + 1);
}

/// Off lands while a rescan is starting, and on right behind it: the drive still reads as
/// active, and it's about to stop, so it has to be on the list to start again.
#[test]
fn a_drive_about_to_stop_is_on_the_list_to_resume() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-claimed-stop-test"));

    state::while_detached_for_test(&drive.volume_id, || {
        drive.index.set_indexing_enabled(false);
        drive.index.set_indexing_enabled(true);
        assert!(
            drive.index.drives_to_resume().contains(&drive.volume_id),
            "its stop is claimed, so without a start it's gone in a moment"
        );
    });
}

/// Off, then on again while the switch-off is still stopping drives one by one: the drive
/// it's on comes back, since going on found it already indexing or already stopping.
#[test]
fn a_switch_off_overtaken_by_a_switch_on_leaves_its_drives_indexing() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-sweep-test"));
    let asked = std::cell::Cell::new(0);

    // Still off when this drive's turn comes, on again by the time it has stopped.
    state::stop_all_indexing_while(|| asked.replace(asked.get() + 1) == 0);
    assert!(
        state::is_active(&drive.volume_id),
        "the setting says on, so the drive indexes"
    );

    // And one whose turn hasn't come yet is never stopped.
    let phases_before = phases(&drive).len();
    state::stop_all_indexing_while(|| false);
    assert!(state::is_active(&drive.volume_id));
    assert!(
        !phases(&drive)[phases_before..].contains(&ActivityPhase::Idle),
        "it wasn't even restarted"
    );
}

/// On, then off before the start has taken the drive's slot: the switch-off can't see a
/// drive that isn't registered yet, so the start has to notice for itself.
#[test]
fn a_start_overtaken_by_a_switch_off_indexes_nothing() {
    let drive = ColdDrive::with_indexing_disabled(test_volume_id("cover-off-on-overtaken-start-test"));
    drive.index.set_indexing_enabled(true);
    let index = drive.index.clone();
    drive
        .volumes
        .on_identity_read(move || index.set_indexing_enabled(false));

    turn_on(&drive);

    assert!(!state::is_active(&drive.volume_id), "the last word is off");
    assert!(
        crate::indexing::read::enrichment::get_read_pool_for(&drive.volume_id).is_none(),
        "and nothing of the start is left behind"
    );
}

/// Off and on while a "Rescan now" is still starting: the rescan ends in the stop, and the
/// start behind it waits for the walk that rescan had already begun. The rescan's own ending
/// must not take that remembered walk with it.
#[test]
fn toggles_during_a_starting_rescan_still_end_with_a_walk() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-starting-rescan-test"));
    let scans = drive.scans_started();
    let gate = finish_gate::arm(&drive.volume_id);
    let (index, volume_id) = (drive.index.clone(), drive.volume_id.clone());
    drive.volumes.on_space_read(move || {
        index.disable_volume(&volume_id).expect("the drive stops");
        crate::indexing::host::runtime::block_on(index.start_volume(&volume_id)).expect("and starts");
    });

    assert_eq!(state::force_scan(&drive.volume_id), Ok(RescanOutcome::Started));
    gate.wait_until_parked();
    assert!(state::is_active(&drive.volume_id), "the last word is on");

    gate.release();
    wait_for_a_finished_walk(&drive, scans + 2);
}

/// The same silence when the old walk ends badly: its drive left after the stop. A report
/// that the scan broke off would name the drive by id, and that id can be a new index's.
#[test]
fn a_stopped_walk_whose_drive_left_reports_nothing_either() {
    let drive = ColdDrive::new(test_volume_id("cover-off-on-left-test"));
    drive.volumes.mount(
        drive.tree.path(),
        crate::indexing::host::volumes::MountIdentity::from_raw(0x0100_00B2),
    );
    let drive = indexed(drive);
    let gate = hold_a_rescan_open(&drive);

    turn_off(&drive);
    let reported = drive.events.kinds_for(&drive.volume_id).len();
    drive.volumes.mark_unmounted(drive.tree.path());

    gate.release();
    cmdr_fs::testing::wait_until(LANDS_WITHIN, "the old walk to let the drive go", || {
        !crate::indexing::hold::is_held(&drive.volume_id)
    });
    let kinds = drive.events.kinds_for(&drive.volume_id);
    assert_eq!(kinds[reported..], [] as [IndexEventKind; 0], "nothing after the stop");
}

/// A rescan the index asks for itself (a watcher that dropped events, a replay that couldn't
/// roll forward) takes the drive's watch down first. Meeting another walk, it waits for that
/// one like any other, and until then the drive doesn't pass for current: nothing hears its
/// changes, so a file deleted meanwhile would stay in search.
#[test]
fn an_automatic_rescan_that_meets_a_walk_runs_when_it_ends() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-automatic-rescan-test"));
    let scans = drive.scans_started();
    let searching = Claim::take(
        &drive.volume_id,
        vec![drive.path("scope")],
        Holder::a_walk(CancellationToken::new(), WalkFor::TheUser),
    );

    crate::indexing::host::runtime::block_on(crate::indexing::lifecycle::manager::perform_registry_rescan(
        &drive.volume_id,
        "watcher overflow",
    ));
    assert_eq!(drive.scans_started(), scans, "nothing walks the drive under the search");
    assert_ne!(
        state::get_freshness(&drive.volume_id),
        Some(Freshness::Fresh),
        "and nothing watches it, so nothing may call it current"
    );

    release_ground(
        &drive.volume_id,
        &crate::indexing::watch::branches::live_for(&drive.volume_id),
        searching,
    );
    wait_for_a_finished_walk(&drive, scans + 1);
}

/// The writer a stopped walk still holds is closed by the time the stop returns, so nothing
/// it does on its way out can reach the drive's next life. That's what lets a journal
/// replay run without waiting for it
/// (`watch::event_loop::tests::replay::a_replay_under_an_old_walk_catches_up_on_its_own`).
#[test]
fn a_stopped_walk_has_no_writer_left() {
    let drive = an_indexed_drive(test_volume_id("cover-off-on-writer-test"));
    let _gate = hold_a_rescan_open(&drive);
    let mut old_writer = None;
    state::with_running_manager(&drive.volume_id, |mgr| old_writer = Some(mgr.writer.clone()));
    let old_writer = old_writer.expect("a running drive has a writer");

    turn_off(&drive);
    assert!(
        old_writer
            .send(crate::indexing::writer::WriteMessage::BumpCurrentEpoch)
            .is_err(),
        "a write from the old life has nowhere to go"
    );
}

/// The headline case on REAL FSEvents: off and on during a rescan ends with a walked drive
/// that a real stream keeps current, and what was deleted while nothing listened is gone.
///
/// `#[ignore]`d for the reason `moves::real_journal` is, and in the same lane
/// (`pnpm check disk-images`).
#[cfg(target_os = "macos")]
mod real_journal {
    use super::*;

    /// Past any delivery a busy `fseventsd` was seen to make (`moves::real_journal`).
    const PATIENCE: Duration = Duration::from_secs(60);

    #[test]
    #[ignore = "real fseventsd deliveries; runs in the opt-in macOS disk-image lane"]
    fn off_and_on_during_a_rescan_ends_with_a_drive_fsevents_keeps_current() {
        let drive = ColdDrive::watched_for_real(test_volume_id("cover-off-on-real-journal-test"));
        std::fs::create_dir_all(drive.tree.path().join("scope")).expect("dirs");
        std::fs::write(drive.tree.path().join("scope/doomed.txt"), "x").expect("file");
        let drive = indexed(drive);
        assert!(drive.is_indexed(&drive.path("scope/doomed.txt")), "precondition");
        let gate = hold_a_rescan_open(&drive);
        let scans = drive.scans_started();

        turn_off(&drive);
        turn_on(&drive);
        assert_eq!(state::get_freshness(&drive.volume_id), Some(Freshness::Stale));
        // Changes nobody watches: the waiting drive has no stream yet.
        std::fs::remove_file(drive.tree.path().join("scope/doomed.txt")).expect("delete");
        std::fs::write(drive.tree.path().join("scope/while-waiting.txt"), "x").expect("file");

        gate.release();
        cmdr_fs::testing::wait_until(PATIENCE, "the drive to get its walk and finish it", || {
            drive.scans_started() == scans + 1 && state::get_freshness(&drive.volume_id) == Some(Freshness::Fresh)
        });
        assert!(drive.is_indexed(&drive.path("scope/while-waiting.txt")));
        assert!(
            !drive.is_indexed(&drive.path("scope/doomed.txt")),
            "a deleted file is gone"
        );
        until_the_watcher_delivers(&drive.tree.path().join("scope"), "live", PATIENCE, |name| {
            drive.is_indexed(&drive.path(&format!("scope/{name}")))
        });
    }
}
