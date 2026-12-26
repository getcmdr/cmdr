//! The service's batching, caching, and cancellation, against a fake probe, plus the wedge
//! report's wording.

use super::*;
use crate::test_support::wait_until_async;
use std::path::PathBuf;
use std::sync::mpsc;

const WAIT: Duration = Duration::from_secs(5);

const POOL: PoolConfig = PoolConfig {
    name: "test-sync-status",
    target_workers: 4,
    max_workers: 8,
    wedged_after: Duration::from_secs(30),
    spare_after: None,
};

const TTLS: Ttls = Ttls {
    settled: Duration::from_secs(60),
    transitional: Duration::from_secs(2),
    structural: Duration::from_secs(30 * 60),
    indeterminate: Duration::from_secs(2),
};

/// A probe that counts how many paths actually reached it, and can be held
/// open so a test controls when it answers.
struct FakeProbe {
    probed: Arc<Mutex<Vec<PathBuf>>>,
    gate: Option<Arc<Mutex<mpsc::Receiver<()>>>>,
    answer: SyncKnowledge,
}

impl FakeProbe {
    fn instant() -> (Probe, Arc<Mutex<Vec<PathBuf>>>) {
        Self::answering(SyncKnowledge::Synced)
    }

    /// A probe that always reports `answer`, so a test can pick which TTL tier
    /// the cached entries land in.
    fn answering(answer: SyncKnowledge) -> (Probe, Arc<Mutex<Vec<PathBuf>>>) {
        let probed = Arc::new(Mutex::new(Vec::new()));
        let fake = FakeProbe {
            probed: Arc::clone(&probed),
            gate: None,
            answer,
        };
        (Arc::new(move |path: &Path| fake.call(path)), probed)
    }

    /// The probe blocks until the returned sender is dropped: our stand-in for
    /// a provider that hasn't replied yet.
    fn held() -> (Probe, Arc<Mutex<Vec<PathBuf>>>, mpsc::Sender<()>) {
        let probed = Arc::new(Mutex::new(Vec::new()));
        let (release, gate) = mpsc::channel();
        let fake = FakeProbe {
            probed: Arc::clone(&probed),
            gate: Some(Arc::new(Mutex::new(gate))),
            answer: SyncKnowledge::Synced,
        };
        (Arc::new(move |path: &Path| fake.call(path)), probed, release)
    }

    fn call(&self, path: &Path) -> SyncKnowledge {
        self.probed.lock_ignore_poison().push(path.to_path_buf());
        if let Some(gate) = &self.gate {
            let _ = gate.lock_ignore_poison().recv();
        }
        self.answer
    }
}

/// A clock the test steps by hand, so "an hour of polling" costs no wall time.
struct TestClock(Arc<Mutex<Instant>>);

impl TestClock {
    fn new() -> (Self, super::super::cache::Clock) {
        let shared = Arc::new(Mutex::new(Instant::now()));
        let read = Arc::clone(&shared);
        (Self(shared), Box::new(move || *read.lock_ignore_poison()))
    }

    fn advance(&self, by: Duration) {
        *self.0.lock_ignore_poison() += by;
    }
}

/// `rel` as this host's absolute app path (`C:/cloud/a.txt` on Windows, where a bare
/// `/cloud` names no native file, so the service would never probe it).
fn row(rel: &str) -> String {
    if cfg!(windows) {
        format!("C:{rel}")
    } else {
        rel.to_string()
    }
}

/// The native file a [`row`] names, as the probe and the cache key it.
fn native_of(rel: &str) -> PathBuf {
    cmdr_fs::app_path::app_text::native(&row(rel)).expect("a test row names a native file")
}

fn paths(dir: &str, count: usize) -> Vec<String> {
    (0..count).map(|n| row(&format!("{dir}/file{n}.txt"))).collect()
}

fn probed_count(probed: &Arc<Mutex<Vec<PathBuf>>>) -> usize {
    probed.lock_ignore_poison().len()
}

fn probed_under(probed: &Arc<Mutex<Vec<PathBuf>>>, dir: &str) -> usize {
    let dir = native_of(dir);
    probed
        .lock_ignore_poison()
        .iter()
        .filter(|path| path.starts_with(&dir))
        .count()
}

