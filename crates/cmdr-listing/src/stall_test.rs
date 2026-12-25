//! A listing whose read stops answering: it reports itself stalled within the
//! deadline, recovers on its own when the volume answers again, stops retrying
//! when cancelled, and never piles up reads on a hung volume.
//!
//! The fake volume stands in for a kernel mount whose server went silent: every
//! read blocks until the test says the server is back, then answers from a script.
//! The engine's mount table puts `/` on a local disk, so a stall there names a
//! drive; the app's real table is its own cell (`host_wiring/listing/mounts.rs`).

use crate::listing_id::ListingId;
use crate::testing::unique_listing_id;
use cmdr_fs::app_path::AppPath;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;

use crate::Listings;
use crate::stall::{HungReads, StallPolicy, StallWatch};
use crate::stalled_on::StalledOn;
use crate::testing::{FakeMountTable, StreamingListingState, TestEngine, TestListingGuard, request};
use cmdr_fs::cloud_files::OnlineOnlyFile;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{BackendKind, ListingPhase, ListingProgress, Volume, VolumeError};

/// Short enough to keep the suite fast, long enough that a healthy read never trips it.
const TEST_POLICY: StallPolicy = StallPolicy {
    stall_after: Duration::from_millis(150),
    first_backoff: Duration::from_millis(20),
    max_backoff: Duration::from_millis(80),
};

/// How long any expected event may take: many times the policy's deadlines, so a
/// timeout means the behavior is missing, never that the machine is busy.
const WITHIN: Duration = Duration::from_secs(5);

/// One scripted read: whether it blocks until the server is back, then what it answers.
#[derive(Clone)]
enum Answer {
    Entries(usize),
    /// `ENOTCONN`: what a silent smbfs mount answers once its server returns.
    NotConnected,
    /// `ETIMEDOUT`: a transient refusal.
    TimedOut,
    /// Some of an archive arrived, then `ETIMEDOUT`.
    BytesThenTimedOut,
    NotFound,
    /// The archive was read, and what's in it is the refusal.
    Archive(fn() -> VolumeError),
}

struct Step {
    hangs: bool,
    answer: Answer,
}

/// A volume whose reads block like a hung kernel mount until `server_back` flips.
struct SilentServerVolume {
    root: &'static AppPath,
    server_back: watch::Receiver<bool>,
    /// What each read does, in call order; the last step repeats.
    script: Mutex<VecDeque<Step>>,
    calls: AtomicUsize,
    in_flight: AtomicUsize,
    max_in_flight: AtomicUsize,
    /// What backend it plays: a plain filesystem unless a test says otherwise.
    kind: BackendKind,
}

impl SilentServerVolume {
    fn new(server_back: watch::Receiver<bool>, script: Vec<Step>) -> Self {
        Self {
            root: AppPath::from_normalized(LOCAL_ROOT).expect("the local root is an app path"),
            server_back,
            script: Mutex::new(script.into()),
            calls: AtomicUsize::new(0),
            in_flight: AtomicUsize::new(0),
            max_in_flight: AtomicUsize::new(0),
            kind: BackendKind::Local,
        }
    }

    /// The same volume, playing an archive's backend: a read that loads the archive's file.
    fn playing_an_archive(mut self) -> Self {
        self.kind = BackendKind::Archive;
        self
    }

    fn next_step(&self) -> Step {
        let mut script = self.script.lock_ignore_poison();
        if script.len() > 1 {
            script.pop_front().expect("checked non-empty")
        } else {
            let last = script.front().expect("a script has at least one step");
            Step {
                hangs: last.hangs,
                answer: last.answer.clone(),
            }
        }
    }
}

/// Keeps the in-flight count honest however the read ends.
struct InFlight<'a>(&'a AtomicUsize);

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn entry(i: usize) -> FileEntry {
    FileEntry::test_row(format!("file-{i}.txt"), format!("/file-{i}.txt"), false, false)
}

