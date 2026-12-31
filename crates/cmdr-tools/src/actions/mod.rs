//! Tool execution logic.
//!
//! Handles the execution of MCP tools and returns results.
//! All tools are designed to match user capabilities exactly.

mod ack;
mod tool_error;
// The category handler modules are `pub(crate)` (not private to `executor`) so the generated
// dispatch in the sibling `crates/cmdr-tools/src/registry.rs` can name their `pub` handler fns; a sibling
// can't otherwise reach `executor`'s descendants (E0603). `ack` stays private (executor-internal).
pub(crate) mod app;
pub(crate) mod async_tools;
pub(crate) mod attributes;
pub(crate) mod await_condition;
pub(crate) mod compare;
pub(crate) mod conflicts;
pub(crate) mod cpu;
pub(crate) mod dialog_confirm;
pub(crate) mod dialogs;
pub(crate) mod downloads;
pub(crate) mod eject;
pub(crate) mod favorites;
pub(crate) mod file_ops;
pub(crate) mod find_copies;
pub(crate) mod image_facts;
pub(crate) mod image_look;
pub(crate) mod indexing;
pub(crate) mod memory;
pub(crate) mod multi_rename;
mod named_results;
pub(crate) mod nav;
pub(crate) mod photos;
pub(crate) mod quit;
pub(crate) mod same_file;
pub(crate) mod search;
pub(crate) mod sync;
pub(crate) mod tags;
pub(crate) mod unlock;
pub(crate) mod view;

use crate::from_app::from_app;
pub(crate) use ack::{
    AckSignal, DEFAULT_ACK_TIMEOUT, NAV_ACK_TIMEOUT, snapshot_generation, snapshot_window_count, wait_for_ack,
};
use named_results::{ambiguous_name, pane_target_paths, shows_search_results};
pub use tool_error::{ToolError, ToolResult};

#[cfg(test)]
mod action_row_tests;
#[cfg(test)]
mod no_selection_tests;
#[cfg(test)]
mod round_trip_tests;
#[cfg(test)]
mod row_number_tests;
#[cfg(test)]
mod tests;

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Listener, Manager, Runtime};

use crate::budget::MAX_TOOL_RESULT_TOKENS;
use cmdr_operation_log::types::OperationId;

#[cfg(test)]
use super::error_codes::{INTERNAL_ERROR, INVALID_PARAMS};
use super::refusal_tokens::{self, RefusalToken};
use cmdr_fs::pluralize::pluralize;
use cmdr_ui_state::pane_state::{PaneFileEntry, PaneState, PaneStateStore};

/// Every conflict policy a transfer can be started or confirmed with, matching
/// the radio buttons a person picks between.
///
/// `stop` is the one that isn't a bulk decision: it leaves the operation asking
/// per file and parking on each clash until somebody answers it (`resolve_conflict`).
/// Without it, every programmatic transfer settled all its clashes upfront, and
/// the per-file prompt was reachable only by hand — which is where a wedging bug
/// sat unfound for months.
///
/// ONE list, shared by `initiate_copy` / `initiate_move` (`file_ops.rs`) and `dialog_confirm`
/// (`dialogs.rs`), and mirrored once on the frontend
/// (`#lib/file-operations/transfer/conflict-policy.ts`). ❌ Don't grow a second
/// copy: the two frontend maps that predated this one had drifted on the
/// conditional names, and a policy the backend accepts but the map doesn't know
/// silently becomes `skip` — "ask me about each file" turning into "skip every
/// file" over somebody's data.
pub(super) const CONFLICT_POLICIES: &[&str] = &[
    "stop",
    "skip_all",
    "overwrite_all",
    "rename_all",
    "overwrite_smaller_all",
    "overwrite_older_all",
];

/// Rejects a conflict policy no surface knows, naming the ones that exist.
pub(super) fn validate_conflict_policy(policy: &str) -> Result<(), ToolError> {
    if CONFLICT_POLICIES.contains(&policy) {
        Ok(())
    } else {
        Err(ToolError::invalid_params(format!(
            "onConflict must be one of: {} (got '{policy}')",
            CONFLICT_POLICIES.join(", ")
        )))
    }
}

