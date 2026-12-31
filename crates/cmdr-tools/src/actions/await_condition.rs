//! `await`: waiting for a pane, a drive's index, or an operation to reach a condition.

use crate::from_app::from_app;
use cmdr_fs::volume::VolumeId;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, Runtime};

use super::{PaneStateStore, ToolError, ToolResult};
use crate::policy::{Refusal, ToolCtx};
use crate::refusal_tokens;
use crate::resources::granted::GrantedViews;
use crate::resources::indexing::freshness_token;
use cmdr_agent_tools::{SettledEnding, SkipList};
use cmdr_index::Freshness;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::{LifecycleStatus, OperationSnapshot, Operations, WriteOperationType};
use cmdr_ui_state::pane_state::{PaneListing, PaneState};
use cmdr_ui_state::terminal_ops::{self, TerminalOp};

/// Execute the `await` tool: poll until a condition is met. Pane conditions
/// watch `PaneStateStore`; `index_status` watches a volume's indexing freshness.
///
/// Under a grant ([`GrantedViews`]) it watches what the caller may see: a pane outside answers nothing but that it
/// is, a volume outside is one with no index, and another's operation is one nobody had.
pub async fn execute_await<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    let condition = params
        .get("condition")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'condition' parameter"))?;
    let timeout_s = params
        .get("timeoutSeconds")
        .and_then(|v| v.as_u64())
        .unwrap_or(15)
        .min(60);

    let views = match ctx.scope() {
        Some(scope) => Some(GrantedViews::open(app, ctx, scope).await?),
        None => None,
    };

    // The volume-scoped and operation-scoped conditions take no pane; branch
    // before pane parsing.
    if condition == "index_status" {
        return await_index_status(params, timeout_s, views.as_ref()).await;
    }
    if condition == "operation_complete" {
        return await_operation_complete(app, params, timeout_s, views.as_ref()).await;
    }
    if condition == "operations_idle" {
        return await_operations_idle(app, timeout_s, views.as_ref()).await;
    }

    let pane = params
        .get("pane")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'pane' parameter (required for this condition)"))?;
    let value = params
        .get("value")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'value' parameter"))?;
    let after_generation = params.get("afterGeneration").and_then(|v| v.as_u64());

    if !["left", "right"].contains(&pane) {
        return Err(ToolError::invalid_params("pane must be 'left' or 'right'"));
    }
    if ![
        "has_item",
        "not_has_item",
        "item_count_gte",
        "item_count_lte",
        "path",
        "path_contains",
    ]
    .contains(&condition)
    {
        return Err(ToolError::invalid_params(
            "condition must be 'has_item', 'not_has_item', 'item_count_gte', 'item_count_lte', 'path', or 'path_contains'",
        ));
    }

    // Expand `~` for path conditions: pane state holds absolute paths, so a literal
    // `~/…` value would never match and the tool would burn its full timeout.
    let value = if matches!(condition, "path" | "path_contains") {
        super::expand_user_path(value)
    } else {
        value.to_string()
    };

    let store = app
        .try_state::<PaneStateStore>()
        .ok_or_else(|| ToolError::internal("Pane state not available"))?;

    if views.is_some() && after_generation.is_some() {
        return Err(ToolError::invalid_params(
            "afterGeneration counts changes in every pane, so it doesn't work with the places you've been given. Leave it out.",
        ));
    }

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_s);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        // Check generation gate
        let current_gen = store.get_generation();
        if let Some(min_gen) = after_generation
            && current_gen <= min_gen
        {
            if tokio::time::Instant::now() >= deadline {
                return Err(ToolError::internal(format!(
                    "Timed out after {timeout_s}s waiting for condition '{condition}' = \"{value}\" on {pane} pane (no state update since generation {min_gen})"
                )));
            }
            tokio::time::sleep(poll_interval).await;
            continue;
        }

        let state = match pane {
            "left" => store.get_left(),
            "right" => store.get_right(),
            _ => unreachable!(),
        };
        let state = match &views {
            None => state,
            // Judged before the condition is looked at, so a pane outside takes as long whatever is in it.
            Some(views) => match views
                .pane(PaneState {
                    tabs: Vec::new(),
                    ..state
                })
                .await
                .shown()
            {
                Some(state) => state,
                None if tokio::time::Instant::now() >= deadline => {
                    return Err(Refusal::PaneOutsideGrant.into_error("await"));
                }
                // It can still come inside: the caller may have just sent it there.
                None => {
                    tokio::time::sleep(poll_interval).await;
                    continue;
                }
            },
        };

        let check = check_pane_condition(condition, &value, &state);
        if check == PaneCheck::Stalled {
            return Err(ToolError::refused(
                refusal_tokens::FOLDER_STALLED,
                format!(
                    "The {pane} pane's folder {} isn't answering: its server or drive stopped responding mid-read, so it has no rows to check '{condition}' against. Cmdr keeps retrying in the background and opens it once it answers. Navigate elsewhere, or retry later.",
                    state.path
                ),
            )
            .with_internal_code()
            .fact("path", &state.path));
        }

        if check == PaneCheck::Met {
            // Build a compact state summary to return
            let file_count = state.files.len();
            let first_items: Vec<String> = state
                .files
                .iter()
                .take(20)
                .map(|f| {
                    let kind = if f.is_directory { "d" } else { "f" };
                    format!("{} {}", kind, f.name)
                })
                .collect();

            // The counter goes up with every pane's changes, one outside included.
            let generation = match &views {
                None => format!(" (generation {current_gen})"),
                Some(_) => String::new(),
            };
            let result = format!(
                "OK: Condition met{generation}\npane: {pane}\npath: {}\nfiles: {} total\nitems:\n{}",
                state.path,
                file_count,
                first_items
                    .iter()
                    .map(|i| format!("  - {i}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            return Ok(json!(result));
        }

        if tokio::time::Instant::now() >= deadline {
            let file_names: Vec<&str> = state.files.iter().take(10).map(|f| f.name.as_str()).collect();
            let generation = match &views {
                None => format!("current generation: {current_gen}, "),
                Some(_) => String::new(),
            };
            return Err(ToolError::internal(format!(
                "Timed out after {timeout_s}s waiting for condition '{condition}' = \"{value}\" on {pane} pane. Current path: \"{}\", {generation}files (first 10): {:?}",
                state.path, file_names
            )));
        }

        tokio::time::sleep(poll_interval).await;
    }
}

/// What one look at a pane says about an `await` condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaneCheck {
    Met,
    /// Not met yet; look again.
    Pending,
    /// The pane's folder stopped answering, so its rows can't answer the condition.
    Stalled,
}