#[tokio::test]
async fn answers_every_requested_path() {
    let (probe, probed) = FakeProbe::instant();
    let service = Service::new(probe, POOL, 1024, TTLS);

    let (statuses, timed_out) = service.statuses_within(paths("/cloud", 20), WAIT).await;

    assert!(!timed_out);
    assert_eq!(statuses.len(), 20);
    assert_eq!(probed_count(&probed), 20);
}

/// A batch whose jobs all finish before anyone waits on it is still done. The
/// out-of-domain probe answers in microseconds, so the pool often beats the
/// caller's subscribe; a lost "done" made that caller sit out its whole deadline,
/// and left the batch looking in flight for every later ask to join.
#[tokio::test]
async fn a_batch_that_finishes_before_anyone_waits_is_still_done() {
    let batch = Batch::new(&["/cloud/a.txt".to_string()]);
    batch.finish_one();

    assert!(batch.is_done(), "the last job's finish is remembered without a waiter");
    tokio::time::timeout(Duration::from_millis(100), batch.wait())
        .await
        .expect("a late waiter returns at once instead of waiting out its deadline");
}

/// A second identical request costs no provider calls at all. Pre-fix, the
/// 3 s idle poll re-queried every visible path forever.
#[tokio::test]
async fn a_repeat_request_is_served_from_cache() {
    let (probe, probed) = FakeProbe::instant();
    let service = Service::new(probe, POOL, 1024, TTLS);

    let requested = paths("/cloud", 30);
    service.statuses_within(requested.clone(), WAIT).await;
    assert_eq!(probed_count(&probed), 30);

    let (statuses, timed_out) = service.statuses_within(requested, WAIT).await;
    assert!(!timed_out);
    assert_eq!(statuses.len(), 30);
    assert_eq!(probed_count(&probed), 30, "the second round asked the provider nothing");
}

/// Coalescing: a second ask for paths already in flight joins that batch
/// instead of starting a parallel fan-out. This is the frontend's retry-after-timeout,
/// which is how the incident had two rounds of threads live at once.
#[tokio::test]
async fn a_second_request_for_in_flight_paths_joins_instead_of_fanning_out() {
    let (probe, probed, release) = FakeProbe::held();
    let service = Service::new(probe, POOL, 1024, TTLS);
    let requested = paths("/cloud", POOL.target_workers);

    // The held probe keeps the batch in flight past the deadline.
    let (_, timed_out) = service
        .statuses_within(requested.clone(), Duration::from_millis(50))
        .await;
    assert!(timed_out);
    assert_eq!(service.batches_started(), 1);
    wait_until_async(WAIT, "the batch reached the provider", || probed_count(&probed) > 0).await;

    let (_, timed_out) = service
        .statuses_within(requested.clone(), Duration::from_millis(50))
        .await;
    assert!(timed_out);
    assert_eq!(
        service.batches_started(),
        1,
        "the retry joined the running batch rather than starting a second fan-out"
    );

    drop(release);
    wait_until_async(WAIT, "the batch finished", || {
        probed_count(&probed) == POOL.target_workers
    })
    .await;
    let (statuses, timed_out) = service.statuses_within(requested, WAIT).await;
    assert!(!timed_out);
    assert_eq!(statuses.len(), POOL.target_workers);
    assert_eq!(
        probed_count(&probed),
        POOL.target_workers,
        "one round of provider calls served all three asks"
    );
}

/// A caller that gave up doesn't hold anything, and the work it started still
/// lands in the cache, so the next poll is free rather than a fresh fan-out
/// into the same unresponsive provider.
#[tokio::test]
async fn a_timed_out_request_keeps_its_results() {
    let (probe, probed, release) = FakeProbe::held();
    let service = Service::new(probe, POOL, 1024, TTLS);

    let requested = paths("/cloud", 2);
    let (statuses, timed_out) = service
        .statuses_within(requested.clone(), Duration::from_millis(50))
        .await;
    assert!(timed_out, "the held provider outlived the deadline");
    assert!(statuses.is_empty());

    drop(release);
    wait_until_async(WAIT, "the abandoned batch finished anyway", || {
        probed_count(&probed) == 2
    })
    .await;

    let (statuses, timed_out) = service.statuses_within(requested, WAIT).await;
    assert!(!timed_out);
    assert_eq!(statuses.len(), 2);
    assert_eq!(
        probed_count(&probed),
        2,
        "the retry reused the abandoned batch's answers instead of re-asking"
    );
}

