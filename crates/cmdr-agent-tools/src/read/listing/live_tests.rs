//! The live read's three layers: the gate over real temp dirs (links included),
//! and the bounded run with injected reads that are slow, stuck, or stoppable.

#![cfg(unix)] // POSIX-only cells: `LocalPosixVolume`, modes, inodes, `libc`, or `std::os::unix` (windows-port plan, task 35).

use std::future::Future;
use std::os::unix::fs::symlink;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cmdr_fs::rt::Runtime;
use cmdr_fs::rt::time::now;
use cmdr_fs::testing::{TestDir, unique_test_id, wait_until_async};
use tokio::sync::Notify;

use super::*;
use crate::host::DiskAccess;
use crate::place::MissToken;
use crate::read::listing::gate::{Gated, ScanSkips, gate_entry_local, gate_local};

/// A place the injected privacy rule guards: any path with this component.
const GUARDED: &str = "Guarded";

fn guarded(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == GUARDED)
}

/// The host's Full Disk Access facts for a test: `Guarded` folders are protected, and the
/// question is open or answered.
struct Guard {
    question_open: bool,
}

impl DiskAccess for Guard {
    fn before_touch(&self, place: &Path) -> DiskAccessFact {
        if self.question_open && guarded(place) {
            DiskAccessFact::Pending
        } else {
            DiskAccessFact::Open
        }
    }

    fn after_denial(&self, _place: &Path) -> DiskAccessFact {
        DiskAccessFact::Open
    }

    fn holds_full_disk_access(&self) -> bool {
        !self.question_open
    }
}

/// The Full Disk Access question is open and `Guarded` folders are protected.
fn pending() -> GatePolicy {
    Arc::new(Guard { question_open: true })
}

/// The question is answered: the same folders are readable.
fn answered() -> GatePolicy {
    Arc::new(Guard { question_open: false })
}

/// A temp dir spelled the way the kernel resolves it (`/var` is a link on macOS),
/// the form a mount root under `/Volumes` already has.
fn physical(dir: &TestDir) -> String {
    std::fs::canonicalize(dir)
        .expect("temp dir resolves")
        .to_string_lossy()
        .into_owned()
}

/// A scanner policy that skips what the real one does for any volume: a junk basename
/// (`.Spotlight-V100`). The app's own cells run the real one.
fn scanner_policy() -> ScanSkips {
    Arc::new(|path: &str| path.rsplit('/').next() == Some(".Spotlight-V100"))
}

fn target(root: &str, path: &str) -> LiveTarget {
    LiveTarget {
        root: root.to_string(),
        path: path.to_string(),
        others: Vec::new(),
        skips: scanner_policy(),
        walked: WalkedPlaces::default(),
    }
}

// ── The gate ──────────────────────────────────────────────────────────────────

#[test]
fn a_folder_the_index_skips_is_refused_and_so_is_anything_inside_it() {
    let dir = TestDir::new("live-skipped");
    std::fs::create_dir_all(dir.join(".Spotlight-V100/Store-V2")).expect("dirs");
    let root = physical(&dir);
    for path in [
        format!("{root}/.Spotlight-V100"),
        format!("{root}/.Spotlight-V100/Store-V2"),
    ] {
        assert_eq!(
            gate_local(&target(&root, &path), answered().as_ref()),
            Err(LiveMiss::Excluded {
                name: ".Spotlight-V100".to_string()
            }),
            "{path}"
        );
    }
}

#[test]
fn a_folder_the_index_lists_is_listed_live_too_even_one_searches_hide() {
    // The index walks `node_modules` (only search hides it by default), so a live
    // read must answer for it the same way, or one tool answers two ways.
    let dir = TestDir::new("live-node-modules");
    std::fs::create_dir_all(dir.join("app/node_modules/react")).expect("dirs");
    let root = physical(&dir);
    let path = format!("{root}/app/node_modules");
    assert_eq!(gate_local(&target(&root, &path), answered().as_ref()), Ok(path));
}

