//! A3 over a row the engine left in doubt: the volume left in the middle of its write, so
//! the row stays pending (`cmdr-operation-log`'s `DETAILS.md` § "A metadata write is recorded
//! before it happens") and its item may wear its before or its after. Every other demand on a
//! row holds it as it holds a landed one.

use std::panic::{AssertUnwindSafe, catch_unwind};

use cmdr_fs::metadata::{
    AttributeChange, AttributeModel, AttributeModelAnswer, AttributeState, AttributeValues, AttributesChange,
    BitChange, DosAttributes, UserFlags,
};
use cmdr_fs::volume::EntryKind;
use cmdr_operation_log::types::OperationId;

use super::super::snapshot::{Node, Snapshot};
use super::attributes::{AttributesAct, JournalRow, assert_change};
use super::messages::ATTRIBUTES_JOURNAL;
use super::{Ctx, Outcome, StepAct};
use crate::types::{WriteCompleteEvent, WriteErrorEvent, WriteOperationError, WriteOperationType};

const A: &str = "test_side_a";
const PATH: &str = "/x.txt";

fn wearing(dos: DosAttributes) -> AttributeState {
    AttributeState {
        mode: Some(0o644),
        flags: UserFlags::NONE,
        dos,
        kind: EntryKind::File,
        has_acl: false,
        system_locked: false,
        identity: None,
        owner: None,
    }
}

fn values(dos: DosAttributes) -> AttributeValues {
    wearing(dos).values()
}

fn snapshot(dos: DosAttributes) -> Snapshot {
    let mut snapshot = Snapshot::new();
    snapshot.insert_volume(A);
    snapshot.insert(
        A,
        PATH,
        Node::File {
            bytes: b"a010|x".to_vec(),
            modified: Some(1_600_000_000),
        },
    );
    snapshot.insert_attributes(A, PATH, wearing(dos));
    snapshot
}

/// Read-only on for `/x.txt`, journaled as one row, `in_doubt` or landed.
fn act(row_before: DosAttributes, in_doubt: bool) -> AttributesAct {
    AttributesAct {
        volume: A.to_owned(),
        sources: vec![PATH.to_owned()],
        change: AttributeChange::NONE.with_dos(DosAttributes::READ_ONLY, BitChange::On),
        inside: None,
        model: AttributeModelAnswer::Available(AttributeModel {
            mode: false,
            flags: UserFlags::NONE,
            dos: DosAttributes::READ_ONLY,
        }),
        links: Vec::new(),
        journal: vec![JournalRow {
            path: PATH.to_owned(),
            change: AttributesChange {
                before: values(row_before),
                after: values(DosAttributes::READ_ONLY),
            },
            in_doubt,
        }],
        writes: vec![PATH.to_owned()],
    }
}

fn disconnected() -> WriteErrorEvent {
    WriteErrorEvent {
        operation_id: "op".to_owned(),
        operation_type: WriteOperationType::Attributes,
        error: WriteOperationError::DeviceDisconnected {
            path: PATH.to_owned(),
            side: None,
        },
        progress_at_stop: None,
        may_be_deleted: None,
        not_transferred: None,
    }
}

fn judge(after: DosAttributes, act: AttributesAct, outcome: Outcome<'_>) {
    let before = snapshot(DosAttributes::NONE);
    let after = snapshot(after);
    let step = StepAct::ChangeAttributes(act.clone());
    let ctx = Ctx {
        act: &step,
        outcome,
        before: &before,
    };
    assert_change(&before, &after, &act, &ctx);
}

fn trips(judge: impl FnOnce()) {
    let panic = catch_unwind(AssertUnwindSafe(judge)).expect_err("A3 should have fired");
    let text = panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
        .unwrap_or_default();
    assert!(text.starts_with(ATTRIBUTES_JOURNAL), "expected A3, got: {text}");
}

// Regression anchor: the nightly `write_sequences` run of 2026-12-27 (getcmdr/cmdr#2609), a
// Change attributes whose volume left in the middle of its first write.
#[test]
fn a_row_in_doubt_passes_whether_its_write_landed_or_not() {
    let failed = disconnected();
    judge(
        DosAttributes::NONE,
        act(DosAttributes::NONE, true),
        Outcome::Failed(&failed),
    );
    judge(
        DosAttributes::READ_ONLY,
        act(DosAttributes::NONE, true),
        Outcome::Failed(&failed),
    );
}

#[test]
fn a_landed_row_still_has_to_match_the_volume() {
    let failed = disconnected();
    trips(|| {
        judge(
            DosAttributes::NONE,
            act(DosAttributes::NONE, false),
            Outcome::Failed(&failed),
        )
    });
}

#[test]
fn a_row_in_doubt_still_has_to_say_what_the_item_wore() {
    let failed = disconnected();
    trips(|| {
        judge(
            DosAttributes::READ_ONLY,
            act(DosAttributes::HIDDEN, true),
            Outcome::Failed(&failed),
        );
    });
}

/// Every write but the last one was answered, so its row can't be in doubt.
#[test]
fn only_the_last_write_can_be_in_doubt() {
    let failed = disconnected();
    let mut earlier = act(DosAttributes::NONE, true);
    earlier.writes.push("/y.txt".to_owned());
    trips(|| judge(DosAttributes::READ_ONLY, earlier, Outcome::Failed(&failed)));
}

#[test]
fn a_completed_change_leaves_no_row_in_doubt() {
    let complete = WriteCompleteEvent::counted(&OperationId::from_wire("op"), WriteOperationType::Attributes, 1, 0, 0);
    trips(|| {
        judge(
            DosAttributes::READ_ONLY,
            act(DosAttributes::NONE, true),
            Outcome::Complete(&complete),
        );
    });
}