/// Checks a pane condition against one pushed state.
///
/// A condition on the ROWS answers [`PaneCheck::Stalled`] while the pane's listing is
/// stalled: the pane holds no rows then, which isn't the folder being empty, and the
/// listing may not land for minutes. A path condition reads the path, which stays true.
fn check_pane_condition(condition: &str, value: &str, state: &PaneState) -> PaneCheck {
    let on_rows = matches!(
        condition,
        "has_item" | "not_has_item" | "item_count_gte" | "item_count_lte"
    );
    if on_rows && state.listing == PaneListing::Stalled {
        return PaneCheck::Stalled;
    }
    let met = match condition {
        "has_item" => state.files.iter().any(|f| f.name == value),
        "not_has_item" => !state.files.iter().any(|f| f.name == value),
        "item_count_gte" => {
            let min_count: usize = value.parse().unwrap_or(1);
            state.files.len() >= min_count
        }
        "item_count_lte" => {
            let max_count: usize = value.parse().unwrap_or(0);
            state.files.len() <= max_count
        }
        "path" => state.path == value,
        "path_contains" => state.path.contains(value),
        _ => false,
    };
    if met { PaneCheck::Met } else { PaneCheck::Pending }
}

/// Whether a volume's current freshness satisfies an `index_status` await
/// target. Reuses the resource's `freshness_token` so the resource text and the
/// await condition agree by construction; never re-derives freshness (the one
/// transition table lives in `indexing/lifecycle/freshness.rs`).
fn index_status_matches(freshness: Option<Freshness>, target: &str) -> bool {
    freshness_token(freshness) == target
}

