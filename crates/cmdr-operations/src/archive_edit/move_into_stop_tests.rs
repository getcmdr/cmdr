//! A Cancel or a Pause once a move INTO a zip has written the zip and started removing the
//! originals (#2277). The zip holds everything by then, so a Cancel stops there: no original goes
//! after it, the zip stays whole, and the one `write-cancelled` counts what's still in place.
//!
//! Each cell runs over a local source and a remote one, and picks its moment by what the source
//! was just asked (`WatchedSource`), ❌ never by the clock.

use crate::types::{OriginalsStillInPlace, StoppedMoveFiles};
use cmdr_fs::testing::test_volume_id;
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::test_support::park_holds_at;
use super::test_support::*;
use crate::transfer::volume::watched_source::{Moment, WatchedSource};
use cmdr_fs::app_path;
use cmdr_fs::volume::InMemoryVolume;
use cmdr_local::LocalVolume;
use cmdr_operation_log::store::{open_read_connection, read_operation};
use cmdr_operation_log::types::{ExecutionStatus, NotRollbackableReason, OperationId, RollbackState};

const WAIT: Duration = Duration::from_secs(20);

/// Two loose files and a folder with two subfolders: enough for every place a stop can land.
const FILES: [(&str, &[u8]); 6] = [
    ("a.txt", b"alpha"),
    ("b.txt", b"bravo"),
    ("d/one.txt", b"one"),
    ("d/sub1/two.txt", b"two"),
    ("d/sub2/three.txt", b"three"),
    ("d/sub2/four.txt", b"four"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Local,
    Remote,
    /// A remote one that removes a thousand files per request.
    ObjectStore,
}

const EVERY_SOURCE: [Source; 3] = [Source::Local, Source::Remote, Source::ObjectStore];

/// One move into `a.zip`, from start to its terminal event.
struct Move {
    engine: TestOperations,
    log: TestOperationLog,
    tmp: tempfile::TempDir,
    source: Arc<WatchedSource>,
    /// Holds the move at its first scan tick until the test knows its id, so no moment comes
    /// before there's an operation to stop.
    gate: Arc<PhaseGateSink>,
    op_id: Mutex<Option<OperationId>>,
}

impl Move {
    async fn of(kind: Source) -> Arc<Self> {
        let log = TestOperationLog::opened("move-into-stop");
        let engine = TestOperations::journaling_into(&log);
        let tmp = tempfile::tempdir().expect("tempdir");
        write_multi_zip(&tmp.path().join("a.zip"), &[("already.txt", b"there before")]);
        let inner: Arc<dyn Volume> = match kind {
            Source::Local => {
                let root = tmp.path().join("src");
                for (name, bytes) in FILES {
                    let path = root.join(name);
                    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
                    std::fs::write(path, bytes).expect("seed");
                }
                Arc::new(LocalVolume::local_folder(
                    "src",
                    root,
                    crate::host::testing::pane_order_host(),
                ))
            }
            Source::Remote | Source::ObjectStore => register_remote_source(&engine, &FILES).await.1,
        };
        let source = WatchedSource::batching(inner, (kind == Source::ObjectStore).then_some(1_000));
        Arc::new(Self {
            engine,
            log,
            tmp,
            source,
            gate: PhaseGateSink::new(WriteOperationPhase::Scanning),
            op_id: Mutex::default(),
        })
    }

    fn events(&self) -> &CollectorEventSink {
        &self.gate.inner
    }

    fn archive(&self) -> PathBuf {
        self.tmp.path().join("a.zip")
    }

    /// Whether the zip holds what the move adds: its rewrite is committed.
    fn zip_is_written(&self) -> bool {
        read_entry(&self.archive(), "d/sub2/four.txt").is_some()
    }

    /// Does `act` once, at the first moment past the commit that `at` names.
    fn when(self: &Arc<Self>, at: impl Fn(Moment) -> bool + Send + Sync + 'static, act: fn(&Self)) {
        let this = Arc::downgrade(self);
        let done = AtomicBool::new(false);
        self.source.watch(move |moment| {
            let Some(this) = this.upgrade() else { return };
            if !done.load(Ordering::SeqCst) && at(moment) && this.zip_is_written() {
                done.store(true, Ordering::SeqCst);
                act(&this);
            }
        });
    }

    fn id(&self) -> OperationId {
        self.op_id.lock_ignore_poison().clone().expect("the move started")
    }

    fn cancel(&self) {
        self.engine.cancel_write_operation(&self.id(), false);
    }

    fn pause(&self) {
        assert!(self.engine.pause_write_operation(&self.id()), "it pauses");
    }

    async fn start(self: &Arc<Self>) {
        self.start_with(["a.txt", "b.txt", "d"]).await;
    }

    /// [`Self::start`], with the originals picked in this order.
    async fn start_with(self: &Arc<Self>, picked: [&str; 3]) {
        let sources = picked
            .iter()
            .map(|name| crate::testing::start_native_of(&crate::testing::under_root(&*self.source, name)))
            .collect();
        let started = self
            .engine
            .route_archive_copy_into(
                Arc::clone(&self.gate) as Arc<dyn OperationEventSink>,
                Arc::clone(&self.source) as Arc<dyn Volume>,
                sources,
                self.archive(),
                test_volume_id(&unique_lane_id()),
                ConflictResolution::Overwrite,
                0,
                true,
                None,
                None,
            )
            .await
            .expect("start the move into the zip");
        *self.op_id.lock_ignore_poison() = Some(OperationId::from_wire(started.operation_id));
        self.gate.release();
    }

    async fn settle(&self) {
        wait_until_async(WAIT, "the move to settle", || {
            !self.events().settled.lock_ignore_poison().is_empty()
        })
        .await;
    }

    /// Which of [`FILES`] the source still holds.
    async fn still_there(&self) -> Vec<&'static str> {
        let mut there = Vec::new();
        for (name, _) in FILES {
            if self
                .source
                .exists(&crate::testing::under_root(&*self.source, name))
                .await
            {
                there.push(name);
            }
        }
        there
    }

    fn assert_the_zip_is_whole(&self, what: &str) {
        for (name, bytes) in FILES.into_iter().chain([("already.txt", b"there before".as_slice())]) {
            assert_eq!(
                read_entry(&self.archive(), name).as_deref(),
                Some(bytes),
                "{what}: the zip keeps {name}"
            );
        }
    }

    /// It ended as ONE cancel that says how many originals are still in place, and the history
    /// says cancelled.
    async fn assert_cancelled_with(&self, still_in_place: u32, what: &str) {
        let files_left = self.still_there().await.len();
        let cancelled = self.events().cancelled.lock_ignore_poison();
        assert_eq!(cancelled.len(), 1, "{what}: one `write-cancelled`");
        assert_eq!(
            cancelled[0].rollback.originals_still_in_place,
            Some(OriginalsStillInPlace {
                count: still_in_place,
                files: Some(StoppedMoveFiles {
                    moved: (FILES.len() - files_left) as u32,
                    left: files_left as u32,
                }),
            }),
            "{what}: the count is of what's still in place"
        );
        assert_eq!(
            cancelled[0].files_processed,
            FILES.len() - files_left,
            "{what}: what left"
        );
        assert!(
            self.events().complete.lock_ignore_poison().is_empty(),
            "{what}: ❌ never done as well"
        );
        assert!(
            self.events().errors.lock_ignore_poison().is_empty(),
            "{what}: nothing went wrong"
        );
        let conn = open_read_connection(self.log.db()).expect("read conn");
        let row = read_operation(&conn, &OperationId::from_wire(self.id().as_str()))
            .expect("read")
            .expect("the move is in the history");
        assert_eq!(row.execution_status, ExecutionStatus::Canceled, "{what}");
        assert_eq!(row.items_done, (FILES.len() - files_left) as u64, "{what}");
        // A zip edit has no undo, stopped or not, and the history never offers one.
        assert_eq!(row.rollback_state, RollbackState::NotRollbackable, "{what}");
        assert_eq!(
            row.not_rollbackable_reason,
            Some(NotRollbackableReason::ZipEditUnsupported),
            "{what}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_before_the_first_original_keeps_them_all() {
    for kind in EVERY_SOURCE {
        let run = Move::of(kind).await;
        run.when(|moment| moment == Moment::Looks, Move::cancel);
        run.start().await;
        run.settle().await;

        assert_eq!(run.source.removed(), Vec::<String>::new(), "{kind:?}: nothing goes");
        assert_eq!(run.still_there().await.len(), FILES.len(), "{kind:?}");
        run.assert_the_zip_is_whole(&format!("{kind:?}"));
        run.assert_cancelled_with(3, &format!("{kind:?}")).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_between_two_originals_keeps_the_rest() {
    for kind in EVERY_SOURCE {
        let run = Move::of(kind).await;
        run.when(|moment| moment == Moment::Removed { nth: 1 }, Move::cancel);
        run.start().await;
        run.settle().await;

        assert_eq!(
            run.source.removed().len(),
            1,
            "{kind:?}: the first went, and nothing after it"
        );
        assert_eq!(
            run.still_there().await,
            [
                "b.txt",
                "d/one.txt",
                "d/sub1/two.txt",
                "d/sub2/three.txt",
                "d/sub2/four.txt"
            ],
            "{kind:?}"
        );
        run.assert_the_zip_is_whole(&format!("{kind:?}"));
        run.assert_cancelled_with(2, &format!("{kind:?}")).await;
    }
}

/// Removals three, four, and so on are inside `d`: a cancel after any of them stops right there.
/// The folder still counts, since part of it is still in place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_deep_inside_a_folder_stops_right_there() {
    for kind in EVERY_SOURCE {
        for nth in 3.. {
            let run = Move::of(kind).await;
            run.when(move |moment| moment == Moment::Removed { nth }, Move::cancel);
            run.start().await;
            run.settle().await;

            let what = format!("{kind:?}, after removal {nth}");
            assert_eq!(
                run.source.files_removed_after(nth),
                Vec::<String>::new(),
                "{what}: no file goes after the cancel"
            );
            run.assert_the_zip_is_whole(&what);
            if !run.source.exists(&crate::testing::under_root(&*run.source, "d")).await {
                // The last original went before the cancel: the move is done, and says so.
                assert_eq!(run.events().complete.lock_ignore_poison().len(), 1, "{what}");
                assert!(run.events().cancelled.lock_ignore_poison().is_empty(), "{what}");
                assert_eq!(run.still_there().await, Vec::<&str>::new(), "{what}");
                assert!(nth >= 5, "{what}: the folder took several removals");
                break;
            }
            run.assert_cancelled_with(1, &what).await;
        }
    }
}

/// Removing the originals is a stage of its own, over their files: the rewrite left the bar
/// full, and this is still ahead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_the_originals_is_a_stage_of_its_own() {
    for kind in EVERY_SOURCE {
        let run = Move::of(kind).await;
        run.start().await;
        run.settle().await;

        let progress = run.events().progress.lock_ignore_poison();
        let told: Vec<_> = progress
            .iter()
            .skip_while(|event| event.phase != WriteOperationPhase::Deleting)
            .map(|event| {
                assert_eq!(event.phase, WriteOperationPhase::Deleting, "{kind:?}: the last stage");
                assert_eq!(event.operation_type, WriteOperationType::ArchiveEdit, "{kind:?}");
                (event.files_done, event.files_total)
            })
            .collect();
        assert_eq!(
            told.first(),
            Some(&(0, 6)),
            "{kind:?}: it opens at zero, counting files"
        );
        assert_eq!(told.last(), Some(&(6, 6)), "{kind:?}: and ends full");
    }
}

/// An original that changed stays, and the stop counts it beside the ones it never reached.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_count_includes_an_original_that_had_to_stay() {
    let run = Move::of(Source::Remote).await;
    let this = Arc::downgrade(&run);
    let step = Mutex::new(0);
    run.source.watch(move |moment| {
        use futures_util::FutureExt;
        let Some(run) = this.upgrade() else { return };
        if !run.zip_is_written() {
            return;
        }
        let mut step = step.lock_ignore_poison();
        if *step == 0 {
            // Before `a.txt` is looked at again, someone saves over it.
            *step = 1;
            let memory = run.source.unwatched::<InMemoryVolume>();
            memory
                .delete(app_path!("/a.txt"))
                .now_or_never()
                .expect("ready")
                .expect("delete");
            memory
                .create_file(app_path!("/a.txt"), b"alpha, saved again")
                .now_or_never()
                .expect("ready")
                .expect("save");
        } else if matches!(moment, Moment::Removed { .. }) {
            run.cancel();
        }
    });
    run.start().await;
    run.settle().await;

    assert_eq!(run.source.removed(), ["/b.txt"]);
    run.assert_cancelled_with(2, "`a.txt` stayed, and `d` was never reached")
        .await;
}

/// So does one that stays because the zip has no place for what it wears (#2311).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_count_includes_an_original_the_zip_doesnt_hold_all_of() {
    let run = Move::of(Source::Remote).await;
    let memory = run.source.unwatched::<InMemoryVolume>();
    let mut hidden = memory
        .read_attributes(app_path!("/a.txt"))
        .await
        .expect("read the attributes");
    hidden.dos = cmdr_fs::metadata::DosAttributes::HIDDEN;
    memory
        .write_attributes(app_path!("/a.txt"), &hidden)
        .await
        .expect("hide it");
    run.when(|moment| moment == Moment::Removed { nth: 1 }, Move::cancel);
    run.start().await;
    run.settle().await;

    assert_eq!(run.source.removed(), ["/b.txt"]);
    run.assert_the_zip_is_whole("one is hidden");
    run.assert_cancelled_with(2, "`a.txt` stayed, and `d` was never reached")
        .await;
}

