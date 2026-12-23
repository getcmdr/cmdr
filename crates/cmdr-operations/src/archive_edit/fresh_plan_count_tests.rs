//! What the planning walk says while a folder is still being read, and how a cancel ends it
//! there (#2348): a folder of a few hundred thousand files takes a slow share minutes.

use cmdr_fs::app_path;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::archive_edit::fresh_listing::{PlanProgress, SORTED_IN_PLACE};
use crate::state::StopRequest;
use crate::testing::TestOperations;
use crate::transfer::volume::forward_volume_methods;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{InMemoryVolume, ListingProgress};

/// How long anything here may take on a busy machine.
const WAIT: Duration = Duration::from_secs(20);

/// A slow share: each listing says how far it got, then waits for the gate.
struct SlowListing {
    inner: InMemoryVolume,
    /// What a listing says it read before it waits.
    halfway: ListingProgress,
    open: watch::Sender<bool>,
    /// Whether a listing ran to its end.
    finished: AtomicBool,
    /// Whether the last listing was handed the operation's cancel.
    hears_cancel: AtomicBool,
}

impl SlowListing {
    async fn holding(files: &[&str]) -> Arc<Self> {
        let inner = InMemoryVolume::new("share");
        inner.create_directory(app_path!("/big")).await.expect("a folder");
        for name in files {
            inner
                .create_file(&crate::testing::app_path_buf(name), b"notes")
                .await
                .expect("a file");
        }
        Arc::new(Self {
            inner,
            halfway: ListingProgress {
                files: files.len() - 1,
                ..ListingProgress::default()
            },
            open: watch::Sender::new(false),
            finished: AtomicBool::new(false),
            hears_cancel: AtomicBool::new(false),
        })
    }
}

impl Volume for SlowListing {
    forward_volume_methods!(inner => name, root, exists, is_directory, get_metadata, get_space_info);

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(on_progress) = on_progress {
                on_progress(self.halfway);
            }
            // Deaf to the cancel, like a local listing.
            let _ = self.open.subscribe().wait_for(|open| *open).await;
            let listed = self.inner.list_directory(path, None).await;
            self.finished.store(true, Ordering::SeqCst);
            listed
        })
    }

    fn list_directory_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        self.hears_cancel.store(cancel.is_some(), Ordering::SeqCst);
        self.list_directory(path, on_progress)
    }
}

/// A plan of `/big` under way, what it has shown, and the operation it runs for.
struct Planning {
    state: Arc<WriteOperationState>,
    shown: Arc<Mutex<Vec<usize>>>,
    plan: tokio::task::JoinHandle<Result<FreshPlan, EditError>>,
    _engine: TestOperations,
}

impl Planning {
    fn start(share: &Arc<SlowListing>) -> Self {
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        let shown = Arc::new(Mutex::new(Vec::new()));
        let plan = {
            let (state, shown) = (Arc::clone(&state), Arc::clone(&shown));
            let source = Arc::clone(share) as Arc<dyn Volume>;
            tokio::spawn(async move {
                let on_progress = |tick: PlanProgress<'_>| shown.lock_ignore_poison().push(tick.files);
                plan_sources_with_context(
                    &source,
                    &[crate::testing::app_path_buf("/big")],
                    ConflictResolution::Stop,
                    &state,
                    None,
                    Some(&on_progress),
                )
                .await
            })
        };
        Self {
            state,
            shown,
            plan,
            _engine: engine,
        }
    }

    async fn shows(&self, files: usize) {
        wait_until_async(WAIT, "the count to move inside the folder", || {
            self.shown.lock_ignore_poison().last() == Some(&files)
        })
        .await;
    }
}

const FILES: [&str; 3] = ["/big/a.txt", "/big/b.txt", "/big/c.txt"];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_count_moves_before_a_big_folder_is_read_to_its_end() {
    let share = SlowListing::holding(&FILES).await;
    let planning = Planning::start(&share);
    planning.shows(2).await;
    assert!(!share.finished.load(Ordering::SeqCst), "it's still being read");

    share.open.send_replace(true);
    let plan = planning.plan.await.expect("no panic");
    assert_eq!(plan.unwrap_or_else(|_| panic!("a plan")).entries.len(), 4);
    let shown = planning.shown.lock_ignore_poison();
    assert_eq!(shown.last(), Some(&3));
    assert!(shown.is_sorted(), "it never goes back: {shown:?}");
}

/// The listing is on its own by then: it isn't cut off halfway, which a phone's session wouldn't
/// survive, and nobody waits for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_halfway_through_a_folder_ends_the_walk_and_lets_the_read_finish() {
    let share = SlowListing::holding(&FILES).await;
    let planning = Planning::start(&share);
    planning.shows(2).await;
    assert!(share.hears_cancel.load(Ordering::SeqCst), "a server's listing can stop");

    planning.state.request_stop(StopRequest::KeepPartials).expect("it runs");
    planning.state.backend_cancel.cancel();
    let ended = tokio::time::timeout(WAIT, planning.plan)
        .await
        .expect("it doesn't wait for the folder")
        .expect("no panic");
    assert!(matches!(ended, Err(EditError::Cancelled)));
    assert!(!share.finished.load(Ordering::SeqCst));

    share.open.send_replace(true);
    wait_until_async(WAIT, "the read to finish by itself", || {
        share.finished.load(Ordering::SeqCst)
    })
    .await;
}

/// More files than are sorted in place, so the sort's own route is walked too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_big_folder_is_planned_in_the_same_order_as_a_small_one() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let order = TreeOrder::bytewise();
    let rows: Vec<FileEntry> = (0..=SORTED_IN_PLACE)
        .rev()
        .map(|index| {
            let name = format!("{index:05}.txt");
            FileEntry::from_listed_text(&name, &format!("/big/{name}"), false, false).expect("a row")
        })
        .collect();
    let few = rows[rows.len() - 3..].to_vec();
    let names = |rows: Vec<FileEntry>| rows.iter().map(|row| row.name.wire().into_owned()).collect::<Vec<_>>();
    let sorted = |rows| in_tree_order(&state, app_path!("/big"), rows, &order);
    let (many, few) = (sorted(rows).await, sorted(few).await);
    let (many, few) = (many.unwrap_or_default(), few.unwrap_or_default());
    assert_eq!(names(few), ["00000.txt", "00001.txt", "00002.txt"]);
    let many = names(many);
    assert_eq!(many.len(), SORTED_IN_PLACE + 1);
    assert!(many.is_sorted());
}
