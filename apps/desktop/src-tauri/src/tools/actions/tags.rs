//! The `tag` tool: set, toggle, or clear macOS Finder color tags on files; add or remove named
//! tags; rename a tag across a folder (the managed operation the rename dialog starts).
//!
//! Thin adapter over the app's tag writes (`host_wiring/tools/tags/`), the same
//! primitives the context-menu tag toggle uses. It resolves target paths off the
//! pane state (names, else the pane's selection, via `pane_target_paths`), then
//! patches the cached listing so the panes re-render the colored dots (reusing
//! `Listings::apply_row_facts` (`RowFacts::Tags`), the enrich path).
//!
//! What it changed is journaled as one `tag` operation credited to the caller
//! (`ctx.caller().initiator()`), so `operations_rollback` puts each file's prior tags back.
//!
//! macOS-only: Finder tags don't exist elsewhere, so off macOS it returns a clean
//! not-supported error.

#[cfg(target_os = "macos")]
use crate::tools::from_app::{TagEdits, TagWriteAsk, TagsLeftAlone, from_app};
use serde_json::Value;
#[cfg(target_os = "macos")]
use serde_json::json;
use tauri::{AppHandle, Runtime};

use super::{ToolError, ToolResult};
use crate::tools::policy::ToolCtx;

pub async fn execute_tag<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, ctx, params);
        Err(ToolError::internal("Finder tags are only supported on macOS"))
    }
    #[cfg(target_os = "macos")]
    {
        execute_tag_macos(app, ctx, params).await
    }
}

#[cfg(target_os = "macos")]
#[path = "tags_named.rs"]
mod named;

/// The color actions.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
enum Verb {
    Set,
    Toggle,
    Clear,
}

#[cfg(target_os = "macos")]
async fn execute_tag_macos<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    let action = params
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'action' parameter"))?;
    let verb = match action {
        "set" => Verb::Set,
        "toggle" => Verb::Toggle,
        "clear" => Verb::Clear,
        "add" | "remove" => return named::execute_named(app, ctx, params, action).await,
        "rename" => return named::execute_rename(app, ctx, params).await,
        _ => {
            return Err(ToolError::invalid_params(format!(
                "action must be 'set', 'toggle', 'clear', 'add', 'remove', or 'rename' (got '{action}')"
            )));
        }
    };

    let colors = parse_colors(params)?;
    if action != "clear" && colors.is_empty() {
        return Err(ToolError::invalid_params(format!(
            "'{action}' requires a non-empty 'colors' array (for example [\"red\", \"blue\"])"
        )));
    }

    let names = crate::tools::params::string_list_param(params, "names")?;

    // Resolution reads PaneStateStore, so flush the FE's pending push first (the
    // `move_cursor` / `select` freshness, without moving the cursor): otherwise a
    // tag right after a bare `nav` could resolve a same-named file from the pane's
    // previous directory.
    let pane = super::required_pane_param(params)?.to_string();
    super::flush_pane_state(app, &pane).await?;
    let (_pane, state) = super::target_pane_state(app, params)?;
    if names.is_none() {
        super::refuse_without_selection(&state, &pane, "tag")?;
    }
    let paths = super::pane_target_paths(app, &pane, &state, names.as_deref()).await?;
    // This writes with nobody asked, and the selection or the folder can have changed since it was judged.
    ctx.refuse_if_the_pane_moved(&state.path, &paths)?;

    let edits = match verb {
        Verb::Set => TagEdits::Set(colors),
        Verb::Toggle => TagEdits::Toggle(colors),
        Verb::Clear => TagEdits::Clear,
    };
    let written = (from_app().tags.write)(TagWriteAsk {
        volume_id: state.volume_id.clone(),
        paths: paths.clone(),
        edits,
        initiator: ctx.caller().initiator(),
    })
    .await;
    let applied = written.applied.map_err(|e| {
        let what = match verb {
            Verb::Set => "Couldn't set tags",
            Verb::Toggle => "Couldn't toggle tag",
            Verb::Clear => "Couldn't clear tags",
        };
        ToolError::internal(format!("{what}: {e}"))
    });
    let operation_id = written.operation_id;
    if let Some(operation_id) = &operation_id {
        crate::tools::hosted::operation_credit::credit_to_caller(ctx, operation_id);
    }
    let outcome = applied?;
    refresh_listing_tags(&state, outcome.updates);

    // Flush the pane's MCP state so the `[tags:…]` marker shows in cmdr://state
    // promptly instead of ~2 s later (the debounced sync). `refresh_listing_tags`
    // patched the backend the listing cache synchronously, and the FE's
    // `syncPaneStateToMcp` re-reads that cache via `getFileAt` — so the forced push
    // carries the new tags without racing the 50 ms-coalesced `directory-diff`.
    // Best-effort: the tags already landed on disk and in the cache, so a flush
    // timeout just delays the marker to the next push rather than failing the tool.
    let _ = super::flush_pane_state(app, &pane).await;

    let changed = paths.len() - outcome.skipped.len();
    tag_answer(
        action,
        &pane,
        changed,
        &skipped_note(&outcome.skipped),
        operation_id
            .as_ref()
            .map(cmdr_operation_log::types::OperationId::as_str),
    )
}

