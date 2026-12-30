//! The transfer queue: its snapshot, the live tree view, and every control the
//! queue window has (`commands/file_system/operations.rs` in the app).

use cmdr_operation_log::types::OperationId;
use cmdr_operations::{
    PauseOutcome, QueueMoveDirection, QueueMoveOutcome, RetryOutcome, StartNowOutcome, TransferTreeViewError,
    TransferTreeViewRequest,
};
use serde::Deserialize;
use serde_json::Value;

use super::super::DemoOperations;
use super::{OperationIdArgs, OperationIdsArgs};
use crate::invoke::{answer, ok, parse};

pub(super) const NAMES: &[&str] = &[
    "list_operations",
    "latest_operation_progress",
    "get_transfer_tree_view",
    "release_transfer_tree",
    "cancel_operation",
    "cancel_operations",
    "pause_operation",
    "resume_operation",
    "pause_all",
    "resume_all",
    "move_queued_operation",
    "place_queued_operation",
    "start_queued_operation_now",
    "dismiss_failed_operation",
    "retry_failed_operation",
    "get_kept_operation",
    "dismiss_all_failed_operations",
];

impl DemoOperations {
    pub(super) async fn queue(&self, command: &str, args: Value) -> Result<Value, Value> {
        let e = &self.engine;
        match command {
            "list_operations" => ok(e.list_operations()),
            "latest_operation_progress" => ok(e.latest_operation_progress()),
            "get_transfer_tree_view" => {
                let a: TreeViewArgs = parse(command, args)?;
                let view: Result<_, TransferTreeViewError> = e
                    .transfer_trees()
                    .view(&OperationId::from_wire(a.operation_id), &a.request);
                answer(view)
            }
            "release_transfer_tree" => {
                let a: OperationIdArgs = parse(command, args)?;
                e.transfer_trees().release(&OperationId::from_wire(a.operation_id));
                Ok(Value::Null)
            }
            "cancel_operation" => {
                let a: OperationIdArgs = parse(command, args)?;
                e.cancel_operation(&OperationId::from_wire(a.operation_id));
                Ok(Value::Null)
            }
            "cancel_operations" => {
                let a: OperationIdsArgs = parse(command, args)?;
                for id in a.operation_ids {
                    e.cancel_operation(&OperationId::from_wire(id));
                }
                Ok(Value::Null)
            }
            "pause_operation" | "resume_operation" => {
                let a: OperationIdArgs = parse(command, args)?;
                let id = OperationId::from_wire(a.operation_id);
                let outcome: PauseOutcome = if command == "pause_operation" {
                    e.pause_operation(&id)
                } else {
                    e.resume_operation(&id)
                };
                ok(outcome)
            }
            "pause_all" => ok(e.pause_all()),
            "resume_all" => ok(e.resume_all()),
            "move_queued_operation" => {
                let a: QueueMoveArgs = parse(command, args)?;
                let outcome: QueueMoveOutcome =
                    e.move_queued_operation(&OperationId::from_wire(a.operation_id), a.direction);
                ok(outcome)
            }
            "place_queued_operation" => {
                let a: QueuePlaceArgs = parse(command, args)?;
                let outcome: QueueMoveOutcome =
                    e.place_queued_operation(&OperationId::from_wire(a.operation_id), a.position);
                ok(outcome)
            }
            "start_queued_operation_now" => {
                let a: StartNowArgs = parse(command, args)?;
                let outcome: StartNowOutcome =
                    e.start_queued_operation_now(&OperationId::from_wire(a.operation_id), a.confirmed);
                ok(outcome)
            }
            "dismiss_failed_operation" => {
                let a: OperationIdArgs = parse(command, args)?;
                e.dismiss_failed_operation(&OperationId::from_wire(a.operation_id));
                Ok(Value::Null)
            }
            "retry_failed_operation" => {
                let a: OperationIdArgs = parse(command, args)?;
                let outcome: Result<RetryOutcome, _> =
                    e.retry_failed_operation(&OperationId::from_wire(a.operation_id)).await;
                answer(outcome)
            }
            "get_kept_operation" => {
                let a: OperationIdArgs = parse(command, args)?;
                let mut rows = e.list_operations().into_iter();
                ok(rows.find(|row| row.operation_id == a.operation_id && !row.status.is_live()))
            }
            "dismiss_all_failed_operations" => {
                e.dismiss_all_failed_operations();
                Ok(Value::Null)
            }
            other => Err(Value::String(format!("the demo doesn't answer `{other}`"))),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TreeViewArgs {
    operation_id: String,
    request: TransferTreeViewRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueMoveArgs {
    operation_id: String,
    direction: QueueMoveDirection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueuePlaceArgs {
    operation_id: String,
    position: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartNowArgs {
    operation_id: String,
    confirmed: bool,
}
