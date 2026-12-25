//! A tag rename cut off by a crash in a chunk of writes, and what else can happen inside a chunk: a
//! cancel, a file retagged by someone else, a share that leaves. On the in-memory volume, so every
//! OS runs them. The same mechanism's fuller cells: `attributes/crash_tests.rs`.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::TagRef;
use cmdr_fs::finder_tags::{FINDER_TAGS_XATTR, TagRename, encode};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError, XattrReadMode};
use cmdr_operation_log::store::{open_read_connection, read_operation_items};
use cmdr_operation_log::types::{Initiator, ItemOutcome, OperationId};

use super::{TagRenameConfig, TagRenameReach};
use crate::UndoReport;
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperationLog, TestOperations};

const WAIT: Duration = Duration::from_secs(10);

/// What the `at`-th tag write meets.
#[derive(Clone)]
enum Meets {
    /// It waits until the test lets it go.
    Hold(Arc<tokio::sync::Notify>),
    /// It lands, and the share leaves before it answers.
    LandsUnanswered,
}

/// An in-memory volume whose `at`-th tag write meets something.
struct Share {
    inner: Arc<InMemoryVolume>,
    writes: AtomicUsize,
    meets: Mutex<Option<(usize, Meets)>>,
}

crate::forward_volume_methods!(impl Volume for Share, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn write_xattr<'a>(
        &'a self,
        path: &'a AppPath,
        name: &'a str,
        value: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let nth = self.writes.fetch_add(1, Ordering::AcqRel) + 1;
            let meets = self.meets.lock_ignore_poison().clone();
            match meets.filter(|(at, _)| *at == nth) {
                Some((_, Meets::Hold(released))) => released.notified().await,
                Some((_, Meets::LandsUnanswered)) => {
                    self.inner.write_xattr(path, name, value).await?;
                    return Err(VolumeError::DeviceDisconnected("the share left".into()));
                }
                None => {}
            }
            self.inner.write_xattr(path, name, value).await
        })
    }
});

fn app(path: &str) -> AppPathBuf {
    AppPath::from_normalized(path).expect("a canonical path").to_owned()
}

fn tagged(names: &[&str]) -> Vec<u8> {
    let tags: Vec<TagRef> = names
        .iter()
        .map(|name| TagRef {
            name: (*name).to_string(),
            color: 0,
        })
        .collect();
    encode(&tags).expect("encodes")
}

struct Rig {
    engine: TestOperations,
    log: TestOperationLog,
    share: Arc<Share>,
}

impl Rig {
    /// Files `/a`, `/b`, `/c`, and `/d`, each tagged "Old", over a volume whose `at`-th write meets
    /// `meets`.
    async fn new(at: usize, meets: Meets) -> Self {
        let share = Arc::new(Share {
            inner: Arc::new(InMemoryVolume::new("V")),
            writes: AtomicUsize::new(0),
            meets: Mutex::new(Some((at, meets))),
        });
        for path in FILES {
            share.inner.create_file(&app(path), b"x").await.expect("a file");
            share.tag(path, &["Old"]).await;
        }
        Self::over(TestOperationLog::opened("tag-rename-crash"), share)
    }

    fn over(log: TestOperationLog, share: Arc<Share>) -> Self {
        let engine = TestOperations::journaling_into(&log);
        engine.volumes().register("v", Arc::clone(&share) as Arc<dyn Volume>);
        Self { engine, log, share }
    }

    fn relaunched_after_a_crash(&self) -> Self {
        Self::over(self.log.after_a_crash("tag-rename-relaunched"), Arc::clone(&self.share))
    }

    async fn start(&self) -> (OperationId, Arc<CollectorEventSink>) {
        let events = Arc::new(CollectorEventSink::new());
        let config = TagRenameConfig {
            rename: TagRename::new("Old", "New", None).expect("two names"),
            reach: TagRenameReach::Folder(app("/")),
            progress_interval_ms: 0,
        };
        let started = self
            .engine
            .start_tag_rename(Arc::clone(&events) as _, "v".into(), config, Initiator::User)
            .await
            .expect("starts");
        (OperationId::from_wire(&started.operation_id), events)
    }

    async fn undo(&self, id: &OperationId) -> UndoReport {
        self.log.writer().flush_blocking().expect("the journal flushes");
        self.engine
            .undo_operations(
                std::slice::from_ref(id),
                Initiator::User,
                Arc::new(CollectorEventSink::new()) as _,
            )
            .await
    }