/// What the call reports. ❌ Never an `OK` on nothing done: a model reads that word as done. Every
/// path skipped (a pane on a volume that stores no tags) is a refusal, which the rail shows as not
/// having gone through. A journaled write names its operation, so the caller can undo it with
/// `operations_rollback` without first listing the history.
#[cfg(target_os = "macos")]
fn tag_answer(action: &str, pane: &str, changed: usize, skipped_note: &str, operation_id: Option<&str>) -> ToolResult {
    if changed == 0 && !skipped_note.is_empty() {
        return Err(ToolError::internal(format!(
            "Nothing changed in the {pane} pane.{skipped_note}"
        )));
    }
    let undo = operation_id
        .map(|id| format!(" operationId: {id} (operations_rollback undoes it)."))
        .unwrap_or_default();
    Ok(json!(format!(
        "OK: {} tags on {} in the {pane} pane.{skipped_note}{undo}",
        action_verb(action),
        cmdr_fs::pluralize::pluralize(changed as u64, "item"),
    )))
}

/// The result's account of files left alone because their existing tags couldn't be
/// read or decoded. Empty when nothing was skipped.
#[cfg(target_os = "macos")]
fn skipped_note(skipped: &[TagsLeftAlone]) -> String {
    // How many it names before summarizing the rest, so a big selection can't flood the caller.
    const MAX_SKIPS_NAMED: usize = 10;
    if skipped.is_empty() {
        return String::new();
    }
    let named: Vec<String> = skipped
        .iter()
        .take(MAX_SKIPS_NAMED)
        .map(|s| format!("{} ({})", s.path, s.why))
        .collect();
    let more = skipped.len().saturating_sub(MAX_SKIPS_NAMED);
    let tail = if more > 0 {
        format!("; and {more} more")
    } else {
        String::new()
    };
    format!(
        " Skipped {} whose existing tags couldn't be read, so their tags are unchanged: {}{tail}.",
        cmdr_fs::pluralize::pluralize(skipped.len() as u64, "item"),
        named.join("; ")
    )
}

/// Parse the `colors` array (color-name strings) into system color indices. An
/// absent `colors` yields an empty vec (valid for `clear`); an unknown name is an
/// honest error naming the accepted set.
#[cfg(target_os = "macos")]
fn parse_colors(params: &Value) -> Result<Vec<u8>, ToolError> {
    let Some(arr) = params.get("colors").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        let name = v
            .as_str()
            .ok_or_else(|| ToolError::invalid_params("'colors' must be an array of color-name strings"))?;
        out.push(color_index(name).ok_or_else(|| {
            ToolError::invalid_params(format!(
                "unknown color '{name}'; use one of red, orange, yellow, green, blue, purple, gray"
            ))
        })?);
    }
    Ok(out)
}

/// The seven Finder color names → the system color index (1..=7). `grey` is an
/// accepted alias for `gray`. Case-insensitive.
#[cfg(target_os = "macos")]
pub(crate) fn color_index(name: &str) -> Option<u8> {
    Some(match name.to_ascii_lowercase().as_str() {
        "gray" | "grey" => 1,
        "green" => 2,
        "purple" => 3,
        "blue" => 4,
        "yellow" => 5,
        "red" => 6,
        "orange" => 7,
        _ => return None,
    })
}

