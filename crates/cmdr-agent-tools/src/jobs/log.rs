//! `operations_list` and `operations_get`: read the durable journal, filtered and paged.
//!
//! Pure reads over a short-lived read-only connection the host opens
//! ([`OperationLogReads`](crate::OperationLogReads)): the journal's writer thread owns the one
//! write connection, and reads never contend with it under WAL. No journal yet answers "no
//! history", ❌ never a refusal.
//!
//! Every classification param (`kind`, `initiator`, `executionStatus`, `rollbackState`) is one of
//! the tool's own `*Filter` enums, whose camelCase tokens a cell pins to the engine enums' wire
//! spelling (and one way, every engine variant to a filter), so input tokens match the output the
//! results already serialize. A `since`, `until`, or `name` of the wrong type, and a `nameMatch`
//! without a `name`, refuse as `invalidParams`; the old parser ignored them.
//!
//! ❗ The answers are pinned byte for byte by the app's golden cells
//! (`apps/desktop/src-tauri/src/tool_cells/tests/operation_log_golden_tests.rs`), key order included.

use std::sync::Arc;

use cmdr_fs::byte_size::format_size;
use cmdr_operation_log::query::{self, NameFilter, NameMatch, OperationItemView, OperationSearchFilters};
use cmdr_operation_log::store::OperationRow;
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId, RollbackState};
use cmdr_search::translate::LocalDays;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::journal::read_journal;
use super::not_transferred::not_transferred_json;
use super::own::may_hear_of;
use crate::budget::fit_to_result_budget;
use crate::ctx::{CallCtx, ToolAnswer};
use crate::host::Host;
use crate::json::{self, wire};
use crate::tool::{Failure, NoRefusal, Tool, WireRefusal};

/// Default op page for `operations_list`.
const DEFAULT_LIST_LIMIT: u32 = 50;
/// Default item page for `operations_get`.
const DEFAULT_ITEM_LIMIT: u32 = 200;
/// Upper bound on any page size, so a huge `limit` can't materialize an unbounded result off one
/// call.
const MAX_LIMIT: u32 = 1000;

// How `operations_list` matches `name`. (Plain comments here: a doc comment on an enum would
// become its field's description on the wire.)
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum NameMatchToken {
    Exact,
    Prefix,
}

// `operations_list`'s `kind` filter: the tool's own tokens, never the engine's enum.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum KindFilter {
    Copy,
    Move,
    Delete,
    Trash,
    Rename,
    CreateFolder,
    CreateFile,
    ArchiveEdit,
    Tag,
    Attributes,
    Edit,
}

impl KindFilter {
    fn engine(self) -> OpKind {
        match self {
            Self::Copy => OpKind::Copy,
            Self::Move => OpKind::Move,
            Self::Delete => OpKind::Delete,
            Self::Trash => OpKind::Trash,
            Self::Rename => OpKind::Rename,
            Self::CreateFolder => OpKind::CreateFolder,
            Self::CreateFile => OpKind::CreateFile,
            Self::ArchiveEdit => OpKind::ArchiveEdit,
            Self::Tag => OpKind::Tag,
            Self::Attributes => OpKind::Attributes,
            Self::Edit => OpKind::Edit,
        }
    }
}

// `operations_list`'s `initiator` filter.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum InitiatorFilter {
    User,
    AiClient,
    Agent,
    AgentEdited,
}

impl InitiatorFilter {
    fn engine(self) -> Initiator {
        match self {
            Self::User => Initiator::User,
            Self::AiClient => Initiator::AiClient,
            Self::Agent => Initiator::Agent,
            Self::AgentEdited => Initiator::AgentEdited,
        }
    }
}

// `operations_list`'s `executionStatus` filter.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ExecutionStatusFilter {
    Queued,
    Running,
    Done,
    // ❗ Not in the schema an agent reads: the app stops at a failure, so no operation of its ends like this.
    #[schemars(skip)]
    PartlyDone,
    Failed,
    Canceled,
}

