//! What each `Sensitive` tool asks a person about, as the table's `ask:` field names it.
//!
//! A plan only reads, and runs twice: once before the question and once after a yes, so the person's
//! answer has to still describe what's there. The two that depend on what only the frontend knows (the
//! Enter policy and what's under the cursor, the settings registry) split into a round trip and a pure
//! `*_plan`, which is what the tests cover.

use cmdr_agent_tools::write::TransferKind;
use cmdr_agent_tools::{Caution, PlaceIdentity, WriteIntent};
use cmdr_operations::{ConflictResolution, LeftBehind, PlannedWrite, Reversibility};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Runtime};
use tokio_util::sync::CancellationToken;

use super::ToolCtx;
use super::actions::async_tools::managed_write_refusal;
use super::actions::{ROUND_TRIP_TIMEOUT_SECS, ToolError, mcp_round_trip_parsed};
use super::ask::{
    AskFacts, AskPlan, IndexingAction, PathWriteAction, PathWriteCaution, PathWriteCautionNote, PathWriteClash,
    PathWriteItem, PathWriteLeavesBehind, PathWriteUndo, SettingValueFact, SettingValueName, fact_text,
};
use super::refusal_tokens;
use crate::file_system::text_editor::SYSTEM_DEFAULT_CHOICE;
use crate::tools::resources::volumes::snapshot_volumes;

// ── open_under_cursor ───────────────────────────────────────────────────────

/// What opening the entry under the cursor would do, as `entry-activation.ts` resolves it. ❌ Only
/// `browse` and `viewer` skip a person, so a new way to launch something reads as a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Activation {
    /// Steps into a folder or archive, or leaves for a real volume.
    Browse,
    /// Shows it in Cmdr's own viewer.
    Viewer,
    /// Hands it to another app.
    Launch,
    /// The Enter policy says to ask each time: the Browse | Open popup.
    Choose,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CursorItem {
    pub activation: Activation,
    pub path: String,
    pub name: String,
    pub is_directory: bool,
}

/// `None` is no entry under the cursor, which the handler refuses on its own.
pub(super) fn open_plan(item: Option<&CursorItem>, opener: Option<String>) -> AskPlan {
    let Some(item) = item else {
        return AskPlan::NoAsk;
    };
    match item.activation {
        Activation::Browse | Activation::Viewer => AskPlan::NoAsk,
        Activation::Launch | Activation::Choose => AskPlan::Ask(AskFacts::OpenFile {
            path: item.path.clone(),
            shown_path: fact_text(&item.path),
            name: fact_text(&item.name),
            is_bundle: item.is_directory,
            opener: opener.as_deref().map(fact_text),
        }),
    }
}

fn parse_cursor_item(payload: &str, expected_id: &str) -> Option<Result<Option<CursorItem>, String>> {
    let resp = serde_json::from_str::<Value>(payload).ok()?;
    if resp.get("requestId").and_then(|v| v.as_str()) != Some(expected_id) {
        return None;
    }
    if resp.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Some(Err("The frontend couldn't say what's under the cursor".to_string()));
    }
    Some(serde_json::from_value(resp.get("item").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string()))
}

pub(super) async fn plan_open_under_cursor<R: Runtime>(app: &AppHandle<R>, _ctx: &ToolCtx, _params: &Value) -> AskPlan {
    let described = mcp_round_trip_parsed(
        app,
        "mcp-describe-open-under-cursor",
        json!({}),
        ROUND_TRIP_TIMEOUT_SECS,
        parse_cursor_item,
    )
    .await;
    let item = match described {
        Ok(item) => item,
        Err(_) => return AskPlan::Refuse(couldnt_read("what's under the cursor")),
    };
    let opener = match &item {
        Some(item) if !item.is_directory => default_opener(&item.path).await,
        _ => None,
    };
    open_plan(item.as_ref(), opener)
}

#[cfg(target_os = "macos")]
async fn default_opener(path: &str) -> Option<String> {
    crate::file_system::open_with::default_app_name(path.to_string(), false).await
}

#[cfg(not(target_os = "macos"))]
async fn default_opener(_path: &str) -> Option<String> {
    None
}

/// A question can't be worded without this, and asking without it would fail open.
fn couldnt_read(what: &str) -> ToolError {
    ToolError::internal(format!("Couldn't read {what}, so nothing happened."))
}