impl Volume for SilentServerVolume {
    fn name(&self) -> &str {
        "Silent server"
    }

    fn root(&self) -> &AppPath {
        self.root
    }

    fn backend_kind(&self) -> BackendKind {
        self.kind
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(now, Ordering::SeqCst);
            let _in_flight = InFlight(&self.in_flight);
            let step = self.next_step();
            if step.hangs {
                let mut back = self.server_back.clone();
                // Err only when the test dropped the sender: treat that as "never back".
                if back.wait_for(|back| *back).await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
            if let (Answer::BytesThenTimedOut, Some(report)) = (&step.answer, on_progress) {
                report(ListingProgress::in_phase(ListingPhase::ReadingArchive {
                    done_bytes: 48,
                    total_bytes: Some(312),
                }));
            }
            match step.answer {
                Answer::Entries(n) => Ok((0..n).map(entry).collect()),
                Answer::NotConnected => Err(VolumeError::IoError {
                    message: "Socket is not connected".into(),
                    raw_os_error: OsErrorClass::NotConnected.host_code(),
                }),
                Answer::TimedOut | Answer::BytesThenTimedOut => Err(VolumeError::IoError {
                    message: "Operation timed out".into(),
                    raw_os_error: OsErrorClass::TimedOut.host_code(),
                }),
                Answer::NotFound => Err(VolumeError::NotFound("/".to_string())),
                Answer::Archive(refusal) => Err(refusal()),
            }
        })
    }

    fn get_metadata<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotFound("not scripted".to_string())) })
    }

    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { true })
    }

    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(true) })
    }
}

/// The local disk's root on this host, which the rig's volume reads: a POSIX `/`
/// is no native path on Windows, so a stall there could name no mount at all.
#[cfg(windows)]
const LOCAL_ROOT: &str = "C:/";
#[cfg(not(windows))]
const LOCAL_ROOT: &str = "/";

