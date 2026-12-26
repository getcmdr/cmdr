//! The `compare_folders` tool: two folder trees, compared the way Synchronize folders (⌘S)
//! compares them, answered as counts per verdict plus a page of rows. It reads names, sizes, and
//! dates only; bytes are `find_copies`' job (`../DETAILS.md` § The tool catalog).
//!
//! The comparison is `sync::oneshot::compare_once`: the SAME walk and `classify` the dialog's
//! sessions run, with no session kept. A walk past [`COMPARE_BUDGET`] is cancelled and answers
//! `comparison: "timedOut"` with no counts, ❌ never a partial tally: half a tree's counts would read
//! as a wrong zero. A folder one side couldn't read is `unknown`, never empty, and is counted in
//! `unreadable`.
//!
//! Each place is `path` + optional `volumeId` in, `location` out, placed by `crate::location`
//! (`../DETAILS.md` § The location contract). A place that doesn't resolve, or whose folder can't be
//! listed, is a typed miss with a `side`, an `Ok` result.

use crate::tools::from_app::from_app;
use std::time::Duration;

use cmdr_fs::volume::VolumeError;
use cmdr_sync::model::{
    ChildState, CompareBy, CompareOptions, NameFilter, NodeId, NodeKind, SyncNode, SyncSide, SyncTree, Verdict,
};
use cmdr_sync::presets::SyncLocation;
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

use super::{ToolError, ToolResult, fit_to_result_budget};
use crate::sync::app::app_sync;
use crate::sync::error::SyncError;
use crate::sync::oneshot::{OneShot, OneShotEnd, compare_once};
use crate::sync::steps::rel_path;
use crate::tools::policy::ToolCtx;
use cmdr_agent_tools::place::{
    LocationInput, LocationMissResult, MissToken, VolumeFacts, resolve, volume_not_connected,
};
use cmdr_agent_tools::zone::format_local_datetime;
use cmdr_fs::location::Location;
use cmdr_search::query::format_size;

/// How long a comparison may walk before it's cancelled. A folder pair that takes longer than this
/// is one a model should narrow (`subfolders: false`, a `filter`, a smaller folder) or hand to a
/// person's dialog, which keeps a session and shows progress.
pub(crate) const COMPARE_BUDGET: Duration = Duration::from_secs(25);

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 500;
/// How many unreadable folders the answer names; `unreadable.count` has them all.
const UNREADABLE_PATHS_SHOWN: usize = 5;

/// A parsed, defaulted `compare_folders` request.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CompareRequest {
    pub options: CompareOptions,
    /// The verdicts the row page lists; `None` is every verdict but `equal`.
    pub verdicts: Option<Vec<Verdict>>,
    pub limit: usize,
    pub offset: usize,
}

/// The wire token of a verdict, the one spelling the params and the answer share.
pub(crate) fn verdict_token(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::LeftOnly => "leftOnly",
        Verdict::RightOnly => "rightOnly",
        Verdict::Equal => "equal",
        Verdict::LeftNewer => "leftNewer",
        Verdict::RightNewer => "rightNewer",
        Verdict::Differs => "differs",
        Verdict::TypeConflict => "typeConflict",
        // A content compare is never asked of the agent, so a pending pair can't reach it; read as
        // the honest "can't tell" if one ever does.
        Verdict::Unknown | Verdict::ContentPending => "unknown",
    }
}

fn verdict_of_token(token: &str) -> Option<Verdict> {
    [
        Verdict::LeftOnly,
        Verdict::RightOnly,
        Verdict::Equal,
        Verdict::LeftNewer,
        Verdict::RightNewer,
        Verdict::Differs,
        Verdict::TypeConflict,
        Verdict::Unknown,
    ]
    .into_iter()
    .find(|v| verdict_token(*v) == token)
}

/// `compareBy`, `subfolders`, `includeHidden`, and `filter`, the options both tools share. A key not
/// given is the dialog's own default.
pub(crate) fn parse_compare_options(params: &Value) -> Result<CompareOptions, ToolError> {
    let mut options = CompareOptions::default();
    match params.get("compareBy").and_then(Value::as_str) {
        None | Some("dateAndSize") => {}
        Some("sizeOnly") => options.by = CompareBy::SizeOnly,
        Some(other) => {
            return Err(ToolError::invalid_params(format!(
                "compareBy must be 'dateAndSize' or 'sizeOnly' (got '{other}'). Comparing bytes isn't offered here."
            )));
        }
    }
    if let Some(subfolders) = params.get("subfolders").and_then(Value::as_bool) {
        options.subfolders = subfolders;
    }
    if let Some(hidden) = params.get("includeHidden").and_then(Value::as_bool) {
        options.include_hidden = hidden;
    }
    if let Some(filter) = params.get("filter") {
        options.filter = parse_filter(filter);
    }
    Ok(options)
}

