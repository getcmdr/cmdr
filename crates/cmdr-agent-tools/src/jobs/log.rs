//! `operations_list` and `operations_get`: read the durable journal, filtered and paged.
//!
//! Pure reads over a short-lived read-only connection the host opens
//! ([`OperationLogReads`](crate::OperationLogReads)): the journal's writer thread owns the one
//! write connection, and reads never contend with it under WAL. No journal yet answers "no
//! history", ❌ never a refusal.
//!
//! Every classification param (`kind`, `initiator`, `executionStatus`, `rollbackState`) and every
//! field of the results crosses the wire as the typed `cmdr_operation_log::types` enums in their
//! camelCase serde form, never a hand-parsed string: input tokens match the output the results
//! already serialize.
//!
//! ❗ The answers are pinned byte for byte by the app's golden cells
//! (`tools/tests/operation_log_golden_tests.rs`), key order included.

use cmdr_operation_log::query::{self, NameFilter, NameMatch, OperationSearchFilters};
use cmdr_operation_log::store::{OperationLogStoreError, OperationRow};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, RollbackState};
use serde_json::{Value, json};

use crate::budget::fit_to_result_budget;
use crate::ctx::{CallCtx, ToolAnswer, ToolFailure};
use crate::host::Host;

/// Default op page for `operations_list`.
const DEFAULT_LIST_LIMIT: u32 = 50;
/// Default item page for `operations_get`.
const DEFAULT_ITEM_LIMIT: u32 = 200;
/// Upper bound on any page size, so a huge `limit` can't materialize an unbounded result off one
/// call.
const MAX_LIMIT: u32 = 1000;

/// The `operations_list` tool: operations from the journal, filtered and paged, newest first.
///
/// A bare (unfiltered) call reads the recent-operations feed (ordered by start time, so a
/// still-running op sorts first); any filter routes through the search query (ordered by end
/// time).
pub async fn operations_list(host: &Host, _ctx: &CallCtx, params: &Value) -> ToolAnswer {
    let (filters, limit, offset) = parse_list_filters(params)?;
    let use_recent = filters_are_empty(&filters);
    let rows = read_journal(host, Vec::new(), move |conn| {
        if use_recent {
            query::recent_operations(conn, limit, offset)
        } else {
            query::search_operations(conn, &filters, limit, offset)
        }
    })
    .await?;
    let rows = rows
        .iter()
        .map(operation_as_a_tool_says_it)
        .collect::<Result<Vec<_>, _>>()?;
    // Cut the page to what one tool result may carry (a 1000-row journal page dwarfs an agent's
    // prompt budget) and report both numbers, so the caller can page with `offset` instead of
    // losing rows silently.
    let fitted = fit_to_result_budget(rows, host.max_result_tokens());
    let (total, returned, truncated) = (fitted.total, fitted.items.len(), fitted.truncated);
    Ok(json!({
        "operations": fitted.items,
        "count": returned,
        "total": total,
        "returned": returned,
        "truncated": truncated,
    }))
}

/// The `operations_get` tool: one operation's header plus a page of its item rows (full paths,
/// per-item outcome). Its `rollbackState` is what a caller watches a rollback settle by.
pub async fn operations_get(host: &Host, _ctx: &CallCtx, params: &Value) -> ToolAnswer {
    let op_id = required_operation_id(params)?;
    let limit = parse_limit(params, "limit", DEFAULT_ITEM_LIMIT)?;
    let offset = parse_offset(params)?;
    let op_id_for_read = op_id.clone();
    let detail = read_journal(host, None, move |conn| {
        query::get_operation(conn, &op_id_for_read, limit, offset)
    })
    .await?;
    match detail {
        Some(mut detail) => {
            // Item rows carry full source and destination paths, so a 200-item page can outgrow
            // one tool result. Cut by size and report it; `totalItems` stays the honest
            // denominator and `offset` fetches the rest.
            let total = detail.total_items as usize;
            let fitted = fit_to_result_budget(std::mem::take(&mut detail.items), host.max_result_tokens());
            let returned = fitted.items.len();
            detail.items = fitted.items;
            let mut value = serde_json::to_value(&detail).map_err(|e| ToolFailure::internal(e.to_string()))?;
            value["operation"] = operation_as_a_tool_says_it(&detail.operation)?;
            value["total"] = total.into();
            value["returned"] = returned.into();
            value["truncated"] = (returned < total).into();
            Ok(value)
        }
        None => Err(ToolFailure::invalid_params(format!(
            "No operation found with id {op_id}"
        ))),
    }
}

/// One journal row as the job tools answer it, for `operation_status`'s outcome.
pub(crate) async fn journaled_operation(host: &Host, op_id: &str) -> Result<Option<OperationRow>, ToolFailure> {
    let id = op_id.to_string();
    read_journal(host, None, move |conn| {
        cmdr_operation_log::store::read_operation(conn, &id)
    })
    .await
}