/// An engine whose mount table puts [`LOCAL_ROOT`] on a local disk, as every
/// machine the tests run on does. On Windows in both spellings the stall report
/// asks in: the plain one first, then the verbatim one `canonicalize` gives.
fn engine_on_a_local_disk() -> TestEngine {
    let mounts = FakeMountTable::default().mount("/", "apfs", "/dev/disk3s1s1");
    #[cfg(windows)]
    let mounts = mounts
        .mount(r"C:\", "ntfs", r"\\?\Volume{00000000-0000-0000-0000-000000000001}\")
        .mount(r"\\?\C:\", "ntfs", r"\\?\Volume{00000000-0000-0000-0000-000000000001}\");
    TestEngine::builder().mounts(Arc::new(mounts)).build()
}

/// One engine, one volume, and the switch that brings its server back.
struct Rig {
    engine: TestEngine,
    volume_id: String,
    volume: Arc<SilentServerVolume>,
    server: watch::Sender<bool>,
    watch: StallWatch,
}

impl Rig {
    fn new(script: Vec<Step>) -> Self {
        Self::with_policy(script, TEST_POLICY)
    }

    fn with_policy(script: Vec<Step>, policy: StallPolicy) -> Self {
        Self::around(script, policy, |volume| volume)
    }

    fn around(script: Vec<Step>, policy: StallPolicy, play: fn(SilentServerVolume) -> SilentServerVolume) -> Self {
        let (server, server_back) = watch::channel(false);
        let volume = Arc::new(play(SilentServerVolume::new(server_back, script)));
        let volume_id = format!("test-stall-{}", uuid::Uuid::new_v4());
        let engine = engine_on_a_local_disk();
        engine
            .volumes
            .register(&volume_id, Arc::clone(&volume) as Arc<dyn Volume>);
        Self {
            engine,
            volume_id,
            volume,
            server,
            watch: StallWatch {
                policy,
                reads: Arc::new(HungReads::new()),
            },
        }
    }

    /// Starts a listing in its own task, the way `list_directory_start_streaming` does.
    fn start(
        &self,
        listing_id: &ListingId,
    ) -> (
        Arc<StreamingListingState>,
        tokio::task::JoinHandle<Result<(), VolumeError>>,
    ) {
        let state = Arc::new(StreamingListingState::with_stall_watch(self.watch.clone()));
        let task = {
            let engine = Listings::clone(&self.engine);
            let state = Arc::clone(&state);
            let volume_id = self.volume_id.clone();
            let listing_id = listing_id.clone();
            tokio::spawn(async move {
                engine
                    .read_with(&state, &request(&listing_id, &volume_id, LOCAL_ROOT))
                    .await
            })
        };
        (state, task)
    }

    async fn wait_for_stall(&self, listing_id: &ListingId) {
        wait_until_async(WITHIN, "the listing to report itself stalled", || {
            self.engine
                .events
                .stalled
                .lock_ignore_poison()
                .iter()
                .any(|(id, _)| id == listing_id)
        })
        .await;
    }

    fn bring_server_back(&self) {
        self.server.send_replace(true);
    }

    fn completed(&self, listing_id: &ListingId) -> Option<usize> {
        self.engine
            .events
            .complete
            .lock_ignore_poison()
            .iter()
            .find(|(id, _)| id == listing_id)
            .map(|(_, count)| *count)
    }
}

fn hang_then(answer: Answer) -> Step {
    Step { hangs: true, answer }
}

fn prompt(answer: Answer) -> Step {
    Step { hangs: false, answer }
}

/// The regression: a read that never answers used to leave the pane on a
/// spinner, and `cmdr://state` on an empty list, for as long as the kernel held it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_that_never_answers_reports_the_listing_stalled_within_the_deadline() {
    let rig = Rig::new(vec![hang_then(Answer::Entries(1))]);
    let listing = TestListingGuard::adopt(&rig.engine, unique_listing_id("stall-never"));

    let (state, task) = rig.start(listing.id());
    rig.wait_for_stall(listing.id()).await;

    assert!(rig.engine.events.complete.lock_ignore_poison().is_empty());
    assert!(rig.engine.events.failed.lock_ignore_poison().is_empty());
    // The event names what the folder lives on: this volume is a plain filesystem
    // backend reading `LOCAL_ROOT`, a local disk on every machine the tests run on.
    assert_eq!(
        rig.engine.events.stalled.lock_ignore_poison().as_slice(),
        [(listing.id().clone(), StalledOn::Drive)]
    );

    state.cancel.cancel();
    let result = task.await.expect("listing task must not panic");
    assert!(result.is_ok(), "a cancel is not a refusal, got {result:?}");
    assert_eq!(
        rig.engine.events.cancelled.lock_ignore_poison().as_slice(),
        [listing.id().clone()]
    );
}

/// The server comes back and the stuck read answers with the stale refusal a
/// silent smbfs mount gives (`ENOTCONN`). The listing asks again on its own and
/// lands, under the same listing id, with no error shown in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_listing_recovers_on_its_own_when_the_server_comes_back() {
    let rig = Rig::new(vec![hang_then(Answer::NotConnected), hang_then(Answer::Entries(2))]);
    let listing = TestListingGuard::adopt(&rig.engine, unique_listing_id("stall-recover"));

    let (_state, task) = rig.start(listing.id());
    rig.wait_for_stall(listing.id()).await;
    rig.bring_server_back();

    let result = task.await.expect("listing task must not panic");
    assert!(result.is_ok(), "got {result:?}");
    assert_eq!(rig.completed(listing.id()), Some(2));
    assert!(
        rig.engine.events.failed.lock_ignore_poison().is_empty(),
        "a stuck read's refusal is stale: it must not reach the pane"
    );
}

