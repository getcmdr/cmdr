//! What a part's driver says at its end reaches the run's one ending.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::KeptAsideReason;

/// ❗ A person who stops a run hears where their file is and what may be gone, though both were
/// said by the part that ran, whose own cancel report nobody sees.
#[test]
fn a_stopped_parts_originals_and_doubtful_items_are_kept_for_the_run() {
    let engine = TestOperations::new();
    let sink = PartSink::new(
        Arc::new(CollectorEventSink::new()),
        Arc::new(engine.new_operation_state(Duration::ZERO)),
        Arc::new(Mutex::new(Rebase::planned(1, 1))),
    );
    let original = RecoveredOriginal {
        path: "/dest/a.txt".into(),
        kept_at: "/dest/a.txt.cmdr-temp-1".into(),
        reason: KeptAsideReason::InUse,
    };
    let items = MayBeDeletedItems {
        item_count: 1,
        paths: vec!["/dest/b.txt".into()],
    };

    let ending = WriteCancelledEvent {
        operation_id: "part".into(),
        operation_type: WriteOperationType::Copy,
        not_transferred: None,
        files_processed: 0,
        rollback: CancelRollback::none()
            .with_recovered(vec![original.clone()])
            .with_may_be_deleted(Some(items.clone())),
    };
    OperationEventSink::emit_cancelled(&sink, ending);

    assert_eq!(sink.take_recovered(), [original]);
    assert_eq!(sink.take_may_be_deleted(), Some(items));
    assert_eq!(
        (sink.take_recovered(), sink.take_may_be_deleted()),
        (vec![], None),
        "once"
    );
}