/// Refuses a tool that would START a file operation while a dialog is up.
///
/// The gate runs BEFORE the tool dispatches, so the agent gets the reason at once
/// instead of waiting out the ack budget for a dialog that will never appear. The
/// blocking dialog's id rides in `data.blockingDialog`, which is what the agent
/// acts on to decide what to close.
///
/// ❌ Scope is STARTING an operation. `queue`, `dialog`, and everything else that
/// steers or answers a running one stays open, which is exactly what an agent
/// needs while a progress dialog or a clash prompt is up. `operations_rollback`
/// opens a dialog, so it refuses too, from the frontend: it alone knows whether a
/// progress dialog is that operation's own, which raises the question itself.
pub(super) fn refuse_while_dialog_blocks<R: Runtime>(app: &AppHandle<R>, verb: &str) -> Result<(), ToolError> {
    let Some(tracker) = app.try_state::<cmdr_ui_state::dialog_state::SoftDialogTracker>() else {
        return Ok(()); // No tracker yet; the FE is the authority and refuses on its own.
    };
    let Some(blocking) = tracker.blocking_dialog() else {
        return Ok(());
    };
    Err(dialog_block_error(verb, &blocking))
}

/// The refusal itself: a sentence a human can read in the agent's transcript, plus
/// the blocking dialog's id as a typed `data.blockingDialog` the agent acts on.
///
/// ❌ Don't spell the recovery out in the sentence too (which tool, which id). Two
/// copies of one fact drift, and the typed field is the copy callers branch on.
pub(super) fn dialog_block_error(verb: &str, blocking: &str) -> ToolError {
    ToolError::refused(
        refusal_tokens::DIALOG_OPEN,
        format!(
            "Can't {verb}: the {blocking} dialog is open, so nothing new can start. Close it first, then try again."
        ),
    )
    .fact("blockingDialog", blocking)
}

/// Resolve the target pane from an optional `pane` param, defaulting to the
/// focused pane, and return its name plus the last-synced state snapshot.
///
/// Shared by the pane-scoped tools that resolve names/selection/cursor off the pane
/// state the FE pushes.
pub(super) fn target_pane_state<R: Runtime>(
    app: &AppHandle<R>,
    params: &Value,
) -> Result<(String, PaneState), ToolError> {
    let store = app
        .try_state::<PaneStateStore>()
        .ok_or_else(|| ToolError::internal("Pane state not available yet"))?;
    let pane = match params.get("pane").and_then(|v| v.as_str()) {
        Some("left") => "left".to_string(),
        Some("right") => "right".to_string(),
        Some(other) => {
            return Err(ToolError::invalid_params(format!(
                "pane must be 'left' or 'right' (got '{other}')"
            )));
        }
        None => store.get_focused_pane(),
    };
    let state = if pane == "right" {
        store.get_right()
    } else {
        store.get_left()
    };
    Ok((pane, state))
}

/// The `pane` param of a tool whose schema requires it (`left` / `right`). Focus moves
/// silently, so these tools never fall back to it.
pub(super) fn required_pane_param(params: &Value) -> Result<&str, ToolError> {
    match params.get("pane").and_then(|v| v.as_str()) {
        Some(pane @ ("left" | "right")) => Ok(pane),
        Some(other) => Err(ToolError::invalid_params(format!(
            "pane must be 'left' or 'right' (got '{other}')"
        ))),
        None => Err(ToolError::invalid_params("Missing 'pane' parameter")),
    }
}

/// The `rowRevision` a row number must come with (#2284): the number says which row, and only the
/// revision `cmdr://state` showed beside it says of which list. The window compares it with the rows
/// it shows (`rowsChanged` for an old one); a missing one never gets that far. `with` names the
/// parameter that needs it.
pub(super) fn row_revision_param(params: &Value, with: &str) -> Result<u64, ToolError> {
    params.get("rowRevision").and_then(Value::as_u64).ok_or_else(|| {
        ToolError::refused(
            refusal_tokens::INVALID_PARAMS,
            format!(
                "'{with}' needs 'rowRevision', the integer cmdr://state shows for that pane: rows move, and without it the \
                 number could be another file. Nothing happened. Read cmdr://state and pass both, or name the file, which \
                 needs none."
            ),
        )
        .fact("missingProperties", ["rowRevision"])
    })
}