/// After a stall, a prompt transient refusal (the server answering "timed out")
/// is retried with backoff until the folder lists.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_listing_retries_prompt_transient_refusals_until_it_lands() {
    let rig = Rig::new(vec![
        hang_then(Answer::TimedOut),
        prompt(Answer::TimedOut),
        prompt(Answer::TimedOut),
        prompt(Answer::Entries(3)),
    ]);
    let listing = TestListingGuard::adopt(&rig.engine, unique_listing_id("stall-transient"));

    let (_state, task) = rig.start(listing.id());
    rig.wait_for_stall(listing.id()).await;
    rig.bring_server_back();

    let result = task.await.expect("listing task must not panic");
    assert!(result.is_ok(), "got {result:?}");
    assert_eq!(rig.completed(listing.id()), Some(3));
    assert!(rig.volume.calls.load(Ordering::SeqCst) >= 4);
}

/// A share that comes back for a moment and drops again for good: the bytes it gave up took
/// the notice off the pane, and every retry is refused at once, so no read ever goes quiet
/// again. The pane showed "Reading the archive: 48 MB of 312 MB" for as long as the share
/// was gone, with nothing reading.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_that_moved_and_then_only_gets_refusals_reports_the_stall_again() {
    let rig = Rig::new(vec![hang_then(Answer::BytesThenTimedOut), prompt(Answer::TimedOut)]);
    let listing = TestListingGuard::adopt(&rig.engine, unique_listing_id("stall-again"));
    let stalls = || rig.engine.events.stalled.lock_ignore_poison().len();

    let (state, task) = rig.start(listing.id());
    rig.wait_for_stall(listing.id()).await;
    rig.bring_server_back();
    wait_until_async(WITHIN, "the stall to be reported again", || stalls() == 2).await;

    // Said once, ❌ not on every refused retry.
    let calls = rig.volume.calls.load(Ordering::SeqCst);
    wait_until_async(WITHIN, "a few more retries", || {
        rig.volume.calls.load(Ordering::SeqCst) >= calls + 3
    })
    .await;
    assert_eq!(stalls(), 2);

    state.cancel.cancel();
    task.await
        .expect("listing task must not panic")
        .expect("a cancel is not a refusal");
}

/// A prompt, lasting answer after the stall is the answer: a folder that's gone
/// once the server is back ends the listing, so the pane can walk up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_lasting_refusal_after_a_stall_ends_the_listing() {
    // A long backoff keeps the background probe out of the way: this test is about
    // what the second, prompt answer means.
    let policy = StallPolicy {
        first_backoff: Duration::from_secs(60),
        max_backoff: Duration::from_secs(60),
        ..TEST_POLICY
    };
    let rig = Rig::with_policy(vec![hang_then(Answer::NotConnected), prompt(Answer::NotFound)], policy);
    let listing = TestListingGuard::adopt(&rig.engine, unique_listing_id("stall-gone"));

    let (_state, task) = rig.start(listing.id());
    rig.wait_for_stall(listing.id()).await;
    rig.bring_server_back();

    let result = task.await.expect("listing task must not panic");
    assert!(matches!(result, Err(VolumeError::NotFound(_))), "got {result:?}");
    assert!(rig.completed(listing.id()).is_none());
}

/// An archive that takes longer than the stall window to read, and turns out too large or
/// damaged, says so. Its refusal came from reading it, so it isn't a leftover of an outage:
/// asking again read the whole archive once more, forever, and the pane blamed the drive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_archives_refusal_is_the_answer_and_never_reads_it_again() {
    let refusals: [fn() -> VolumeError; 2] = [
        || VolumeError::ArchiveTooLarge("too many items".into()),
        || VolumeError::ArchiveDamaged("bad header".into()),
    ];
    for refusal in refusals {
        // Were the refusal asked again, the second read would list and the pane would never hear it.
        let rig = Rig::around(
            vec![hang_then(Answer::Archive(refusal)), prompt(Answer::Entries(1))],
            TEST_POLICY,
            SilentServerVolume::playing_an_archive,
        );
        let listing = TestListingGuard::adopt(&rig.engine, unique_listing_id("stall-archive"));

        let (_state, task) = rig.start(listing.id());
        rig.wait_for_stall(listing.id()).await;
        rig.bring_server_back();

        let error = task
            .await
            .expect("listing task must not panic")
            .expect_err("the archive's refusal ends the listing");
        assert_eq!(std::mem::discriminant(&error), std::mem::discriminant(&refusal()));
        assert_eq!(rig.volume.calls.load(Ordering::SeqCst), 1, "read it once");
    }
}