impl ExecutionStatusFilter {
    fn engine(self) -> ExecutionStatus {
        match self {
            Self::Queued => ExecutionStatus::Queued,
            Self::Running => ExecutionStatus::Running,
            Self::Done => ExecutionStatus::Done,
            Self::PartlyDone => ExecutionStatus::PartlyDone,
            Self::Failed => ExecutionStatus::Failed,
            Self::Canceled => ExecutionStatus::Canceled,
        }
    }
}

// `operations_list`'s `rollbackState` filter.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RollbackStateFilter {
    NotRollbackable,
    Rollbackable,
    RollingBack,
    RolledBack,
    PartiallyRolledBack,
}

impl RollbackStateFilter {
    fn engine(self) -> RollbackState {
        match self {
            Self::NotRollbackable => RollbackState::NotRollbackable,
            Self::Rollbackable => RollbackState::Rollbackable,
            Self::RollingBack => RollbackState::RollingBack,
            Self::RolledBack => RollbackState::RolledBack,
            Self::PartiallyRolledBack => RollbackState::PartiallyRolledBack,
        }
    }
}

/// `operations_list`'s request.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OperationsListRequest {
    /// Start time at or after this (Unix seconds, as startedAt is).
    pub(crate) since: Option<i64>,
    /// Start time at or before this (Unix seconds, as startedAt is).
    pub(crate) until: Option<i64>,
    /// Item name to match (case- and Unicode-folded), exact or prefix per nameMatch; not a
    /// substring search.
    pub(crate) name: Option<String>,
    /// Default prefix.
    pub(crate) name_match: Option<NameMatchToken>,
    pub(crate) kind: Option<KindFilter>,
    pub(crate) initiator: Option<InitiatorFilter>,
    pub(crate) execution_status: Option<ExecutionStatusFilter>,
    pub(crate) rollback_state: Option<RollbackStateFilter>,
    /// Default 50, max 1000; a page may come back shorter, with returned, total, and truncated;
    /// use offset for the rest.
    pub(crate) limit: Option<u64>,
    /// Operations to skip.
    pub(crate) offset: Option<u64>,
    /// true adds exact bytes and timestamps to rounded sizes and dates.
    #[expect(
        dead_code,
        reason = "every answer holds both; it tells the in-app model's compact rows which to keep"
    )]
    pub(crate) exact: Option<bool>,
}

/// `operations_get`'s request.
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OperationsGetRequest {
    /// The operation's id, as given by operations_list, a copy/move/delete response,
    /// cmdr://state operations, or the queue tool.
    pub(crate) operation_id: String,
    /// Default 200, max 1000; a page may come back shorter, with returned, total, and truncated;
    /// use offset for the rest.
    pub(crate) limit: Option<u64>,
    /// Item rows to skip.
    pub(crate) offset: Option<u64>,
}

/// What `operations_get` refuses.
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "refusal", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum LogRefusal {
    /// No journal row with this id.
    UnknownOperation { operation_id: String },
}

impl WireRefusal for LogRefusal {
    fn message(&self) -> String {
        match self {
            Self::UnknownOperation { operation_id } => format!("No operation found with id {operation_id}"),
        }
    }

    fn every_variant() -> Vec<Self> {
        vec![Self::UnknownOperation {
            operation_id: "op-1".to_string(),
        }]
    }
}

/// How many of an operation's items its `operations_list` row names. `itemCount` says how many
/// it did, and `operations_get` has them all.
const NAMED_ITEMS: u32 = 3;

/// One operation as `operations_list` answers it: the journal's row, its first items, and the
/// calendar its times are spoken on.
pub(crate) struct ListedOperation {
    row: OperationRow,
    first_items: Vec<OperationItemView>,
    days: Arc<dyn LocalDays + Send + Sync>,
}