fn parse_filter(filter: &Value) -> NameFilter {
    let patterns = |key: &str| -> Vec<String> {
        filter
            .get(key)
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default()
    };
    NameFilter {
        include: patterns("include"),
        exclude: patterns("exclude"),
    }
}

impl CompareRequest {
    pub(crate) fn from_params(params: &Value) -> Result<Self, ToolError> {
        let verdicts = match params.get("verdicts").and_then(Value::as_array) {
            None => None,
            Some(tokens) => {
                let mut parsed = Vec::new();
                for token in tokens.iter().filter_map(Value::as_str) {
                    parsed.push(verdict_of_token(token).ok_or_else(|| {
                        ToolError::invalid_params(format!("'{token}' isn't a verdict compare_folders lists."))
                    })?);
                }
                Some(parsed)
            }
        };
        let limit = params.get("limit").and_then(Value::as_u64).map_or(DEFAULT_LIMIT, |n| {
            usize::try_from(n).unwrap_or(MAX_LIMIT).clamp(1, MAX_LIMIT)
        });
        let offset = params
            .get("offset")
            .and_then(Value::as_u64)
            .map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX));
        Ok(Self {
            options: parse_compare_options(params)?,
            verdicts,
            limit,
            offset,
        })
    }

    fn lists(&self, verdict: Verdict) -> bool {
        match &self.verdicts {
            Some(listed) => listed.contains(&verdict),
            None => verdict != Verdict::Equal,
        }
    }
}

// ── Placing the two sides ─────────────────────────────────────────────────────

/// A side's place as the resolver put it, or the miss to answer instead.
pub(crate) enum Placed {
    Here(Location),
    Miss(Box<LocationMissResult>),
}

/// Places `params[key]` (`left` or `right`): the location contract's resolution, and a volume that
/// isn't connected is its own miss, since nothing here can read it.
pub(crate) async fn place_side(facts: &VolumeFacts, params: &Value, key: &str) -> Result<Placed, ToolError> {
    let input = params
        .get(key)
        .and_then(LocationInput::from_params)
        .ok_or_else(|| ToolError::invalid_params(format!("Missing '{key}.path'")))?;
    match resolve(facts, &input) {
        Err(miss) => Ok(Placed::Miss(Box::new(miss.into()))),
        Ok(resolved) if !resolved.live => Ok(Placed::Miss(Box::new(volume_not_connected(facts, &resolved)))),
        Ok(resolved) => Ok(Placed::Here(resolved.location)),
    }
}

/// A miss as the tool's answer, naming which side it is about.
pub(crate) fn miss_answer(side: SyncSide, miss: &LocationMissResult) -> ToolResult {
    let mut answer = serde_json::to_value(miss).map_err(|e| ToolError::internal(e.to_string()))?;
    answer["side"] = side_token(side).into();
    Ok(answer)
}

fn side_token(side: SyncSide) -> &'static str {
    match side {
        SyncSide::Left => "left",
        SyncSide::Right => "right",
    }
}

/// Both sides placed, or the first miss as the answer.
pub(crate) async fn place_both(params: &Value) -> Result<Result<(Location, Location), Value>, ToolError> {
    let facts = (from_app().volumes.facts)().await;
    let left = match place_side(&facts, params, "left").await? {
        Placed::Here(location) => location,
        Placed::Miss(miss) => return Ok(Err(miss_answer(SyncSide::Left, &miss)?)),
    };
    let right = match place_side(&facts, params, "right").await? {
        Placed::Here(location) => location,
        Placed::Miss(miss) => return Ok(Err(miss_answer(SyncSide::Right, &miss)?)),
    };
    Ok(Ok((left, right)))
}

fn sync_location(location: &Location) -> SyncLocation {
    SyncLocation {
        volume_id: location.volume_id.clone(),
        path: location.path.clone(),
    }
}

// ── The answer ────────────────────────────────────────────────────────────────

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SideBlock<'a> {
    location: &'a Location,
}

/// Items per verdict. Folders both sides hold (and that agree) aren't items: their children are
/// what differs, so a folder pair never counts twice.
// DEFAULT-OK: zero of everything is a comparison with nothing to count.
#[derive(Serialize, Default, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Counts {
    left_only: u64,
    right_only: u64,
    equal: u64,
    left_newer: u64,
    right_newer: u64,
    differs: u64,
    type_conflict: u64,
    unknown: u64,
}