// ── set_setting ─────────────────────────────────────────────────────────────

/// What `mcp-describe-setting` knows about a setting, off the frontend's registry.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SettingDescription {
    pub label: String,
    pub old_value: Value,
    pub ask_free: bool,
    /// `true`, `false`, or `"offOnly"`, as the registry's `mcpSettable` means them.
    pub mcp_settable: Value,
    /// The value is a secret, so `old_value` is already masked and the new one must be too.
    pub sensitive: bool,
    /// The organization's policy refuses this value.
    pub locked: bool,
    /// The active color theme decides this setting right now (its `accent`, or a forcing
    /// `appearance`), so a write would change nothing on screen.
    #[serde(default)]
    pub set_by_theme: bool,
    /// Why the registry refuses this value, when it does.
    pub invalid: Option<String>,
    /// The registry's option label for the current value, when the setting has options.
    #[serde(default)]
    pub old_value_label: Option<String>,
    /// The registry's option label for the asked-for value, when the setting has options.
    #[serde(default)]
    pub new_value_label: Option<String>,
    /// The value names an app (a bundle id, an `.app` path, or the text editor's `system`), so the
    /// question names the app.
    #[serde(default)]
    pub value_names_app: bool,
}

const MASKED: &str = "********";

/// `None` is a setting the registry doesn't know: it refuses, since nothing can say what it does.
/// `app_name` names the app an app-picker value points at (`app_display_name` outside tests).
pub(super) fn setting_plan(
    id: &str,
    new_value: &Value,
    described: Option<SettingDescription>,
    app_name: impl Fn(&str) -> Option<String>,
) -> AskPlan {
    let Some(setting) = described else {
        return AskPlan::Refuse(ToolError::refused(
            refusal_tokens::UNKNOWN_SETTING,
            format!("Cmdr has no setting called '{id}'."),
        ));
    };
    if setting.mcp_settable == json!(false) {
        return AskPlan::Refuse(ToolError::refused(
            refusal_tokens::NOT_SETTABLE_OVER_MCP,
            format!(
                "'{id}' records a person's consent answer, so it can't be set over MCP. Only the person can change it, in Cmdr itself."
            ),
        ));
    }
    if setting.mcp_settable == json!("offOnly") && new_value != &json!(false) {
        return AskPlan::Refuse(ToolError::refused(
            refusal_tokens::ONLY_OFF_OVER_MCP,
            format!(
                "'{id}' records a person's data-sharing choice, so over MCP it can only be turned off (false). Only the person can turn it on, in Cmdr itself."
            ),
        ));
    }
    if setting.locked {
        return AskPlan::Refuse(ToolError::refused(
            refusal_tokens::MANAGED_BY_ORGANIZATION,
            format!("'{id}' is managed by the organization's policy on this computer, so it can't be changed here."),
        ));
    }
    if setting.set_by_theme {
        return AskPlan::Refuse(ToolError::refused(
            refusal_tokens::SET_BY_THEME,
            format!(
                "'{id}' is set by the active color theme right now, so changing it here would have no effect. To change it, switch 'theme.active' to 'cmdr' (Cmdr's own look) or to a theme that doesn't set it."
            ),
        ));
    }
    if let Some(reason) = setting.invalid {
        return AskPlan::Refuse(ToolError::refused(
            refusal_tokens::INVALID_VALUE,
            format!("'{id}' can't take that value: {reason}"),
        ));
    }
    // Asking a person to agree to nothing would train them to click through. The handler's write is
    // a no-op, and it still answers the caller.
    if setting.ask_free || (!setting.sensitive && &setting.old_value == new_value) {
        return AskPlan::NoAsk;
    }
    let side = |value: &Value, label: Option<String>| {
        if setting.sensitive {
            SettingValueFact {
                raw: MASKED.to_string(),
                name: None,
            }
        } else {
            value_fact(value, label, setting.value_names_app, &app_name)
        }
    };
    AskPlan::Ask(AskFacts::SetSetting {
        id: fact_text(id),
        label: fact_text(&setting.label),
        old_value: side(&setting.old_value, setting.old_value_label.clone()),
        new_value: side(new_value, setting.new_value_label.clone()),
    })
}