/// Pull `volumeId` + status `value` for an `index_status` await, verbatim.
/// Volume ids are used AS-IS — MTP ids embed colons (`mtp-{device}:{storage}`,
/// and the device id may itself hold `:`), so they must never be split.
fn index_status_params(params: &Value) -> Result<(VolumeId, String), ToolError> {
    let volume_id = params
        .get("volumeId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("index_status requires a 'volumeId' parameter"))?;
    let value = params
        .get("value")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'value' parameter"))?;
    if !matches!(value, "fresh" | "scanning" | "stale" | "paused") {
        return Err(ToolError::invalid_params(
            "index_status value must be 'fresh', 'scanning', 'stale', or 'paused'",
        ));
    }
    Ok((VolumeId::from_wire(volume_id), value.to_string()))
}

/// Poll a volume's indexing freshness until it reaches the target status. Reads
/// the single freshness store (`get_volume_index_status`) each tick — the same
/// store the FE status reads.
async fn await_index_status(params: &Value, timeout_s: u64, views: Option<&GrantedViews<'_>>) -> ToolResult {
    let (volume_id, target) = index_status_params(params)?;

    // Fast-fail an unknown / never-registered volume id rather than polling the full
    // timeout only to keep reporting 'off': a volume with no registered index can never
    // reach fresh / scanning / stale. Mirrors `operation_complete`'s unknown-id honesty.
    // After `indexing enable`, the volume IS registered (the enable tool's ordering
    // contract returns only once freshness has left its pre-scan state), so a
    // legitimate enable → await chain still passes this gate.
    let covered = views.is_none_or(|views| views.covers_volume(&volume_id, None));
    if !covered || !(from_app().engines.index)().volume_ids().contains(&volume_id) {
        return Err(ToolError::invalid_params(format!(
            "Unknown volume '{volume_id}': no index is registered for it, so index_status can't reach '{target}'. Enable indexing first (indexing enable), or see cmdr://state volumes for indexable ids."
        )));
    }

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_s);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        let freshness = (from_app().engines.index)().volume_status(&volume_id).freshness;
        if index_status_matches(freshness, &target) {
            return Ok(json!(format!(
                "OK: Condition met — volume '{volume_id}' index_status is {}",
                freshness_token(freshness)
            )));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(ToolError::internal(format!(
                "Timed out after {timeout_s}s waiting for volume '{volume_id}' index_status = '{target}' (currently {})",
                freshness_token(freshness)
            )));
        }
        tokio::time::sleep(poll_interval).await;
    }
}

// ── Operation await conditions ───────────────────────────────────────

/// How an `await operation_complete` tick resolves against the two sources: the
/// terminal-ops ring (settled outcome) and the live registry (`list_operations`).
#[derive(Debug, PartialEq, Eq)]
enum CompleteResolution {
    /// The op settled; carries its terminal outcome.
    Settled(SettledEnding),
    /// The op is still queued / running / paused — keep polling.
    StillRunning,
    /// The op is in neither source: an unknown id (or one that settled and aged
    /// off the bounded ring). Reported honestly instead of hanging.
    Unknown,
}