#[test]
fn a_protected_folder_is_refused_while_the_disk_access_question_is_open() {
    let dir = TestDir::new("live-guarded");
    let root = physical(&dir);
    // It doesn't exist, so the refusal can only have come before a stat.
    let path = format!("{root}/{GUARDED}/taxes");
    assert_eq!(
        gate_local(&target(&root, &path), pending().as_ref()),
        Err(LiveMiss::NeedsDiskAccess(PrivacyGate::Pending))
    );
    // Answered, the same place is just missing.
    assert_eq!(
        gate_local(&target(&root, &path), answered().as_ref()),
        Err(LiveMiss::NotFound)
    );
}

// ── The entry gate (`folder_sizes`' stat) ──────────────────────────────────────

/// ❗ An entry's own last name is the item: a link there is reported where it sits, never
/// followed (a link that leaves the volume is still the volume's link).
#[test]
fn an_entry_that_is_a_link_is_gated_where_it_sits_not_where_it_points() {
    let ours = TestDir::new("live-entry-link");
    let theirs = TestDir::new("live-entry-link-target");
    std::fs::create_dir(theirs.join("photos")).expect("dir");
    symlink(theirs.join("photos"), ours.join("photos")).expect("link");
    let root = physical(&ours);
    let path = format!("{root}/photos");
    assert_eq!(
        gate_entry_local(&target(&root, &path), answered().as_ref()),
        Ok(Gated::Link),
        "a link leaving the volume answers as a link, unstatted"
    );
    // The folder gate follows it, and refuses where it leads.
    assert!(matches!(
        gate_local(&target(&root, &path), answered().as_ref()),
        Err(LiveMiss::LeadsOffVolume { .. })
    ));
}

/// The entry's PARENT resolves through its links, as a read of it would.
#[test]
fn an_entrys_parent_resolves_through_its_links() {
    let dir = TestDir::new("live-entry-parent");
    std::fs::create_dir_all(dir.join("real")).expect("dir");
    symlink(dir.join("real"), dir.join("alias")).expect("link");
    let root = physical(&dir);
    assert_eq!(
        gate_entry_local(&target(&root, &format!("{root}/alias/a.txt")), answered().as_ref()),
        Ok(Gated::Entry(format!("{root}/real/a.txt")))
    );
}

/// ❗ A link's target is vetted before any stat (which follows it): a link onto a protected place
/// answers as a link, and the place is never touched; one onto a dead place likewise.
#[test]
fn a_link_onto_a_protected_place_is_gated_as_a_link_and_never_followed() {
    let volume = TestDir::new("live-entry-link-guarded");
    let elsewhere = TestDir::new("live-entry-link-guarded-target");
    let root = physical(&volume);
    // The target doesn't exist: only a refusal before any touch tells the two cases apart.
    symlink(elsewhere.join(GUARDED).join("secret"), volume.join("inbox")).expect("link");
    let ask = target(&root, &format!("{root}/inbox"));
    assert_eq!(gate_entry_local(&ask, pending().as_ref()), Ok(Gated::Link));
    // EVERY link answers as a link, unstatted: one onto an existing in-volume place that only the
    // privacy check refuses, and one onto an allowed place.
    std::fs::create_dir_all(volume.join(GUARDED)).expect("dir");
    symlink(volume.join(GUARDED), volume.join("to-guarded")).expect("link");
    std::fs::write(volume.join("real.txt"), b"x").expect("file");
    symlink(volume.join("real.txt"), volume.join("ok")).expect("link");
    for name in ["to-guarded", "ok"] {
        for policy in [pending(), answered()] {
            assert_eq!(
                gate_entry_local(&target(&root, &format!("{root}/{name}")), policy.as_ref()),
                Ok(Gated::Link),
                "{name}"
            );
        }
    }
}

#[test]
fn a_protected_entry_is_refused_before_it_is_touched_while_the_question_is_open() {
    let dir = TestDir::new("live-entry-guarded");
    let root = physical(&dir);
    // Neither exists, so a refusal can only have come before a stat.
    for path in [format!("{root}/{GUARDED}"), format!("{root}/{GUARDED}/taxes.pdf")] {
        assert_eq!(
            gate_entry_local(&target(&root, &path), pending().as_ref()),
            Err(LiveMiss::NeedsDiskAccess(PrivacyGate::Pending)),
            "{path}"
        );
    }
}