/// Leaving the folder stops the background retries: no read starts after the cancel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_stalled_listing_stops_its_retries() {
    let rig = Rig::new(vec![hang_then(Answer::TimedOut), prompt(Answer::TimedOut)]);
    let listing = TestListingGuard::adopt(&rig.engine, unique_listing_id("stall-cancel"));

    let (state, task) = rig.start(listing.id());
    rig.wait_for_stall(listing.id()).await;
    rig.bring_server_back();
    wait_until_async(WITHIN, "a few background retries", || {
        rig.volume.calls.load(Ordering::SeqCst) >= 4
    })
    .await;

    state.cancel.cancel();
    task.await
        .expect("listing task must not panic")
        .expect("a cancel is not a refusal");
    let calls_at_cancel = rig.volume.calls.load(Ordering::SeqCst);
    // allowed-test-sleep: asserting that NOTHING happens needs a window to watch; it spans
    // several max backoffs, so a retry loop that outlived the cancel would show in it
    tokio::time::sleep(TEST_POLICY.max_backoff * 5).await;
    assert_eq!(rig.volume.calls.load(Ordering::SeqCst), calls_at_cancel);
}

/// Every read on a hung mount pins a blocking thread until the kernel lets go,
/// so a volume known to be hung takes only a few at once, however many times the
/// user retries or navigates.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reads_on_a_hung_volume_stay_bounded_however_many_listings_start() {
    let rig = Rig::new(vec![hang_then(Answer::Entries(1))]);
    let first = TestListingGuard::adopt(&rig.engine, unique_listing_id("stall-bound-first"));
    let (_first_state, _first_task) = rig.start(first.id());
    rig.wait_for_stall(first.id()).await;

    let mut more = Vec::new();
    for i in 0..10 {
        let guard = TestListingGuard::adopt(&rig.engine, unique_listing_id(&format!("stall-bound-{i}")));
        let (state, task) = rig.start(guard.id());
        more.push((guard, state, task));
    }
    // Every later listing stalls too, which is the moment each one has started
    // (or been refused) the reads it's going to start.
    for (guard, _, _) in &more {
        rig.wait_for_stall(guard.id()).await;
    }

    let peak = rig.volume.max_in_flight.load(Ordering::SeqCst);
    assert!(
        peak <= crate::stall::MAX_READS_ON_A_HUNG_VOLUME,
        "{peak} reads in flight on one hung volume"
    );

    // And they all land once the server is back.
    rig.bring_server_back();
    for (guard, _, task) in more {
        task.await
            .expect("listing task must not panic")
            .expect("lists once back");
        assert_eq!(rig.completed(guard.id()), Some(1));
    }
}

/// A slow read that ticks every third of the stall deadline, with whatever
/// `tick` reports for step `n`, and then lists `STEPS` entries.
struct SlowButSteady {
    root: &'static AppPath,
    tick: fn(usize) -> ListingProgress,
}

impl SlowButSteady {
    const STEPS: usize = 8;
}

impl Volume for SlowButSteady {
    fn name(&self) -> &str {
        "Slow but steady"
    }
    fn root(&self) -> &AppPath {
        self.root
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            for step in 1..=Self::STEPS {
                // allowed-test-sleep: this fake backend IS a slow read; each wait is one
                // tick of work arriving, shorter than the stall deadline
                tokio::time::sleep(TEST_POLICY.stall_after / 3).await;
                if let Some(report) = on_progress {
                    report((self.tick)(step));
                }
            }
            Ok((0..Self::STEPS).map(entry).collect())
        })
    }
    fn get_metadata<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotFound("not scripted".to_string())) })
    }
    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { true })
    }
    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(true) })
    }
}