/// Refuses a tool that acts on a pane's selection when that pane has none. Falling back to the
/// cursor would aim at whatever the row happens to be: `select` left, `nav_to_path` right, and
/// `tag clear` wipes the right pane's cursor item, a file nobody asked about. The message names the
/// way to say which files without a selection, where there is one.
pub(super) fn refuse_without_selection(state: &PaneState, pane: &str, verb: &str) -> Result<(), ToolError> {
    if state.selection.is_empty() {
        let by_name = match verb {
            "copy" => ", or `copy`, which takes paths",
            "move" => ", or `move`, which takes paths",
            "delete" => ", or `trash`, which takes paths",
            "compress" => ", or `compress`, which takes paths",
            "rename" | "tag" => ", or pass 'names'",
            _ => "",
        };
        return Err(ToolError::refused(
            refusal_tokens::NO_SELECTION,
            format!(
                "Nothing to {verb}: nothing is selected in the {pane} pane, and the file under the cursor doesn't \
                 count. Use select first{by_name}."
            ),
        ));
    }
    Ok(())
}

/// Flush the frontend's pending pane-state push for `pane` before a handler reads
/// `PaneStateStore`, so name/selection/cursor resolution sees the LIVE listing.
///
/// `move_cursor` and `select` get this freshness as a side effect (their actions
/// call `syncStateToMcpNow` before replying); a handler that only READS state to
/// resolve targets (`tag_in_pane`, `initiate_copy`, and the rest) has no such action, so a bare `nav` leaves the store a
/// debounced-sync behind and a same-named file from the pane's previous directory
/// could resolve as the target. This round-trip closes that window without moving
/// the cursor or changing the selection. The FE `mcp-sync-state` listener replies
/// once the push lands.
pub(super) async fn flush_pane_state<R: Runtime>(app: &AppHandle<R>, pane: &str) -> Result<(), ToolError> {
    mcp_round_trip(app, "mcp-sync-state", json!({ "pane": pane }), "ok".to_string())
        .await
        .map(|_| ())
}

/// The one LOADED row called `name`, or `None`. Never `..` or a kind's trailing action row: neither is
/// an item to act on. Several rows sharing a name are refused with their paths. ❗ Search results
/// can hold another one past the loaded rows, so a tool that takes names goes through
/// [`pane_target_paths`].
pub(super) fn row_named<'a>(state: &'a PaneState, name: &str) -> Result<Option<&'a PaneFileEntry>, ToolError> {
    let mut rows = state
        .files
        .iter()
        .filter(|f| f.name == name && !f.is_action() && f.name != "..");
    let Some(first) = rows.next() else { return Ok(None) };
    let mut paths = vec![first.path.as_str()];
    paths.extend(rows.map(|f| f.path.as_str()).filter(|path| *path != first.path));
    if paths.len() > 1 {
        return Err(ambiguous_name(name, paths.len(), &paths));
    }
    Ok(Some(first))
}

/// Resolve the absolute paths a pane tool should act on: explicit `names` win,
/// else the current selection. ❌ Never the item under the cursor (`refuse_without_selection`).
///
/// Paths come from the last-synced pane state, so the loaded window is the
/// authority: a `name` not in the listing, or a selection outside the loaded
/// window, is an honest error rather than a silent miss.
pub(super) fn resolve_pane_target_paths(state: &PaneState, names: Option<&[String]>) -> Result<Vec<String>, ToolError> {
    if let Some(names) = names {
        if names.is_empty() {
            return Err(ToolError::invalid_params("'names' must be a non-empty array"));
        }
        let mut paths = Vec::with_capacity(names.len());
        let mut missing = Vec::new();
        for name in names {
            match row_named(state, name)? {
                Some(entry) => paths.push(entry.path.clone()),
                None => missing.push(name.clone()),
            }
        }
        if !missing.is_empty() {
            return Err(ToolError::invalid_params(format!(
                "not in the {} listing: {}",
                if state.path.is_empty() { "current" } else { &state.path },
                missing.join(", ")
            )));
        }
        return Ok(paths);
    }

    if state.selection.is_empty() {
        return Err(ToolError::refused(
            refusal_tokens::NO_SELECTION,
            "Nothing is selected. Use select first, or pass 'names'.",
        ));
    }
    let rows = state.selected_window_rows().unwrap_or_default();
    let paths: Vec<String> = rows.iter().map(|entry| entry.path.clone()).collect();
    if paths.is_empty() {
        return Err(ToolError::invalid_params(
            "some selected items aren't in the loaded window; pass 'names' explicitly",
        ));
    }
    Ok(paths)
}