/// The lower-case wire token for an operation kind (`copy`, `archive_edit`, …),
/// matching the `type:` field in `cmdr://state operations`.
fn operation_type_token(kind: WriteOperationType) -> &'static str {
    match kind {
        WriteOperationType::Copy => "copy",
        WriteOperationType::Move => "move",
        WriteOperationType::Delete => "delete",
        WriteOperationType::Trash => "trash",
        WriteOperationType::Rename => "rename",
        WriteOperationType::CreateFolder => "create_folder",
        WriteOperationType::CreateFile => "create_file",
        WriteOperationType::ArchiveEdit => "archive_edit",
        WriteOperationType::Compress => "compress",
        WriteOperationType::Tag => "tag",
        WriteOperationType::Sync => "sync",
        WriteOperationType::Attributes => "attributes",
        WriteOperationType::Edit => "edit",
    }
}

/// The record once it's whole, and whether it's still filling in: an ending whose list of what it
/// left behind isn't in yet is a moment more to wait, ❌ never "completed" with nothing said of that.
fn at_rest(terminal: Option<TerminalOp>) -> (Option<TerminalOp>, bool) {
    match terminal {
        Some(op) if op.outcome.skipped == SkipList::Pending => (None, true),
        terminal => (terminal, false),
    }
}

/// How the wait for `operation_id` ended, with what it left behind.
fn settled_text(operation_id: &OperationId, terminal: Option<&TerminalOp>, status: SettledEnding) -> String {
    let left_behind = terminal
        .and_then(|op| op.outcome.left_behind())
        .map_or_else(String::new, |note| format!(". {note} See operation_status"));
    let (kind, settled_at) = terminal
        .map(|op| (operation_type_token(op.outcome.operation_type), op.settled_at_unix_ms))
        .unwrap_or(("operation", 0));
    format!(
        "OK: {kind} '{operation_id}' settled — {} (settledAtUnixMs={settled_at}){left_behind}",
        status.token()
    )
}

/// Pure classifier for one `operation_complete` tick. Ring outcome wins (a
/// settled op leaves the live registry); otherwise a live membership means it's
/// still going; neither means unknown.
fn classify_operation_complete(terminal: Option<SettledEnding>, is_live: bool) -> CompleteResolution {
    match (terminal, is_live) {
        (Some(status), _) => CompleteResolution::Settled(status),
        (None, true) => CompleteResolution::StillRunning,
        (None, false) => CompleteResolution::Unknown,
    }
}

/// Whether the queue is idle: no operation is running or queued. Paused ops don't
/// count — a paused op is parked indefinitely, so requiring it to drain would
/// hang `operations_idle` forever.
fn operations_are_idle(statuses: &[LifecycleStatus]) -> bool {
    !statuses
        .iter()
        .any(|s| matches!(s, LifecycleStatus::Running | LifecycleStatus::Queued))
}

/// The engine's queue; empty before there is one.
fn queued_operations<R: Runtime>(app: &AppHandle<R>) -> Vec<OperationSnapshot> {
    crate::hosted::host(app)
        .engine()
        .map(Operations::list_operations)
        .unwrap_or_default()
}

/// Poll until a specific operation settles (completed / cancelled / failed).
/// Reads the terminal-ops ring and the live registry each tick; an id in neither
/// errors honestly rather than hanging.
///
/// With `views`, only the caller's own: any other id is one nobody had, from the first look on.
async fn await_operation_complete<R: Runtime>(
    app: &AppHandle<R>,
    params: &Value,
    timeout_s: u64,
    views: Option<&GrantedViews<'_>>,
) -> ToolResult {
    let operation_id = &params
        .get("value")
        .and_then(|v| v.as_str())
        .map(OperationId::from_wire)
        .ok_or_else(|| ToolError::invalid_params("operation_complete requires 'value' (the operationId)"))?;
    let unknown = || {
        ToolError::invalid_params(format!(
            "Unknown operationId '{operation_id}': it isn't a currently running operation and hasn't recently settled. See cmdr://state operations for live ops, or operations_list for completed history."
        ))
    };
    if let Some(views) = views
        && !views.started(operation_id).await
    {
        return Err(unknown());
    }

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_s);
    let poll_interval = std::time::Duration::from_millis(250);

    loop {
        let (terminal, settling) = at_rest(terminal_ops::lookup(operation_id));
        let is_live = queued_operations(app)
            .iter()
            .any(|op| op.operation_id == operation_id.as_str());
        match classify_operation_complete(terminal.as_ref().map(|op| op.outcome.ending), is_live || settling) {
            CompleteResolution::Settled(status) => {
                return Ok(json!(settled_text(operation_id, terminal.as_ref(), status)));
            }
            CompleteResolution::Unknown => {
                return Err(unknown());
            }
            CompleteResolution::StillRunning => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(ToolError::internal(format!(
                        "Timed out after {timeout_s}s waiting for operation '{operation_id}' to complete (still running)"
                    )));
                }
                tokio::time::sleep(poll_interval).await;
            }
        }
    }
}

