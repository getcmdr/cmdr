//! The `list_suggestions` tool: what the agent has already put in front of the user, as
//! summaries.
//!
//! `Access::Read`. It answers with sweeps and the groups inside them, each carrying a
//! `COUNT(*)` of its ops. ❌ It never returns individual ops: a group of 60 000 is
//! legitimate, and a tool that listed their paths to say "there are 60 000" would spend the
//! whole turn's budget on the answer. `get_suggestion_group` pages the ops.

use crate::from_app::from_app;
use cmdr_fs::volume::VolumeId;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager, Runtime};

use super::audience::Audience;
use crate::{ToolCtx, ToolError, ToolResult};
use cmdr_agent_tools::zone::format_local_date;
use cmdr_main_db::proposals::{GroupSummary, ProposalSweep, ServerDraft, get_sweep, list_groups};
use cmdr_main_db::types::{ProposalStatus, ProposalVerb, Reversibility};
use cmdr_main_db::{AgentDb, AgentStoreError};
use cmdr_suggested_ops::facts::RunsAs;

/// Which groups to list. Defaults to `pending` — what's waiting on the user is the question
/// nearly every call is asking.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum StatusFilter {
    #[default]
    Pending,
    Approved,
    Interrupted,
    Completed,
    Rejected,
    /// Every status, for "what have you suggested lately?".
    All,
}

impl StatusFilter {
    fn status(self) -> Option<ProposalStatus> {
        match self {
            StatusFilter::Pending => Some(ProposalStatus::Pending),
            StatusFilter::Approved => Some(ProposalStatus::Approved),
            StatusFilter::Interrupted => Some(ProposalStatus::Interrupted),
            StatusFilter::Completed => Some(ProposalStatus::Completed),
            StatusFilter::Rejected => Some(ProposalStatus::Rejected),
            StatusFilter::All => None,
        }
    }

    fn token(self) -> &'static str {
        match self.status() {
            Some(status) => status.as_token(),
            None => "all",
        }
    }
}

/// One group, as a summary. Counts only: the ops themselves are a page away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupSummaryOut {
    pub group_id: i64,
    /// The sweep this group belongs to. Amending it later takes both ids, so the pair
    /// travels together wherever a group is read.
    pub sweep_id: i64,
    pub verb: ProposalVerb,
    pub status: ProposalStatus,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    pub source_volume_id: VolumeId,
    /// The shared destination folder, the rename parent, or the archive path. Absent for
    /// trash and delete, which bind no target at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    /// How far this group could be taken back if the user approves it: a fact the review
    /// dialog discloses, never a reason anything refuses the group.
    pub reversible: Reversibility,
    /// What this group would run as if the user approves it, when that isn't its verb, read now
    /// from its source volume (`permanentDelete`: a trash group on a volume with no Trash, which
    /// the user approves as a permanent delete). The same answer the review dialog shows
    /// (`cmdr_suggested_ops::facts`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runs_as: Option<RunsAs>,
    /// Ops in the live set. This is what would run.
    pub op_count: u64,
    /// Ops the user deselected. Their rows stay, so the record says what was offered.
    #[serde(skip_serializing_if = "is_zero")]
    pub excluded_op_count: u64,
    /// Ops another suggestion took over: a newer one names the same file, or one that ran
    /// already moved it. They never run.
    #[serde(skip_serializing_if = "is_zero")]
    pub taken_over_op_count: u64,
    /// True when a pattern produced this group. Its `displayName` IS that pattern.
    #[serde(skip_serializing_if = "crate::read::is_false")]
    pub from_selector: bool,
    /// What an `addServer` / `editServer` group would save. Such a group has no ops, so its
    /// `opCount` is 0 and this is the whole proposal. Never a secret: a draft has no field for
    /// one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<ServerOut>,
}

/// A server group's draft as the model reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerOut {
    #[serde(flatten)]
    pub draft: ServerDraft,
    /// The saved place an edit changes; absent for an add.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editing: Option<VolumeId>,
}

/// A draft without what an SSH name stands for. The model knows the name, since it picked it; the
/// address, account, and key file behind it are for the card alone.
fn as_the_model_reads_it(draft: ServerDraft) -> ServerDraft {
    if draft.ssh_host.is_none() {
        return draft;
    }
    ServerDraft {
        host: None,
        port: None,
        username: None,
        key_file: None,
        ..draft
    }
}

fn is_zero(count: &u64) -> bool {
    *count == 0
}

/// One sweep: one agent wake's output, with the groups of it that matched the filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SweepOut {
    pub sweep_id: i64,
    pub created_at: i64,
    /// The date spelled out, because the model can't turn an epoch into one reliably.
    pub created_at_human: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    pub groups: Vec<GroupSummaryOut>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ListSuggestionsResult {
    /// The filter that was applied, echoed so the model states what it looked at.
    pub status: String,
    pub sweeps: Vec<SweepOut>,
    /// Groups matching the filter, in total.
    pub total: usize,
    /// Groups in this answer.
    pub returned: usize,
    /// True when the answer left groups out. Say "returned of total" when it is.
    pub truncated: bool,
}

pub(crate) fn list_suggestions_schema() -> Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "status": {
                "type": "string",
                "enum": ["pending", "approved", "interrupted", "completed", "rejected", "all"],
                "description": "Default pending: still waiting on the user. interrupted: the app restarted mid-execution, so the user decides again."
            }
        },
        "additionalProperties": false
    })
}

