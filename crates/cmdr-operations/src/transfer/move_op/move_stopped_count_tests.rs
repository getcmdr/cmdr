//! What a staged move stopped while it removes its originals says it moved, and what its undo brings
//! home. On `move_journal_tests.rs`' rig.

use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::{OperationId, RollbackState};

use super::journal_tests::MoveLoop;
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::host::SinkDecorator;
use crate::testing::TestOperations;
use crate::types::{WriteOperationError, WriteSourceItemDoneEvent};

/// Presses Cancel once the first original is gone.
struct CancelsAfterTheFirstOriginal<'a> {
    inner: CollectorEventSink,
    engine: &'a TestOperations,
}

impl SinkDecorator for CancelsAfterTheFirstOriginal<'_> {
    fn inner(&self) -> &dyn OperationEventSink {
        &self.inner
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        if event.source_removed {
            let id = OperationId::from_wire(event.operation_id.as_str());
            self.engine.cancel_write_operation(&id, false);
        }
        self.inner.emit_source_item_done(event);
    }
}

/// Stopped while it removes the originals: message and history say what left its old place (#2570),
/// and the undo, which reads the rows, still brings exactly that home.
#[test]
fn a_cross_fs_move_stopped_while_it_removes_the_originals_counts_and_undoes_what_went() {
    let fixture = MoveLoop::new("op-stop-removing");
    let names = ["a.txt", "b.txt", "c.txt"];
    let sources = names.map(|name| fixture.write(&format!("src/{name}"), name.as_bytes()));
    std::fs::create_dir_all(fixture.path("dst")).expect("mk dst");
    let state = fixture.state();
    let _registered = fixture.engine.register_state(&fixture.op_id, Arc::clone(&state));
    let events = CancelsAfterTheFirstOriginal {
        inner: CollectorEventSink::new(),
        engine: &fixture.engine,
    };

    let result = fixture.move_cross_fs_on(&state, &events, &sources, &fixture.path("dst"));

    assert!(
        matches!(result, Err(WriteOperationError::Cancelled { .. })),
        "{result:?}"
    );
    assert_eq!(fixture.names_in("src"), ["b.txt", "c.txt"]);
    assert_eq!(events.inner.cancelled.lock_ignore_poison()[0].files_processed, 1);
    let row = fixture.op_row();
    assert_eq!((row.item_count, row.items_done), (3, 1));
    assert_eq!(row.rollback_state, RollbackState::Rollbackable);

    let undo = tokio::runtime::Runtime::new()
        .expect("a runtime")
        .block_on(fixture.attempt_rollback())
        .expect("it can be undone");

    assert_eq!(undo.skipped, 2, "the two that never left: {undo:?}");
    for name in names {
        assert_eq!(fixture.read(&format!("src/{name}")), name, "home");
    }
    assert_eq!(fixture.names_in("dst"), ["b.txt", "c.txt"], "their copies stay");
}
