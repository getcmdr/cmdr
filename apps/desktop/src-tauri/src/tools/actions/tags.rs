//! The `tag` tool: set, toggle, or clear macOS Finder color tags on files; add or remove named
//! tags; rename a tag across a folder (the managed operation the rename dialog starts).
//!
//! Thin adapter over `file_system::tags_io` (`toggle_color` / `apply_merge`) — the same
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

#[cfg(target_os = "macos")]
async fn execute_tag_macos<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    let action = params
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'action' parameter"))?;
    use crate::file_system::tags_io::TagVerb;
    let verb = match action {
        "set" => TagVerb::Set,
        "toggle" => TagVerb::Toggle,
        "clear" => TagVerb::Clear,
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

    let volume_id = state.volume_id.as_deref();
    let mut written = crate::file_system::tags_io::TagWrites::default();
    let applied = apply_tag_action(volume_id, verb, &paths, &colors, &mut written)
        .await
        .map_err(|e| {
            let what = match verb {
                TagVerb::Set => "Couldn't set tags",
                TagVerb::Toggle => "Couldn't toggle tag",
                TagVerb::Clear => "Couldn't clear tags",
            };
            ToolError::internal(format!("{what}: {e}"))
        });
    // Journal what landed, even when a later file refused: those files changed.
    let operation_id = written
        .journal_off_thread(ctx.caller().initiator(), applied.is_ok())
        .await;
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
        crate::pluralize::pluralize(changed as u64, "item"),
    )))
}