pub(crate) async fn execute_list_suggestions<R: Runtime>(
    app: &AppHandle<R>,
    ctx: &ToolCtx,
    params: &Value,
) -> ToolResult {
    let filter = filter_of(params)?;
    let audience = Audience::of(ctx.caller().initiator());
    let db_path = app
        .try_state::<AgentDb>()
        .ok_or_else(|| ToolError::internal("Cmdr's suggestion store isn't open yet."))?
        .db_path()
        .to_path_buf();

    let result = tokio::task::spawn_blocking(move || {
        let conn = cmdr_main_db::open_read_connection(&db_path)?;
        list_from(&conn, filter, audience)
    })
    .await
    .map_err(|e| ToolError::internal(e.to_string()))?
    .map_err(|e| ToolError::internal(e.to_string()))?;
    serde_json::to_value(&result).map_err(|e| ToolError::internal(e.to_string()))
}

fn filter_of(params: &Value) -> Result<StatusFilter, ToolError> {
    match params.get("status") {
        Some(value) => serde_json::from_value(value.clone()).map_err(|_| {
            ToolError::invalid_params("status must be pending, approved, interrupted, completed, rejected, or all.")
        }),
        None => Ok(StatusFilter::default()),
    }
}

fn list_from(
    conn: &Connection,
    filter: StatusFilter,
    audience: Audience,
) -> Result<ListSuggestionsResult, AgentStoreError> {
    let groups: Vec<GroupSummaryOut> = groups_for(conn, filter.status(), audience)?
        .into_iter()
        .map(to_group_summary)
        .collect();
    // Cut to what one tool result may carry BEFORE reading sweeps, so a long backlog
    // costs a handful of header reads rather than one per group.
    let fitted = crate::fit_to_result_budget(groups);
    let mut sweeps = Vec::new();
    for set_id in distinct_set_ids(&fitted.items) {
        if let Some(sweep) = get_sweep(conn, set_id)? {
            sweeps.push(sweep);
        }
    }
    Ok(shape_list(
        filter.token(),
        fitted.items,
        fitted.total,
        fitted.truncated,
        &sweeps,
    ))
}

/// `list_suggestions` for the agent, over a store of the caller's own.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn list_over(conn: &Connection, params: &Value) -> ToolResult {
    let audience = Audience::of(cmdr_operation_log::types::Initiator::Agent);
    let result = list_from(conn, filter_of(params)?, audience).map_err(|e| ToolError::internal(e.to_string()))?;
    serde_json::to_value(&result).map_err(|e| ToolError::internal(e.to_string()))
}

/// The groups in `status` this caller may know about: dropped before anything counts them.
pub(super) fn groups_for(
    conn: &Connection,
    status: Option<ProposalStatus>,
    audience: Audience,
) -> Result<Vec<GroupSummary>, AgentStoreError> {
    let mut groups = list_groups(conn, status)?;
    groups.retain(|summary| audience.may_know_of(summary.server.as_ref()));
    Ok(groups)
}

/// The set ids of a group page, in the order the groups appear (newest sweep first).
fn distinct_set_ids(groups: &[GroupSummaryOut]) -> Vec<i64> {
    let mut ids: Vec<i64> = Vec::new();
    for group in groups {
        if !ids.contains(&group.sweep_id) {
            ids.push(group.sweep_id);
        }
    }
    ids
}

/// Nest the group summaries under their sweeps, keeping the order they arrived in (newest
/// first). Pure, so the shape is testable without a database.
///
/// A group whose sweep couldn't be read is dropped rather than shown parentless: the sweep
/// is what dates a suggestion, and an undated one reads as new.
pub(super) fn shape_list(
    status: &str,
    groups: Vec<GroupSummaryOut>,
    total: usize,
    truncated: bool,
    sweeps: &[ProposalSweep],
) -> ListSuggestionsResult {
    let mut out: Vec<SweepOut> = Vec::new();
    let mut returned = 0;
    for group in groups {
        let set_id = group.sweep_id;
        let Some(sweep) = sweeps.iter().find(|sweep| sweep.id == set_id) else {
            continue;
        };
        returned += 1;
        match out.iter_mut().find(|existing| existing.sweep_id == set_id) {
            Some(existing) => existing.groups.push(group),
            None => out.push(SweepOut {
                sweep_id: sweep.id,
                created_at: sweep.created_at,
                created_at_human: format_local_date(sweep.created_at.max(0) as u64),
                rationale: sweep.rationale.clone(),
                groups: vec![group],
            }),
        }
    }
    ListSuggestionsResult {
        status: status.to_string(),
        sweeps: out,
        total,
        returned,
        truncated,
    }
}

/// One stored group header plus its counts, as the model reads it.
pub fn to_group_summary(summary: GroupSummary) -> GroupSummaryOut {
    let GroupSummary {
        group,
        live_op_count,
        total_op_count,
        retired_op_count,
        server,
    } = summary;
    let runs_as = (from_app().suggestions.source_runs_as)(group.verb, &group.source_volume_id);
    GroupSummaryOut {
        group_id: group.id,
        sweep_id: group.set_id,
        verb: group.verb,
        status: group.status,
        display_name: group.display_name,
        rationale: group.rationale,
        source_volume_id: group.source_volume_id.clone(),
        destination: group.destination.map(|path| path.wire().into_owned()),
        runs_as,
        reversible: group.reversible,
        op_count: live_op_count,
        excluded_op_count: total_op_count
            .saturating_sub(live_op_count)
            .saturating_sub(retired_op_count),
        taken_over_op_count: retired_op_count,
        from_selector: group.selector.is_some(),
        server: server.map(|proposal| ServerOut {
            draft: as_the_model_reads_it(proposal.draft),
            editing: proposal.edit.map(|edit| edit.editing),
        }),
    }
}