/// Patch the resulting tags into the focused pane's cached listing so the dots
/// re-render immediately, reusing the same `Listings::apply_row_facts` (`RowFacts::Tags`) path the
/// context-menu toggle and `enrich_tags` use. No matching listing (a rare
/// path/volume mismatch) simply skips the in-place refresh — the tags still
/// landed on disk and the dots update on the next visible-range enrich.
#[cfg(target_os = "macos")]
fn refresh_listing_tags(
    state: &cmdr_ui_state::pane_state::PaneState,
    updates: Vec<(String, Vec<cmdr_fs::entry::TagRef>)>,
) {
    if updates.is_empty() {
        return;
    }
    let volume_id = state
        .volume_id
        .as_deref()
        .map_or_else(cmdr_fs::volume::root_volume_id, cmdr_fs::volume::VolumeId::from_wire);
    let listings = (from_app().engines.listings)();
    // The youngest listing showing the pane's folder, as the pane's own.
    let Ok(folder) = cmdr_fs::app_path::app_text::parse_on_volume(&state.path) else {
        return;
    };
    let showing = listings.listings_for_path_on_volume(&volume_id, &folder);
    let listing = listings
        .summaries()
        .into_iter()
        .find(|summary| showing.contains(&summary.listing_id));
    if let Some(listing) = listing {
        listings.apply_row_facts(&listing.listing_id, cmdr_listing::RowFacts::Tags(updates));
    }
}

#[cfg(target_os = "macos")]
fn action_verb(action: &str) -> &'static str {
    match action {
        "set" => "Set",
        "toggle" => "Toggled",
        "clear" => "Cleared",
        "add" => "Added",
        "remove" => "Removed",
        _ => "Updated",
    }
}

#[cfg(all(test, target_os = "macos"))] // Finder tags: the tool and every helper here are macOS-only.
mod tests {
    use super::*;

    #[test]
    fn color_index_maps_the_seven_names() {
        // Finder's own indexes: a wrong one writes another color to the file.
        for (index, name) in ["gray", "green", "purple", "blue", "yellow", "red", "orange"]
            .iter()
            .enumerate()
        {
            assert_eq!(color_index(name).map(usize::from), Some(index + 1), "{name}");
        }
        assert_eq!(color_index("Orange"), Some(7));
        assert_eq!(color_index("grey"), Some(1)); // alias
        assert_eq!(color_index("mauve"), None);
    }

    /// #541: a file left alone is named in the answer, with why.
    #[test]
    fn a_skipped_file_is_named_in_the_answer() {
        let note = skipped_note(&[TagsLeftAlone {
            path: "/test_dir/bad.txt".to_string(),
            why: "the existing tags are in a format Cmdr can't decode".to_string(),
        }]);
        assert!(
            note.contains("/test_dir/bad.txt (the existing tags are in a format"),
            "{note}"
        );
        assert_eq!(skipped_note(&[]), "");
    }

    /// Found in a live run: a pane inside a zip answered `OK: Set tags on 0 items`.
    #[test]
    fn nothing_tagged_is_never_an_ok() {
        let error = tag_answer("set", "left", 0, " Skipped 1 item.", None).expect_err("nothing was tagged");
        assert_eq!(error.message, "Nothing changed in the left pane. Skipped 1 item.");

        assert_eq!(
            tag_answer("set", "left", 1, " Skipped 1 item.", None).expect("one was tagged"),
            json!("OK: Set tags on 1 item in the left pane. Skipped 1 item.")
        );
        assert_eq!(
            tag_answer("clear", "right", 2, "", None).expect("both were cleared"),
            json!("OK: Cleared tags on 2 items in the right pane.")
        );
    }

    /// A journaled write names its operation, so the caller can roll it back directly.
    #[test]
    fn a_journaled_tag_write_names_the_operation_to_roll_back() {
        assert_eq!(
            tag_answer("set", "left", 1, "", Some("op-1")).expect("one was tagged"),
            json!("OK: Set tags on 1 item in the left pane. operationId: op-1 (operations_rollback undoes it).")
        );
    }
}