/// Poll until no operation is running or queued (paused ops excluded — see
/// `operations_are_idle`). With `views`, the queue is the caller's own operations.
async fn await_operations_idle<R: Runtime>(
    app: &AppHandle<R>,
    timeout_s: u64,
    views: Option<&GrantedViews<'_>>,
) -> ToolResult {
    let started = tokio::time::Instant::now();
    let deadline = started + std::time::Duration::from_secs(timeout_s);
    let poll_interval = std::time::Duration::from_millis(250);
    let mut polls = 0_u32;

    loop {
        polls += 1;
        let mut snapshot: Vec<(OperationId, LifecycleStatus)> = queued_operations(app)
            .iter()
            .map(|op| (OperationId::from_wire(op.operation_id.as_str()), op.status))
            .collect();
        if let Some(views) = views {
            let own = views.started_among(snapshot.iter().map(|(id, _)| id.clone())).await;
            snapshot.retain(|(id, _)| own.contains(id));
        }
        let statuses: Vec<LifecycleStatus> = snapshot.iter().map(|(_, status)| *status).collect();
        if operations_are_idle(&statuses) {
            // ⚠️ Diagnostic anchor, keep it. This tool once answered "idle" while
            // a copy admitted eight seconds earlier was ~20% done, silently
            // invalidating the test that trusted it, and it has not reproduced —
            // so the next occurrence has to be diagnosable from the log alone.
            // The snapshot IS the evidence: an empty list means
            // `list_operations` never saw the operation, a non-empty one means
            // every row read as paused or settled, and the poll count separates
            // "concluded on the first look" from "watched the queue drain".
            // Debug, because the file target is unconditionally Debug (so it's in
            // every report bundle) while the terminal stays quiet.
            log::debug!(
                target: "mcp::await",
                "operations_idle: idle after {polls} poll(s) in {:?}, snapshot: {}",
                started.elapsed(),
                describe_operations(&snapshot),
            );
            return Ok(json!("OK: Condition met — no running or queued operations."));
        }
        if tokio::time::Instant::now() >= deadline {
            let running = statuses
                .iter()
                .filter(|s| matches!(s, LifecycleStatus::Running | LifecycleStatus::Queued))
                .count();
            log::debug!(
                target: "mcp::await",
                "operations_idle: timed out after {polls} poll(s), snapshot: {}",
                describe_operations(&snapshot),
            );
            return Err(ToolError::internal(format!(
                "Timed out after {timeout_s}s waiting for the queue to go idle ({running} still running or queued)"
            )));
        }
        tokio::time::sleep(poll_interval).await;
    }
}