    fn rows(&self, id: &OperationId) -> Vec<(String, ItemOutcome)> {
        self.log.writer().flush_blocking().expect("the journal flushes");
        let conn = open_read_connection(self.log.db()).expect("read conn");
        let rows = read_operation_items(&conn, id.as_str(), 10).expect("rows");
        rows.into_iter().map(|row| (row.source_name, row.outcome)).collect()
    }
}

impl Share {
    async fn tag(&self, path: &str, names: &[&str]) {
        self.inner
            .write_xattr(&app(path), FINDER_TAGS_XATTR, &tagged(names))
            .await
            .expect("tagged");
    }

    /// Each file's raw tags value.
    async fn tags(&self) -> Vec<Vec<u8>> {
        let answers = self
            .inner
            .read_xattr_many(&FILES.map(app), FINDER_TAGS_XATTR, XattrReadMode::Verified)
            .await;
        answers
            .into_iter()
            .map(|answer| answer.expect("readable").expect("tagged"))
            .collect()
    }

    async fn stands_at_write(&self, nth: usize) {
        wait_until_async(WAIT, "the held write", || self.writes.load(Ordering::Acquire) == nth).await;
    }
}

const FILES: [&str; 4] = ["/a", "/b", "/c", "/d"];

async fn settled(events: &CollectorEventSink) {
    wait_until_async(WAIT, "the rename to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_between_two_files_undoes_the_ones_renamed() {
    let rig = Rig::new(3, Meets::Hold(Arc::default())).await;
    let (id, _events) = rig.start().await;
    rig.share.stands_at_write(3).await;
    let [old, new] = [tagged(&["Old"]), tagged(&["New"])];
    assert_eq!(rig.share.tags().await, [&new, &new, &old, &old].map(Clone::clone));

    let next = rig.relaunched_after_a_crash();
    assert_eq!(
        next.rows(&id),
        ["a", "b", "c", "d"].map(|name| (name.to_string(), ItemOutcome::Pending))
    );
    next.share.tag("/b", &["Mine"]).await;
    let undo = next.undo(&id).await;

    assert_eq!((undo.restored, undo.skipped), (1, 1), "{undo:?}");
    assert_eq!(
        next.share.tags().await,
        [old.clone(), tagged(&["Mine"]), old.clone(), old]
    );
}

/// A file retagged after its write was recorded keeps what the other app gave it, and the row says
/// what the write really replaced. The cancel after it leaves no row for the files never reached.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retag_and_a_cancel_inside_a_chunk_leave_only_true_rows() {
    let released = Arc::new(tokio::sync::Notify::new());
    let rig = Rig::new(1, Meets::Hold(Arc::clone(&released))).await;
    let (id, events) = rig.start().await;
    rig.share.stands_at_write(1).await;
    rig.share.tag("/b", &["Old", "Mine"]).await;
    let second = Arc::new(tokio::sync::Notify::new());
    *rig.share.meets.lock_ignore_poison() = Some((2, Meets::Hold(Arc::clone(&second))));
    released.notify_one();
    rig.share.stands_at_write(2).await;
    rig.engine.cancel_operation(&id);
    second.notify_one();
    settled(&events).await;

    let [old, new] = [tagged(&["Old"]), tagged(&["New"])];
    assert_eq!(
        rig.share.tags().await,
        [new, tagged(&["New", "Mine"]), old.clone(), old.clone()]
    );
    assert_eq!(
        rig.rows(&id),
        ["a", "b"].map(|name| (name.to_string(), ItemOutcome::Done))
    );
    let undo = rig.undo(&id).await;
    assert_eq!((undo.restored, undo.skipped), (2, 0), "{undo:?}");
    assert_eq!(
        rig.share.tags().await,
        [old.clone(), tagged(&["Old", "Mine"]), old.clone(), old]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_whose_answer_never_came_is_left_for_the_undo() {
    let rig = Rig::new(2, Meets::LandsUnanswered).await;
    let (id, events) = rig.start().await;
    settled(&events).await;

    assert_eq!(
        rig.rows(&id),
        [("a".into(), ItemOutcome::Done), ("b".into(), ItemOutcome::Pending)]
    );
    let undo = rig.undo(&id).await;

    assert_eq!((undo.restored, undo.skipped), (2, 0), "{undo:?}");
    assert_eq!(rig.share.tags().await, [(); 4].map(|()| tagged(&["Old"])));
}
