//! The `propose_sync` tool: opens the Synchronize folders dialog (⌥⇧F5) filled in for a person to
//! review. It never starts anything: the dialog's own Start, pressed by a person, hands the plan to
//! the write engine. `Initiate`, like `copy`: `ctx_params`, the payload through `ctx.stamp`, and it
//! answers `{ awaitingPerson, dialog }` (`file_ops::open_dialog`).
//!
//! The frontend event is `mcp-sync` with `{ left: { volumeId, path }, right: { volumeId, path }, mode,
//! options, initiator, guard }`. `options` carries only the keys the caller gave, in
//! `CompareOptions`' wire spelling (`by`, `subfolders`, `includeHidden`, `filter`), so the dialog's
//! own defaults fill the rest. Both places are resolved here first, so the dialog never opens on a
//! place nothing can read.

use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

use super::compare::place_both;
use super::file_ops::open_dialog;
use super::{ToolError, ToolResult, refuse_while_dialog_blocks};
use crate::tools::from_app::{NamedOptions, SyncProposal, from_app};
use crate::tools::policy::ToolCtx;

/// The soft dialog's id, registered by the frontend (`ModalDialog dialogId`).
pub(crate) const SYNC_DIALOG: &str = "synchronize-folders";

/// The direction the dialog opens in.
fn parse_mode(params: &Value) -> Result<&'static str, ToolError> {
    match params.get("mode").and_then(Value::as_str) {
        None | Some("compareOnly") => Ok("compareOnly"),
        Some("bothWays") => Ok("bothWays"),
        Some("updateRight") => Ok("updateRight"),
        Some("mirrorRight") => Ok("mirrorRight"),
        Some(other) => Err(ToolError::invalid_params(format!(
            "mode must be 'compareOnly', 'bothWays', 'updateRight', or 'mirrorRight' (got '{other}')"
        ))),
    }
}

/// The options the caller named, as a partial `CompareOptions`: a key left out stays out.
fn options_payload(params: &Value) -> Result<Value, ToolError> {
    let parsed = super::compare::parse_compare_options(params)?;
    let mut options = json!({});
    if params.get("compareBy").is_some() {
        options["by"] = serde_json::to_value(parsed.by).map_err(|e| ToolError::internal(e.to_string()))?;
    }
    if params.get("subfolders").is_some() {
        options["subfolders"] = parsed.subfolders.into();
    }
    if params.get("includeHidden").is_some() {
        options["includeHidden"] = parsed.include_hidden.into();
    }
    if params.get("filter").is_some() {
        options["filter"] = serde_json::to_value(&parsed.filter).map_err(|e| ToolError::internal(e.to_string()))?;
    }
    Ok(options)
}

/// Records what this call proposed in the backend and answers the id the dialog carries to `sync_open`:
/// who asked (the caller, never a webview's word) and the plan it asked for. The session credits its run
/// from this, so the person's changes show as a difference from it (`sync/session_provenance.rs`).
fn record_proposal(
    ctx: &ToolCtx,
    params: &Value,
    left: &cmdr_fs::location::Location,
    right: &cmdr_fs::location::Location,
    mode: &str,
) -> Result<String, ToolError> {
    let root = |place: &cmdr_fs::location::Location| {
        cmdr_fs::app_path::app_text::read_on_volume(&place.path)
            .map(|root| (place.volume_id.clone(), root))
            .map_err(|_| ToolError::invalid_params("A folder of the proposal isn't a path Cmdr can open."))
    };
    let sync_mode = match mode {
        "bothWays" => cmdr_sync::model::SyncMode::BothWays,
        "updateRight" => cmdr_sync::model::SyncMode::UpdateRight,
        "mirrorRight" => cmdr_sync::model::SyncMode::MirrorRight,
        _ => cmdr_sync::model::SyncMode::CompareOnly,
    };
    let named = NamedOptions {
        by: params.get("compareBy").is_some(),
        subfolders: params.get("subfolders").is_some(),
        include_hidden: params.get("includeHidden").is_some(),
        filter: params.get("filter").is_some(),
    };
    Ok((from_app().sync.propose)(SyncProposal {
        proposer: ctx.caller().initiator(),
        left: root(left)?,
        right: root(right)?,
        mode: sync_mode,
        options: super::compare::parse_compare_options(params)?,
        named,
    }))
}

/// Opens the sync dialog on two folders, in `mode`, for a person to review and start.
///
/// Ack contract: as `copy`, a round trip the frontend answers once the dialog is up, then the
/// `synchronize-folders` soft dialog must appear.
pub async fn execute_propose_sync<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    let mode = parse_mode(params)?;
    let options = options_payload(params)?;
    refuse_while_dialog_blocks(app, "sync")?;
    let (left, right) = match place_both(params).await? {
        Ok(places) => places,
        Err(miss) => return Ok(miss),
    };
    let proposal = record_proposal(ctx, params, &left, &right, mode)?;
    let payload = json!({
        "left": { "volumeId": left.volume_id, "path": left.path },
        "right": { "volumeId": right.volume_id, "path": right.path },
        "mode": mode,
        "options": options,
        "proposal": proposal,
    });
    open_dialog(app, "sync", "mcp-sync", ctx.stamp(payload), SYNC_DIALOG).await
}

#[cfg(test)]
#[path = "sync_test.rs"]
mod tests;
