//! A server that goes silent before it has said what a path is (getcmdr/cmdr#2347): the
//! question which volume serves the path is watched like the read after it.
//!
//! On tokio's paused clock, with every task on the test's own runtime, so time passes only
//! where everything waits, however slow the machine is.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::unique_test_id;
use cmdr_fs::volume::{BackendKind, InMemoryVolume, ListingProgress, RoutedKind, Volume, VolumeError};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::Listings;
use crate::stall::{HungReads, MAX_READS_ON_A_HUNG_VOLUME, StallPolicy, StallWatch};
use crate::stalled_on::StalledOn;
use crate::testing::{FakeMountTable, StreamingListingState, TestEngine, TestListingGuard, request, unique_listing_id};

/// What a share the system mounts gives the question before the app's registry calls it
/// undecided (`ROUTING_DISK_DEADLINE`).
const MOUNTED_SHARE_DEADLINE: Duration = Duration::from_secs(2);

/// How a server that went silent leaves the question, until it's back.
#[derive(Clone, Copy)]
enum Silent {
    /// Unanswered, as over a direct connection.
    Unanswered,
    /// Given up on after [`MOUNTED_SHARE_DEADLINE`], as on a share the system mounts.
    UndecidedAfterTheDeadline,
    /// The same, and the mount's own reads block as well, as the kernel's do.
    TheWholeMount,
}

/// The drive the container is on, whose root lists. A file is at the container's path, so
/// it's no folder there, which the drive says once it answers at all.
struct Drive {
    backend: BackendKind,
    /// Set when its reads block until the server is back.
    back: Option<watch::Receiver<bool>>,
}

impl Volume for Drive {
    fn name(&self) -> &str {
        "Testnas"
    }

    fn root(&self) -> &AppPath {
        app_path!("/")
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn backend_kind(&self) -> BackendKind {
        self.backend
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(back) = &self.back {
                until_back(back.clone()).await;
            }
            if path == app_path!("/") {
                return Ok(Vec::new());
            }
            Err(VolumeError::NotADirectory(path.wire().into_owned()))
        })
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotFound(path.wire().into_owned())) })
    }

    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { true })
    }

    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(false) })
    }
}