/// Expands a leading `~` in an agent-supplied path to the user's home directory.
///
/// Every agent-supplied path must pass through this (or `user_path_param`, which wraps it)
/// before validation, comparison, or emission to the frontend — agents routinely send
/// `~/Downloads` and the frontend only understands absolute paths. Virtual paths
/// (`mtp://…`, direct-SMB) never start with `~`, so they pass through untouched.
fn expand_user_path(path: &str) -> String {
    cmdr_fs::tilde::expand_tilde(path)
}

// ── Fitting a result to the caller's context ──────────────────────────────────

pub(crate) use cmdr_agent_tools::FittedItems;

/// Take as many leading `items` as fit [`MAX_TOOL_RESULT_TOKENS`]: the crate's one fitter
/// (`cmdr_agent_tools::fit_to_result_budget`, which says why there's a ceiling at all) at the
/// app's ceiling. Always keeps at least one item.
pub(crate) fn fit_to_result_budget<T: serde::Serialize>(items: Vec<T>) -> FittedItems<T> {
    cmdr_agent_tools::fit_to_result_budget(items, MAX_TOOL_RESULT_TOKENS)
}

/// Extracts a required path parameter, expanding a leading `~` via `expand_user_path`.
///
/// Use this instead of raw `params.get(key)` for any param that names a filesystem path.
fn user_path_param(params: &Value, key: &str) -> Result<String, ToolError> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .map(expand_user_path)
        .ok_or_else(|| ToolError::invalid_params(format!("Missing '{key}' parameter")))
}

/// True for scheme-prefixed virtual paths (`mtp://…`, `smb://…`) that don't live on the
/// local filesystem and must skip local existence checks.
pub(crate) fn is_virtual_path(path: &str) -> bool {
    path.split_once("://").is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    })
}

/// Validates that an agent-supplied path exists, without wedging on a hung mount.
///
/// Two kinds of path skip the check, for the same reason: the local filesystem knows
/// nothing about them, so `Path::exists()` would answer a confident false. Scheme
/// paths (`mtp://…`, `smb://…`, see `is_virtual_path`), and paths a ROUTE serves —
/// inside a `.zip`, or inside a repo's virtual `.git` trees — where the volume that
/// answers has no inode to offer. The frontend's navigation/open path is the
/// authority for both, and it refuses an unreachable one honestly.
///
/// The local probe crosses at `app_text::native` and runs on the blocking pool under a 2 s timeout because
/// `Path::exists()` on a dead network mount can block indefinitely, and an MCP handler
/// must never do un-timed filesystem I/O (same contract as `cmdr_fs::deadline`).
pub async fn validate_path_exists(path: &str) -> Result<(), ToolError> {
    // Read as a volume's path (a POSIX `/x` on Windows is a share's or a phone's), then the
    // route gate over the app path.
    let routed = cmdr_fs::app_path::app_text::read_on_volume(path)
        .is_ok_and(|place| (from_app().volumes.routes_over_its_parent)(&place));
    if is_virtual_path(path) || routed {
        return Ok(());
    }
    let native = cmdr_fs::app_path::app_text::native(path)
        .ok_or_else(|| ToolError::invalid_params(format!("Path does not exist: {path}")))?;
    let exists = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        tokio::task::spawn_blocking(move || native.exists()),
    )
    .await;
    match exists {
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => Err(ToolError::invalid_params(format!("Path does not exist: {path}"))),
        Ok(Err(e)) => Err(ToolError::internal(format!("Path check failed: {e}"))),
        Err(_) => Err(ToolError::internal(format!(
            // allowed-pluralize-noun: "exists" is a verb here, not a plural noun
            "Timed out after two seconds checking whether {path} exists — the volume may be unresponsive"
        ))),
    }
}

