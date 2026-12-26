//! The `tag` tool's named-tag actions, macOS only like the rest of it (`tags.rs` declares this
//! under its one gate): `add` / `remove` through the tag editor's write, and `rename` as the
//! managed operation the rename dialog starts.

use crate::tools::from_app::from_app;
use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

use super::super::{ToolError, ToolResult};
use crate::tools::policy::ToolCtx;

/// `add` / `remove`: named tags (`tags`) on the pane's targets, through the tag editor's own write
/// (`tags_io::edit_tags`): one write per file, every other tag kept, ONE journaled operation.
pub(super) async fn execute_named<R: Runtime>(
    app: &AppHandle<R>,
    ctx: &ToolCtx,
    params: &Value,
    action: &str,
) -> ToolResult {
    use crate::file_system::tag_editor::{TagEditRefusal, TagEditRequest, writer_edits};
    let tags = crate::tools::params::string_list_param(params, "tags")?.unwrap_or_default();
    if tags.is_empty() {
        return Err(ToolError::invalid_params(format!(
            "'{action}' requires a non-empty 'tags' array (for example [\"Project Alpha\"])"
        )));
    }
    let colors = super::parse_colors(params)?;
    if colors.len() > 1 {
        return Err(ToolError::invalid_params(
            "'add' takes at most one color, for the tags it creates",
        ));
    }
    let color = colors.first().copied().unwrap_or(0);
    let requests = tags
        .into_iter()
        .map(|name| match action {
            "add" => TagEditRequest::Add { name, color },
            _ => TagEditRequest::Remove { name },
        })
        .collect();
    let edits = writer_edits(requests).map_err(|refusal| {
        ToolError::invalid_params(match refusal {
            TagEditRefusal::BlankName => "a tag name is empty".to_string(),
            TagEditRefusal::NameWithLineBreak => "a tag name holds a line break, which Finder can't store".to_string(),
            TagEditRefusal::NotAColor { color } => format!("color index {color} isn't one of Finder's"),
        })
    })?;

    let names = crate::tools::params::string_list_param(params, "names")?;
    let pane = super::super::required_pane_param(params)?.to_string();
    super::super::flush_pane_state(app, &pane).await?;
    let (_pane, state) = super::super::target_pane_state(app, params)?;
    if names.is_none() {
        super::super::refuse_without_selection(&state, &pane, "tag")?;
    }
    let paths = super::super::pane_target_paths(app, &pane, &state, names.as_deref()).await?;
    ctx.refuse_if_the_pane_moved(&state.path, &paths)?;

    let mut written = crate::file_system::tags_io::TagWrites::by(ctx.caller().initiator());
    let applied =
        crate::file_system::tags_io::edit_tags(state.volume_id.as_deref(), paths.clone(), &edits, &mut written)
            .await
            .map_err(|e| ToolError::internal(format!("Couldn't change tags: {e}")));
    let operation_id = written.finish_off_thread(applied.is_ok()).await;
    if let Some(operation_id) = &operation_id {
        crate::tools::hosted::operation_credit::credit_to_caller(ctx, operation_id);
    }
    let outcome = applied?;
    super::refresh_listing_tags(&state, outcome.updates);
    let _ = super::super::flush_pane_state(app, &pane).await;
    let changed = paths.len() - outcome.skipped.len();
    super::tag_answer(
        action,
        &pane,
        changed,
        &super::skipped_note(&outcome.skipped),
        operation_id
            .as_ref()
            .map(cmdr_operation_log::types::OperationId::as_str),
    )
}

/// `rename`: renames a tag across the pane's folder (`scope`) as the managed operation the rename
/// dialog starts (`Operations::start_tag_rename`): progress, Stop, and one journaled operation.
/// Answers its operationId at once; `await` it for the outcome.
pub(super) async fn execute_rename<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    use crate::file_system::tag_editor::{TagRenameRequest, TagRenameScope};
    let text = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ToolError::invalid_params(format!("'rename' requires '{key}'")))
    };
    let (from, to) = (text("from")?, text("to")?);
    let scope = match params
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("folder_and_inside")
    {
        "this_folder" => TagRenameScope::ThisFolder,
        "folder_and_inside" => TagRenameScope::FolderAndInside,
        "spotlight" => TagRenameScope::Spotlight,
        other => {
            return Err(ToolError::invalid_params(format!(
                "scope must be 'this_folder', 'folder_and_inside', or 'spotlight' (got '{other}')"
            )));
        }
    };
    let pane = super::super::required_pane_param(params)?.to_string();
    super::super::flush_pane_state(app, &pane).await?;
    let (_pane, state) = super::super::target_pane_state(app, params)?;
    let volume_id = state.volume_id.clone().unwrap_or_else(|| "root".to_string());
    // A merge takes the existing tag's color, by the dialog's rule (Finder's registry first).
    let merge_color = Some(())
        .filter(|()| !cmdr_fs::finder_tags::same_tag_name(&from, &to))
        .and_then(|()| crate::file_system::tag_editor::merge_color(&to, None));
    let request = TagRenameRequest {
        from,
        to,
        merge_color,
        scope,
        folder: state.path.clone(),
    };
    let engine =
        (from_app().engines.operations)().ok_or_else(|| ToolError::internal("The write engine isn't up yet"))?;
    let events = engine
        .host()
        .operation_sink()
        .ok_or_else(|| ToolError::internal("The write engine has no event sink"))?;
    let config = crate::file_system::tag_editor::rename_config(volume_id.clone(), request, 200)
        .await
        .map_err(|e| ToolError::internal(format!("Couldn't start the rename: {e:?}")))?;
    let started = engine
        .start_tag_rename(events, volume_id, config, ctx.caller().initiator())
        .await
        .map_err(|e| ToolError::internal(format!("Couldn't start the rename: {e:?}")))?;
    crate::tools::hosted::operation_credit::credit_to_caller(
        ctx,
        &cmdr_operation_log::types::OperationId::from_wire(&started.operation_id),
    );
    Ok(json!(format!(
        "OK: Renaming the tag in the {pane} pane's folder. operationId: {} (await operation_complete for the outcome; operations_rollback undoes it).",
        started.operation_id
    )))
}