/// Resolves once the server is back, and never when the test ends first.
async fn until_back(mut back: watch::Receiver<bool>) {
    if back.wait_for(|back| *back).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// A server with a container it's silent about until the test says it's back, and a healthy one.
struct Rig {
    engine: TestEngine,
    volume_id: String,
    server: watch::Sender<bool>,
    questions: Arc<Questions>,
    reads: Arc<HungReads>,
    started: Instant,
}

// DEFAULT-OK: nobody asked anything yet.
#[derive(Default)]
struct Questions {
    asked: AtomicUsize,
    under_way: AtomicUsize,
}

struct UnderWay(Arc<Questions>);

impl Drop for UnderWay {
    fn drop(&mut self) {
        self.0.under_way.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Rig {
    async fn new(kind: RoutedKind, silent: Silent) -> Self {
        Self::on(BackendKind::Local, kind, silent).await
    }

    async fn on(backend: BackendKind, kind: RoutedKind, silent: Silent) -> Self {
        let mounts = FakeMountTable::default().mount("/", "smbfs", "//test_user_1@testnas.local/share");
        let engine = TestEngine::builder()
            .mounts(Arc::new(mounts))
            .runtime(Handle::current())
            .build();
        let inside = InMemoryVolume::new("Inside");
        inside.create_directory(app_path!("/box")).await.expect("seed the root");
        inside
            .create_file(app_path!("/box/a.txt"), b"a")
            .await
            .expect("seed a row");
        inside
            .create_directory(app_path!("/healthy"))
            .await
            .expect("seed the other root");

        let (server, back) = watch::channel(false);
        let drive = Drive {
            backend,
            back: matches!(silent, Silent::TheWholeMount).then(|| back.clone()),
        };
        let volume_id = unique_test_id("route-question");
        engine.volumes.register(&volume_id, Arc::new(drive) as Arc<dyn Volume>);
        let inside: Arc<dyn Volume> = Arc::new(inside);
        engine
            .volumes
            .route(&volume_id, app_path!("/box"), Arc::clone(&inside), kind);
        engine.volumes.route(&volume_id, app_path!("/healthy"), inside, kind);

        let questions = Arc::new(Questions::default());
        let counted = Arc::clone(&questions);
        engine.volumes.check_routes_with(Arc::new(move |path| {
            if !path.starts_with(app_path!("/box")) {
                return Box::pin(async { None });
            }
            counted.asked.fetch_add(1, Ordering::SeqCst);
            counted.under_way.fetch_add(1, Ordering::SeqCst);
            let under_way = UnderWay(Arc::clone(&counted));
            let answers = until_back(back.clone());
            Box::pin(async move {
                let _under_way = under_way;
                match silent {
                    Silent::Unanswered => {
                        answers.await;
                        None
                    }
                    Silent::UndecidedAfterTheDeadline | Silent::TheWholeMount => {
                        tokio::time::timeout(MOUNTED_SHARE_DEADLINE, answers)
                            .await
                            .is_err()
                            .then_some(kind)
                    }
                }
            })
        }));
        Self {
            engine,
            volume_id,
            server,
            questions,
            reads: Arc::new(HungReads::new()),
            started: Instant::now(),
        }
    }

    /// Opens the container, as a pane does, under the production policy.
    fn open(
        &self,
    ) -> (
        TestListingGuard,
        Arc<StreamingListingState>,
        JoinHandle<Result<(), VolumeError>>,
    ) {
        self.open_at("/box")
    }

    /// Opens any other path the same way.
    fn open_at(
        &self,
        path: &'static str,
    ) -> (
        TestListingGuard,
        Arc<StreamingListingState>,
        JoinHandle<Result<(), VolumeError>>,
    ) {
        let guard = TestListingGuard::adopt(&self.engine, unique_listing_id("route-question-listing"));
        let state = Arc::new(StreamingListingState::with_stall_watch(StallWatch {
            policy: StallPolicy::PRODUCTION,
            reads: Arc::clone(&self.reads),
        }));
        let (engine, watched) = (Listings::clone(&self.engine), Arc::clone(&state));
        let (id, volume_id) = (guard.id().clone(), self.volume_id.clone());
        let task = tokio::spawn(async move { engine.read_with(&watched, &request(&id, &volume_id, path)).await });
        (guard, state, task)
    }

    fn stalled(&self) -> Vec<StalledOn> {
        self.engine
            .events
            .stalled
            .lock_ignore_poison()
            .iter()
            .map(|(_, on)| *on)
            .collect()
    }

    /// Lets the clock run until a listing says it's stalled, and answers how long it took.
    async fn until_stalled(&self) -> Duration {
        while self.stalled().is_empty() {
            assert!(
                self.started.elapsed() < Duration::from_secs(60),
                "no stall was ever reported"
            );
            let_pass(Duration::from_millis(50)).await;
        }
        self.started.elapsed()
    }

    fn rows(&self) -> Vec<usize> {
        self.engine
            .events
            .complete
            .lock_ignore_poison()
            .iter()
            .map(|(_, rows)| *rows)
            .collect()
    }
}

/// Lets the paused clock run on by `time`, which takes no real time at all.
async fn let_pass(time: Duration) {
    // allowed-test-sleep: the paused clock jumps here once everything else waits, however busy the machine is.
    tokio::time::sleep(time).await;
}

/// How late a report may read on a clock looked at every 50 ms.
const LOOK: Duration = Duration::from_millis(100);

/// The regression: the pane stayed on "Opening folder…" for as long as the server was
/// silent. Now it says so when a folder's would, and opens by itself.
#[tokio::test(start_paused = true)]
async fn a_server_silent_about_a_container_stalls_like_a_folder_and_then_opens() {
    for kind in [RoutedKind::Archive, RoutedKind::Restic] {
        // A direct connection names itself. A local drive's word comes off the mount table, by the
        // path's native spelling, and `/box` has none on Windows.
        let rig = Rig::on(BackendKind::Smb, kind, Silent::Unanswered).await;
        let (_guard, _state, task) = rig.open();

        let took = rig.until_stalled().await;
        let due = StallPolicy::PRODUCTION.stall_after;
        assert!(took >= due && took <= due + LOOK, "{kind:?}: said so after {took:?}");
        assert_eq!(rig.stalled(), [StalledOn::Server], "{kind:?}");

        // However long it takes: one question, and one report.
        let_pass(Duration::from_secs(600)).await;
        assert_eq!(
            (rig.questions.asked.load(Ordering::SeqCst), rig.stalled().len()),
            (1, 1)
        );

        rig.server.send_replace(true);
        task.await.unwrap().expect("the container opens");
        assert_eq!(rig.rows(), [1], "{kind:?}");
    }
}

/// On a share the system mounts, the question gives up after two seconds. The rest of the
/// eight are the read's, and an answer the drive gives about a path it can't know isn't the
/// end of it.
#[tokio::test(start_paused = true)]
async fn an_undecided_container_is_asked_about_again_once_the_drive_answers() {
    for kind in [RoutedKind::Archive, RoutedKind::Restic] {
        let rig = Rig::new(kind, Silent::UndecidedAfterTheDeadline).await;
        let (_guard, _state, task) = rig.open();

        // The drive itself answers here, that it has no such folder, while the server stays
        // silent about the container for one question more.
        let_pass(MOUNTED_SHARE_DEADLINE + Duration::from_millis(500)).await;
        assert_eq!(rig.questions.asked.load(Ordering::SeqCst), 2);
        assert!(!task.is_finished(), "the drive's refusal isn't the answer");
        rig.server.send_replace(true);

        task.await.unwrap().expect("the container opens");
        assert_eq!(rig.rows(), [1], "{kind:?}");
        assert!(rig.stalled().is_empty(), "it never took eight seconds");
    }
}

/// A share the system mounts that went silent altogether: the two seconds the question gave up
/// after count toward the eight, and once the server is back the container opens by itself.
#[tokio::test(start_paused = true)]
async fn a_mounted_share_that_comes_back_opens_the_container() {
    for kind in [RoutedKind::Archive, RoutedKind::Restic] {
        let rig = Rig::new(kind, Silent::TheWholeMount).await;
        let (_guard, _state, task) = rig.open();

        let took = rig.until_stalled().await;
        let due = StallPolicy::PRODUCTION.stall_after;
        assert!(took >= due && took <= due + LOOK, "{kind:?}: said so after {took:?}");

        let_pass(Duration::from_secs(60)).await;
        assert!(
            !task.is_finished(),
            "{kind:?}: it waits for as long as the server is out"
        );
        rig.server.send_replace(true);

        task.await.unwrap().expect("the container opens");
        assert_eq!(rig.rows(), [1], "{kind:?}");
        assert_eq!(rig.stalled().len(), 1);
    }
}

/// A drive that answers while the route stays undecided gets its say in the end: the pane
/// shows the refusal rather than asking for good.
#[tokio::test(start_paused = true)]
async fn a_route_that_stays_undecided_ends_on_the_drives_answer() {
    let rig = Rig::new(RoutedKind::Archive, Silent::UndecidedAfterTheDeadline).await;
    let (_guard, _state, task) = rig.open();

    let refused = task.await.unwrap().expect_err("the drive has no such folder");
    assert!(matches!(refused, VolumeError::NotADirectory(_)), "{refused:?}");
    assert_eq!(rig.questions.asked.load(Ordering::SeqCst), 4);
    assert_eq!(rig.questions.under_way.load(Ordering::SeqCst), 0);
}

/// Esc and Go back land at once. The question goes on by itself, since dropping one midway
/// wedges a phone, and ends with the server's answer.
#[tokio::test(start_paused = true)]
async fn a_cancel_during_the_question_lands_at_once_and_the_question_ends_by_itself() {
    let rig = Rig::new(RoutedKind::Archive, Silent::Unanswered).await;
    let (_guard, state, task) = rig.open();
    rig.until_stalled().await;

    let pressed = Instant::now();
    state.cancel.cancel();
    task.await.unwrap().expect("a cancel is no failure");

    assert_eq!(pressed.elapsed(), Duration::ZERO);
    assert_eq!(rig.engine.events.cancelled.lock_ignore_poison().len(), 1);
    assert_eq!(
        rig.questions.under_way.load(Ordering::SeqCst),
        1,
        "left to finish by itself"
    );

    rig.server.send_replace(true);
    let_pass(LOOK).await;
    assert_eq!(rig.questions.under_way.load(Ordering::SeqCst), 0);
    assert!(rig.rows().is_empty(), "nobody waits for its answer");
}

/// Going back and trying again, over and over, on a server that never answers: only so many
/// questions run at once, and none of them for good. Another folder still opens after.
#[tokio::test(start_paused = true)]
async fn trying_again_piles_up_no_questions_and_leaves_none_running() {
    let rig = Rig::new(RoutedKind::Archive, Silent::Unanswered).await;
    for _ in 0..MAX_READS_ON_A_HUNG_VOLUME * 3 {
        let (_guard, state, task) = rig.open();
        let_pass(StallPolicy::PRODUCTION.stall_after + LOOK).await;
        state.cancel.cancel();
        task.await.unwrap().expect("a cancel is no failure");
        assert!(rig.questions.under_way.load(Ordering::SeqCst) <= MAX_READS_ON_A_HUNG_VOLUME);
    }

    // Longer than any abandoned question may run, and the server still hasn't said a word.
    let_pass(Duration::from_secs(600)).await;
    assert_eq!(rig.questions.under_way.load(Ordering::SeqCst), 0);
}

/// A phone's question is never dropped, however long ago its listing gave up: a transaction
/// abandoned midway wedges the phone. It ends with the phone's answer.
#[tokio::test(start_paused = true)]
async fn an_abandoned_question_to_a_phone_runs_until_the_phone_answers() {
    for backend in [BackendKind::Mtp, BackendKind::Adb] {
        let rig = Rig::on(backend, RoutedKind::Archive, Silent::Unanswered).await;
        let (_guard, state, task) = rig.open();
        rig.until_stalled().await;
        state.cancel.cancel();
        task.await.unwrap().expect("a cancel is no failure");

        let_pass(Duration::from_secs(600)).await;
        assert_eq!(
            rig.questions.under_way.load(Ordering::SeqCst),
            1,
            "{backend:?}: dropped"
        );

        rig.server.send_replace(true);
        let_pass(LOOK).await;
        assert_eq!(rig.questions.under_way.load(Ordering::SeqCst), 0, "{backend:?}");
    }
}

/// Four hanging questions about one container say nothing about the rest of the server: the way
/// back out of it opens at once, and so does another container.
#[tokio::test(start_paused = true)]
async fn questions_hanging_on_one_container_hold_up_no_other_path() {
    let rig = Rig::new(RoutedKind::Archive, Silent::Unanswered).await;
    let hanging: Vec<_> = (0..MAX_READS_ON_A_HUNG_VOLUME).map(|_| rig.open()).collect();
    let_pass(StallPolicy::PRODUCTION.stall_after + LOOK).await;
    assert_eq!(
        rig.questions.under_way.load(Ordering::SeqCst),
        MAX_READS_ON_A_HUNG_VOLUME,
        "test setup: as many as may hang"
    );

    for path in ["/", "/healthy"] {
        let (_guard, _state, task) = rig.open_at(path);
        let opened = tokio::time::timeout(LOOK, task).await;
        opened
            .unwrap_or_else(|_| panic!("{path} waited"))
            .unwrap()
            .expect("it opens");
    }
    drop(hanging);
}

/// A path that routes nowhere is asked about without a task, so an ordinary folder opens as
/// it did.
#[tokio::test(start_paused = true)]
async fn an_answer_at_hand_takes_no_time() {
    let rig = Rig::new(RoutedKind::Archive, Silent::Unanswered).await;
    rig.server.send_replace(true);
    let (_guard, _state, task) = rig.open();
    task.await.unwrap().expect("it opens");
    assert_eq!(rig.started.elapsed(), Duration::ZERO);
    assert!(rig.stalled().is_empty());
}