/// Emit an event to the frontend and wait for a response (5s timeout).
///
/// The frontend must emit `mcp-response` with `{ requestId, ok, error? }`.
/// Returns `success_msg` on success, or the frontend's error message on failure.
async fn mcp_round_trip<R: Runtime>(
    app: &AppHandle<R>,
    event: &str,
    payload: Value,
    success_msg: String,
) -> ToolResult {
    mcp_round_trip_with_timeout(app, event, payload, success_msg, ROUND_TRIP_TIMEOUT_SECS).await
}

/// Default budget for an `mcp-response` round-trip that isn't a navigation.
pub(crate) const ROUND_TRIP_TIMEOUT_SECS: u64 = 5;

/// The longest a single `holdMs` can stretch a round-trip, so a confused or
/// hostile hold can't park a tool call for good. Well above the 90 s the delete
/// dialog waits on a cloud folder's walk, its one user today.
pub(crate) const MAX_ROUND_TRIP_HOLD: std::time::Duration = std::time::Duration::from_secs(300);

/// A round-trip whose only answer is "the frontend accepted it".
///
/// Same wait and budget as [`mcp_round_trip`], minus the success wording: callers that
/// aren't an MCP tool have nobody to say it to, and inventing a message to throw away is
/// how a caller ends up reporting an outcome it never checked.
pub(crate) async fn mcp_round_trip_ack<R: Runtime>(
    app: &AppHandle<R>,
    event: &str,
    payload: Value,
) -> Result<(), ToolError> {
    mcp_round_trip_parsed(app, event, payload, ROUND_TRIP_TIMEOUT_SECS, parse_mcp_ack).await
}

/// Parse an `mcp-response` event payload against the request ID we're waiting for.
///
/// This correlation is what makes a round-trip ack **per-request**: it's independent of
/// pane-state pushes (and their byte-identical dedupe), and a reply belonging to some
/// other in-flight request can never satisfy ours.
///
/// Returns `None` when the payload is malformed or carries a different `requestId`,
/// `Some(Ok(()))` on `ok: true`, and `Some(Err(message))` otherwise. A missing `ok`
/// field counts as failure — a malformed reply must never become a false-positive OK.
fn parse_mcp_response(payload: &str, expected_id: &str) -> Option<Result<(), String>> {
    let resp = serde_json::from_str::<Value>(payload).ok()?;
    if resp.get("requestId").and_then(|v| v.as_str()) != Some(expected_id) {
        return None;
    }
    Some(if resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        Ok(())
    } else {
        let err = resp
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string();
        Err(err)
    })
}

/// A round trip's plain refusal: the frontend's sentence, and the typed token it sent beside it
/// (`refusal`, as `set_setting`'s direct-mode checks do), so the client gets the token and not
/// only the sentence.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct AckRefusal {
    message: String,
    token: Option<RefusalToken>,
}

impl From<AckRefusal> for ToolError {
    fn from(refusal: AckRefusal) -> Self {
        match refusal.token {
            Some(token) => ToolError::refused(token, refusal.message).with_internal_code(),
            None => ToolError::internal(refusal.message),
        }
    }
}

/// [`parse_mcp_response`] that keeps the frontend's `refusal` token (through `from_wire`).
fn parse_mcp_ack(payload: &str, expected_id: &str) -> Option<Result<(), AckRefusal>> {
    let resp = serde_json::from_str::<Value>(payload).ok()?;
    Some(parse_mcp_response(payload, expected_id)?.map_err(|message| AckRefusal {
        message,
        token: resp.get("refusal").and_then(Value::as_str).map(RefusalToken::from_wire),
    }))
}

/// What the frontend says an operation's start did, answering a `dialog_confirm`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OperationStartAck {
    /// The operation started. `None` when the press spawned none (a move that
    /// renamed in place).
    Started { operation_id: Option<OperationId> },
    /// The FE refused the start because a dialog is in the way, and named it
    /// (`blockedBy`). Its gate runs after `refuse_while_dialog_blocks` reads the
    /// tracker, so this is a dialog that opened in between.
    Blocked { blocking_dialog: String },
}