#[test]
fn an_entry_the_index_skips_is_refused() {
    let dir = TestDir::new("live-entry-skipped");
    std::fs::create_dir_all(dir.join(".Spotlight-V100")).expect("dirs");
    let root = physical(&dir);
    assert_eq!(
        gate_entry_local(&target(&root, &format!("{root}/.Spotlight-V100")), answered().as_ref()),
        Err(LiveMiss::Excluded {
            name: ".Spotlight-V100".to_string()
        })
    );
}

/// A root has no last name to keep: it gates as the folder it is.
#[test]
fn a_root_gates_as_a_folder() {
    let dir = TestDir::new("live-entry-root");
    let root = physical(&dir);
    assert_eq!(
        gate_entry_local(&target(&root, &root), answered().as_ref()),
        gate_local(&target(&root, &root), answered().as_ref()).map(Gated::Entry)
    );
}

#[test]
fn a_link_into_a_protected_folder_is_refused_before_its_target_is_touched() {
    let volume = TestDir::new("live-link-guarded");
    let elsewhere = TestDir::new("live-link-guarded-target");
    let root = physical(&volume);
    // The link's target doesn't exist: reaching it at all would answer `NotFound`.
    symlink(elsewhere.join(GUARDED).join("secret"), volume.join("inbox")).expect("link");
    assert_eq!(
        gate_local(&target(&root, &format!("{root}/inbox")), pending().as_ref()),
        Err(LiveMiss::NeedsDiskAccess(PrivacyGate::Pending))
    );
}

#[test]
fn a_link_onto_another_volume_is_refused_and_names_where_it_lands() {
    let ours = TestDir::new("live-link-ours");
    let theirs = TestDir::new("live-link-theirs");
    std::fs::create_dir(theirs.join("photos")).expect("dir");
    symlink(theirs.join("photos"), ours.join("photos")).expect("link");
    let (root, their_root) = (physical(&ours), physical(&theirs));
    let other = OtherVolume {
        volume_id: "theirs".to_string(),
        name: "Their drive".to_string(),
        root: their_root.clone(),
    };
    let ask = LiveTarget {
        others: vec![other.clone()],
        ..target(&root, &format!("{root}/photos"))
    };
    assert_eq!(
        gate_local(&ask, answered().as_ref()),
        Err(LiveMiss::LeadsOffVolume {
            to: Some(other),
            path: format!("{their_root}/photos"),
        })
    );
    // With no known volume there, it's refused all the same.
    assert!(matches!(
        gate_local(&target(&root, &format!("{root}/photos")), answered().as_ref()),
        Err(LiveMiss::LeadsOffVolume { to: None, .. })
    ));
}

#[test]
fn a_link_on_the_boot_disk_onto_a_deeper_volume_is_refused() {
    // The boot disk's root holds every path, so "under our root" isn't enough: a
    // deeper live root is another volume's ground.
    let share = TestDir::new("live-deeper-share");
    let disk = TestDir::new("live-deeper-disk");
    symlink(&*share, disk.join("nas")).expect("link");
    let share_root = physical(&share);
    let ask = LiveTarget {
        others: vec![OtherVolume {
            volume_id: "nas".to_string(),
            name: "testshare".to_string(),
            root: share_root.clone(),
        }],
        ..target("/", &format!("{}/nas", physical(&disk)))
    };
    assert!(matches!(
        gate_local(&ask, answered().as_ref()),
        Err(LiveMiss::LeadsOffVolume { to: Some(OtherVolume { ref volume_id, .. }), .. }) if volume_id == "nas"
    ));
}

#[test]
fn a_link_inside_the_volume_lists_the_folder_it_points_to_under_the_volumes_own_root() {
    let dir = TestDir::new("live-link-inside");
    std::fs::create_dir_all(dir.join("documents/invoices")).expect("dirs");
    symlink("documents/invoices", dir.join("invoices")).expect("link");
    // The root as the volume spells it, NOT resolved: the answer keeps that spelling.
    let root = dir.to_string_lossy().into_owned();
    assert_eq!(
        gate_local(&target(&root, &format!("{root}/invoices")), answered().as_ref()),
        Ok(format!("{root}/documents/invoices"))
    );
}