/// The operation snapshot a decision was made on, for the log: `id=status` per
/// row, or `none` for an empty one. The empty case is the whole point, so it
/// gets a word rather than rendering as nothing at all.
fn describe_operations(snapshot: &[(OperationId, LifecycleStatus)]) -> String {
    if snapshot.is_empty() {
        return "none".to_string();
    }
    snapshot
        .iter()
        .map(|(id, status)| format!("{id}={status:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod pane_condition_tests {
    use super::*;
    use cmdr_ui_state::pane_state::{PaneFileEntry, PaneListing, PaneState};

    fn pane(listing: PaneListing, files: &[&str]) -> PaneState {
        PaneState {
            path: "/Volumes/nas/photos".to_string(),
            files: files
                .iter()
                .map(|name| PaneFileEntry {
                    name: (*name).to_string(),
                    ..Default::default()
                })
                .collect(),
            listing,
            ..Default::default()
        }
    }

    #[test]
    fn a_settled_pane_matches_as_before() {
        let settled = pane(PaneListing::Settled, &["a.jpg"]);
        assert_eq!(check_pane_condition("has_item", "a.jpg", &settled), PaneCheck::Met);
        assert_eq!(check_pane_condition("has_item", "b.jpg", &settled), PaneCheck::Pending);
        assert_eq!(check_pane_condition("not_has_item", "b.jpg", &settled), PaneCheck::Met);
    }

    #[test]
    fn a_stalled_pane_answers_stalled_for_every_condition_on_its_rows() {
        // A stalled pane holds no rows, which isn't the folder being empty: "not
        // there" and "at most N" would be lies, and "there" would wait out the timeout.
        let stalled = pane(PaneListing::Stalled, &[]);
        for (condition, value) in [
            ("has_item", "a.jpg"),
            ("not_has_item", "a.jpg"),
            ("item_count_gte", "1"),
            ("item_count_lte", "0"),
        ] {
            assert_eq!(
                check_pane_condition(condition, value, &stalled),
                PaneCheck::Stalled,
                "{condition}"
            );
        }
    }

    #[test]
    fn a_stalled_pane_still_answers_path_conditions_from_its_path() {
        // The path is true while the folder stalls; only the rows are missing.
        let stalled = pane(PaneListing::Stalled, &[]);
        assert_eq!(
            check_pane_condition("path", "/Volumes/nas/photos", &stalled),
            PaneCheck::Met
        );
        assert_eq!(check_pane_condition("path_contains", "nas", &stalled), PaneCheck::Met);
        assert_eq!(check_pane_condition("path", "/Users/me", &stalled), PaneCheck::Pending);
    }
}

#[cfg(test)]
mod index_status_tests {
    use super::*;

    #[test]
    fn matches_each_freshness_token() {
        assert!(index_status_matches(Some(Freshness::Fresh), "fresh"));
        assert!(index_status_matches(Some(Freshness::Scanning), "scanning"));
        assert!(index_status_matches(Some(Freshness::Stale), "stale"));
        // Cross-pairs don't match.
        assert!(!index_status_matches(Some(Freshness::Fresh), "scanning"));
        assert!(!index_status_matches(Some(Freshness::Stale), "fresh"));
        // A never-indexed volume (None) never matches a live-status target.
        assert!(!index_status_matches(None, "fresh"));
        assert!(!index_status_matches(None, "stale"));
    }

    #[test]
    fn preserves_mtp_volume_id_with_colons_verbatim() {
        // The whole point of the two-field form: an MTP volume id whose device id
        // holds colons must round-trip untouched (no `<volumeId>:<status>` packing
        // to naively split).
        let params = json!({ "volumeId": "mtp-AA:BB:CC:65537", "value": "fresh" });
        let (volume_id, status) = index_status_params(&params).expect("valid params");
        assert_eq!(volume_id.as_str(), "mtp-AA:BB:CC:65537");
        assert_eq!(status, "fresh");
    }

    #[test]
    fn waits_for_a_drive_to_pause_for_disk_space() {
        let params = json!({ "volumeId": "root", "value": "paused" });
        let (_, status) = index_status_params(&params).expect("paused is a status an agent can wait for");
        assert!(index_status_matches(Some(Freshness::Paused), &status));
    }

    #[test]
    fn rejects_unknown_status_value() {
        let params = json!({ "volumeId": "root", "value": "bogus" });
        assert!(index_status_params(&params).is_err());
    }

    #[test]
    fn requires_volume_id() {
        let params = json!({ "value": "fresh" });
        assert!(index_status_params(&params).is_err());
    }
}

#[cfg(test)]
mod operation_await_tests {
    use super::*;
    use cmdr_agent_tools::SettledOp;
    use cmdr_operations::SkippedItems;

    #[test]
    fn settled_op_reports_its_terminal_status_even_if_not_live() {
        assert_eq!(
            classify_operation_complete(Some(SettledEnding::Completed), false),
            CompleteResolution::Settled(SettledEnding::Completed)
        );
        // Ring outcome wins even over a (stale) live membership.
        assert_eq!(
            classify_operation_complete(Some(SettledEnding::Failed), true),
            CompleteResolution::Settled(SettledEnding::Failed)
        );
    }

    #[test]
    fn live_op_with_no_terminal_record_keeps_polling() {
        assert_eq!(
            classify_operation_complete(None, true),
            CompleteResolution::StillRunning
        );
    }

    #[test]
    fn id_in_neither_source_is_unknown_not_a_hang() {
        assert_eq!(classify_operation_complete(None, false), CompleteResolution::Unknown);
    }

    #[test]
    fn idle_iff_nothing_running_or_queued() {
        // Empty registry is idle.
        assert!(operations_are_idle(&[]));
        // A running or queued op blocks idle.
        assert!(!operations_are_idle(&[LifecycleStatus::Running]));
        assert!(!operations_are_idle(&[LifecycleStatus::Queued]));
        assert!(!operations_are_idle(&[
            LifecycleStatus::Paused,
            LifecycleStatus::Running
        ]));
        // A lone paused op is idle: it's parked, so requiring it to drain would hang forever.
        assert!(operations_are_idle(&[LifecycleStatus::Paused]));
    }

    /// The two readings the diagnostic line has to keep apart: "the snapshot was
    /// empty" (nothing was ever registered) and "the snapshot had rows, none of
    /// them live". An empty list rendering as nothing at all would collapse them.
    #[test]
    fn an_empty_snapshot_is_described_as_none() {
        assert_eq!(describe_operations(&[]), "none");
        assert_eq!(
            describe_operations(&[
                (OperationId::from_wire("op-a"), LifecycleStatus::Paused),
                (OperationId::from_wire("op-b"), LifecycleStatus::Done),
            ]),
            "op-a=Paused, op-b=Done"
        );
    }

    /// A move that stopped with 595 files unmoved (#2594): its ending comes first, its list after it.
    #[test]
    fn a_wait_ends_only_once_what_stayed_is_known_and_says_it() {
        let id = OperationId::from_wire("op-await-left-behind");
        terminal_ops::record(
            &id,
            SettledOp {
                operation_type: WriteOperationType::Move,
                ending: SettledEnding::Failed,
                files_done: Some(609),
                files_skipped: None,
                bytes_done: None,
                originals_kept: 0,
                error: None,
                skipped: SkipList::Pending,
                not_transferred: None,
                not_confirmed: false,
                stayed_in_source: 0,
                archive_files_left_out: 0,
            },
        );
        let (early, settling) = at_rest(terminal_ops::lookup(&id));
        assert!(early.is_none() && settling, "its list isn't in yet");

        terminal_ops::settle(
            &id,
            Some(SkippedItems {
                not_done: Some(595),
                ..SkippedItems::default()
            }),
        );
        let (ended, settling) = at_rest(terminal_ops::lookup(&id));
        assert!(!settling);
        let text = settled_text(&id, ended.as_ref(), SettledEnding::Failed);
        assert!(text.contains("609 items moved, 595 not moved."), "{text}");
    }
}