impl ListedOperation {
    /// The row, its numbers spoken, and what it worked on: `from` and `to` are the first item's
    /// folders, `names` the first items in that folder, and `newNames` what they became when that
    /// isn't the same. An operation that journaled no items has none of the four, but for one a crash cut off,
    /// whose lone item is in `names`.
    fn as_the_tool_says_it(&self) -> Value {
        let mut value = operation_as_a_tool_says_it(&self.row);
        let Some(fields) = value.as_object_mut() else {
            return value;
        };
        let mut say = |key: &str, said: Value| fields.insert(key.to_string(), said);
        say("startedAtHuman", minute(self.days.as_ref(), self.row.started_at).into());
        if let Some(ended) = self.row.ended_at {
            say("endedAtHuman", minute(self.days.as_ref(), ended).into());
        }
        say("bytesTotalHuman", format_size(self.row.bytes_total).into());
        let Some((from, _)) = self.first_items.first().and_then(|item| split(&item.source_path)) else {
            // One a crash cut off in its first item recorded none, but the journal knows what it was on.
            let cut_off = self.row.cut_off.as_ref().filter(|job| !job.in_sync);
            if let Some(name) = cut_off.and_then(|job| job.name.as_deref()) {
                say("names", vec![shown_text(name)].into());
            }
            return value;
        };
        say("from", shown_text(from).into());
        let to = self.first_items[0].dest_path.as_deref().and_then(split);
        if let Some((to, _)) = to {
            say("to", shown_text(to).into());
        }
        let items: Vec<(&str, Option<&str>)> = self
            .first_items
            .iter()
            .filter_map(|item| {
                let (folder, name) = split(&item.source_path)?;
                let new_name = item.dest_path.as_deref().and_then(split).map(|(_, name)| name);
                (folder == from).then_some((name, new_name))
            })
            .collect();
        say("names", items.iter().map(|(name, _)| shown_text(name)).collect());
        if items.iter().any(|(name, new)| new.is_some_and(|new| new != *name)) {
            say(
                "newNames",
                items
                    .iter()
                    .map(|(name, new)| shown_text(new.unwrap_or(name)))
                    .collect(),
            );
        }
        value
    }
}

/// A path's folder and last name; the root's own items keep `/` as their folder.
fn split(path: &str) -> Option<(&str, &str)> {
    let (folder, name) = path.rsplit_once('/')?;
    Some((if folder.is_empty() { "/" } else { folder }, name))
}

/// A path's or name's text as an agent reads it (`crate::shown`).
fn shown_text(text: &str) -> String {
    cmdr_fs::app_path::shown_name(text).into()
}

/// Unix seconds, the journal's clock, as `2026-12-20 14:03` on the person's calendar.
fn minute(days: &(dyn LocalDays + Send + Sync), at_secs: i64) -> String {
    let at = days.local_at(u64::try_from(at_secs).unwrap_or(0));
    format!("{} {:02}:{:02}", at.date(), at.hour(), at.minute())
}

/// The `operations_list` tool: operations from the journal, filtered and paged, newest first.
///
/// A bare (unfiltered) call reads the recent-operations feed (ordered by start time, so a
/// still-running op sorts first); any filter routes through the search query (ordered by end
/// time).
pub(crate) struct OperationsListTool;

impl Tool for OperationsListTool {
    type Request = OperationsListRequest;
    type Answer = Vec<ListedOperation>;
    type Refusal = NoRefusal;

    async fn run(
        host: &Host,
        call: &CallCtx,
        request: OperationsListRequest,
    ) -> Result<Vec<ListedOperation>, Failure<NoRefusal>> {
        let (mut filters, limit, offset) = list_filters(&request);
        if call.scope.is_some() {
            // An agent under a grant hears of its own operations. One with no identity has none.
            let Some(agent) = &call.agent else {
                return Ok(Vec::new());
            };
            filters.agent_id = Some(agent.id.to_string());
        }
        let use_recent = filters_are_empty(&filters);
        let days = host.days_arc();
        read_journal(host, Vec::new(), move |conn| {
            let rows = if use_recent {
                query::recent_operations(conn, limit, offset)
            } else {
                query::search_operations(conn, &filters, limit, offset)
            }?;
            rows.into_iter()
                .map(|row| {
                    Ok(ListedOperation {
                        first_items: query::get_operation(
                            conn,
                            &OperationId::from_wire(row.op_id.as_str()),
                            NAMED_ITEMS,
                            0,
                        )?
                        .map(|detail| detail.items)
                        .unwrap_or_default(),
                        row,
                        days: Arc::clone(&days),
                    })
                })
                .collect()
        })
        .await
    }