impl Counts {
    fn add(&mut self, verdict: Verdict) {
        let slot = match verdict {
            Verdict::LeftOnly => &mut self.left_only,
            Verdict::RightOnly => &mut self.right_only,
            Verdict::Equal => &mut self.equal,
            Verdict::LeftNewer => &mut self.left_newer,
            Verdict::RightNewer => &mut self.right_newer,
            Verdict::Differs => &mut self.differs,
            Verdict::TypeConflict => &mut self.type_conflict,
            Verdict::Unknown | Verdict::ContentPending => &mut self.unknown,
        };
        *slot += 1;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnreadablePath {
    side: &'static str,
    path: String,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Unreadable {
    /// Every folder a side couldn't list; the rows under each read `unknown`.
    count: u64,
    /// The first few, by relative path.
    paths: Vec<UnreadablePath>,
}

/// One side of a row.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowSide {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size_human: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    modified: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    modified_human: Option<String>,
}

impl RowSide {
    fn of(node: &SyncNode) -> Self {
        Self {
            kind: match node.kind {
                NodeKind::File => "file",
                NodeKind::Dir => "folder",
                NodeKind::Symlink => "symlink",
            },
            size: node.size,
            size_human: node.size.map(format_size),
            modified: node.mtime,
            modified_human: node.mtime.map(format_local_datetime),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    /// Relative to the two folders.
    path: String,
    verdict: &'static str,
    left: Option<RowSide>,
    right: Option<RowSide>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Compared<'a> {
    comparison: &'static str,
    left: SideBlock<'a>,
    right: SideBlock<'a>,
    compare_by: &'static str,
    tolerance_secs: u64,
    subfolders: bool,
    include_hidden: bool,
    counts: Counts,
    unreadable: Unreadable,
    /// The verdicts the rows list.
    listed: Vec<&'static str>,
    rows: Vec<Row>,
    /// Rows the listed verdicts matched, before paging.
    total: usize,
    returned: usize,
    truncated: bool,
    offset: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<usize>,
}

/// Whether a pair is a folder both sides hold and agree on: no item of its own.
fn is_shared_folder(left: Option<&SyncNode>, right: Option<&SyncNode>, verdict: Verdict) -> bool {
    verdict == Verdict::Equal
        && matches!((left, right), (Some(l), Some(r)) if l.kind == NodeKind::Dir && r.kind == NodeKind::Dir)
}

fn path_of(tree: &SyncTree, node: NodeId) -> String {
    rel_path(tree, node).unwrap_or_else(|| tree.node(node).name.clone())
}

/// Counts, unreadable folders, and one page of rows, read off a finished comparison.
fn shape(done: &OneShot, request: &CompareRequest, left: &Location, right: &Location) -> ToolResult {
    let mut counts = Counts::default();
    let mut unreadable = Unreadable::default();
    let mut listed_rows: Vec<Row> = Vec::new();
    let mut total = 0usize;
    for (_, item) in done.pairs.iter() {
        let l = item.left.map(|id| (id, done.left.node(id)));
        let r = item.right.map(|id| (id, done.right.node(id)));
        for (side, tree, entry) in [(SyncSide::Left, &done.left, l), (SyncSide::Right, &done.right, r)] {
            if let Some((id, _)) = entry
                && tree.child_state(id) == ChildState::Unreadable
            {
                unreadable.count += 1;
                if unreadable.paths.len() < UNREADABLE_PATHS_SHOWN {
                    unreadable.paths.push(UnreadablePath {
                        side: side_token(side),
                        path: path_of(tree, id),
                    });
                }
            }
        }
        if is_shared_folder(l.map(|e| e.1), r.map(|e| e.1), item.verdict) {
            continue;
        }
        counts.add(item.verdict);
        if !request.lists(item.verdict) {
            continue;
        }
        total += 1;
        // Only the page's rows are built: a million-row comparison pays for what it shows.
        if total <= request.offset || listed_rows.len() >= request.limit {
            continue;
        }
        let path = match (l, r) {
            (Some((id, _)), _) => path_of(&done.left, id),
            (None, Some((id, _))) => path_of(&done.right, id),
            (None, None) => continue,
        };
        listed_rows.push(Row {
            path,
            verdict: verdict_token(item.verdict),
            left: l.map(|e| RowSide::of(e.1)),
            right: r.map(|e| RowSide::of(e.1)),
        });
    }
    let fitted = fit_to_result_budget(listed_rows);
    let returned = fitted.items.len();
    let shown_to = request.offset.saturating_add(returned);
    let more = shown_to < total;
    let options = &request.options;
    let listed = [
        Verdict::LeftOnly,
        Verdict::RightOnly,
        Verdict::Equal,
        Verdict::LeftNewer,
        Verdict::RightNewer,
        Verdict::Differs,
        Verdict::TypeConflict,
        Verdict::Unknown,
    ]
    .into_iter()
    .filter(|v| request.lists(*v))
    .map(verdict_token)
    .collect();
    let answer = Compared {
        comparison: "done",
        left: SideBlock { location: left },
        right: SideBlock { location: right },
        compare_by: match options.by {
            CompareBy::SizeOnly => "sizeOnly",
            CompareBy::DateAndSize | CompareBy::Content => "dateAndSize",
        },
        tolerance_secs: options.tolerance_secs,
        subfolders: options.subfolders,
        include_hidden: options.include_hidden,
        counts,
        unreadable,
        listed,
        rows: fitted.items,
        total,
        returned,
        truncated: more,
        offset: request.offset,
        next_offset: more.then_some(shown_to),
    };
    serde_json::to_value(answer).map_err(|e| ToolError::internal(e.to_string()))
}

/// A walk that ended without a comparison, as the answer.
fn ended(end: OneShotEnd, left: &Location, right: &Location) -> ToolResult {
    let side_place = |side: SyncSide| if side == SyncSide::Left { left } else { right };
    match end {
        OneShotEnd::TimedOut => Ok(json!({
            "comparison": "timedOut",
            "budgetSecs": COMPARE_BUDGET.as_secs(),
            "detail": "The comparison ran past its time budget, so nothing is counted. Narrow it with subfolders false, a filter, or smaller folders, or open the sync dialog for a person (propose_sync).",
        })),
        OneShotEnd::Failed(SyncError::Cancelled) => Ok(json!({ "comparison": "cancelled" })),
        OneShotEnd::Failed(SyncError::RootUnreadable { side, error }) => {
            let (token, detail) = match error {
                VolumeError::NotFound(_) => (MissToken::NotFound, "Nothing is at that path on the volume."),
                VolumeError::NotADirectory(_) => (MissToken::NotAFolder, "That path is a file, not a folder."),
                VolumeError::PermissionDenied { .. } => {
                    (MissToken::PermissionDenied, "The folder's permissions refuse the read.")
                }
                _ => (
                    MissToken::Unreachable,
                    "The volume didn't answer. It may be disconnected or slow.",
                ),
            };
            miss_answer(
                side,
                &LocationMissResult::on(side_place(side), token, detail.to_string()),
            )
        }
        OneShotEnd::Failed(SyncError::VolumeNotFound { side }) => miss_answer(
            side,
            &LocationMissResult::on(
                side_place(side),
                MissToken::Unreachable,
                "That volume isn't answering right now. It may have been disconnected.".to_string(),
            ),
        ),
        OneShotEnd::Failed(SyncError::InvalidPath { side }) => Err(ToolError::invalid_params(format!(
            "The {} path isn't a folder path Cmdr can read.",
            side_token(side)
        ))),
        OneShotEnd::Failed(SyncError::TooLarge { side }) => Ok(json!({
            "comparison": "tooLarge",
            "side": side_token(side),
            "detail": "That side holds more entries than one comparison can. Compare a smaller folder.",
        })),
        OneShotEnd::Failed(other) => Err(ToolError::internal(other.to_string())),
    }
}

/// The comparison itself, with the budget a caller names so a test can shrink it.
pub(crate) async fn run_compare(
    left: &Location,
    right: &Location,
    request: &CompareRequest,
    ctx: &ToolCtx,
    budget: Duration,
) -> ToolResult {
    let outcome = compare_once(
        &sync_location(left),
        &sync_location(right),
        &request.options,
        app_sync().runtime(),
        &ctx.cancel,
        budget,
    )
    .await;
    match outcome {
        Ok(done) => shape(&done, request, left, right),
        Err(end) => ended(end, left, right),
    }
}

/// `compare_folders`: read both folder trees and say what differs.
pub async fn execute_compare_folders<R: Runtime>(_app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    let request = CompareRequest::from_params(params)?;
    let (left, right) = match place_both(params).await? {
        Ok(places) => places,
        Err(miss) => return Ok(miss),
    };
    run_compare(&left, &right, &request, ctx, COMPARE_BUDGET).await
}

#[cfg(test)]
#[path = "compare_test.rs"]
mod tests;
