//! Tests for Quick Look's resolve (`platform/macos/mod.rs`): the stall rule on a copy-out
//! and the slot it frees, driven with a short stall limit instead of the real 45 s.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::app_path::AppPath;

use super::{PULLS, resolve_within};
use crate::file_system::volume::{
    InMemoryVolume, ListingProgress, StreamLength, Volume, VolumeError, VolumeReadStream,
};
use crate::quick_look::QuickLookOutcome;

const STALL: Duration = Duration::from_millis(250);

/// A phone whose files list and stat at once but whose first chunk only arrives once the
/// test opens `gate`: a pull stuck inside one USB transaction.
struct StuckPhone {
    inner: InMemoryVolume,
    gate: Arc<tokio::sync::Semaphore>,
    waiting: Arc<AtomicUsize>,
}

struct GatedStream {
    inner: Box<dyn VolumeReadStream>,
    gate: Arc<tokio::sync::Semaphore>,
    waiting: Arc<AtomicUsize>,
}

impl VolumeReadStream for GatedStream {
    fn next_chunk(&mut self) -> Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            self.waiting.fetch_add(1, Ordering::SeqCst);
            // Held for good: once the gate opens, every chunk passes.
            self.gate.acquire().await.expect("the gate stays open").forget();
            self.gate.add_permits(1);
            self.inner.next_chunk().await
        })
    }

    fn total_size(&self) -> StreamLength {
        self.inner.total_size()
    }

    fn bytes_read(&self) -> u64 {
        self.inner.bytes_read()
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        self.inner.modified_at()
    }

    fn metadata(&self, wanted: cmdr_fs::metadata::MetadataClasses) -> cmdr_fs::metadata::CarriedMetadata {
        self.inner.metadata(wanted)
    }
}

impl Volume for StuckPhone {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn root(&self) -> &AppPath {
        self.inner.root()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<cmdr_fs::entry::FileEntry>, VolumeError>> + Send + 'a>> {
        self.inner.list_directory(path, on_progress)
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::entry::FileEntry, VolumeError>> + Send + 'a>> {
        self.inner.get_metadata(path)
    }

    fn paths_are_os_visible(&self) -> bool {
        false
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let inner = self.inner.open_read_stream(path).await?;
            Ok(Box::new(GatedStream {
                inner,
                gate: Arc::clone(&self.gate),
                waiting: Arc::clone(&self.waiting),
            }) as Box<dyn VolumeReadStream>)
        })
    }
}

/// An in-memory phone under `id` holding `names`, each a few bytes: stuck behind a closed
/// gate when `gate` is given, else answering at once. Returns each file's path.
async fn a_phone(
    id: &str,
    names: &[&str],
    gate: Option<(Arc<tokio::sync::Semaphore>, Arc<AtomicUsize>)>,
) -> Vec<String> {
    use crate::file_system::volume::manager::get_volume_manager;

    let root = format!("mtp://{id}/1");
    let inner = InMemoryVolume::new("Phone").with_root(&root);
    let mut paths = Vec::new();
    for name in names {
        let path = format!("{root}/{name}");
        inner
            .create_file(
                AppPath::from_normalized(&path).expect("a canonical phone path"),
                b"hello",
            )
            .await
            .expect("seed the file");
        paths.push(path);
    }
    let volume: Arc<dyn Volume> = match gate {
        Some((gate, waiting)) => Arc::new(StuckPhone { inner, gate, waiting }),
        None => Arc::new(inner),
    };
    get_volume_manager().register(&cmdr_fs::testing::test_volume_id(id), volume);
    paths
}

/// Two copy-outs stuck inside a chunk give up after the stall limit, answering
/// `NotPreviewable`, and give their slots back: a third request previews at once rather
/// than queueing behind them forever. Once the phone answers, the stuck pulls stop at
/// their chunk boundary and leave no temp. Pre-fix a stuck pull held its slot for good,
/// and two of them stopped Quick Look until a restart.
#[tokio::test]
async fn copy_outs_stuck_on_a_phone_give_up_and_free_their_slots() {
    let extract = crate::test_support::TestDir::new("quick_look_stall");
    crate::file_viewer::init_materialize_dir(extract.to_path_buf());
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let waiting = Arc::new(AtomicUsize::new(0));
    let stuck = a_phone(
        "ql-stuck-phone",
        &["a.txt", "b.txt"],
        Some((Arc::clone(&gate), Arc::clone(&waiting))),
    )
    .await;
    let ready = a_phone("ql-ready-phone", &["c.txt"], None).await;

    let mut stalled = Vec::new();
    for (i, path) in stuck.iter().enumerate() {
        let ticket = PULLS.begin();
        stalled.push(tokio::spawn(resolve_within(
            path.clone(),
            "ql-stuck-phone".to_string(),
            ticket,
            STALL,
        )));
        crate::test_support::wait_until_async(Duration::from_secs(5), "the pull to reach its first chunk", || {
            waiting.load(Ordering::SeqCst) > i
        })
        .await;
    }
    for request in stalled {
        let answer = request.await.expect("the request task");
        assert!(
            matches!(answer, Ok(Err(QuickLookOutcome::NotPreviewable))),
            "a stuck copy-out previews nothing, got {:?}",
            answer.map(|r| r.map(|_| ()))
        );
    }

    let answer = tokio::time::timeout(
        Duration::from_secs(5),
        resolve_within(ready[0].clone(), "ql-ready-phone".to_string(), PULLS.begin(), STALL),
    )
    .await
    .expect("the stuck pulls gave their slots back");
    let resolved = answer
        .expect("the task ran")
        .expect("a file on a phone that answers previews");
    assert_eq!(std::fs::read(&resolved.shown).expect("the copy is on disk"), b"hello");
    drop(resolved);
    // The ready phone's copy is kept for going back; only the stuck pulls' temps are at issue.
    crate::file_viewer::copy_cache::forget_all();

    gate.add_permits(1);
    crate::test_support::wait_until_async(Duration::from_secs(5), "the stuck pulls to remove their temps", || {
        cmdr_fs::dir_read::read_dir(&extract).is_ok_and(|entries| entries.count() == 0)
    })
    .await;
}
