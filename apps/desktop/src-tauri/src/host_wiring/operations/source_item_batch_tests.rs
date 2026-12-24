use super::{SourceItemAdded, SourceItemBatch};
use cmdr_operations::{SourceItemOutcome, WriteSourceItemDoneEvent, WriteSourceItemsDoneEvent};

fn done(operation_id: &str, source_path: &str) -> WriteSourceItemDoneEvent {
    WriteSourceItemDoneEvent {
        operation_id: operation_id.to_owned(),
        source_path: source_path.to_owned(),
        source_removed: true,
        outcome: SourceItemOutcome::Done,
        skip_reason: None,
    }
}

fn paths(batch: &WriteSourceItemsDoneEvent) -> Vec<&str> {
    batch.items.iter().map(|item| item.source_path.as_str()).collect()
}

#[test]
fn the_first_item_arms_one_flush_and_the_rest_join_it() {
    let batch = SourceItemBatch::new();
    assert_eq!(
        batch.add(done("op-1", "/a")),
        SourceItemAdded {
            send_now: None,
            arm_flush: true
        }
    );
    assert_eq!(
        batch.add(done("op-1", "/b")),
        SourceItemAdded {
            send_now: None,
            arm_flush: false
        }
    );
    let sent = batch.take().expect("the open batch");
    assert_eq!(sent.operation_id, "op-1");
    assert_eq!(paths(&sent), ["/a", "/b"], "in the order they finished");
    assert!(batch.take().is_none(), "taking empties it");
}

#[test]
fn an_item_after_a_take_opens_a_fresh_batch_and_arms_again() {
    let batch = SourceItemBatch::new();
    let _ = batch.add(done("op-1", "/a"));
    let _ = batch.take();
    assert!(batch.add(done("op-1", "/b")).arm_flush);
}

#[test]
fn a_full_batch_goes_out_at_once_and_the_next_item_starts_another() {
    let batch = SourceItemBatch::new();
    let mut sent = None;
    for i in 0..SourceItemBatch::MAX_ITEMS {
        let added = batch.add(done("op-1", &format!("/{i}")));
        if added.send_now.is_some() {
            sent = added.send_now;
        }
    }
    let sent = sent.expect("the batch that filled");
    assert_eq!(sent.items.len(), SourceItemBatch::MAX_ITEMS);
    assert!(batch.take().is_none(), "nothing left open");
    assert!(batch.add(done("op-1", "/next")).arm_flush);
}

#[test]
fn an_item_of_another_operation_closes_the_open_batch() {
    let batch = SourceItemBatch::new();
    let _ = batch.add(done("op-1", "/a"));
    let added = batch.add(done("op-2", "/b"));
    let closed = added.send_now.expect("op-1's batch");
    assert_eq!(closed.operation_id, "op-1");
    assert_eq!(paths(&closed), ["/a"]);
    assert!(added.arm_flush, "op-2's batch is a new one");
    let open = batch.take().expect("op-2's batch");
    assert_eq!(open.operation_id, "op-2");
    assert_eq!(paths(&open), ["/b"]);
}

#[test]
fn every_field_of_an_item_crosses_unchanged() {
    let batch = SourceItemBatch::new();
    let event = WriteSourceItemDoneEvent {
        operation_id: "op-1".to_owned(),
        source_path: "/kept".to_owned(),
        source_removed: false,
        outcome: SourceItemOutcome::Skipped,
        skip_reason: None,
    };
    let _ = batch.add(event);
    let item = &batch.take().expect("the batch").items[0];
    assert_eq!(item.source_path, "/kept");
    assert!(!item.source_removed);
    assert_eq!(item.outcome, SourceItemOutcome::Skipped);
}
