//! The compare commands over the app's test engine: an operation nobody registered is a typed
//! refusal, never a panic or a silent success.

use std::sync::Arc;

use cmdr_operation_log::types::OperationId;
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{CompareRefusal, ConflictId};

use super::{cancel_write_conflict_compare, compare_with, pending_write_conflict_compare};

const UNKNOWN_OPERATION: &str = "test-conflict-ops-unknown-operation";

#[test]
fn comparing_an_unknown_operation_refuses_as_unknown_operation() {
    let sink = Arc::new(CollectorEventSink::new());
    let refusal = compare_with(sink.clone(), &OperationId::from(UNKNOWN_OPERATION), ConflictId(1));
    assert!(matches!(refusal, Err(CompareRefusal::UnknownOperation)), "{refusal:?}");
    assert!(
        sink.compared.lock().expect("unpoisoned").is_empty(),
        "nothing was started, so nothing is reported"
    );
}

#[test]
fn cancelling_an_unknown_operations_compare_says_nothing_was_running() {
    assert!(!cancel_write_conflict_compare(
        UNKNOWN_OPERATION.to_string(),
        ConflictId(1)
    ));
}

#[test]
fn an_unknown_operation_has_no_compare_status() {
    assert!(pending_write_conflict_compare(UNKNOWN_OPERATION.to_string()).is_none());
}
