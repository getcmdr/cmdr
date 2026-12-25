//! A cancel that lands while the resolver still gathers what its prompt shows
//! (stats and entry kinds, round trips on a phone or a server): the slot isn't
//! armed yet, so the cancel finds no question to take away. The resolver has to
//! notice, or it parks on a question nobody is there to answer. A `#[path]` child
//! of `conflict.rs`.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{EntryKind, InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::types::OperationId;

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;

const PATIENCE: Duration = Duration::from_secs(5);

/// Cancels its operation when asked what kind an entry is. As the SOURCE of a clash
/// whose type the preflight knew, it's asked only once the resolver is past its own
/// cancel check and about to put the question up.
struct CancelsWhenAsked {
    inner: Arc<InMemoryVolume>,
    engine: Arc<TestOperations>,
    operation: OperationId,
}

crate::forward_volume_methods!(impl Volume for CancelsWhenAsked, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        self.engine.cancel_write_operation(&self.operation, false);
        self.inner.entry_kind(path)
    }
});

async fn holding_a_file(name: &str) -> Arc<InMemoryVolume> {
    let volume = InMemoryVolume::new(name);
    volume.create_file(app_path!("/a.txt"), b"same").await.expect("a file");
    Arc::new(volume)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_landing_before_the_question_is_up_ends_the_operation() {
    let engine = Arc::new(TestOperations::new());
    let operation = OperationId::from_wire("op-late-cancel");
    let destination: Arc<dyn Volume> = holding_a_file("dst").await;
    let source: Arc<dyn Volume> = Arc::new(CancelsWhenAsked {
        inner: holding_a_file("src").await,
        engine: Arc::clone(&engine),
        operation: operation.clone(),
    });
    engine.volumes().register("src", Arc::clone(&source));
    engine.volumes().register("dst", Arc::clone(&destination));
    let state = Arc::new(
        engine
            .new_operation_state(Duration::ZERO)
            .with_journal_volumes("src".to_owned(), "dst".to_owned()),
    );
    let _registered = engine.register_state("op-late-cancel", Arc::clone(&state));
    let events = CollectorEventSink::new();
    let config = VolumeCopyConfig::default();
    let latch = std::sync::Mutex::new(ApplyToAll::default());

    let resolved = tokio::time::timeout(
        PATIENCE,
        resolve_volume_conflict(
            &source,
            app_path!("/a.txt"),
            &destination,
            app_path!("/a.txt"),
            &config,
            &events,
            "op-late-cancel",
            &state,
            &latch,
            Some(4),
            Some(4),
            Some(false),
            None,
        ),
    )
    .await
    .expect("the resolver ends with its operation, rather than waiting for an answer nobody gives");

    let stopped = resolved.expect_err("a cancel resolves nothing");
    assert!(
        matches!(stopped.error, VolumeError::Cancelled(_)),
        "{:?}",
        stopped.error
    );
    assert!(
        events.conflicts.lock_ignore_poison().is_empty(),
        "a cancelled operation asks nothing"
    );
    assert!(!state.conflict_slot.is_awaiting(), "and holds no question");
}

/// The local engine's twin: its resolver has no cancel check of its own before the
/// question, so an operation already stopped is the whole case.
#[test]
fn a_local_clash_of_a_stopped_operation_asks_nothing() {
    let dir = cmdr_fs::testing::TestDir::new("late_cancel");
    let (source, destination) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&source, b"same").expect("a file");
    std::fs::write(&destination, b"same").expect("a file");
    let engine = TestOperations::new();
    let operation = engine.register("op-stopped");
    engine.cancel_write_operation(operation.id(), false);

    let (state, events) = (Arc::clone(operation.state()), Arc::new(CollectorEventSink::new()));
    let sink = Arc::clone(&events);
    let (answer, answered) = std::sync::mpsc::channel();
    // On its own thread: without the check it blocks for good.
    let _resolver = std::thread::spawn(move || {
        let resolved = crate::conflict::resolve_conflict(
            &source,
            &destination,
            IncomingItem::Leaf,
            &crate::types::WriteOperationConfig::default(),
            &*sink,
            "op-stopped",
            &state,
            &mut ApplyToAll::default(),
        );
        let _ = answer.send(resolved.map(|_| ()));
    });

    let resolved = answered.recv_timeout(PATIENCE).expect("the resolver ends");
    assert!(
        matches!(resolved, Err(crate::types::WriteOperationError::Cancelled { .. })),
        "{resolved:?}"
    );
    assert!(events.conflicts.lock_ignore_poison().is_empty());
}
