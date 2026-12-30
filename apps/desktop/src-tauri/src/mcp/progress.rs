//! A wait an MCP client can watch: `operation_status` with `waitSeconds` from a client that sent a progress
//! token answers once, as it always does, and says how far the operation is in `notifications/progress`
//! until then. The ticks are the tool's own `untilProgress`, asked for again after each, so nothing here
//! polls and nothing here knows an operation.

use std::time::{Duration, Instant};

use cmdr_tools::{ToolCtx, ToolError, execute_tool};
use rmcp::model::{ProgressNotificationParam, ProgressToken};
use rmcp::{Peer, RoleServer};
use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

/// The tool whose wait can be watched.
const WAITS: &str = "operation_status";

/// Runs `name`, and tells `client` about each step under `token` when it's a wait that has steps.
pub(super) async fn execute_and_tell<R: Runtime>(
    app: &AppHandle<R>,
    ctx: &ToolCtx,
    name: &str,
    arguments: &Value,
    client: &Peer<RoleServer>,
    token: Option<ProgressToken>,
) -> Result<Value, ToolError> {
    let waits = arguments["waitSeconds"].as_u64().unwrap_or(0);
    // A client that asks for the steps itself gets each as an answer.
    let asks_itself = arguments.get("untilProgress").is_some();
    let Some(token) = token.filter(|_| name == WAITS && waits > 0 && !asks_itself) else {
        return execute_tool(app, ctx, name, arguments).await;
    };
    let until = Instant::now() + Duration::from_secs(waits);
    let mut arguments = arguments.clone();
    arguments["untilProgress"] = json!(true);
    let mut told = None;
    loop {
        let mut answer = execute_tool(app, ctx, name, &arguments).await?;
        if answer["waited"] != "progress" {
            return Ok(answer);
        }
        if let Some(step) = step(&answer["progress"], token.clone()).filter(|step| told < Some(step.progress)) {
            told = Some(step.progress);
            // A client that's gone cancels the call, which ends the wait above.
            let _ = client.notify_progress(step).await;
        }
        let left = until.saturating_duration_since(Instant::now()).as_secs_f64().ceil();
        if left <= 0.0 {
            answer["waited"] = json!("timedOut");
            return Ok(answer);
        }
        // Whole seconds, so the last ask can run a moment over what was asked for.
        arguments["waitSeconds"] = json!(left as u64);
    }
}

/// `progress` as MCP says it: bytes where they're counted, files otherwise. A client is promised a number
/// that only grows, so one that didn't isn't told.
fn step(progress: &Value, token: ProgressToken) -> Option<ProgressNotificationParam> {
    let count = |key: &str| progress[key].as_f64();
    let (done, total) = match count("bytesTotal") {
        Some(total) => (count("bytesDone")?, Some(total)),
        None => (count("filesDone")?, count("filesTotal")),
    };
    let mut step = ProgressNotificationParam::new(token, done);
    step.total = total;
    step.message = progress["spoken"].as_str().map(str::to_string);
    Some(step)
}