/// The user scrolls, so the paths still queued for the old visible range must
/// never reach the provider.
#[tokio::test]
async fn superseding_a_batch_stops_its_queued_paths() {
    let (probe, probed, release) = FakeProbe::held();
    let service = Service::new(probe, POOL, 1024, TTLS);

    // Far more paths than the pool has workers, so most of them stay queued.
    let (_, timed_out) = service
        .statuses_within(paths("/old", 200), Duration::from_millis(50))
        .await;
    assert!(timed_out);
    wait_until_async(WAIT, "the first batch reached the provider", || {
        probed_count(&probed) > 0
    })
    .await;

    // A different visible range supersedes it. `join_or_start` runs before the
    // first await, so the old batch is already cancelled here.
    let wanted = paths("/new", 3);
    let second = service.statuses_within(wanted, Duration::from_millis(50));
    let (_, timed_out) = second.await;
    assert!(timed_out, "the workers are still held by the old batch");
    assert_eq!(service.batches_started(), 2);

    drop(release);
    wait_until_async(WAIT, "the new visible range was probed", || {
        probed_under(&probed, "/new") == 3
    })
    .await;

    let abandoned = probed_under(&probed, "/old");
    assert!(
        abandoned <= POOL.max_workers,
        "{abandoned} of 200 superseded paths reached the provider; only the ones already inside \
         a call should have (at most {} workers)",
        POOL.max_workers
    );
}

/// The blocking entry point the native context menu uses is bounded too, and it
/// reads the cache the batch path fills.
#[tokio::test(flavor = "multi_thread")]
async fn the_blocking_entry_point_honours_its_deadline() {
    let (probe, probed, release) = FakeProbe::held();
    let service = Service::new(probe, POOL, 1024, TTLS);

    let status = service.status_within_blocking(&row("/cloud/a.txt"), Duration::from_millis(50));
    assert_eq!(
        status,
        SyncStatus::Unknown,
        "an unanswered probe falls back, it doesn't hang"
    );

    drop(release);
    wait_until_async(WAIT, "the probe finished behind the deadline", || {
        probed_count(&probed) == 1
    })
    .await;
    assert_eq!(
        service.status_within_blocking(&row("/cloud/a.txt"), Duration::from_millis(50)),
        SyncStatus::Synced,
        "the answer it waited for is cached for the next ask"
    );
}

/// The whole of "stop re-probing paths that are not cloud files": an idle pane
/// on an ordinary folder asks about it forever, and after the first round it
/// costs nothing. Pre-fix the answer aged out after 60 s, which is what put 43
/// sync-status batches a minute on an idle app.
///
/// The pairing with the test below is the change: this one says expiry no
/// longer drives the re-probe, that one says invalidation still does. Trusting
/// invalidation over expiry is only safe with both.
#[tokio::test]
async fn a_not_a_cloud_file_answer_outlasts_the_idle_poll_by_far() {
    let (probe, probed) = FakeProbe::answering(SyncKnowledge::NotCloudManaged);
    let (clock, read) = TestClock::new();
    let service = Service::with_clock(probe, POOL, 1024, TTLS, read);

    let requested = paths("/plain", 10);
    let (statuses, _) = service.statuses_within(requested.clone(), WAIT).await;
    assert_eq!(probed_count(&probed), 10);
    assert_eq!(
        statuses.get(&row("/plain/file0.txt")),
        Some(&SyncStatus::Unknown),
        "no badge, because no provider owns it"
    );

    // Twenty minutes of idle polling, each step past the settled tier that used
    // to expire this answer every 60 s.
    for _ in 0..20 {
        clock.advance(TTLS.settled + Duration::from_secs(1));
        service.statuses_within(requested.clone(), WAIT).await;
    }
    assert_eq!(
        probed_count(&probed),
        10,
        "twenty minutes of polling an ordinary folder cost no provider calls at all"
    );

    // Still bounded, so a provider installed later is eventually noticed.
    clock.advance(TTLS.structural);
    service.statuses_within(requested, WAIT).await;
    assert_eq!(probed_count(&probed), 20, "the structural answer expires in the end");
}