/// A folder that stays for what it wears itself lost every file, so it takes nothing off the files that moved.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_the_zip_doesnt_hold_all_of_is_no_file_that_stayed() {
    let run = Move::of(Source::Remote).await;
    let memory = run.source.unwatched::<InMemoryVolume>();
    let mut hidden = memory
        .read_attributes(app_path!("/d/sub1"))
        .await
        .expect("read the attributes");
    hidden.dos = cmdr_fs::metadata::DosAttributes::HIDDEN;
    memory
        .write_attributes(app_path!("/d/sub1"), &hidden)
        .await
        .expect("hide it");
    // `d` is gone through first, and the stop comes with `b.txt` still ahead.
    let this = Arc::downgrade(&run);
    run.source.watch(move |moment| {
        let Some(run) = this.upgrade() else { return };
        if matches!(moment, Moment::Removed { .. }) && run.source.removed().iter().any(|gone| gone == "/a.txt") {
            run.cancel();
        }
    });
    run.start_with(["d", "a.txt", "b.txt"]).await;
    run.settle().await;

    assert_eq!(run.still_there().await, ["b.txt"]);
    run.assert_cancelled_with(2, "the hidden folder stayed, and `b.txt` was never reached")
        .await;
}

/// Asking a server what an original wears takes a request of its own, right before the one that
/// removes it. A Cancel that comes in between still keeps it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_the_source_is_asked_about_attributes_removes_nothing_after_it() {
    for kind in [Source::Remote, Source::ObjectStore] {
        for nth in 1.. {
            let run = Move::of(kind).await;
            let (asks, removed) = (Arc::new(Mutex::new(0)), Arc::new(Mutex::new(None)));
            let (this, told) = (Arc::downgrade(&run), Arc::clone(&removed));
            run.source.watch(move |moment| {
                let Some(run) = this.upgrade() else { return };
                if moment != Moment::AsksAttributes || !run.zip_is_written() {
                    return;
                }
                let mut asks = asks.lock_ignore_poison();
                *asks += 1;
                if *asks == nth {
                    *told.lock_ignore_poison() = Some(run.source.requests());
                    run.cancel();
                }
            });
            run.start().await;
            run.settle().await;

            let what = format!("{kind:?}, at ask {nth}");
            let Some(removed) = *removed.lock_ignore_poison() else {
                assert!(nth > 3, "{what}: the picked files, and at least two folders");
                break;
            };
            assert_eq!(
                run.source.files_removed_after(removed),
                Vec::<String>::new(),
                "{what}: no file goes after the cancel"
            );
            run.assert_the_zip_is_whole(&what);
        }
    }
}