/// Parse an `mcp-response` for an operation start.
///
/// Same `requestId` correlation as [`parse_mcp_response`]. `ok: true` is
/// [`OperationStartAck::Started`], carrying the spawned `operationId` when present. A
/// failure that names a dialog in `blockedBy` is [`OperationStartAck::Blocked`], so
/// the refusal keeps its typed identity. Any other failure is `Some(Err(msg))`.
/// `None` for a malformed or mismatched payload.
fn parse_operation_start_response(payload: &str, expected_id: &str) -> Option<Result<OperationStartAck, String>> {
    let resp = serde_json::from_str::<Value>(payload).ok()?;
    if resp.get("requestId").and_then(|v| v.as_str()) != Some(expected_id) {
        return None;
    }
    if resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        let operation_id = resp
            .get("operationId")
            .and_then(|v| v.as_str())
            .map(OperationId::from_wire);
        Some(Ok(OperationStartAck::Started { operation_id }))
    } else if let Some(blocking_dialog) = resp.get("blockedBy").and_then(|v| v.as_str()) {
        Some(Ok(OperationStartAck::Blocked {
            blocking_dialog: blocking_dialog.to_string(),
        }))
    } else {
        let err = resp
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error")
            .to_string();
        Some(Err(err))
    }
}

/// What the frontend says an `mcp-nav-to-path` did to the pane.
///
/// The FE names the outcome and the backend words it, so the tool result describes what
/// the pane ACTUALLY did rather than what was asked of it. ❌ Never inferred from message
/// text (`error-string-match`): the discriminant is the contract, and it's mirrored by
/// `NavLandingOutcome` in `apps/desktop/src/routes/(main)/mcp-nav-landing.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NavAck {
    /// The pane came to rest on the requested location.
    Navigated { path: String },
    /// The pane came to rest somewhere else. An edge-flow fallback (MTP-fatal, retry,
    /// open-home) took it there after the destination failed to list.
    FellBack { path: String },
    /// The pane never came to rest. `path` is what it holds meanwhile, which for a volume
    /// switch is the destination it committed optimistically.
    DidNotSettle { path: String },
    /// The pane is on the requested folder, but its volume stopped answering mid-read:
    /// the listing keeps retrying in the background. Reported the moment the pane shows
    /// the stall, so a stalled folder doesn't hold the tool for its whole budget.
    Stalled { path: String },
}

/// Parse an `mcp-response` for a navigation, against the request ID we're waiting for.
///
/// Same `requestId` correlation as [`parse_mcp_response`]; the success arm carries the
/// typed `outcome` plus the pane's resting `path`. A reply with no `outcome` is a decline
/// that happened before the pane moved (no explorer mounted, an unresolvable path, a
/// synchronous refusal) and keeps its message verbatim.
fn parse_nav_response(payload: &str, expected_id: &str) -> Option<Result<NavAck, String>> {
    let resp = serde_json::from_str::<Value>(payload).ok()?;
    if resp.get("requestId").and_then(|v| v.as_str()) != Some(expected_id) {
        return None;
    }
    let path = resp
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    match resp.get("outcome").and_then(|v| v.as_str()) {
        Some("navigated") => Some(Ok(NavAck::Navigated { path })),
        Some("fell-back") => Some(Ok(NavAck::FellBack { path })),
        Some("did-not-settle") => Some(Ok(NavAck::DidNotSettle { path })),
        Some("stalled") => Some(Ok(NavAck::Stalled { path })),
        // No outcome to go on: fall back to the plain ok/error rule, where a missing
        // `ok` counts as failure so a malformed reply can never become a false OK.
        _ => Some(match parse_mcp_response(payload, expected_id)? {
            Ok(()) => Ok(NavAck::Navigated { path }),
            Err(err) => Err(err),
        }),
    }
}