#[test]
fn a_missing_folder_and_a_link_loop_are_not_found() {
    let dir = TestDir::new("live-missing");
    let root = physical(&dir);
    assert_eq!(
        gate_local(&target(&root, &format!("{root}/nope")), answered().as_ref()),
        Err(LiveMiss::NotFound)
    );
    symlink(dir.join("b"), dir.join("a")).expect("link");
    symlink(dir.join("a"), dir.join("b")).expect("link");
    assert_eq!(
        gate_local(&target(&root, &format!("{root}/a")), answered().as_ref()),
        Err(LiveMiss::NotFound)
    );
}

// ── The bounded run ───────────────────────────────────────────────────────────

/// Millisecond budgets, so a deadline test takes a moment.
const FAST: LiveReadConfig = LiveReadConfig {
    timeout: Duration::from_millis(150),
    cancel_grace: Duration::from_millis(50),
};

/// A read that never answers until the test releases it, ignoring its stop
/// token: a thread stuck in a kernel call. `returned` flips when it finally does.
struct Stuck {
    release: Arc<Notify>,
    returned: Arc<AtomicBool>,
}

impl Stuck {
    fn new() -> Self {
        Self {
            release: Arc::new(Notify::new()),
            returned: Arc::new(AtomicBool::new(false)),
        }
    }

    fn read(&self) -> impl FnOnce(CancellationToken) -> BoxedRead + 'static {
        let (release, returned) = (self.release.clone(), self.returned.clone());
        move |_stop| {
            Box::pin(async move {
                release.notified().await;
                returned.store(true, Ordering::SeqCst);
                Ok(Vec::new())
            })
        }
    }
}

type BoxedRead = Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, LiveMiss>> + Send>>;

#[tokio::test]
async fn a_read_past_its_deadline_is_abandoned_and_holds_its_slot_until_it_returns() {
    let volume_id = unique_test_id("live-deadline");
    let stuck = Stuck::new();
    let runtime = Runtime::current();
    let turn = CancellationToken::new();
    // A bound of its own: a regression here would hang the suite, not fail it.
    let answer = tokio::time::timeout(
        Duration::from_secs(5),
        run_bounded(&runtime, &volume_id, FAST, &turn, stuck.read()),
    )
    .await
    .expect("the deadline answers within five seconds");
    assert_eq!(answer.err(), Some(LiveMiss::Unreachable(Stall::Deadline)));
    assert!(!stuck.returned.load(Ordering::SeqCst), "abandoned, not stopped");

    // The thread is still parked, so the volume's slot is too.
    assert!(IN_FLIGHT.lock_ignore_poison().contains(&volume_id));
    stuck.release.notify_one();
    wait_until_async(Duration::from_secs(5), "the abandoned read to free its slot", || {
        !IN_FLIGHT.lock_ignore_poison().contains(&volume_id)
    })
    .await;
}

/// The turn's runtime is single-threaded and ends with the turn; the read runs on the host's
/// runtime, so dropping the turn's runtime with a read abandoned (or still stuck) must not strand
/// the slot: it frees when the read returns.
#[tokio::test(flavor = "multi_thread")]
async fn a_slot_frees_after_the_turns_current_thread_runtime_is_dropped() {
    let volume_id = unique_test_id("live-turn-dropped");
    let stuck = Stuck::new();
    let host = Runtime::current();
    let read = stuck.read();
    let id = volume_id.clone();
    let answer = std::thread::spawn(move || {
        let turn = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a turn's runtime");
        let answer = turn.block_on(run_bounded(&host, &id, FAST, &CancellationToken::new(), read));
        drop(turn);
        answer
    })
    .join()
    .expect("the turn's thread finishes");
    assert_eq!(answer.err(), Some(LiveMiss::Unreachable(Stall::Deadline)));
    assert!(
        IN_FLIGHT.lock_ignore_poison().contains(&volume_id),
        "the read still holds it"
    );

    stuck.release.notify_one();
    wait_until_async(Duration::from_secs(5), "the slot to free after the turn ended", || {
        !IN_FLIGHT.lock_ignore_poison().contains(&volume_id)
    })
    .await;
    assert!(
        stuck.returned.load(Ordering::SeqCst),
        "the read finished on the host's runtime"
    );
}