    fn shape(rows: Vec<ListedOperation>, budget: usize) -> Value {
        let rows: Vec<Value> = rows.iter().map(ListedOperation::as_the_tool_says_it).collect();
        // Cut the page to what one tool result may carry (a 1000-row journal page dwarfs an agent's
        // prompt budget) and report both numbers, so the caller can page with `offset` instead of
        // losing rows silently.
        let fitted = fit_to_result_budget(rows, budget);
        let (total, returned, truncated) = (fitted.total, fitted.items.len(), fitted.truncated);
        json!({
            "operations": fitted.items,
            "count": returned,
            "total": total,
            "returned": returned,
            "truncated": truncated,
        })
    }
}

/// The `operations_get` tool: one operation's header plus a page of its item rows (full paths,
/// per-item outcome). Its `rollbackState` is what a caller watches a rollback settle by.
pub(crate) struct OperationsGetTool;

impl Tool for OperationsGetTool {
    type Request = OperationsGetRequest;
    type Answer = query::OperationDetail;
    type Refusal = LogRefusal;

    async fn run(
        host: &Host,
        call: &CallCtx,
        request: OperationsGetRequest,
    ) -> Result<query::OperationDetail, Failure<LogRefusal>> {
        if request.operation_id.is_empty() {
            return Err(Failure::InvalidParam {
                field: "operationId",
                takes: Some("an operation id"),
            });
        }
        let limit = page_limit(request.limit, DEFAULT_ITEM_LIMIT);
        let offset = page_offset(request.offset);
        let unknown = |operation_id| Failure::Tool(LogRefusal::UnknownOperation { operation_id });
        let op_id = OperationId::from_wire(request.operation_id.as_str());
        if !may_hear_of(host, call, &op_id).await {
            return Err(unknown(request.operation_id));
        }
        let detail = read_journal(host, None, move |conn| {
            query::get_operation(conn, &op_id, limit, offset)
        })
        .await?;
        detail.ok_or_else(|| unknown(request.operation_id))
    }

    fn shape(mut detail: query::OperationDetail, budget: usize) -> Value {
        // Item rows carry full source and destination paths, so a 200-item page can outgrow
        // one tool result. Cut by size and report it; `totalItems` stays the honest
        // denominator and `offset` fetches the rest.
        let total = detail.total_items as usize;
        let not_transferred = detail.not_transferred.take();
        // The list of what stayed is what the call may be about, and the rows have an `offset` for the rest.
        let not_transferred = not_transferred.map(|list| not_transferred_json(&list, budget / 2));
        let left = if not_transferred.is_some() { budget / 2 } else { budget };
        let fitted = fit_to_result_budget(std::mem::take(&mut detail.items), left);
        let returned = fitted.items.len();
        detail.items = fitted.items;
        let mut value = wire(&detail);
        // No agent gets the Retry's link, and the list only of an operation that has one. ❗ Before anything
        // joins, last field first: a removed one's place goes to the last.
        if let Some(fields) = value.as_object_mut() {
            fields.remove("retriedAs");
            fields.remove("notTransferred");
        }
        value["operation"] = operation_as_a_tool_says_it(&detail.operation);
        value["total"] = total.into();
        value["returned"] = returned.into();
        value["truncated"] = (returned < total).into();
        if let Some(list) = not_transferred {
            value["notTransferred"] = list;
        }
        value
    }
}

/// The `operations_list` tool's handler.
pub async fn operations_list(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<OperationsListTool>(host, ctx, params).await
}

/// The `operations_get` tool's handler.
pub async fn operations_get(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<OperationsGetTool>(host, ctx, params).await
}