/// Emit an event to the frontend and wait for the reply `parse` accepts.
///
/// The shared body behind every `mcp-response` round-trip: mint a request id, listen for
/// the correlated reply, emit, and bound the wait. Each caller brings its own parser, so
/// what a reply is allowed to say lives with the tool rather than in three copies of this
/// listener.
///
/// A reply carrying `holdMs` instead of an answer is a HOLD: the frontend knows its
/// answer will legitimately take longer (a delete dialog waiting on a cloud folder's walk
/// before it knows whether it may trash at all), so the deadline moves to that long from
/// now plus the usual budget, capped at [`MAX_ROUND_TRIP_HOLD`]. A silent frontend still
/// times out on the short budget, and a held one still answers the moment it can.
pub(crate) async fn mcp_round_trip_parsed<R: Runtime, T, E, F>(
    app: &AppHandle<R>,
    event: &str,
    mut payload: Value,
    timeout_secs: u64,
    parse: F,
) -> Result<T, ToolError>
where
    T: Send + 'static,
    E: Into<ToolError> + Send + 'static,
    F: Fn(&str, &str) -> Option<Result<T, E>> + Send + 'static,
{
    // With no window there's no frontend to answer, and an emit would go nowhere.
    if (from_app().window.is_gone)() {
        return Err(crate::ask::no_window());
    }
    let request_id = uuid::Uuid::new_v4().to_string();
    payload["requestId"] = json!(request_id);

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<RoundTripReply<T, E>>();
    let expected_id = request_id.clone();

    let listener_id = app.listen("mcp-response", move |event| {
        let reply = match parse_round_trip_hold(event.payload(), &expected_id) {
            Some(hold) => Some(RoundTripReply::Hold(hold)),
            None => parse(event.payload(), &expected_id).map(RoundTripReply::Answer),
        };
        if let Some(reply) = reply {
            // A send after we stopped listening has nobody to tell.
            let _ = tx.send(reply);
        }
    });

    app.emit(event, payload)?;

    let budget = std::time::Duration::from_secs(timeout_secs);
    let started = tokio::time::Instant::now();
    let mut deadline = started + budget;
    let mut held: Option<std::time::Duration> = None;
    let result = loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(RoundTripReply::Hold(hold))) => {
                deadline = tokio::time::Instant::now() + hold + budget;
                held = Some(hold);
            }
            Ok(Some(RoundTripReply::Answer(answer))) => break Ok(answer),
            Ok(None) => break Err(ToolError::internal("Frontend response channel dropped")),
            Err(_) => break Err(round_trip_timeout(started.elapsed(), held)),
        }
    };
    app.unlisten(listener_id);

    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(err.into()),
        Err(err) => Err(err),
    }
}

/// What one `mcp-response` meant for a round-trip in flight.
enum RoundTripReply<T, E> {
    /// Wait this much longer: the answer is coming, and slowly on purpose.
    Hold(std::time::Duration),
    /// The answer, as the caller's parser read it.
    Answer(Result<T, E>),
}

/// A HOLD for `expected_id`: `{ requestId, holdMs }`, capped at [`MAX_ROUND_TRIP_HOLD`].
/// `None` for anything else, which the caller's parser reads as an answer.
fn parse_round_trip_hold(payload: &str, expected_id: &str) -> Option<std::time::Duration> {
    let resp = serde_json::from_str::<Value>(payload).ok()?;
    if resp.get("requestId").and_then(|v| v.as_str()) != Some(expected_id) {
        return None;
    }
    let hold_ms = resp.get("holdMs")?.as_u64()?;
    Some(std::time::Duration::from_millis(hold_ms).min(MAX_ROUND_TRIP_HOLD))
}

/// The timeout, saying how long it waited and, when the frontend asked for longer,
/// that it did. ❗ The event went out, so the action may still run: an unknown
/// outcome, ❌ never worded as a failure.
fn round_trip_timeout(waited: std::time::Duration, held: Option<std::time::Duration>) -> ToolError {
    let waited = pluralize(waited.as_secs(), "second");
    ToolError::outcome_unknown(match held {
        None => format!("Frontend did not respond within {waited}, so the outcome is unknown: it may still go ahead"),
        Some(hold) => format!(
            "Frontend did not respond within {waited}, though it asked to wait up to {} for a check before starting, \
             so the outcome is unknown: it may still go ahead",
            pluralize(hold.as_secs(), "second")
        ),
    })
}

/// How to resolve an unknown outcome from opening a dialog, added to the timeout's own wording.
const DIALOG_OPEN_CHECK: &str = ". Read `cmdr://state` dialogs to see whether it opened before trying again";