/// One side of the change: the raw value, plus the name a person knows it by. An option's label wins;
/// an app-picker value names its app. A name that only repeats the raw value is dropped, so the
/// question doesn't say the same thing twice.
fn value_fact(
    value: &Value,
    label: Option<String>,
    names_app: bool,
    app_name: &impl Fn(&str) -> Option<String>,
) -> SettingValueFact {
    let raw = fact_text(&value_text(value));
    let name = if raw.is_empty() {
        None
    } else if let Some(label) = label {
        Some(SettingValueName::Named {
            text: fact_text(&label),
        })
    } else if names_app && raw == SYSTEM_DEFAULT_CHOICE {
        Some(SettingValueName::SystemDefault)
    } else if names_app {
        app_name(&raw).map(|text| SettingValueName::Named { text: fact_text(&text) })
    } else {
        None
    };
    let name = name.filter(|name| !matches!(name, SettingValueName::Named { text } if text.eq_ignore_ascii_case(&raw)));
    SettingValueFact { raw, name }
}

/// The app a stored app-picker value names, the way Finder shows it. A bundle id resolves through
/// LaunchServices; a "Choose an app…" path reads its bundle, or its filename once it's gone.
/// `None` when nothing on this Mac answers to it: the question then shows the raw id alone.
#[cfg(target_os = "macos")]
fn app_display_name(choice: &str) -> Option<String> {
    use crate::file_system::open_with::{installed_app_path, read_app_display_name};
    let path = std::path::Path::new(choice);
    if path.is_absolute() {
        if path.is_dir() {
            return Some(read_app_display_name(path));
        }
        return path.file_stem().map(|stem| stem.to_string_lossy().into_owned());
    }
    installed_app_path(choice).map(|app| read_app_display_name(&app))
}

#[cfg(not(target_os = "macos"))]
fn app_display_name(_choice: &str) -> Option<String> {
    None
}

/// A value as a person reads it: a string as itself, anything else as JSON.
fn value_text(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_string)
}

fn parse_setting_description(payload: &str, expected_id: &str) -> Option<Result<Option<SettingDescription>, String>> {
    let resp = serde_json::from_str::<Value>(payload).ok()?;
    if resp.get("requestId").and_then(|v| v.as_str()) != Some(expected_id) {
        return None;
    }
    if resp.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Some(Err("The frontend couldn't describe the setting".to_string()));
    }
    Some(serde_json::from_value(resp.get("setting").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string()))
}

pub(super) async fn plan_set_setting<R: Runtime>(app: &AppHandle<R>, _ctx: &ToolCtx, params: &Value) -> AskPlan {
    let (Some(id), Some(value)) = (params.get("id").and_then(|v| v.as_str()), params.get("value")) else {
        // The handler answers a missing parameter in its own words.
        return AskPlan::NoAsk;
    };
    if let Some(refusal) = managed_write_refusal(id, value) {
        return AskPlan::Refuse(refusal);
    }
    let described = mcp_round_trip_parsed(
        app,
        "mcp-describe-setting",
        json!({ "settingId": id, "value": value }),
        ROUND_TRIP_TIMEOUT_SECS,
        parse_setting_description,
    )
    .await;
    match described {
        Ok(described) => setting_plan(id, value, described, app_display_name),
        Err(_) => AskPlan::Refuse(couldnt_read("that setting")),
    }
}

// ── quit ────────────────────────────────────────────────────────────────────

pub(super) async fn plan_quit<R: Runtime>(_app: &AppHandle<R>, _ctx: &ToolCtx, _params: &Value) -> AskPlan {
    AskPlan::Ask(AskFacts::Quit)
}

// ── eject, indexing ─────────────────────────────────────────────────────────

/// What a person calls this volume: its switcher row's name, else the registered volume's
/// (a row the snapshot doesn't carry: a Linux drive past `root`, a listing that timed out),
/// else its id, since asking without a name beats not asking.
async fn volume_name(volume_id: &str) -> String {
    let listed = snapshot_volumes()
        .await
        .into_iter()
        .find(|volume| volume.id == volume_id)
        .map(|volume| volume.name);
    let name = listed
        .or_else(|| {
            crate::volume_registry::get_volume_manager()
                .get(volume_id)
                .map(|volume| volume.name().to_string())
        })
        .unwrap_or_else(|| volume_id.to_string());
    fact_text(&name)
}

