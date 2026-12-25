//! The `favorites` tool: manage the user's favorites (add / rename / remove /
//! reorder).
//!
//! Thin adapter over the typed edits of `crate::favorite_gate` (smart backend
//! / thin frontend). Each mutation persists `favorites.json` and re-emits
//! `volumes-changed` itself, so every surface listing favorites refreshes live. The handler
//! invents no ack and returns the backend result directly (the `indexing` /
//! `queue` precedent, so there is no FE action to ack).
//!
//! Ids are discoverable via `cmdr://state` under `favorites:`.
//!
//! **Under a grant** a caller has the favorites whose folder is inside, and no others: the id of one outside
//! refuses like an id nobody has, and a new order leaves the others where they are ([`with_the_rest`]). An
//! `add` names its folder, which the path door judged.

use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};

use super::{ToolError, ToolResult, expand_user_path};
use crate::favorite_gate::AddFavoriteError;
use crate::tools::ToolCtx;
use crate::tools::agent_path::scoped::outside_grant;
use crate::tools::resources::granted::GrantedViews;

pub async fn execute_favorites<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> ToolResult {
    let Some(scope) = ctx.scope() else {
        return edit(params).await;
    };
    let views = GrantedViews::open(app, ctx, scope).await?;
    let (mut all, mut own) = (Vec::new(), Vec::new());
    for favorite in crate::favorites::store::list() {
        if views.holds(&favorite.path).await {
            own.push(favorite.id.clone());
        }
        all.push(favorite.id);
    }
    let not_own = |ids: &[String]| ids.iter().find(|id| !own.contains(id)).cloned();
    match params.get("action").and_then(Value::as_str) {
        Some("rename" | "remove") => {
            if let Some(id) = not_own(&[require_id(params)?]) {
                return Err(outside_grant("/id", &id));
            }
        }
        Some("reorder") => {
            let asked = ordered_ids(params)?;
            if let Some(id) = not_own(&asked) {
                return Err(outside_grant("/orderedIds", &id));
            }
            let whole = with_the_rest(&all, &own, &asked).ok_or_else(|| {
                ToolError::invalid_params(
                    "'orderedIds' has to name each favorite in cmdr://state once: it's the complete new ordering",
                )
            })?;
            return edit(&json!({ "action": "reorder", "orderedIds": whole })).await;
        }
        _ => {}
    }
    edit(params).await
}

/// The whole list with the caller's `own` favorites in the order it asked for, in the places they had among the
/// ones it doesn't hear of. `None` when `asked` isn't each of its own once.
fn with_the_rest(all: &[String], own: &[String], asked: &[String]) -> Option<Vec<String>> {
    let mut sorted = [own.to_vec(), asked.to_vec()];
    sorted.iter_mut().for_each(|ids| ids.sort_unstable());
    if sorted[0] != sorted[1] {
        return None;
    }
    let mut next = asked.iter();
    all.iter()
        .map(|id| match own.contains(id) {
            true => next.next().cloned(),
            false => Some(id.clone()),
        })
        .collect()
}

fn ordered_ids(params: &Value) -> Result<Vec<String>, ToolError> {
    crate::tools::params::string_list_param(params, "orderedIds")?
        .filter(|ids: &Vec<String>| !ids.is_empty())
        .ok_or_else(|| {
            ToolError::invalid_params("reorder requires a non-empty 'orderedIds' array (the complete new ordering)")
        })
}

async fn edit(params: &Value) -> ToolResult {
    let action = params
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'action' parameter"))?;

    match action {
        "add" => {
            let path = params
                .get("path")
                .and_then(|v| v.as_str())
                .map(expand_user_path)
                .ok_or_else(|| ToolError::invalid_params("add requires a 'path' parameter"))?;
            let name = params.get("name").and_then(|v| v.as_str()).map(str::to_string);
            crate::favorite_gate::add_favorite(path.clone(), name)
                .await
                .map_err(|e| match e {
                    // Refusals, ❌ not faults: say so where the caller can act on them rather than
                    // reporting an internal problem.
                    AddFavoriteError::NotAPlace => ToolError::invalid_params(format!(
                        "Can't favorite {path}: favorites point at folders on disks, shares, servers, \
                         and phones, and this path isn't one of those."
                    )),
                    AddFavoriteError::PlaceNotConnected => ToolError::invalid_params(format!(
                        "Can't favorite {path} yet: the place it's on isn't connected. Connect to it \
                         first, then add the favorite."
                    )),
                    other => ToolError::internal(format!("Couldn't add favorite: {other}")),
                })?;
            Ok(json!(format!("OK: Added favorite for {path}.")))
        }
        "rename" => {
            let id = require_id(params)?;
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| ToolError::invalid_params("rename requires a 'name' parameter"))?;
            crate::favorite_gate::rename_favorite(id.clone(), name.to_string())
                .await
                .map_err(|e| ToolError::internal(format!("Couldn't rename favorite: {}", e)))?;
            Ok(json!(format!("OK: Renamed favorite {id} to {name}.")))
        }
        "remove" => {
            let id = require_id(params)?;
            crate::favorite_gate::remove_favorite(id.clone())
                .await
                .map_err(|e| ToolError::internal(format!("Couldn't remove favorite: {}", e)))?;
            Ok(json!(format!("OK: Removed favorite {id}.")))
        }
        "reorder" => {
            crate::favorite_gate::reorder_favorites(ordered_ids(params)?)
                .await
                .map_err(|e| ToolError::internal(format!("Couldn't reorder favorites: {}", e)))?;
            Ok(json!("OK: Reordered favorites."))
        }
        other => Err(ToolError::invalid_params(format!(
            "action must be 'add', 'rename', 'remove', or 'reorder' (got '{other}')"
        ))),
    }
}

fn require_id(params: &Value) -> Result<String, ToolError> {
    params
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| ToolError::invalid_params("This action requires an 'id' parameter (see cmdr://state favorites)"))
}