/// What the frontend says came of asking it to open a dialog or editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DialogOpenAck {
    /// It's showing, or on its way into the tracker.
    Opened,
    /// A dialog is in the way, and the reply names it (`blockedBy`). Its gate runs after
    /// `refuse_while_dialog_blocks` reads the tracker, so this is one that opened in between.
    Blocked { blocking_dialog: String },
    /// The frontend won't open it, for a reason it names: `refusal` is what a caller branches on.
    Refused { refusal: String, message: String },
}

/// Parse an `mcp-response` for opening a dialog. Same `requestId` correlation as
/// [`parse_mcp_response`], and the first answer for a request is the one that counts. A refusal
/// keeps its typed identity, ❌ never in the message text.
pub(super) fn parse_dialog_open_response(payload: &str, expected_id: &str) -> Option<Result<DialogOpenAck, String>> {
    let resp = serde_json::from_str::<Value>(payload).ok()?;
    if resp.get("requestId").and_then(|v| v.as_str()) != Some(expected_id) {
        return None;
    }
    if resp.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Some(Ok(DialogOpenAck::Opened));
    }
    if let Some(blocking_dialog) = resp.get("blockedBy").and_then(|v| v.as_str()) {
        return Some(Ok(DialogOpenAck::Blocked {
            blocking_dialog: blocking_dialog.to_string(),
        }));
    }
    let message = resp
        .get("error")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown error")
        .to_string();
    Some(match resp.get("refusal").and_then(|v| v.as_str()) {
        Some(refusal) => Ok(DialogOpenAck::Refused {
            refusal: refusal.to_string(),
            message,
        }),
        None => Err(message),
    })
}

/// Emit an event that opens a dialog or editor, and wait for the frontend to say what came of it.
///
/// The budget has to outlast the frontend's own wait for the source rows to settle
/// (`ROW_SETTLE_BUDGET_MS`), or a busy pane answers `outcome_unknown` about a dialog that opened.
/// `verb` is the one the caller gave `refuse_while_dialog_blocks`, so a refusal from either side
/// reads the same.
pub(super) async fn mcp_open_dialog<R: Runtime>(
    app: &AppHandle<R>,
    verb: &str,
    event: &str,
    payload: Value,
    timeout_secs: u64,
) -> Result<(), ToolError> {
    let ack = mcp_round_trip_parsed(app, event, payload, timeout_secs, parse_dialog_open_response)
        .await
        .map_err(|mut err| {
            if err.outcome_is_unknown() {
                err.message.push_str(DIALOG_OPEN_CHECK);
            }
            err
        })?;
    match ack {
        DialogOpenAck::Opened => Ok(()),
        DialogOpenAck::Blocked { blocking_dialog } => Err(dialog_block_error(verb, &blocking_dialog)),
        DialogOpenAck::Refused { refusal, message } => {
            Err(ToolError::refused(RefusalToken::from_wire(&refusal), message))
        }
    }
}

/// Word an operation start's [`OperationStartAck`] for the agent.
///
/// A blocked start is [`dialog_block_error`], the same refusal
/// `refuse_while_dialog_blocks` gives, so the agent sees one answer whichever side
/// caught the dialog.
pub(super) fn operation_start_result(verb: &str, ack: OperationStartAck) -> Result<Option<OperationId>, ToolError> {
    match ack {
        OperationStartAck::Started { operation_id } => Ok(operation_id),
        OperationStartAck::Blocked { blocking_dialog } => Err(dialog_block_error(verb, &blocking_dialog)),
    }
}

/// Emit a navigation event (`mcp-nav-to-path`, `mcp-volume-select`) and report what the
/// pane actually did with it.
async fn mcp_nav_round_trip<R: Runtime>(
    app: &AppHandle<R>,
    event: &str,
    payload: Value,
    timeout_secs: u64,
) -> Result<NavAck, ToolError> {
    mcp_round_trip_parsed(app, event, payload, timeout_secs, parse_nav_response).await
}

/// Like `mcp_round_trip` but with a configurable timeout.
async fn mcp_round_trip_with_timeout<R: Runtime>(
    app: &AppHandle<R>,
    event: &str,
    payload: Value,
    success_msg: String,
    timeout_secs: u64,
) -> ToolResult {
    mcp_round_trip_parsed(app, event, payload, timeout_secs, parse_mcp_ack).await?;
    Ok(json!(success_msg))
}