/// An operation as a tool answers it: `operationId`, the name `operations_get` and
/// `operations_rollback` take, since models handed `opId` guessed wrong. The journal's own row
/// keeps `opId`, which the operation log dialog reads over IPC.
///
/// ❗ Under `preserve_order` (the app's build) `Map::remove` swap-removes, so the row's last
/// field (`devSummary`) takes `opId`'s slot. The goldens pin that order.
fn operation_as_a_tool_says_it(row: &OperationRow) -> Result<Value, ToolFailure> {
    let mut value = serde_json::to_value(row).map_err(|e| ToolFailure::internal(e.to_string()))?;
    if let Some(fields) = value.as_object_mut()
        && let Some(id) = fields.remove("opId")
    {
        fields.insert("operationId".to_string(), id);
    }
    Ok(value)
}

/// Parse `operations_list`'s filters and paging into the query API's shape, or a typed
/// `invalid_params` on a malformed value.
fn parse_list_filters(params: &Value) -> Result<(OperationSearchFilters, u32, u32), ToolFailure> {
    let filters = OperationSearchFilters {
        since: params.get("since").and_then(|v| v.as_i64()),
        until: params.get("until").and_then(|v| v.as_i64()),
        name: parse_name_filter(params)?,
        // The tool exposes a single `kind`; the query takes a set (empty means any).
        kinds: parse_enum_param::<OpKind>(params, "kind")?.into_iter().collect(),
        initiator: parse_enum_param::<Initiator>(params, "initiator")?,
        execution_status: parse_enum_param::<ExecutionStatus>(params, "executionStatus")?,
        rollback_state: parse_enum_param::<RollbackState>(params, "rollbackState")?,
    };
    let limit = parse_limit(params, "limit", DEFAULT_LIST_LIMIT)?;
    let offset = parse_offset(params)?;
    Ok((filters, limit, offset))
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
}

/// A `name` filter, defaulting to prefix match. The name is an exact or prefix match on the
/// folded item name (index-served), NOT a substring search: the schema says so, since a
/// `contains` scan isn't index-backed.
fn parse_name_filter(params: &Value) -> Result<Option<NameFilter>, ToolFailure> {
    let Some(text) = params.get("name").and_then(|v| v.as_str()) else {
        return Ok(None);
    };
    if text.is_empty() {
        return Ok(None);
    }
    let match_kind = match params.get("nameMatch").and_then(|v| v.as_str()) {
        None | Some("prefix") => NameMatch::Prefix,
        Some("exact") => NameMatch::Exact,
        Some(_) => return Err(ToolFailure::invalid_params("nameMatch must be 'exact' or 'prefix'")),
    };
    Ok(Some(NameFilter {
        text: text.to_string(),
        match_kind,
    }))
}

/// Deserialize an optional typed-enum param from its camelCase wire token. Absent or null means
/// `None`; an unrecognized token is a typed `invalid_params` (the schema's `enum` already holds
/// well-behaved callers to the set).
fn parse_enum_param<T: serde::de::DeserializeOwned>(params: &Value, key: &str) -> Result<Option<T>, ToolFailure> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value::<T>(value.clone())
            .map(Some)
            .map_err(|_| ToolFailure::invalid_params(format!("Invalid value for '{key}'"))),
    }
}

/// A page limit, clamped to [`MAX_LIMIT`]; absent means `default`.
fn parse_limit(params: &Value, key: &str, default: u32) -> Result<u32, ToolFailure> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => {
            let n = value
                .as_u64()
                .ok_or_else(|| ToolFailure::invalid_params(format!("'{key}' must be a non-negative integer")))?;
            Ok((n.min(MAX_LIMIT as u64)) as u32)
        }
    }
}

/// A paging offset; absent means 0.
fn parse_offset(params: &Value) -> Result<u32, ToolFailure> {
    match params.get("offset") {
        None | Some(Value::Null) => Ok(0),
        Some(value) => {
            let n = value
                .as_u64()
                .ok_or_else(|| ToolFailure::invalid_params("'offset' must be a non-negative integer"))?;
            Ok(n.min(u32::MAX as u64) as u32)
        }
    }
}

/// The required `operationId` param.
pub(crate) fn required_operation_id(params: &Value) -> Result<String, ToolFailure> {
    params
        .get("operationId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .ok_or_else(|| ToolFailure::invalid_params("Missing 'operationId' parameter"))
}

/// Run `read` on a fresh read-only journal connection, on the host runtime's blocking pool. No
/// journal yet yields `empty`, so a tool degrades to "no history" rather than refusing.
async fn read_journal<T, F>(host: &Host, empty: T, read: F) -> Result<T, ToolFailure>
where
    T: Send + 'static,
    F: FnOnce(&rusqlite::Connection) -> Result<T, OperationLogStoreError> + Send + 'static,
{
    let journal = std::sync::Arc::clone(
        host.log_reads()
            .ok_or_else(|| ToolFailure::unavailable("operationLog"))?,
    );
    host.runtime()
        .spawn_blocking(move || {
            let Some(conn) = journal.open_read().map_err(ToolFailure::internal)? else {
                return Ok(empty);
            };
            read(&conn).map_err(|e| ToolFailure::internal(e.to_string()))
        })
        .await
        .map_err(|e| ToolFailure::internal(e.to_string()))?
}

#[cfg(test)]
mod tests;