/// A read that didn't answer is not a fact about the file, so it must not be
/// remembered like one: the retry comes seconds later, not half an hour.
#[tokio::test]
async fn a_failed_read_is_retried_almost_immediately() {
    let (probe, probed) = FakeProbe::answering(SyncKnowledge::Indeterminate);
    let (clock, read) = TestClock::new();
    let service = Service::with_clock(probe, POOL, 1024, TTLS, read);

    let requested = paths("/plain", 4);
    service.statuses_within(requested.clone(), WAIT).await;
    assert_eq!(probed_count(&probed), 4);

    clock.advance(TTLS.indeterminate + Duration::from_millis(1));
    service.statuses_within(requested, WAIT).await;
    assert_eq!(probed_count(&probed), 8, "the failure was retried, not cached");
}

/// Invalidation reaches the provider again rather than serving the old answer.
/// With the negative answer now living half an hour, this is what keeps a badge
/// honest: every realistic way a file's cloud state changes goes through an FS
/// event or an explicit invalidation, so trusting invalidation over expiry is
/// exactly as safe as this test is.
#[tokio::test]
async fn invalidation_forces_a_re_probe() {
    // The longest-lived answer there is, so this can't pass by expiry.
    let (probe, probed) = FakeProbe::answering(SyncKnowledge::NotCloudManaged);
    let service = Service::new(probe, POOL, 1024, TTLS);

    let requested = paths("/plain", 3);
    service.statuses_within(requested.clone(), WAIT).await;
    assert_eq!(probed_count(&probed), 3);

    service.invalidate_dir(&native_of("/plain"));
    service.statuses_within(requested.clone(), WAIT).await;
    assert_eq!(probed_count(&probed), 6, "the whole directory was re-probed");

    service.invalidate_path(&native_of("/plain/file1.txt"));
    service.statuses_within(requested, WAIT).await;
    assert_eq!(probed_count(&probed), 7, "only the invalidated path was re-probed");
}

fn wedged_on(subject: &str) -> WedgedWorker {
    WedgedWorker {
        thread: "cmdr-sync-status-2".to_string(),
        busy_for: Duration::from_secs(31),
        activity: Some(crate::file_system::framework_pool::Activity {
            call: "NSURL getResourceValue(NSURLUbiquitousItemIsUploadingKey)",
            subject: subject.to_string(),
        }),
    }
}

/// A wedge names the provider it's stuck in, so a hang in the log points at Dropbox or
/// iCloud Drive without decoding the path by hand.
#[cfg(target_os = "macos")] // macOS's CloudStorage layout names the provider
#[test]
fn a_wedge_report_names_the_call_the_path_and_the_provider() {
    let home = Path::new("/Users/test");
    let path = "/Users/test/Library/CloudStorage/Dropbox/Work/report.pdf";
    let report = wedge_report(&wedged_on(path), Some(home));

    assert!(
        report.starts_with("cmdr-sync-status-2 has been inside NSURL getResourceValue"),
        "{report}"
    );
    assert!(report.contains(path), "{report}");
    assert!(report.contains("provider Dropbox"), "{report}");

    let icloud = "/Users/test/Library/Mobile Documents/com~apple~CloudDocs/notes.md";
    assert!(
        wedge_report(&wedged_on(icloud), Some(home)).contains("provider iCloud Drive"),
        "iCloud Drive lives outside CloudStorage and is named too"
    );
}

/// A path no known root covers (a symlink into a domain, a mirror-mode Drive folder)
/// still logs, saying so rather than guessing.
#[test]
fn a_wedge_outside_every_known_root_says_its_provider_is_unknown() {
    let report = wedge_report(&wedged_on("/Users/test/My Drive/a.txt"), Some(Path::new("/Users/test")));
    assert!(report.contains("provider unknown"), "{report}");
}