/// Lists a [`SlowButSteady`] read to its end, and hands back the engine that
/// heard its events.
async fn list_slow_but_steady(tick: fn(usize) -> ListingProgress, name: &str) -> TestEngine {
    let engine = engine_on_a_local_disk();
    let volume_id = format!("test-steady-{}", uuid::Uuid::new_v4());
    engine.volumes.register(
        &volume_id,
        Arc::new(SlowButSteady {
            root: cmdr_fs::app_path!("/"),
            tick,
        }) as Arc<dyn Volume>,
    );
    {
        let listing = TestListingGuard::adopt(&engine, unique_listing_id(name));
        let state = Arc::new(StreamingListingState::with_stall_watch(StallWatch {
            policy: TEST_POLICY,
            reads: Arc::new(HungReads::new()),
        }));
        let result = engine.read_with(&state, &request(listing.id(), &volume_id, "/")).await;
        assert!(result.is_ok(), "got {result:?}");
    }
    engine
}

/// A slow folder that keeps producing entries is busy, not stalled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_that_keeps_making_progress_never_reports_a_stall() {
    let engine = list_slow_but_steady(
        |files| ListingProgress {
            files,
            ..ListingProgress::default()
        },
        "stall-steady",
    )
    .await;

    let sink = &engine.events;
    assert!(
        sink.stalled.lock_ignore_poison().is_empty(),
        "a steady read must not stall"
    );
    assert_eq!(sink.complete.lock_ignore_poison().len(), 1);
}

/// ❗ A backup's index load enumerates no entry for its whole length (seconds on a
/// NAS), so its bytes arriving must count as movement, or every load reads as a
/// dead server and starts a second read. The phase also reaches the pane, which
/// words it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phase_that_keeps_moving_never_reports_a_stall_and_reaches_the_pane() {
    let engine = list_slow_but_steady(
        |step| {
            ListingProgress::in_phase(ListingPhase::LoadingIndex {
                done_bytes: step as u64 * 1_000,
                total_bytes: SlowButSteady::STEPS as u64 * 1_000,
                done_files: step as u32,
                total_files: SlowButSteady::STEPS as u32,
            })
        },
        "stall-phase",
    )
    .await;

    let sink = &engine.events;
    assert!(
        sink.stalled.lock_ignore_poison().is_empty(),
        "an index load whose bytes keep arriving must not stall"
    );
    let phases = sink.phases.lock_ignore_poison();
    assert_eq!(phases.len(), SlowButSteady::STEPS, "every phase tick reaches the pane");
    assert_eq!(
        phases.last().map(|(_, phase)| *phase),
        Some(ListingPhase::LoadingIndex {
            done_bytes: 8_000,
            total_bytes: 8_000,
            done_files: 8,
            total_files: 8,
        })
    );
    assert_eq!(sink.complete.lock_ignore_poison().len(), 1);
}

