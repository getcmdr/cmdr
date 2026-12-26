//! What a delete says of each item it was given (#2528): a stopped one names how many are gone, the
//! number its history has, and one that left before it started isn't among them.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::{ExecutionStatus, SkipReason};

use super::{delete_files_with_progress_inner, delete_volume_files_with_progress_inner};
use crate::OperationIntent;
use crate::event_sinks::{CollectorEventSink, OperationEventSink, SinkDecorator};
use crate::source_binding::{ExpectedSources, SourceFingerprint, retain_bound_sources};
use crate::state::WriteOperationState;
use crate::testing::{TestOperations, app_path_of};
use crate::types::{
    WriteOperationConfig, WriteOperationError, WriteOperationPhase, WriteOperationType, WriteProgressEvent,
    WriteSourceItemDoneEvent,
};

/// Where a person presses Cancel.
#[derive(Clone, Copy, PartialEq)]
enum StopAt {
    /// Once the scan has counted a file.
    Scan,
    /// Once this many picked items are gone.
    ItemsDone(usize),
}

struct Stopping {
    inner: CollectorEventSink,
    state: Arc<WriteOperationState>,
    at: StopAt,
}

impl Stopping {
    fn new(state: &Arc<WriteOperationState>, at: StopAt) -> Self {
        Self {
            inner: CollectorEventSink::new(),
            state: Arc::clone(state),
            at,
        }
    }

    fn stop(&self) {
        self.state.intent().set_for_test(OperationIntent::Stopped);
    }

    /// The one cancel it reported.
    fn said_gone(&self) -> usize {
        let cancelled = self.inner.cancelled.lock_ignore_poison();
        assert_eq!(cancelled.len(), 1, "one cancel");
        cancelled[0].files_processed
    }
}

impl SinkDecorator for Stopping {
    fn inner(&self) -> &dyn OperationEventSink {
        &self.inner
    }
    fn emit_progress(&self, event: WriteProgressEvent) {
        if self.at == StopAt::Scan && event.phase == WriteOperationPhase::Scanning && event.files_done > 0 {
            self.stop();
        }
        self.inner.emit_progress(event);
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        self.inner.emit_source_item_done(event);
        if self.at == StopAt::ItemsDone(self.inner.source_items_done.lock_ignore_poison().len()) {
            self.stop();
        }
    }
}

fn header(state: &WriteOperationState, status: ExecutionStatus) -> (Option<u64>, u64) {
    let header = state.endings.header(status);
    (header.item_count, header.items_done)
}

fn files(dir: &TestDir, names: &[&str]) -> Vec<PathBuf> {
    let write = |name: &&str| {
        let path = dir.join(name);
        std::fs::write(&path, name.as_bytes()).expect("write");
        path
    };
    names.iter().map(write).collect()
}

#[test]
fn a_stopped_local_delete_says_how_many_are_gone_as_its_history_does() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let dir = TestDir::new("delete_endings_stopped");
    let sources = files(&dir, &["a", "b", "c", "d", "e"]);
    let events = Stopping::new(&state, StopAt::ItemsDone(2));

    let ended = delete_files_with_progress_inner(&events, "op", &state, &sources, &WriteOperationConfig::default());

    assert!(matches!(ended, Err(WriteOperationError::Cancelled { .. })));
    assert_eq!(sources.iter().filter(|source| source.exists()).count(), 3);
    assert_eq!(events.said_gone(), 2);
    assert_eq!(header(&state, ExecutionStatus::Canceled), (Some(5), 2));
}