/// A Pause holds the removal where it is, inside a folder too, and a Resume finishes it. What
/// changed while it was held is looked at again, ❌ never removed on what it was before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_holds_the_removal_and_rechecks_after_it() {
    for kind in EVERY_SOURCE {
        let run = Move::of(kind).await;
        // The third removal is the first one inside `d`.
        run.when(|moment| moment == Moment::Removed { nth: 3 }, Move::pause);
        run.start().await;

        wait_until_async(WAIT, "the third removal", || run.source.requests() >= 3).await;
        park_holds_at(|| run.source.requests() as u64, "a paused removal goes nowhere").await;
        assert_eq!(run.source.files_removed_after(3), Vec::<String>::new(), "{kind:?}");
        let newcomer = crate::testing::under_root(&*run.source, "d/new.txt");
        run.source
            .create_file(&newcomer, b"made while it was paused")
            .await
            .expect("a new file");

        assert!(run.engine.resume_write_operation(&run.id()), "it resumes");
        run.settle().await;

        assert!(run.source.exists(&newcomer).await, "{kind:?}: the newcomer stays");
        assert_eq!(
            run.still_there().await,
            Vec::<&str>::new(),
            "{kind:?}: the originals go"
        );
        assert_eq!(run.events().complete.lock_ignore_poison().len(), 1, "{kind:?}");
        run.assert_the_zip_is_whole(&format!("{kind:?}"));
    }
}