/// The result's account of files left alone because their existing tags couldn't be
/// read or decoded. Empty when nothing was skipped.
#[cfg(target_os = "macos")]
fn skipped_note(skipped: &[crate::file_system::tags::TagSkip]) -> String {
    // How many it names before summarizing the rest, so a big selection can't flood the caller.
    const MAX_SKIPS_NAMED: usize = 10;
    if skipped.is_empty() {
        return String::new();
    }
    let named: Vec<String> = skipped
        .iter()
        .take(MAX_SKIPS_NAMED)
        .map(|s| format!("{} ({})", s.path, s.reason))
        .collect();
    let more = skipped.len().saturating_sub(MAX_SKIPS_NAMED);
    let tail = if more > 0 {
        format!("; and {more} more")
    } else {
        String::new()
    };
    format!(
        " Skipped {} whose existing tags couldn't be read, so their tags are unchanged: {}{tail}.",
        crate::pluralize::pluralize(skipped.len() as u64, "item"),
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

/// Applies the tag mutation and returns the resulting per-path tag sets so the
/// caller can patch the listing cache, plus the files left alone. `set` preserves
/// colorless (custom-named) tags and any existing colored tag whose color is
/// requested; `toggle` uses Finder's all-have→remove rule per color; `clear`
/// removes every tag.
///
/// `set` and `toggle` both MERGE with what's on disk, so a file whose existing tags
/// can't be read or fully decoded is skipped and reported, never treated as
/// untagged (that would drop its custom tags). `clear` keeps nothing, so a value it
/// can't decode is cleared all the same, but a file it can't READ is skipped too: with no
/// before to journal, the clear couldn't be undone.
///
/// Every file it changes lands in `written`, the record the caller journals for undo. The
/// pane tool and the agent tools' `Tags` seam (`tools/hosted/tags.rs`) both write through this.
#[cfg(target_os = "macos")]
pub(crate) async fn apply_tag_action(
    volume_id: Option<&str>,
    verb: crate::file_system::tags_io::TagVerb,
    paths: &[String],
    colors: &[u8],
    written: &mut crate::file_system::tags_io::TagWrites,
) -> Result<crate::file_system::tags::TagToggleOutcome, crate::file_system::tags_io::TagWriteError> {
    use crate::file_system::tags::{TagSkip, TagToggleOutcome};
    use crate::file_system::tags_io::{TagVerb, apply_merge, clear_tags, read_for_merge, toggle_color};

    match verb {
        TagVerb::Clear => clear_tags(volume_id, paths.to_vec(), written).await,
        TagVerb::Toggle => {
            // Toggle each requested color across all paths. Each `toggle_color`
            // reads current on-disk state, so the last color's result reflects
            // every prior toggle — it's the refresh snapshot. `colors` is
            // validated non-empty for toggle, so `last` is always assigned. An
            // unreadable file is skipped by every pass, so the first pass's
            // skips are the whole list.
            let mut last = TagToggleOutcome::default();
            let mut skipped: Option<Vec<TagSkip>> = None;
            for &color in colors {
                last = toggle_color(volume_id, paths.to_vec(), color, written).await?;
                skipped.get_or_insert(std::mem::take(&mut last.skipped));
            }
            last.skipped = skipped.unwrap_or_default();
            Ok(last)
        }
        TagVerb::Set => {
            let (current, skipped) = read_for_merge(volume_id, paths.to_vec()).await;
            let updates = apply_merge(current, |tags| desired_tags_for_set(tags, colors), written).await?;
            Ok(TagToggleOutcome { updates, skipped })
        }
    }
}

/// The desired tag set for `set`: keep every colorless (custom-named) tag, keep an
/// existing colored tag whose color is requested (preserving a custom name), drop
/// colored tags whose color isn't requested, and add the canonical system tag for
/// a requested color the file lacks. Pure, so it's unit-testable.
#[cfg(target_os = "macos")]
fn desired_tags_for_set(current: &[cmdr_fs::entry::TagRef], colors: &[u8]) -> Vec<cmdr_fs::entry::TagRef> {
    use cmdr_fs::entry::TagRef;
    let mut out: Vec<TagRef> = current.iter().filter(|t| t.color == 0).cloned().collect();
    for &color in colors {
        if out.iter().any(|t| t.color == color) {
            continue; // deduped requested colors
        }
        if let Some(existing) = current.iter().find(|t| t.color == color) {
            out.push(existing.clone());
        } else if let Some(name) = crate::file_system::tags::system_color_name(color) {
            out.push(TagRef {
                name: name.to_string(),
                color,
            });
        }
    }
    out
}

/// Patch the resulting tags into the focused pane's cached listing so the dots
/// re-render immediately, reusing the same `Listings::apply_row_facts` (`RowFacts::Tags`) path the
/// context-menu toggle and `enrich_tags` use. No matching listing (a rare
/// path/volume mismatch) simply skips the in-place refresh — the tags still
/// landed on disk and the dots update on the next visible-range enrich.
#[cfg(target_os = "macos")]
fn refresh_listing_tags(
    state: &crate::ui_state::pane_state::PaneState,
    updates: Vec<(String, Vec<cmdr_fs::entry::TagRef>)>,
) {
    if updates.is_empty() {
        return;
    }
    let volume_id = state
        .volume_id
        .as_deref()
        .map_or_else(cmdr_fs::volume::root_volume_id, cmdr_fs::volume::VolumeId::from_wire);
    let listings = crate::listing_host::listings();
    // The youngest listing showing the pane's folder, as the pane's own.
    let Ok(folder) = crate::app_text::parse_on_volume(&state.path) else {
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
    use crate::file_system::tags_io::TagVerb;
    use cmdr_fs::entry::TagRef;

    fn tag(name: &str, color: u8) -> TagRef {
        TagRef {
            name: name.to_string(),
            color,
        }
    }

    #[test]
    fn color_index_maps_the_seven_names() {
        assert_eq!(color_index("red"), Some(6));
        assert_eq!(color_index("Orange"), Some(7));
        assert_eq!(color_index("gray"), Some(1));
        assert_eq!(color_index("grey"), Some(1)); // alias
        assert_eq!(color_index("mauve"), None);
    }

    #[test]
    fn set_keeps_colorless_tags_and_adds_canonical_color() {
        // A custom colorless "Important" tag survives; blue gets its canonical tag.
        let current = vec![tag("Important", 0)];
        let desired = desired_tags_for_set(&current, &[4]);
        assert_eq!(desired, vec![tag("Important", 0), tag("Blue", 4)]);
    }

    #[test]
    fn set_preserves_a_custom_named_tag_of_a_requested_color() {
        // A custom red-colored tag is kept (name preserved) rather than replaced
        // by the canonical "Red".
        let current = vec![tag("Urgent", 6)];
        let desired = desired_tags_for_set(&current, &[6]);
        assert_eq!(desired, vec![tag("Urgent", 6)]);
    }

    #[test]
    fn set_drops_colored_tags_not_requested() {
        let current = vec![tag("Red", 6), tag("Blue", 4)];
        let desired = desired_tags_for_set(&current, &[4]);
        assert_eq!(desired, vec![tag("Blue", 4)]);
    }

    /// #541: `set` merges with the file's existing tags, so one it can't decode is
    /// skipped and named in the result, its bytes untouched.
    #[tokio::test]
    async fn set_and_toggle_skip_a_file_with_undecodable_tags() {
        use crate::file_system::tags::TAGS_XATTR;
        const DISK: &str = "mcp-tags-test-disk";
        let disk =
            cmdr_local::LocalPosixVolume::local_folder("Disk", "/", cmdr_fs::volume::host::VolumeHost::detached());
        crate::file_system::volume::manager::get_volume_manager()
            .register(&cmdr_fs::testing::test_volume_id(DISK), std::sync::Arc::new(disk));
        let dir = crate::test_support::TestDir::new(&format!("mcp_tags_skip_{}", std::process::id()));
        let bad = dir.join("bad.txt");
        let good = dir.join("good.txt");
        std::fs::write(&bad, b"x").unwrap();
        std::fs::write(&good, b"x").unwrap();
        xattr::set(&bad, TAGS_XATTR, b"garbage").unwrap();
        let paths = vec![bad.to_string_lossy().into_owned(), good.to_string_lossy().into_owned()];

        for action in [TagVerb::Set, TagVerb::Toggle] {
            let mut written = crate::file_system::tags_io::TagWrites::default();
            let outcome = apply_tag_action(Some(DISK), action, &paths, &[6, 4], &mut written)
                .await
                .unwrap();
            assert_eq!(
                xattr::get(&bad, TAGS_XATTR).unwrap().as_deref(),
                Some(&b"garbage"[..]),
                "{action:?} must leave the undecodable value alone"
            );
            assert_eq!(outcome.skipped.len(), 1, "one skip reported by {action:?}");
            assert_eq!(outcome.skipped[0].path, paths[0]);
            assert_eq!(outcome.updates.len(), 1, "{action:?} still writes the readable file");
            let note = skipped_note(&outcome.skipped);
            assert!(note.contains(&paths[0]), "the result names the skipped file: {note}");
        }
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

    #[test]
    fn set_dedupes_repeated_requested_colors() {
        let desired = desired_tags_for_set(&[], &[6, 6]);
        assert_eq!(desired, vec![tag("Red", 6)]);
    }
}
