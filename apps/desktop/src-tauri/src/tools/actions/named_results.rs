//! Files a tool names on a pane, as paths. A folder's names are its own, but search results come from
//! many folders and the mirror holds only the loaded rows, so there the window looks each name up
//! among ALL the results: with a second `notes.txt` past the loaded rows, a tool acted on the first
//! (#2284).

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

use super::{ROUND_TRIP_TIMEOUT_SECS, ToolError, mcp_round_trip_parsed, parse_mcp_ack, resolve_pane_target_paths};
use crate::tools::refusal_tokens;
use crate::ui_state::pane_state::PaneState;

/// The scheme of a search-results pane's path (`snapshot-store.svelte.ts`'s `SEARCH_RESULTS_PREFIX`).
const SEARCH_RESULTS_SCHEME: &str = "search-results://";

/// Whether the pane shows search results, whose rows come from many folders.
pub(super) fn shows_search_results(state: &PaneState) -> bool {
    state.path.starts_with(SEARCH_RESULTS_SCHEME)
}

/// The paths a pane tool acts on: [`resolve_pane_target_paths`], with `names` on search results
/// looked up among all of them. `state` is the pane's freshly flushed one.
pub(super) async fn pane_target_paths<R: Runtime>(
    app: &AppHandle<R>,
    pane: &str,
    state: &PaneState,
    names: Option<&[String]>,
) -> Result<Vec<String>, ToolError> {
    match names {
        Some(names) if !names.is_empty() && shows_search_results(state) => results_named(app, pane, names).await,
        _ => resolve_pane_target_paths(state, names),
    }
}

/// The files one name fits, as the window answers (`result-rows.ts`'s `NamedResult`): `paths` is cut,
/// `total` never is.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct NamedResult {
    total: usize,
    paths: Vec<String>,
}

async fn results_named<R: Runtime>(app: &AppHandle<R>, pane: &str, names: &[String]) -> Result<Vec<String>, ToolError> {
    let payload = json!({ "pane": pane, "names": names });
    let found = mcp_round_trip_parsed(
        app,
        "mcp-find-results",
        payload,
        ROUND_TRIP_TIMEOUT_SECS,
        parse_named_results,
    )
    .await?;
    if found.len() != names.len() {
        return Err(ToolError::internal(
            "Cmdr's window didn't say which search results have those names, so nothing happened",
        ));
    }
    let mut paths = Vec::with_capacity(names.len());
    let mut missing = Vec::new();
    for (name, result) in names.iter().zip(found) {
        match result.paths.as_slice() {
            [] => missing.push(name.as_str()),
            [path] if result.total == 1 => paths.push(path.clone()),
            several => return Err(ambiguous_name(name, result.total, several)),
        }
    }
    if !missing.is_empty() {
        return Err(ToolError::invalid_params(format!(
            "not in the search results: {}",
            missing.join(", ")
        )));
    }
    Ok(paths)
}

/// [`parse_mcp_ack`] whose `ok` carries `found`, one per name asked. An `ok` without it is an answer
/// to nothing.
fn parse_named_results(payload: &str, expected_id: &str) -> Option<Result<Vec<NamedResult>, ToolError>> {
    Some(match parse_mcp_ack(payload, expected_id)? {
        Err(refusal) => Err(refusal.into()),
        Ok(()) => serde_json::from_str::<Value>(payload)
            .ok()
            .and_then(|mut reply| serde_json::from_value(reply["found"].take()).ok())
            .ok_or_else(|| ToolError::internal("Cmdr's window answered without the search results it was asked for")),
    })
}

/// The refusal for a name `total` files have: the name alone can't say which one is meant.
pub(super) fn ambiguous_name(name: &str, total: usize, paths: &[impl AsRef<str>]) -> ToolError {
    let shown: Vec<&str> = paths.iter().map(AsRef::as_ref).collect();
    let refusal = ToolError::refused(
        refusal_tokens::AMBIGUOUS_NAME,
        format!(
            // allowed-pluralize-noun: only ever two or more
            "{total} rows are called '{name}', so nothing happened. Select the one you mean by its row number and rowRevision (cmdr://state)."
        ),
    );
    let refusal = if total > shown.len() {
        refusal.fact("total", total)
    } else {
        refusal
    };
    refusal.fact("paths", shown)
}