/// getcmdr/cmdr#1934: a read inside an archive blocks on that one file (a large
/// cloud-only zip downloads for minutes), not on the drive it sits on. Pre-fix those
/// reads counted against the DRIVE's hung-volume gate, so a few tries into the zip held
/// every other folder on the drive, the way back out included, until the download ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reads_stuck_inside_an_archive_never_hold_the_drives_other_folders() {
    use cmdr_fs::volume::RoutedKind;

    let (server, server_back) = watch::channel(false);
    let drive = Arc::new(SilentServerVolume::new(
        server_back.clone(),
        vec![prompt(Answer::Entries(2))],
    ));
    let archive = Arc::new(SilentServerVolume::new(
        server_back,
        vec![hang_then(Answer::Entries(1))],
    ));
    let engine = engine_on_a_local_disk();
    let drive_id = format!("test-stall-drive-{}", uuid::Uuid::new_v4());
    engine
        .volumes
        .register(&drive_id, Arc::clone(&drive) as Arc<dyn Volume>);
    let zip_path = format!("{LOCAL_ROOT}backup.zip");
    let zip = AppPath::from_normalized(&zip_path).expect("the zip's path is an app path");
    engine.volumes.route(
        &drive_id,
        zip,
        Arc::clone(&archive) as Arc<dyn Volume>,
        RoutedKind::Archive,
    );
    let watch = StallWatch {
        policy: TEST_POLICY,
        reads: Arc::new(HungReads::new()),
    };
    let start = |listing_id: &ListingId, path: &str| {
        let state = Arc::new(StreamingListingState::with_stall_watch(watch.clone()));
        let engine = Listings::clone(&engine);
        let (listing_id, volume_id, path) = (listing_id.clone(), drive_id.clone(), path.to_string());
        let task_state = Arc::clone(&state);
        let task = tokio::spawn(async move {
            engine
                .read_with(&task_state, &request(&listing_id, &volume_id, &path))
                .await
        });
        (state, task)
    };

    // More tries into the zip than the gate lets onto one hung volume.
    let mut tries = Vec::new();
    for i in 0..crate::stall::MAX_READS_ON_A_HUNG_VOLUME + 2 {
        let guard = TestListingGuard::adopt(&engine, unique_listing_id(&format!("stall-zip-{i}")));
        let (_state, task) = start(guard.id(), &zip_path);
        wait_until_async(WITHIN, "the try into the zip to stall", || {
            engine
                .events
                .stalled
                .lock_ignore_poison()
                .iter()
                .any(|(id, _)| id == guard.id())
        })
        .await;
        tries.push((guard, task));
    }

    // The drive's own folder still lists at once.
    let back = TestListingGuard::adopt(&engine, unique_listing_id("stall-zip-back"));
    let (_state, task) = start(back.id(), LOCAL_ROOT);
    tokio::time::timeout(WITHIN, task)
        .await
        .expect("the drive's folder must not wait behind the zip's stuck reads")
        .expect("listing task must not panic")
        .expect("the drive's folder lists");
    assert_eq!(
        engine
            .events
            .complete
            .lock_ignore_poison()
            .iter()
            .find(|(id, _)| id == back.id())
            .map(|(_, count)| *count),
        Some(2)
    );

    server.send_replace(true);
    for (_guard, task) in tries {
        let _ = task.await;
    }
}

/// A listing inside a zip whose file is only in the cloud, read through the engine: the zip's
/// file is `BYTES` long, and `volume` serves the archive's reads.
struct CloudZipRig {
    engine: TestEngine,
    drive_id: String,
    zip_path: String,
    /// The zip's native spelling, which the engine's crossing gives and the stall names.
    zip_native: std::path::PathBuf,
    volume: Arc<SilentServerVolume>,
    server: watch::Sender<bool>,
    watch: StallWatch,
}

impl CloudZipRig {
    const BYTES: u64 = 3_000_000_000;

    fn new(script: Vec<Step>) -> Self {
        let (server, server_back) = watch::channel(false);
        let volume = Arc::new(SilentServerVolume::new(server_back, script).playing_an_archive());
        let zip_path = format!("{LOCAL_ROOT}backup.zip");
        // The native spelling the engine's crossing gives (`\\?\C:\backup.zip` on Windows).
        let zip_native = AppPath::from_normalized(&zip_path)
            .expect("the zip's path is an app path")
            .to_native()
            .expect("the zip's path has a native spelling");
        let mounts = FakeMountTable::default()
            .mount("/", "apfs", "/dev/disk3s1s1")
            .online_only(zip_native.clone(), Self::BYTES);
        let engine = TestEngine::builder().mounts(Arc::new(mounts)).build();
        let drive_id = format!("test-stall-cloud-{}", uuid::Uuid::new_v4());
        let drive = Arc::new(SilentServerVolume::new(
            watch::channel(true).1,
            vec![prompt(Answer::Entries(1))],
        ));
        engine.volumes.register(&drive_id, drive as Arc<dyn Volume>);
        let zip = AppPath::from_normalized(&zip_path).expect("the zip's path is an app path");
        engine.volumes.route(
            &drive_id,
            zip,
            Arc::clone(&volume) as Arc<dyn Volume>,
            cmdr_fs::volume::RoutedKind::Archive,
        );
        // A stall window far past the test's patience: only the cloud notice can arrive.
        let policy = StallPolicy {
            stall_after: Duration::from_secs(60),
            ..TEST_POLICY
        };
        Self {
            engine,
            drive_id,
            zip_path,
            zip_native,
            volume,
            server,
            watch: StallWatch {
                policy,
                reads: Arc::new(HungReads::new()),
            },
        }
    }