#[tokio::test]
async fn a_second_read_while_the_first_is_stuck_answers_at_once() {
    let volume_id = unique_test_id("live-busy");
    let stuck = Stuck::new();
    let first = run_bounded(
        &Runtime::current(),
        &volume_id,
        FAST,
        &CancellationToken::new(),
        stuck.read(),
    )
    .await;
    assert_eq!(first.err(), Some(LiveMiss::Unreachable(Stall::Deadline)));

    let started = now();
    let never_runs = |_stop| -> BoxedRead { panic!("a second read must not start behind a stuck one") };
    let second = run_bounded(
        &Runtime::current(),
        &volume_id,
        FAST,
        &CancellationToken::new(),
        never_runs,
    )
    .await;
    assert_eq!(second.err(), Some(LiveMiss::Unreachable(Stall::Busy)));
    assert!(started.elapsed() < FAST.timeout, "busy answers without waiting");
    stuck.release.notify_one();
}

#[tokio::test]
async fn a_read_that_stops_when_asked_still_reads_as_the_deadline() {
    let volume_id = unique_test_id("live-stoppable");
    let stoppable = |stop: CancellationToken| -> BoxedRead {
        Box::pin(async move {
            stop.cancelled().await;
            Err(LiveMiss::Cancelled)
        })
    };
    let answer = run_bounded(
        &Runtime::current(),
        &volume_id,
        FAST,
        &CancellationToken::new(),
        stoppable,
    )
    .await;
    assert_eq!(answer.err(), Some(LiveMiss::Unreachable(Stall::Deadline)));
    wait_until_async(Duration::from_secs(5), "the stopped read to free its slot", || {
        !IN_FLIGHT.lock_ignore_poison().contains(&volume_id)
    })
    .await;
}

#[tokio::test]
async fn stop_answers_cancelled_mid_read_and_the_slot_frees_when_the_read_returns() {
    let volume_id = unique_test_id("live-cancel");
    let stuck = Stuck::new();
    let turn = CancellationToken::new();
    let budget = LiveReadConfig {
        timeout: Duration::from_secs(30),
        ..FAST
    };
    let stopper = turn.clone();
    tokio::spawn(async move { stopper.cancel() });
    let started = now();
    let answer = run_bounded(&Runtime::current(), &volume_id, budget, &turn, stuck.read()).await;
    assert_eq!(answer.err(), Some(LiveMiss::Cancelled));
    assert!(started.elapsed() < budget.timeout, "Stop doesn't wait out the read");
    assert!(
        IN_FLIGHT.lock_ignore_poison().contains(&volume_id),
        "the read is still parked"
    );

    stuck.release.notify_one();
    wait_until_async(Duration::from_secs(5), "the cancelled read to free its slot", || {
        !IN_FLIGHT.lock_ignore_poison().contains(&volume_id)
    })
    .await;
}

#[tokio::test]
async fn dropping_the_call_tells_the_read_to_stop() {
    let volume_id = unique_test_id("live-drop");
    let told = Arc::new(AtomicBool::new(false));
    let seen = told.clone();
    let read = move |stop: CancellationToken| -> BoxedRead {
        Box::pin(async move {
            stop.cancelled().await;
            seen.store(true, Ordering::SeqCst);
            Err(LiveMiss::Cancelled)
        })
    };
    let turn = CancellationToken::new();
    let budget = LiveReadConfig {
        timeout: Duration::from_secs(30),
        ..FAST
    };
    // An AI client hanging up drops the call mid-read.
    let runtime = Runtime::current();
    let call = run_bounded(&runtime, &volume_id, budget, &turn, read);
    assert!(tokio::time::timeout(Duration::from_millis(20), call).await.is_err());
    wait_until_async(
        Duration::from_secs(5),
        "the dropped call's read to be told to stop",
        || told.load(Ordering::SeqCst),
    )
    .await;
}

#[tokio::test]
async fn a_read_that_answers_in_time_is_the_answer() {
    let volume_id = unique_test_id("live-ok");
    let quick = |_stop| -> BoxedRead { Box::pin(async { Err(LiveMiss::NotFound) }) };
    let answer = run_bounded(&Runtime::current(), &volume_id, FAST, &CancellationToken::new(), quick).await;
    assert_eq!(answer.err(), Some(LiveMiss::NotFound));
}

// ── Wire shapes ───────────────────────────────────────────────────────────────