pub(super) async fn plan_eject<R: Runtime>(_app: &AppHandle<R>, _ctx: &ToolCtx, params: &Value) -> AskPlan {
    let Some(volume_id) = params.get("volumeId").and_then(|v| v.as_str()) else {
        return AskPlan::NoAsk;
    };
    AskPlan::Ask(AskFacts::Eject {
        volume_id: fact_text(volume_id),
        name: volume_name(volume_id).await,
        whole_disk: params.get("scope").and_then(|v| v.as_str()) == Some("disk"),
    })
}

pub(super) async fn plan_indexing<R: Runtime>(_app: &AppHandle<R>, _ctx: &ToolCtx, params: &Value) -> AskPlan {
    let (Some(action), Some(volume_id)) = (
        params.get("action").and_then(|v| v.as_str()),
        params.get("volumeId").and_then(|v| v.as_str()),
    ) else {
        return AskPlan::NoAsk;
    };
    let action = match action {
        "enable" => IndexingAction::Enable,
        "disable" => IndexingAction::Disable,
        "rescan" => IndexingAction::Rescan,
        "forget" => IndexingAction::Forget,
        // Nothing runs for it: the handler refuses in its own words.
        _ => return AskPlan::NoAsk,
    };
    AskPlan::Ask(AskFacts::Indexing {
        action,
        volume_id: fact_text(volume_id),
        name: volume_name(volume_id).await,
    })
}

// ── tag ─────────────────────────────────────────────────────────────────────

/// Only a rename over the whole disk (`scope: "spotlight"`) asks: it reaches files nobody has open.
/// Every other call of `tag` (its colors, `add`, `remove`, and the two folder scopes) needs nobody,
/// and a missing or odd parameter is the handler's to refuse in its own words.
pub(super) async fn plan_tag<R: Runtime>(_app: &AppHandle<R>, _ctx: &ToolCtx, params: &Value) -> AskPlan {
    tag_plan(params)
}

fn tag_plan(params: &Value) -> AskPlan {
    let text = |key: &str| params.get(key).and_then(|v| v.as_str());
    match (text("action"), text("scope"), text("from"), text("to")) {
        (Some("rename"), Some("spotlight"), Some(from), Some(to)) => AskPlan::Ask(AskFacts::TagRename {
            from: fact_text(from),
            to: fact_text(to),
        }),
        _ => AskPlan::NoAsk,
    }
}

// ── remove_manual_server ────────────────────────────────────────────────────

pub(super) async fn plan_remove_manual_server<R: Runtime>(
    app: &AppHandle<R>,
    ctx: &ToolCtx,
    params: &Value,
) -> AskPlan {
    let Some(host_id) = params.get("hostId").and_then(|v| v.as_str()) else {
        return AskPlan::NoAsk;
    };
    match crate::network::manual_servers::manual_server_label(host_id, app) {
        Some(name) => AskPlan::Ask(AskFacts::RemoveServer {
            host_id: fact_text(host_id),
            name: fact_text(&name),
        }),
        // Under a grant, only a person's yes may tell the agent which servers are saved.
        None if ctx.scope().is_some() => AskPlan::Ask(AskFacts::RemoveServer {
            host_id: fact_text(host_id),
            name: fact_text(host_id),
        }),
        // Nothing to remove: the handler says so.
        None => AskPlan::NoAsk,
    }
}

// ── path writes (copy, move, …) ─────────────────────────────────────────────

/// How many item names a path write's question lists before the count says the rest.
pub(super) const NAMES_SHOWN: usize = 3;

/// The last name of an app path's text.
pub(super) fn leaf_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path)
}

/// The folder an app path's text sits in, or the text itself for a root.
pub(super) fn folder_of(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    match trimmed.rfind(['/', '\\']) {
        Some(0) => "/",
        Some(at) => &trimmed[..at],
        None => trimmed,
    }
}

