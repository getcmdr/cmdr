//! Skip identical's check in the volume resolver: which sizes it trusts.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::volume::{InMemoryVolume, Volume};

use super::IdenticalClash;
use crate::testing::TestOperations;

/// The preview scan saw the source empty, and a stat now says it holds bytes:
/// the stale hint must not make the pair "two empty files", which skips the
/// copy unread and leaves the destination without the source's new bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_empty_size_hint_never_skips_a_source_that_grew() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let src: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("src"));
    let dst: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dst"));
    src.create_file(app_path!("/a.txt"), b"written after the scan")
        .await
        .expect("a test file");
    dst.create_file(app_path!("/a.txt"), b"").await.expect("a test file");

    let clash = IdenticalClash {
        source: (&src, app_path!("/a.txt"), Some(0)),
        destination: (&dst, app_path!("/a.txt"), Some(0)),
        file_on_file: true,
    };
    let identical = clash.is_identical(&state, "op-stale-hint").await;

    assert_eq!(identical, Some(false), "the source holds bytes the destination lacks");
    assert_eq!(state.skipped_identical(), 0);
}

// ---------------------------------------------------------------------------
// A prompt queued behind the one that latched "Skip all identical"
// ---------------------------------------------------------------------------

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{EntryKind, VolumeError};

use crate::event_sinks::{CollectorEventSink, OperationEventSink, SinkDecorator};
use crate::state::{ConflictResolutionResponse, WriteOperationState};
use crate::types::{ConflictResolution, VolumeCopyConfig};

/// A destination whose `held` path answers "what's there?" only once the
/// operation is parked on a person, so the clash at `held` reaches the dispatch
/// mutex while another clash's prompt is up, and queues behind it. Only its
/// first ask waits.
struct HeldDest {
    inner: Arc<InMemoryVolume>,
    held: AppPathBuf,
    state: Arc<WriteOperationState>,
    /// Set once `held` was answered while the other prompt was up.
    queued: Arc<AtomicBool>,
}

crate::forward_volume_methods!(impl Volume for HeldDest, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if path == &*self.held && !self.queued.load(Ordering::SeqCst) {
                let state = Arc::clone(&self.state);
                cmdr_fs::testing::wait_until_async(Duration::from_secs(5), "the other clash's prompt", move || {
                    state.conflict_slot.is_awaiting()
                })
                .await;
                self.queued.store(true, Ordering::SeqCst);
            }
            self.inner.entry_kind(path).await
        })
    }
});

/// Answers each prompt with `response`, but only once the held clash has
/// queued behind it (plus a beat for it to reach the mutex).
struct AnswerOnceQueued {
    inner: CollectorEventSink,
    state: Arc<WriteOperationState>,
    queued: Arc<AtomicBool>,
    response: ConflictResolutionResponse,
}

impl SinkDecorator for AnswerOnceQueued {
    fn inner(&self) -> &dyn OperationEventSink {
        &self.inner
    }
    fn emit_conflict(&self, event: crate::ArmedConflict) {
        let clash = event.conflict_id;
        self.inner.emit_conflict(event);
        let (state, queued, response) = (Arc::clone(&self.state), Arc::clone(&self.queued), self.response.clone());
        std::thread::spawn(move || {
            cmdr_fs::testing::wait_until(Duration::from_secs(5), "the held clash to queue", || {
                queued.load(Ordering::SeqCst)
            });
            // allowed-test-sleep: the queued clash's wait on the dispatch mutex can't be observed; this is its head start
            std::thread::sleep(Duration::from_millis(200));
            let _ = state.conflict_slot.answer(clash, response);
        });
    }
}

/// "Skip all identical" answered on one clash reaches a clash already queued
/// behind that prompt: it was checked before the latch existed, so it checks
/// again once its turn comes, instead of asking about two identical files.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn skip_all_identical_reaches_a_prompt_already_queued_behind_it() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let src = Arc::new(InMemoryVolume::new("src"));
    let dst = Arc::new(InMemoryVolume::new("dst"));
    for folder in ["/in", "/in/a", "/in/b"] {
        src.create_directory(&AppPathBuf::from_text(folder).expect("a test path"))
            .await
            .expect("a folder");
    }
    for folder in ["/out", "/out/a", "/out/b"] {
        dst.create_directory(&AppPathBuf::from_text(folder).expect("a test path"))
            .await
            .expect("a folder");
    }
    src.create_file(app_path!("/in/a/diff.txt"), b"new bytes")
        .await
        .expect("a file");
    dst.create_file(app_path!("/out/a/diff.txt"), b"old bytes")
        .await
        .expect("a file");
    src.create_file(app_path!("/in/b/same.txt"), b"same bytes")
        .await
        .expect("a file");
    dst.create_file(app_path!("/out/b/same.txt"), b"same bytes")
        .await
        .expect("a file");
    // A third source takes the batch to the concurrent driver, so the two folders merge at once.
    src.create_file(app_path!("/in/c.txt"), b"fresh").await.expect("a file");

    let queued = Arc::new(AtomicBool::new(false));
    let dest: Arc<dyn Volume> = Arc::new(HeldDest {
        inner: Arc::clone(&dst),
        held: AppPathBuf::from_text("/out/b/same.txt").expect("a test path"),
        state: Arc::clone(&state),
        queued: Arc::clone(&queued),
    });
    let events = Arc::new(AnswerOnceQueued {
        inner: CollectorEventSink::new(),
        state: Arc::clone(&state),
        queued,
        response: ConflictResolutionResponse {
            resolution: ConflictResolution::Overwrite,
            apply_to_all: false,
            skip_identical_from_now: true,
        },
    });
    let config = VolumeCopyConfig {
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    };

    crate::copy_volumes_with_progress(
        events.clone(),
        "op-queued",
        &state,
        Arc::clone(&src) as Arc<dyn Volume>,
        &["/in/a", "/in/b", "/in/c.txt"].map(|source| AppPathBuf::from_text(source).expect("a test path")),
        dest,
        app_path!("/out"),
        &config,
    )
    .await
    .expect("the copy completes");

    let prompts = events.inner.conflicts.lock_ignore_poison().clone();
    assert_eq!(prompts.len(), 1, "only the different file asks: {prompts:?}");
    assert!(prompts[0].destination_path.ends_with("diff.txt"));
    assert_eq!(state.skipped_identical(), 1);
}
