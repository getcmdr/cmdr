//! `operations_rollback`: open the rollback question for a person to answer.
//!
//! It opens `RollbackConfirmDialog` and answers that a person decides
//! (`tools/actions/DETAILS.md` § `operations_rollback`). The journal reads
//! (`operations_list`, `operations_get`) live in `cmdr-agent-tools` (`jobs/log.rs`); this one
//! moves there with the rollback tool (#1993 M10b), and reads the journal through the same door
//! (`tools/hosted/log_reads.rs`).

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

use super::dialog_confirm::ROLLBACK_CONFIRMATION;
use super::file_ops::open_dialog;
use super::{ToolError, ToolResult};
use crate::operations_host::AppOperationVolumes;
use crate::tools::policy::ToolCtx;
use cmdr_operation_log::query;
use cmdr_operation_log::rollback::{RollbackRefusal, VolumeLookup, check_rollbackable};
use cmdr_operation_log::store::{OperationLogStoreError, OperationRow};
use cmdr_operation_log::types::{OpKind, RollbackState};
use cmdr_operations::{LifecycleStatus, OperationSnapshot};

/// Open the rollback question for an operation, for a person to answer.
///
/// Whether it CAN roll back is checked here, so a refusal raises no dialog. What it says and
/// whether it's the right moment are the frontend's: `mcp-rollback-dialog` carries the facts
/// its wording is picked from, and its answer says the question is up, or what's in the way
/// (`#lib/file-operations/tool-rollback.svelte.ts`). The answer is typed
/// `{ awaitingPerson, dialog }`: nothing has been reversed.
///
/// Confirming runs the path a person's press runs, and `dialog_confirm` is the only way past
/// them (`dialog_confirm.rs`).
pub async fn execute_operations_rollback<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    let op_id = required_operation_id(params)?;
    let engine = crate::operations_host::operations()
        .map_err(|_| ToolError::internal("the app isn't wired up to report operation progress yet"))?;

    let snapshot = engine.list_operations();
    let live = snapshot
        .iter()
        .find(|op| op.operation_id == op_id && op.status != LifecycleStatus::Failed);
    let question = if let Some(op) = live {
        live_question(op)?
    } else {
        let id = op_id.clone();
        let row = with_read_connection(app, None, move |conn| query::get_operation(conn, &id, 0, 0))
            .await?
            .map(|detail| detail.operation);
        logged_question(row, &AppOperationVolumes)?
    };
    open_rollback_question(app, ctx, &op_id, question).await
}

/// Asks the frontend to raise the question, and waits until it's on screen.
async fn open_rollback_question<R: Runtime>(
    app: &AppHandle<R>,
    ctx: &ToolCtx,
    op_id: &str,
    question: RollbackQuestion,
) -> ToolResult {
    let mut payload = serde_json::to_value(&question).map_err(|e| ToolError::internal(e.to_string()))?;
    payload["operationId"] = op_id.into();
    open_dialog(
        app,
        "roll back",
        "mcp-rollback-dialog",
        ctx.stamp(payload),
        ROLLBACK_CONFIRMATION,
    )
    .await
}

// ── Pure decision cores (unit-tested) ─────────────────────────────────────────

/// The facts the frontend words a rollback question from. They're facts rather than a chosen
/// variant so the words stay in `reversal-wording.ts`, the one place that picks them.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "target", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum RollbackQuestion {
    /// Still running: confirming takes the existing cancel-with-rollback path.
    Live,
    /// Over: confirming dispatches the rollback engine.
    Logged {
        kind: OpKind,
        /// It's already partly rolled back, so a yes picks that up.
        rest: bool,
    },
}

/// What to ask about a running operation. Its strategy decides here, and whether now's the moment
/// is the frontend's call, on the phase.
fn live_question(op: &OperationSnapshot) -> Result<RollbackQuestion, ToolError> {
    if op.can_reverse() {
        Ok(RollbackQuestion::Live)
    } else {
        Err(live_refusal(op))
    }
}

/// What to ask about a finished operation, through the gate its dispatch will run.
fn logged_question(row: Option<OperationRow>, volumes: &dyn VolumeLookup) -> Result<RollbackQuestion, ToolError> {
    let row = row.ok_or_else(|| refusal_error(&RollbackRefusal::UnknownOperation))?;
    check_rollbackable(volumes, &row).map_err(|refusal| refusal_error(&refusal))?;
    Ok(RollbackQuestion::Logged {
        kind: row.kind,
        rest: row.rollback_state == RollbackState::PartiallyRolledBack,
    })
}

/// A running operation whose strategy can't reverse. `data.refusal` is what a caller branches on.
fn live_refusal(op: &OperationSnapshot) -> ToolError {
    ToolError::invalid_params(format!(
        "Operation {} can't roll back while it runs ({:?}), so no dialog opened. queue cancel stops it and keeps what it wrote.",
        op.operation_id, op.rollback_support
    ))
    .with_data(json!({ "refusal": "cantReverse", "detail": op.rollback_support }))
}

/// The journal's typed refusal as a tool error: `data.refusal` is its `kind`, `data.detail` what
/// it carries (the stored reason, the missing volume). ❌ Never only in the sentence.
fn refusal_error(refusal: &RollbackRefusal) -> ToolError {
    let message = match refusal {
        RollbackRefusal::UnknownOperation => "No operation has that id, so no dialog opened.".to_string(),
        RollbackRefusal::AlreadyRollingBack => "It's already rolling back, so no dialog opened.".to_string(),
        RollbackRefusal::AlreadyRolledBack => "It's already rolled back, so no dialog opened.".to_string(),
        RollbackRefusal::IsARollback => {
            "It's a rollback of another operation, and a rollback can't be rolled back, so no dialog opened."
                .to_string()
        }
        RollbackRefusal::NotRollbackable(reason) => {
            format!("This operation can't be rolled back ({reason:?}), so no dialog opened.")
        }
        RollbackRefusal::VolumeUnavailable { volume_id } => {
            format!("A volume it touched isn't connected ({volume_id}), so no dialog opened.")
        }
        // A tool's rollback always takes the whole operation, so this only words the
        // variant for completeness.
        RollbackRefusal::Selection(reason) => {
            format!("The item selection can't run ({reason:?}), so no dialog opened.")
        }
    };
    let wire = serde_json::to_value(refusal).unwrap_or(Value::Null);
    let mut data = json!({ "refusal": wire.get("kind").cloned().unwrap_or(Value::Null) });
    if let Some(detail) = wire.get("detail") {
        data["detail"] = detail.clone();
    }
    ToolError::invalid_params(message).with_data(data)
}

/// The required `operationId` param.
fn required_operation_id(params: &Value) -> Result<String, ToolError> {
    params
        .get("operationId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .ok_or_else(|| ToolError::invalid_params("Missing 'operationId' parameter"))
}

/// Run `read` on a short-lived read-only journal connection, off the MCP task. A missing journal
/// yields `empty`, so the question degrades to "no history" rather than erroring.
async fn with_read_connection<R, T, F>(app: &AppHandle<R>, empty: T, read: F) -> Result<T, ToolError>
where
    R: Runtime,
    T: Send + 'static,
    F: FnOnce(&rusqlite::Connection) -> Result<T, OperationLogStoreError> + Send + 'static,
{
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let Some(conn) = crate::tools::hosted::log_reads::open_journal(&app).map_err(ToolError::internal)? else {
            return Ok(empty);
        };
        read(&conn).map_err(|e| ToolError::internal(e.to_string()))
    })
    .await
    .map_err(|e| ToolError::internal(e.to_string()))?
}

#[cfg(test)]
mod tests;