/// A caution's notes, one per kind of ground: the question says each kind there, so a repo's
/// hooks read as code that runs, never only as private data.
fn caution_notes(caution: &Caution) -> Vec<PathWriteCautionNote> {
    use cmdr_agent_tools::WriteTargetRefusal::Autostart;
    let (Caution::HoldsProtected {
        kinds,
        path,
        inside,
        more,
    }
    | Caution::LandsInProtected {
        kinds,
        path,
        inside,
        more,
    }) = caution;
    let holds = matches!(caution, Caution::HoldsProtected { .. });
    let (private, autostart) = (kinds.iter().any(|kind| *kind != Autostart), kinds.contains(&Autostart));
    let whys = [
        (
            autostart,
            if holds {
                PathWriteCaution::HoldsAutostart
            } else {
                PathWriteCaution::LandsInAutostart
            },
        ),
        (
            private,
            if holds {
                PathWriteCaution::HoldsPrivateData
            } else {
                PathWriteCaution::LandsInPrivateData
            },
        ),
    ];
    whys.into_iter()
        .filter(|(shown, _)| *shown)
        .map(|(_, why)| PathWriteCautionNote {
            why,
            path: fact_text(path),
            inside: inside.as_deref().map(fact_text),
            more: *more,
        })
        .collect()
}

/// What the question says stays in place, or `None` when everything moves.
fn leaves_behind_note(left: &LeftBehind) -> Option<PathWriteLeavesBehind> {
    (!left.is_nothing()).then(|| PathWriteLeavesBehind {
        first: left.left.items.first().map(|item| fact_text(&item.path)),
        more: u32::try_from(left.left.total.saturating_sub(1)).unwrap_or(u32::MAX),
        may_be_more: !left.complete,
    })
}

/// Whether a caution is about `source`: the caution's place is the source, sits under it, or is
/// where it lands (`landing`), or sits under that. Both are app text from one plan (the engine's
/// walk reports in app text too), so they compare as given.
fn cautioned(intent: &WriteIntent, source: &str, landing: Option<&str>) -> bool {
    let at_or_under = |path: &str, place: &str| {
        let place = place.trim_end_matches(['/', '\\']);
        path == place
            || path
                .strip_prefix(place)
                .is_some_and(|rest| rest.starts_with(['/', '\\']))
    };
    intent.cautions.iter().any(|caution| {
        let (Caution::HoldsProtected { path, .. } | Caution::LandsInProtected { path, .. }) = caution;
        at_or_under(path, source) || landing.is_some_and(|landing| at_or_under(path, landing))
    })
}

/// A path write's question from the intent the crate planned, or `None` for a kind that never asks
/// (a create and a tag are `LightWrite`). The intent rides the facts, never the wire: the call
/// RUNS from it (`CallCtx::agreed`), and the re-check compares it whole.
pub(super) fn path_write_facts(intent: &WriteIntent, destination_volume: Option<String>) -> Option<AskFacts> {
    let action = match intent.kind {
        PlannedWrite::Copy => PathWriteAction::Copy,
        PlannedWrite::Move => PathWriteAction::Move,
        PlannedWrite::Trash => PathWriteAction::Trash,
        PlannedWrite::Compress => PathWriteAction::Compress,
        PlannedWrite::Rename { .. } => PathWriteAction::Rename,
        PlannedWrite::CreateFolder | PlannedWrite::CreateFile | PlannedWrite::Tag => return None,
    };
    let shown_destination = intent.destination.as_ref().map(|place| place.path.clone());
    // The place the write would really land, when the typed path isn't it (a link in the way).
    let resolved_destination = match (&intent.destination_identity, &shown_destination) {
        (Some(PlaceIdentity::Disk { real, .. }), Some(typed)) => {
            let native_typed = cmdr_fs::app_path::app_text::native(typed);
            let real_path = std::path::Path::new(real);
            match native_typed.as_deref().is_some_and(|native| native == real_path) {
                true => None,
                false => Some(fact_text(
                    &cmdr_fs::app_path::app_text::of_native(real_path).unwrap_or_else(|| real.clone()),
                )),
            }
        }
        _ => None,
    };
    Some(AskFacts::PathWrite {
        action,
        item_count: u32::try_from(intent.sources.len()).unwrap_or(u32::MAX),
        // The items a caution is about come first, so one can't hide in "and N more".
        items: {
            let landing_of = |source: &str| {
                shown_destination
                    .as_deref()
                    .map(|folder| format!("{}/{}", folder.trim_end_matches(['/', '\\']), leaf_of(source)))
            };
            // A rename's items carry the name each gets, in source order.
            let (mut first, rest): (Vec<_>, Vec<_>) = intent
                .sources
                .iter()
                .enumerate()
                .partition(|(_, source)| cautioned(intent, &source.path, landing_of(&source.path).as_deref()));
            first.extend(rest);
            first
        }
        .into_iter()
        .take(NAMES_SHOWN)
        .map(|(index, source)| PathWriteItem {
            name: fact_text(leaf_of(&source.path)),
            folder: fact_text(folder_of(&source.path)),
            new_name: intent.new_names.get(index).map(|name| fact_text(name)),
        })
        .collect(),
        shown_destination: shown_destination.as_deref().map(fact_text),
        resolved_destination,
        destination_volume,
        on_clash: match intent.policy {
            ConflictResolution::Rename => PathWriteClash::KeepBoth,
            _ => PathWriteClash::Skip,
        },
        cautions: intent
            .cautions
            .iter()
            .flat_map(caution_notes)
            // A move that copies takes no private data along, so the question never says it does:
            // `leaves_behind` says what stays.
            .filter(|note| intent.leaves_behind.is_none() || note.why != PathWriteCaution::HoldsPrivateData)
            .collect(),
        leaves_behind: intent.leaves_behind.as_ref().and_then(leaves_behind_note),
        folders_merge: intent.folders_merge,
        undo: match intent.reversibility {
            Reversibility::FullyRollbackable => PathWriteUndo::Yes,
            Reversibility::Not(_) => PathWriteUndo::No,
            Reversibility::Unknown(_) => PathWriteUndo::Unknown,
        },
        intent: Some(Box::new(intent.clone())),
    })
}