/// ❗ What a scan counted is all still there: the number said used to be the scan's.
#[tokio::test]
async fn a_volume_delete_stopped_at_any_point_says_what_is_gone() {
    for (at, gone) in [(StopAt::Scan, 0), (StopAt::ItemsDone(1), 1)] {
        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        let volume = Arc::new(InMemoryVolume::new("Testnas"));
        for path in [app_path!("/a.txt"), app_path!("/b.txt"), app_path!("/c.txt")] {
            volume.create_file(path, b"x").await.expect("seed");
        }
        let sources = [app_path!("/a.txt"), app_path!("/b.txt"), app_path!("/c.txt")].map(ToOwned::to_owned);
        let events = Stopping::new(&state, at);

        let ended = delete_volume_files_with_progress_inner(
            Arc::clone(&volume) as Arc<dyn Volume>,
            "nas",
            &events,
            "op",
            &state,
            &sources,
            &WriteOperationConfig::default(),
        )
        .await;

        assert!(matches!(ended, Err(WriteOperationError::Cancelled { .. })));
        let mut left = 0;
        for source in &sources {
            left += usize::from(volume.exists(source).await);
        }
        assert_eq!(left, 3 - gone);
        assert_eq!(events.said_gone(), gone);
        assert_eq!(header(&state, ExecutionStatus::Canceled).1, gone as u64);
    }
}

#[test]
fn an_item_that_changed_before_the_delete_started_is_told_and_not_counted_as_deleted() {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let dir = TestDir::new("delete_endings_changed");
    let sources = files(&dir, &["a", "b"]);
    let prints = sources.iter().map(|source| {
        let print = SourceFingerprint::capture_local(source).expect("readable");
        (app_path_of(source), print)
    });
    let expected = ExpectedSources::new(prints);
    std::fs::write(&sources[0], b"another document").expect("change it");
    let events = CollectorEventSink::new();
    let delete = WriteOperationType::Delete;

    let kept =
        retain_bound_sources(&events, "op", delete, &state, Some(&expected), sources.clone()).expect("b is left");
    delete_files_with_progress_inner(&events, "op", &state, &kept, &WriteOperationConfig::default()).expect("deletes");

    assert_eq!([sources[0].exists(), sources[1].exists()], [true, false]);
    let complete = events.complete.lock_ignore_poison();
    assert_eq!((complete[0].files_processed, complete[0].files_skipped), (2, 1));
    assert_eq!(complete[0].skip_reasons[0].reason, SkipReason::Drift);
    assert_eq!(header(&state, ExecutionStatus::Done), (Some(1), 1), "one went");
}

/// A delete that only took empty folders, beside an item that had left: the folders went, so neither the
/// message nor the history says 0.
#[tokio::test]
async fn a_delete_of_empty_folders_beside_an_item_that_left_counts_the_folders() {
    let engine = TestOperations::new();
    let dir = TestDir::new("delete_endings_folders");
    let delete = WriteOperationType::Delete;
    for on_a_volume in [false, true] {
        let state = Arc::new(engine.new_operation_state(Duration::ZERO));
        let events = CollectorEventSink::new();
        state.endings.source_never_started(SkipReason::SourceGone, None);
        if on_a_volume {
            let volume = Arc::new(InMemoryVolume::new("Testnas"));
            volume.create_directory(app_path!("/empty")).await.expect("seed");
            volume.create_directory(app_path!("/empty/inner")).await.expect("seed");
            let sources = [app_path!("/empty").to_owned()];
            let config = WriteOperationConfig::default();
            delete_volume_files_with_progress_inner(volume, "nas", &events, "op", &state, &sources, &config)
                .await
                .expect("deletes");
        } else {
            std::fs::create_dir_all(dir.join("empty/inner")).expect("mkdir");
            let sources = [dir.join("empty")];
            delete_files_with_progress_inner(&events, "op", &state, &sources, &WriteOperationConfig::default())
                .expect("deletes");
            assert!(!sources[0].exists());
        }

        let complete = events.complete.lock_ignore_poison()[0].clone();
        assert_eq!(complete.operation_type, delete);
        assert_eq!((complete.files_processed, complete.files_skipped), (1, 1));
        assert_eq!(complete.folders_removed, 2, "on a volume: {on_a_volume}");
        assert_eq!(
            header(&state, ExecutionStatus::Done),
            (Some(2), 2),
            "on a volume: {on_a_volume}"
        );
    }
}