/// What the live read's gate does TODAY with a trailing `/` and a `..` in the path a
/// tool was given: it walks the path physically, one link at a time, so both land
/// where the OS would. Pinned so the app-path type's boundary rules (a trailing `/`
/// dropped, a `..` resolved by the volume or refused) show up here as deliberate
/// flips.
#[test]
fn a_trailing_slash_and_a_dot_dot_through_a_link_land_where_the_os_does_today() {
    let dir = TestDir::new("live-wire-shapes");
    std::fs::create_dir_all(dir.join("real/inner")).expect("dirs");
    std::fs::create_dir_all(dir.join("real/y")).expect("dirs");
    std::fs::create_dir_all(dir.join("x/y")).expect("dirs");
    symlink("../real/inner", dir.join("x/link")).expect("link");
    let root = dir.to_string_lossy().into_owned();
    let gate = |rel: &str| gate_local(&target(&root, &format!("{root}/{rel}")), answered().as_ref());

    assert_eq!(gate("x/link"), Ok(format!("{root}/real/inner")));
    assert_eq!(gate("x/link/"), Ok(format!("{root}/real/inner")));
    assert_eq!(gate("x/link/../y"), Ok(format!("{root}/real/y")));
    assert_eq!(gate("x/./y"), Ok(format!("{root}/x/y")));
}

/// A RAR set with a part gone answers that the SET is incomplete, naming the part to bring
/// back, ❌ never that the volume stopped answering: read as a dropped volume, it would send
/// the model off to report a disconnect while the share is fine.
#[test]
fn a_missing_archive_part_names_the_part_and_is_not_an_unreachable_volume() {
    let error = VolumeError::MissingArchivePart("test_set.part2.rar".to_string());
    let miss = volume_miss(&error, None, answered().as_ref(), true, false);
    assert_eq!(
        miss,
        LiveMiss::MissingArchivePart {
            part: "test_set.part2.rar".to_string()
        }
    );
    let location = Location {
        volume_id: "root".to_string(),
        path: "/tmp/test_set.part1.rar".to_string(),
    };
    let result = miss.into_result(&location, "Macintosh HD", false);
    assert_eq!(result.miss, MissToken::NotFound);
    assert!(result.detail.contains("`test_set.part2.rar`"), "{}", result.detail);
    assert!(!result.detail.contains("disconnect"), "{}", result.detail);
}

/// An archive past what Cmdr spends on one may be fine, so the model hears that,
/// ❌ never that it's damaged or that the volume stopped answering.
#[test]
fn an_archive_too_large_to_browse_is_not_called_damaged() {
    let error = VolumeError::ArchiveTooLarge("its paths exceed the limit".into());
    let miss = volume_miss(&error, None, answered().as_ref(), true, true);
    assert_eq!(miss, LiveMiss::ArchiveTooLarge);
    let location = Location {
        volume_id: "root".to_string(),
        path: "/tmp/release.7z".to_string(),
    };
    let result = miss.into_result(&location, "Macintosh HD", false);
    assert_eq!(result.miss, MissToken::NotAFolder);
    assert!(result.detail.contains("too large"), "{}", result.detail);
}

/// An archive Cmdr can't open is a fact about its bytes, ❌ never a volume that stopped
/// answering. `NotSupported` means that only from an archive route: off one, it's a
/// backend that can't list, which stays the generic miss.
#[test]
fn an_unreadable_archive_is_not_a_folder_and_not_an_unreachable_volume() {
    let damaged = VolumeError::ArchiveDamaged("bad local header".into());
    assert_eq!(
        volume_miss(&damaged, None, answered().as_ref(), true, false),
        LiveMiss::ArchiveUnreadable
    );
    let rejected = VolumeError::NotSupported;
    assert_eq!(
        volume_miss(&rejected, None, answered().as_ref(), true, true),
        LiveMiss::ArchiveUnreadable
    );
    assert_eq!(
        volume_miss(&rejected, None, answered().as_ref(), true, false),
        LiveMiss::Unreachable(Stall::Failed)
    );
    let location = Location {
        volume_id: "root".to_string(),
        path: "/tmp/release.zip/inner.zip".to_string(),
    };
    let result = LiveMiss::ArchiveUnreadable.into_result(&location, "Macintosh HD", false);
    assert_eq!(result.miss, MissToken::NotAFolder);
    assert!(!result.detail.contains("answering"), "{}", result.detail);
}