/// What a transfer tool's `ask:` entry runs: the crate plans the write (placing every end, running
/// the sensitive gate, reading the destination's identity and each source's fingerprint, asking
/// the engine whether undo can reverse it), and the question shows that plan. A protected end
/// refuses here, before anyone is asked; an end that can't be placed asks nobody, and the call
/// answers the miss itself. The second read, after a yes, plans again, and any difference (a link
/// swapped in, a source touched) refuses `changedWhileAsking`.
pub(super) async fn plan_path_write<R: Runtime>(
    app: &AppHandle<R>,
    ctx: &ToolCtx,
    kind: TransferKind,
    params: &Value,
) -> AskPlan {
    path_write_plan(&super::hosted::host(app), kind, params, &ctx.cancel).await
}

/// `copy_items`' `ask:` entry. A `dryRun` starts nothing, so it asks nobody: the call plans the
/// same copy (the same gate refuses what the real one would) and answers the plan.
pub(super) async fn plan_copy_items<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> AskPlan {
    if is_dry_run(params) {
        return AskPlan::NoAsk;
    }
    plan_path_write(app, ctx, TransferKind::Copy, params).await
}

/// `move_items`' `ask:` entry, the same shape as `copy_items`'.
pub(super) async fn plan_move_items<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> AskPlan {
    if is_dry_run(params) {
        return AskPlan::NoAsk;
    }
    plan_path_write(app, ctx, TransferKind::Move, params).await
}

/// `trash_items`' `ask:` entry: the crate's trash plan (it refuses a place with no Trash, and
/// walks a folder for what it carries along), and the question shows it.
pub(super) async fn plan_trash_items<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> AskPlan {
    if is_dry_run(params) {
        return AskPlan::NoAsk;
    }
    trash_write_plan(&super::hosted::host(app), params, &ctx.cancel).await
}

/// `operations_rollback`'s `ask:` entry: the journal's own view of the operation, which refuses
/// before anyone is asked what can't run (an unknown id, one beyond undo, one still going). A
/// `dryRun` starts nothing, so it asks nobody.
pub(super) async fn plan_operations_rollback<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> AskPlan {
    if is_dry_run(params) {
        return AskPlan::NoAsk;
    }
    rollback_plan(&super::hosted::host(app), params, &ctx.cancel).await
}

