//! Compact access to the focused pane's existing backend listing cache.

use crate::tools::from_app::from_app;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::VolumeId;
use std::collections::HashSet;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, Runtime};

use crate::tools::resources::granted::GrantedViews;
use crate::tools::{ToolCtx, ToolError, ToolResult};
use cmdr_fs::location::Location;
use cmdr_ui_state::PaneStateStore;
use cmdr_ui_state::pane_state::PaneState;

/// The most rows one listing returns, before the size cut in [`build_pane_listing`]. Both
/// cuts report through `total` / `returned` / `truncated`, never silently.
const MAX_PANE_FILES: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PaneListingSource {
    path: String,
    name: String,
    is_directory: bool,
    is_symlink: bool,
    size: Option<u64>,
    modified: Option<u64>,
}

impl PaneListingSource {
    /// A row of the pane's listing. What a link leads to is left out for a caller that doesn't read through
    /// links (`ToolCtx::reads_through_links`).
    fn of(entry: FileEntry, reads_through_links: bool) -> Self {
        Self {
            path: entry.path.wire().into_owned(),
            name: entry.listed_name().into_owned(),
            is_directory: entry.is_directory && (reads_through_links || !entry.is_symlink),
            is_symlink: entry.is_symlink,
            size: entry.size,
            modified: entry.modified_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaneListingEntry {
    /// Shown to the agent (every escape as U+FFFD); `unaddressable` marks one holding an escape.
    #[serde(serialize_with = "crate::tools::read::shown")]
    pub name: String,
    /// `true` when `name` holds an escape: act on it in the app. Absent otherwise.
    #[serde(skip_serializing_if = "crate::tools::read::is_false")]
    pub unaddressable: bool,
    #[serde(skip_serializing_if = "crate::tools::read::is_false")]
    pub is_directory: bool,
    #[serde(skip_serializing_if = "crate::tools::read::is_false")]
    pub is_symlink: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PaneListingScope {
    Selection,
    Folder,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaneListingResult {
    pub pane: String,
    /// The pane's folder: the shared parent and volume a rename proposal needs, shown
    /// (`super::shown_location`).
    #[serde(serialize_with = "super::shown_location")]
    pub location: Location,
    pub scope: PaneListingScope,
    pub total: usize,
    pub returned: usize,
    pub truncated: bool,
    pub entries: Vec<PaneListingEntry>,
}

pub(crate) fn build_pane_listing(
    pane: String,
    state: &PaneState,
    cached_entries: Vec<PaneListingSource>,
) -> Result<PaneListingResult, ToolError> {
    let volume_id = state
        .volume_id
        .clone()
        .ok_or_else(|| ToolError::internal("The focused pane's volume isn't available yet"))?;
    let (scope, entries) = if state.selection.is_empty() {
        (PaneListingScope::Folder, cached_entries)
    } else {
        // Resolved through the loaded window with the global-index conversion, or a scrolled
        // pane resolves to the wrong rows, and a rename plan gets built on them.
        let selected_paths: HashSet<_> = state
            .selected_window_rows()
            .ok_or_else(|| ToolError::internal("Some selected rows aren't available in the pane cache"))?
            .into_iter()
            .map(|entry| entry.path.as_str())
            .collect();
        let entries: Vec<_> = cached_entries
            .into_iter()
            .filter(|entry| selected_paths.contains(entry.path.as_str()))
            .collect();
        if entries.len() != selected_paths.len() {
            return Err(ToolError::internal(
                "Some selected rows no longer match the focused pane's listing",
            ));
        }
        (PaneListingScope::Selection, entries)
    };
    let total = entries.len();
    let entries: Vec<_> = entries
        .into_iter()
        .take(MAX_PANE_FILES)
        .map(|entry| PaneListingEntry {
            unaddressable: crate::tools::read::holds_escape(&entry.name),
            name: entry.name,
            is_directory: entry.is_directory,
            is_symlink: entry.is_symlink,
            size: entry.size,
            modified: entry.modified,
        })
        .collect();
    // Second cut, by SIZE: 200 rows of long names can still outgrow one tool result, and a
    // result the model can't be shown is worse than a short one.
    let entries = crate::tools::fit_to_result_budget(entries).items;
    let returned = entries.len();
    Ok(PaneListingResult {
        pane,
        location: Location {
            volume_id,
            path: state.path.clone(),
        },
        scope,
        total,
        returned,
        truncated: total > returned,
        entries,
    })
}

/// `entries` of `folder`, where the pane physically is, as a caller with a grant reads them: one outside has its name
/// and kind alone, and where the pane's order would say what's left out or what a link leads to, those come after all
/// the others, by name.
fn without_facts_outside(
    views: &GrantedViews<'_>,
    folder: &str,
    pane: &PaneState,
    entries: Vec<PaneListingSource>,
) -> Vec<PaneListingSource> {
    let order_tells = views.order_tells(pane, folder);
    let (mut own, mut others): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .map(|entry| match views.is_inside(folder, &entry.name) {
            true => entry,
            false => PaneListingSource {
                size: None,
                modified: None,
                ..entry
            },
        })
        .partition(|entry| !order_tells || !(entry.is_symlink || views.leaves_out_facts_of(folder, &entry.name)));
    others.sort_by(|a, b| a.name.cmp(&b.name));
    own.append(&mut others);
    own
}

/// `list_pane_files` always reads the currently focused pane and takes no parameters.
pub fn list_pane_files_schema() -> Value {
    serde_json::json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

pub async fn execute_list_pane_files<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, _params: &Value) -> ToolResult {
    let store = app
        .try_state::<PaneStateStore>()
        .ok_or_else(|| ToolError::internal("Pane state isn't available yet"))?;
    let pane = store.get_focused_pane();
    let state = match pane.as_str() {
        "left" => store.get_left(),
        "right" => store.get_right(),
        _ => return Err(ToolError::internal("The focused pane isn't available yet")),
    };
    ctx.refuse_if_the_pane_moved(&state.path, &[])?;
    let volume_id = state
        .volume_id
        .as_deref()
        .ok_or_else(|| ToolError::internal("The focused pane's volume isn't available yet"))?;
    let entries = cmdr_fs::app_path::app_text::parse_on_volume(&state.path)
        .ok()
        .and_then(|folder| (from_app().engines.listings)().cached_entries(&VolumeId::from_wire(volume_id), &folder))
        .ok_or_else(|| ToolError::internal("The focused pane's listing isn't available yet"))?
        .into_iter()
        .map(|entry| PaneListingSource::of(entry, ctx.reads_through_links()))
        .collect::<Vec<_>>();
    let entries = match ctx.scope() {
        Some(scope) => {
            let views = GrantedViews::open(app, ctx, scope).await?;
            without_facts_outside(&views, &views.folder_of(&state).await?, &state, entries)
        }
        None => entries,
    };
    let result = build_pane_listing(pane, &state, entries)?;
    serde_json::to_value(result).map_err(|error| ToolError::internal(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_ui_state::pane_state::PaneFileEntry;

    fn source(index: usize) -> PaneListingSource {
        PaneListingSource {
            path: format!("/shots/shot-{index}.png"),
            name: format!("shot-{index}.png"),
            is_directory: false,
            is_symlink: false,
            size: Some(index as u64),
            modified: Some(1_700_000_000 + index as u64),
        }
    }

    fn pane_file(index: usize) -> PaneFileEntry {
        PaneFileEntry {
            name: format!("shot-{index}.png"),
            path: format!("/shots/shot-{index}.png"),
            size: Some(index as u64),
            ..Default::default()
        }
    }

    #[test]
    fn folder_scope_is_compact_capped_and_carries_its_location() {
        let state = PaneState {
            path: "/shots".to_string(),
            volume_id: Some("root".to_string()),
            files: (0..205).map(pane_file).collect(),
            total_files: 205,
            ..Default::default()
        };
        let result = build_pane_listing("right".to_string(), &state, (0..205).map(source).collect()).unwrap();
        let wire = serde_json::to_value(&result).unwrap();
        assert_eq!(
            wire["location"],
            serde_json::json!({ "volumeId": "root", "path": "/shots" }),
            "the folder is a location the next tool takes as is"
        );
        assert_eq!(result.scope, PaneListingScope::Folder);
        assert_eq!(result.total, 205);
        assert_eq!(result.returned, 200);
        assert!(result.truncated);
        assert_eq!(result.entries[0].name, "shot-0.png");
    }

    /// An agent working under a grant can put a link to anywhere in its own folder, so its row says no more
    /// than that it's a link.
    #[test]
    fn a_link_row_says_what_it_leads_to_only_to_a_caller_that_reads_through_links() {
        let link = |to_folder: bool| FileEntry::test_row("link", "/shots/link", to_folder, true);
        let row = |to_folder, reads_through_links| PaneListingSource::of(link(to_folder), reads_through_links);
        assert_eq!(row(true, false), row(false, false));
        assert!(row(true, false).is_symlink);
        assert!(row(true, true).is_directory);
    }

    /// A name or folder holding an escape (built by hand) reads shown
    /// and `unaddressable`, the `location` too; a plain row carries no flag.
    #[test]
    fn an_escaped_row_reads_shown_and_unaddressable() {
        let escaped = cmdr_fs::app_path::escape_bytes(b"caf\xE9.png").into_owned();
        let state = PaneState {
            path: format!("/shots/{escaped}"),
            volume_id: Some("root".to_string()),
            total_files: 2,
            ..Default::default()
        };
        let sources = vec![
            PaneListingSource {
                path: format!("/shots/{escaped}"),
                name: escaped,
                ..source(0)
            },
            source(1),
        ];
        let wire = serde_json::to_value(build_pane_listing("left".to_string(), &state, sources).unwrap()).unwrap();
        assert_eq!(
            wire["location"],
            serde_json::json!({ "volumeId": "root", "path": "/shots/caf\u{FFFD}.png", "unaddressable": true })
        );
        assert_eq!(wire["entries"][0]["name"], serde_json::json!("caf\u{FFFD}.png"));
        assert_eq!(wire["entries"][0]["unaddressable"], serde_json::json!(true));
        assert_eq!(wire["entries"][1]["name"], serde_json::json!("shot-1.png"));
        assert!(wire["entries"][1].get("unaddressable").is_none());
    }

    #[test]
    fn a_pane_of_very_long_names_still_fits_one_tool_result() {
        use crate::tools::budget::MAX_TOOL_RESULT_TOKENS;
        use cmdr_agent_tools::estimate_serialized_tokens;

        // 200 rows is the row cap, not a size cap: names this long blow the tool-result
        // ceiling, so the size cut takes over and the counts stay honest.
        let long_name = |index: usize| format!("{}-{index}.png", "screenshot-of-something-quite-specific".repeat(4));
        let state = PaneState {
            path: "/shots".to_string(),
            volume_id: Some("root".to_string()),
            files: (0..300)
                .map(|i| PaneFileEntry {
                    name: long_name(i),
                    path: format!("/shots/{}", long_name(i)),
                    ..pane_file(i)
                })
                .collect(),
            total_files: 300,
            ..Default::default()
        };
        let sources: Vec<PaneListingSource> = (0..300)
            .map(|i| PaneListingSource {
                path: format!("/shots/{}", long_name(i)),
                name: long_name(i),
                ..source(i)
            })
            .collect();

        let result = build_pane_listing("left".to_string(), &state, sources).unwrap();
        assert_eq!(result.total, 300, "the honest denominator is every file in scope");
        assert_eq!(result.returned, result.entries.len());
        assert!(result.truncated);
        let spent: usize = result.entries.iter().map(estimate_serialized_tokens).sum();
        assert!(
            spent <= MAX_TOOL_RESULT_TOKENS,
            "the listing must fit the tool-result ceiling (spent {spent})"
        );
    }

    #[test]
    fn selection_scope_returns_only_selected_cached_rows() {
        let state = PaneState {
            path: "/shots".to_string(),
            volume_id: Some("root".to_string()),
            files: (0..5).map(pane_file).collect(),
            selection: cmdr_ui_state::pane_state::PaneSelection::rows(vec![1, 3]),
            ..Default::default()
        };
        let result = build_pane_listing("left".to_string(), &state, (0..5).map(source).collect()).unwrap();
        assert_eq!(result.scope, PaneListingScope::Selection);
        assert_eq!(
            result
                .entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["shot-1.png", "shot-3.png"]
        );
    }

    /// `selected_indices` are GLOBAL listing indices; `files` is only the loaded window from
    /// `loaded_start` (see `PaneState` and `tools::actions`'s `checked_sub(loaded_start)`).
    /// Reading the window with a global index hands a rename plan the wrong files.
    #[test]
    fn a_scrolled_pane_selects_the_rows_the_user_picked() {
        let state = PaneState {
            path: "/shots".to_string(),
            volume_id: Some("root".to_string()),
            // Global rows 100..104 are loaded; the user selected 101 and 103.
            files: (100..104).map(pane_file).collect(),
            loaded_start: 100,
            loaded_end: 104,
            selection: cmdr_ui_state::pane_state::PaneSelection::rows(vec![101, 103]),
            total_files: 5_000,
            ..Default::default()
        };
        let result = build_pane_listing("left".to_string(), &state, (100..104).map(source).collect()).unwrap();
        assert_eq!(result.scope, PaneListingScope::Selection);
        assert_eq!(
            result
                .entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["shot-101.png", "shot-103.png"]
        );
    }

    #[test]
    fn selection_scope_refuses_to_silently_drop_a_stale_selected_row() {
        let state = PaneState {
            path: "/shots".to_string(),
            volume_id: Some("root".to_string()),
            files: (0..5).map(pane_file).collect(),
            selection: cmdr_ui_state::pane_state::PaneSelection::rows(vec![1, 3]),
            ..Default::default()
        };
        assert!(build_pane_listing("left".to_string(), &state, vec![source(1)]).is_err());
    }
}