/// One operation as the journal has it, without its item rows, for `operation_status`'s outcome.
pub(crate) async fn journaled_operation<R: Send + 'static>(
    host: &Host,
    op_id: &OperationId,
) -> Result<Option<query::OperationDetail>, Failure<R>> {
    let id = op_id.clone();
    read_journal(host, None, move |conn| query::get_operation(conn, &id, 0, 0)).await
}

/// An operation as a tool answers it: `operationId`, the name `operations_get` and
/// `operations_rollback` take, since models handed `opId` guessed wrong. The journal's own row
/// keeps `opId`, which the operation log dialog reads over IPC.
///
/// `agent` is said only of an operation credited to one: its `name` is the OS's, `verified` how
/// far to trust it, and `clientName` only what the agent calls itself.
///
/// ❗ Under `preserve_order` (the app's build) `Map::remove` swap-removes, so the row's last
/// field (`devSummary`) takes `opId`'s slot. The goldens pin that order.
fn operation_as_a_tool_says_it(row: &OperationRow) -> Value {
    let mut value = wire(row);
    // For a person's list: a tool has every name in `names` or the items. ❗ First, while they're the last fields.
    if let Some(fields) = value.as_object_mut() {
        fields.remove("cutOff");
        fields.remove("editedIn");
        fields.remove("editedFile");
    }
    if row.agent.is_none()
        && let Some(fields) = value.as_object_mut()
    {
        fields.remove("agent");
    }
    if let Some(fields) = value.as_object_mut()
        && let Some(id) = fields.remove("opId")
    {
        fields.insert("operationId".to_string(), id);
    }
    value
}

/// `operations_list`'s filters and paging in the query API's shape.
fn list_filters(request: &OperationsListRequest) -> (OperationSearchFilters, u32, u32) {
    let filters = OperationSearchFilters {
        since: request.since,
        until: request.until,
        name: name_filter(request),
        // The tool exposes a single `kind`; the query takes a set (empty means any).
        kinds: request.kind.map(KindFilter::engine).into_iter().collect(),
        initiator: request.initiator.map(InitiatorFilter::engine),
        execution_status: request.execution_status.map(ExecutionStatusFilter::engine),
        rollback_state: request.rollback_state.map(RollbackStateFilter::engine),
        // A caller working under a grant gets its own (`run` adds it).
        agent_id: None,
    };
    (
        filters,
        page_limit(request.limit, DEFAULT_LIST_LIMIT),
        page_offset(request.offset),
    )
}

/// Whether no filter is set: the bare-list case that reads the recent feed.
fn filters_are_empty(f: &OperationSearchFilters) -> bool {
    f.since.is_none()
        && f.until.is_none()
        && f.name.is_none()
        && f.kinds.is_empty()
        && f.initiator.is_none()
        && f.execution_status.is_none()
        && f.rollback_state.is_none()
        && f.agent_id.is_none()
}

/// A `name` filter, defaulting to prefix match. The name is an exact or prefix match on the
/// folded item name (index-served), NOT a substring search: the schema says so, since a
/// `contains` scan isn't index-backed.
fn name_filter(request: &OperationsListRequest) -> Option<NameFilter> {
    let text = request.name.as_deref().filter(|text| !text.is_empty())?;
    let match_kind = match request.name_match {
        None | Some(NameMatchToken::Prefix) => NameMatch::Prefix,
        Some(NameMatchToken::Exact) => NameMatch::Exact,
    };
    Some(NameFilter {
        text: text.to_string(),
        match_kind,
    })
}

/// A page limit, clamped to [`MAX_LIMIT`] (a clamp stays a clamp: a narrow type would start
/// refusing); absent means `default`.
fn page_limit(limit: Option<u64>, default: u32) -> u32 {
    limit.map_or(default, |n| n.min(MAX_LIMIT as u64) as u32)
}

/// A paging offset; absent means 0.
fn page_offset(offset: Option<u64>) -> u32 {
    offset.map_or(0, |n| n.min(u32::MAX as u64) as u32)
}

#[cfg(test)]
mod tests;