    fn start(&self, listing_id: &ListingId) -> tokio::task::JoinHandle<Result<(), VolumeError>> {
        let state = Arc::new(StreamingListingState::with_stall_watch(self.watch.clone()));
        let engine = Listings::clone(&self.engine);
        let request = request(listing_id, &self.drive_id, &self.zip_path);
        tokio::spawn(async move { engine.read_with(&state, &request).await })
    }

    async fn wait_for_stall(&self, listing_id: &ListingId) -> Option<OnlineOnlyFile> {
        wait_until_async(WITHIN, "the listing to say it's downloading", || {
            self.stall_of(listing_id).is_some()
        })
        .await;
        self.stall_of(listing_id).expect("waited for it")
    }

    /// The cloud-only file the listing's stall named, once it stalled.
    fn stall_of(&self, listing_id: &ListingId) -> Option<Option<OnlineOnlyFile>> {
        self.engine
            .events
            .stalled_cloud_files
            .lock_ignore_poison()
            .iter()
            .find(|(id, _)| id == listing_id)
            .map(|(_, file)| file.clone())
    }
}

/// getcmdr/cmdr#1934: we know up front, from one metadata read, that a zip's file is only in
/// the cloud, so the pane says it's downloading within the viewer's one second, long before
/// the ordinary stall window, and names the file and its size.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_inside_a_cloud_only_zip_says_it_is_downloading_within_a_second() {
    let rig = CloudZipRig::new(vec![hang_then(Answer::Entries(1))]);
    let listing = TestListingGuard::adopt(&rig.engine, unique_listing_id("stall-cloud-notice"));

    let task = rig.start(listing.id());
    let cloud_file = rig.wait_for_stall(listing.id()).await;

    let file = cloud_file.expect("the stall names the cloud-only file");
    assert_eq!(file.path, rig.zip_native);
    assert_eq!(file.bytes, CloudZipRig::BYTES);

    rig.server.send_replace(true);
    tokio::time::timeout(WITHIN, task)
        .await
        .expect("the zip lists once it's down")
        .expect("listing task must not panic")
        .expect("the zip lists");
}

/// The stall machinery stacks no read on a downloading file: one read waits out the whole
/// download, and the provider's late refusal (offline, signed out) is the answer, ❌ never a
/// stale one to ask again, which would block on the file anew.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cloud_download_keeps_one_read_and_answers_its_providers_refusal() {
    let rig = CloudZipRig::new(vec![hang_then(Answer::NotConnected), prompt(Answer::Entries(1))]);
    let listing = TestListingGuard::adopt(&rig.engine, unique_listing_id("stall-cloud-refusal"));

    let task = rig.start(listing.id());
    rig.wait_for_stall(listing.id()).await;
    rig.server.send_replace(true);
    let result = tokio::time::timeout(WITHIN, task)
        .await
        .expect("the listing ends on the provider's answer")
        .expect("listing task must not panic");

    assert!(matches!(result, Err(VolumeError::IoError { .. })), "got {result:?}");
    assert_eq!(
        rig.volume.calls.load(Ordering::SeqCst),
        1,
        "no retry asked the file again"
    );
    assert_eq!(rig.volume.max_in_flight.load(Ordering::SeqCst), 1);
    assert!(rig.engine.events.complete.lock_ignore_poison().is_empty());
}