/// [`plan_operations_rollback`] over a host of the caller's choosing (the tests' own).
pub(super) async fn rollback_plan(
    host: &cmdr_agent_tools::Host,
    params: &Value,
    cancel: &CancellationToken,
) -> AskPlan {
    match cmdr_agent_tools::jobs::plan_rollback(host, params, cancel).await {
        Ok(plan) => AskPlan::Ask(AskFacts::Rollback {
            operation_id: plan.operation_id,
            op_kind: plan.kind,
            archive_subkind: plan.archive_subkind,
            started_by: plan.started_by,
            item_count: plan.item_count,
            items_done: plan.items,
            execution_status: plan.execution_status,
            rest: plan.rest,
            cautions: plan.cautions.iter().flat_map(caution_notes).collect(),
            agreed: plan.cautions,
        }),
        Err(failure) => AskPlan::Refuse(super::hosted::tool_error(failure)),
    }
}

pub(super) fn is_dry_run(params: &Value) -> bool {
    params.get("dryRun").and_then(Value::as_bool) == Some(true)
}

/// `extract_archive`'s `ask:` entry: the same question as a copy's, over the archive's top-level
/// entries as the sources. A `dryRun` asks nobody, as a copy's does.
pub(super) async fn plan_extract_archive<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> AskPlan {
    if params.get("dryRun").and_then(Value::as_bool) == Some(true) {
        return AskPlan::NoAsk;
    }
    extract_plan(&super::hosted::host(app), params, &ctx.cancel).await
}

/// [`plan_extract_archive`] over a host of the caller's choosing (the tests' own).
pub(super) async fn extract_plan(host: &cmdr_agent_tools::Host, params: &Value, cancel: &CancellationToken) -> AskPlan {
    ask_about(cmdr_agent_tools::write::plan_extract(host, params, cancel).await).await
}

/// `rename_items`' `ask:` entry: the question lists each old name beside its new one. A `dryRun`
/// starts nothing, so it asks nobody.
pub(super) async fn plan_rename_items<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> AskPlan {
    if is_dry_run(params) {
        return AskPlan::NoAsk;
    }
    let planned = cmdr_agent_tools::write::plan_rename(&super::hosted::host(app), params, &ctx.cancel).await;
    ask_about(planned).await
}

/// `compress_items`' `ask:` entry: the question names the archive it makes. A `dryRun` asks nobody.
pub(super) async fn plan_compress_items<R: Runtime>(app: &AppHandle<R>, ctx: &ToolCtx, params: &Value) -> AskPlan {
    if is_dry_run(params) {
        return AskPlan::NoAsk;
    }
    let planned = cmdr_agent_tools::write::plan_compress(&super::hosted::host(app), params, &ctx.cancel).await;
    ask_about(planned).await
}

/// [`plan_path_write`] over a host of the caller's choosing (the tests' own).
pub(super) async fn path_write_plan(
    host: &cmdr_agent_tools::Host,
    kind: TransferKind,
    params: &Value,
    cancel: &CancellationToken,
) -> AskPlan {
    ask_about(cmdr_agent_tools::write::plan_transfer(host, kind, params, cancel).await).await
}

/// A trash's question, over a host of the caller's choosing.
pub(super) async fn trash_write_plan(
    host: &cmdr_agent_tools::Host,
    params: &Value,
    cancel: &CancellationToken,
) -> AskPlan {
    ask_about(cmdr_agent_tools::write::plan_trash(host, params, cancel).await).await
}

/// The question a crate's plan becomes: the facts a person is shown, a refusal before anyone is
/// asked, or nothing to ask (an end that couldn't be placed).
pub(super) async fn ask_about(planned: Result<Option<WriteIntent>, cmdr_agent_tools::ToolFailure>) -> AskPlan {
    let intent = match planned {
        Ok(Some(intent)) => intent,
        Ok(None) => return AskPlan::NoAsk,
        Err(failure) => return AskPlan::Refuse(super::hosted::tool_error(failure)),
    };
    let destination_volume = match &intent.destination {
        Some(place) => Some(volume_name(&place.volume_id).await),
        None => None,
    };
    match path_write_facts(&intent, destination_volume) {
        Some(facts) => AskPlan::Ask(facts),
        None => AskPlan::Refuse(ToolError::internal("A write that never asks reached the question.")),
    }
}

#[cfg(test)]
#[path = "ask_plans_tests.rs"]
mod tests;
