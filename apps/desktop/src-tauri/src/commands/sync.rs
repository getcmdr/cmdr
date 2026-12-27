//! IPC for Synchronize folders (⌘S, #871). Thin: the sessions are
//! `crate::sync::session`'s, the presets file `crate::sync::preset_store`'s, the
//! settings a review reads `crate::settings::load_sync_settings`'s.
//!
//! Long work (a walk, a re-classify, the content pass, a run's source check) runs in
//! its own task on the host's runtime; a command awaits it, and `sync_cancel` ends
//! it. Each walk listing and content read carries its own stall limit
//! (`cmdr_sync::walk`, `cmdr_sync::content`), so no command needs a total deadline.
//! The grid's commands are in-memory but grow with the rows (a filter change
//! re-reads every one), so they're `async` too: off the main thread.

use std::sync::Arc;

use cmdr_operations::OperationEventSink;
use cmdr_sync::model::{CompareOptions, PlanAction, SyncMode};
use cmdr_sync::presets::{
    MAX_PRESETS, PresetMove, PresetSaveRefusal, SyncLocation, SyncPreset, delete_in, move_in, rename_in, save_in,
};
use cmdr_sync::view::SyncShowFilters;

use crate::operations_host::{event_sink, operations, refuse_not_installed};
use crate::settings::load_sync_settings;
use crate::sync::app::{app_sync, tauri_emit};
use crate::sync::error::SyncError;
use crate::sync::last_settings::{LAST_SETTINGS, LastSync, SyncLastSettings};
use crate::sync::preset_store::PRESETS;
use crate::sync::session::{StartConsent, resolve_sides};
use crate::sync::wire::{
    SyncActionChanged, SyncOpened, SyncReady, SyncReview, SyncRowsPage, SyncStartedAnswer, SyncViewChanged,
};

/// Opens a session comparing `left` and `right` and starts walking both trees.
/// Answers its id at once; `SyncWalkProgress` reports each side's totals, and
/// `sync_wait_ready` hears how the walk ended. `volumeNotFound` / `invalidPath`
/// when a side can't be resolved, `rootsOverlap` when one root is or holds the other.
///
/// `proposal` is the id `propose_sync` made and the dialog carries (`None` for a person's own).
/// The backend holds what was proposed and who proposed it, so the webview can only point at a
/// proposal, and the session credits the run itself (`State::credited`): `sync_start` takes no
/// initiator.
#[tauri::command]
#[specta::specta]
pub async fn sync_open(
    app: tauri::AppHandle,
    left: SyncLocation,
    right: SyncLocation,
    mode: SyncMode,
    options: CompareOptions,
    proposal: Option<String>,
) -> Result<SyncOpened, SyncError> {
    let (left, right) = resolve_sides(&left, &right).await?;
    let session_id = app_sync().open(left, right, mode, options, proposal.as_deref(), tauri_emit(app));
    Ok(SyncOpened { session_id })
}

/// Waits for the session's running walk or pass, then answers the grid's size and
/// counts and the plan's review. Without a comparison, why: `rootUnreadable`,
/// `tooLarge`, `cancelled`.
#[tauri::command]
#[specta::specta]
pub async fn sync_wait_ready(app: tauri::AppHandle, session_id: String) -> Result<SyncReady, SyncError> {
    app_sync().wait_ready(&session_id, load_sync_settings(&app)).await
}

/// Cancels the session's running walk, content pass, or source check. Answers
/// whether one was running.
#[tauri::command]
#[specta::specta]
pub async fn sync_cancel(session_id: String) -> Result<bool, SyncError> {
    app_sync().cancel(&session_id)
}

/// Ends the session (the dialog closed), cancelling its work. Answers whether it was
/// open.
#[tauri::command]
#[specta::specta]
pub async fn sync_close(session_id: String) -> bool {
    app_sync().close(&session_id)
}

/// Visible rows `fromRow..fromRow + count` of the grid (at most 500).
#[tauri::command]
#[specta::specta]
pub async fn sync_get_rows(session_id: String, from_row: u32, count: u32) -> Result<SyncRowsPage, SyncError> {
    app_sync().rows(&session_id, from_row, count)
}

/// Opens or closes a folder row of comparison `generation`. Answers the grid's new
/// size, or `staleRows` when the rows were rebuilt since.
#[tauri::command]
#[specta::specta]
pub async fn sync_set_expanded(
    session_id: String,
    generation: u32,
    item_id: u32,
    expanded: bool,
) -> Result<SyncViewChanged, SyncError> {
    app_sync().set_expanded(&session_id, generation, item_id, expanded)
}

/// The show filters (`→ = ≠ ←`, duplicates, singles). Answers the grid's new size and
/// the counts.
#[tauri::command]
#[specta::specta]
pub async fn sync_set_filters(session_id: String, filters: SyncShowFilters) -> Result<SyncViewChanged, SyncError> {
    app_sync().set_filters(&session_id, filters)
}

/// The person's action for a row of comparison `generation`, cascading to a
/// folder's subtree, whatever the mode's promise (the review's `modeDeviation`
/// warns when it's broken). Answers the visible rows to
/// draw again, `actionRefused` with the plan's typed reason, or `staleRows` when
/// the rows were rebuilt since.
#[tauri::command]
#[specta::specta]
pub async fn sync_set_action(
    session_id: String,
    generation: u32,
    item_id: u32,
    action: PlanAction,
) -> Result<SyncActionChanged, SyncError> {
    app_sync().set_action(&session_id, generation, item_id, Some(action))
}

/// Puts a row of comparison `generation` (and its subtree) back to the plan's action.
#[tauri::command]
#[specta::specta]
pub async fn sync_reset_action(
    session_id: String,
    generation: u32,
    item_id: u32,
) -> Result<SyncActionChanged, SyncError> {
    app_sync().set_action(&session_id, generation, item_id, None)
}

/// New mode and options: re-walks when Subfolders or hidden files changed, else
/// re-classifies (or only re-plans for a mode change). Waits for it, then answers
/// as `sync_wait_ready`. `busy` while a walk or pass runs.
#[tauri::command]
#[specta::specta]
pub async fn sync_set_options(
    app: tauri::AppHandle,
    session_id: String,
    mode: SyncMode,
    options: CompareOptions,
) -> Result<SyncReady, SyncError> {
    app_sync()
        .set_options(&session_id, mode, options, load_sync_settings(&app))
        .await
}

/// Compares the content of every pair whose sizes match (Compare by content),
/// reporting `SyncContentProgress`. Cancel keeps what it settled. Answers as
/// `sync_wait_ready`.
#[tauri::command]
#[specta::specta]
pub async fn sync_compare_contents(app: tauri::AppHandle, session_id: String) -> Result<SyncReady, SyncError> {
    app_sync().compare_contents(&session_id, load_sync_settings(&app)).await
}

/// The confirmation: what a run would do in groups, the guards' refusals and
/// warnings, and how each side's deletes go, with each side's facts read now.
#[tauri::command]
#[specta::specta]
pub async fn sync_summary(app: tauri::AppHandle, session_id: String) -> Result<SyncReview, SyncError> {
    app_sync().review(&session_id, load_sync_settings(&app)).await
}

/// Runs the reviewed plan as one Sync operation (queue row, progress, pause,
/// cancel), credited to who the session says (a person's own dialog, or its proposer, mixed
/// when the plan changed since), reporting progress every `progressIntervalMs` (the transfer dialogs'
/// setting). `reviewChanged` (with the new review) when anything it depends on
/// changed since the last `sync_summary`; `guardRefused` while the guards refuse it.
/// `acceptedRemovalsPlan` is the `planRevision` of the review where the person switched on
/// "delete anyway": it lifts the removal limit for that one plan and no other refusal, and one that
/// isn't the plan's now answers `reviewChanged`. `null` accepts nothing.
/// Copies whose source changed since the comparison are left out, and counted.
#[tauri::command]
#[specta::specta]
pub async fn sync_start(
    app: tauri::AppHandle,
    session_id: String,
    progress_interval_ms: u64,
    accept_hidden_links: bool,
    accepted_removals_plan: Option<u64>,
) -> Result<SyncStartedAnswer, SyncError> {
    let engine = operations().map_err(|e| SyncError::CouldntStart {
        error: refuse_not_installed(e),
    })?;
    let events: Arc<dyn OperationEventSink> = event_sink().map_err(|e| SyncError::CouldntStart {
        error: refuse_not_installed(e),
    })?;
    app_sync()
        .start(
            &session_id,
            load_sync_settings(&app),
            engine,
            events,
            progress_interval_ms,
            StartConsent {
                hidden_links: accept_hidden_links,
                removals_of_plan: accepted_removals_plan,
            },
        )
        .await
}

/// The saved presets, top to bottom.
#[tauri::command]
#[specta::specta]
pub fn get_sync_presets() -> Vec<SyncPreset> {
    PRESETS.entries()
}

/// Saves a preset at the end of the list; one with the same name is replaced where
/// it stands. Answers the list after, or `listFull` past `MAX_PRESETS`.
#[tauri::command]
#[specta::specta]
pub fn save_sync_preset(app: tauri::AppHandle, preset: SyncPreset) -> Result<Vec<SyncPreset>, PresetSaveRefusal> {
    let mut refused = None;
    let presets = PRESETS.edit(&app, "a save", |presets| match save_in(presets, preset, MAX_PRESETS) {
        Ok(()) => true,
        Err(refusal) => {
            refused = Some(refusal);
            false
        }
    });
    refused.map_or(Ok(presets), Err)
}

/// Deletes a preset by id. No-op when it isn't there. Answers the list after.
#[tauri::command]
#[specta::specta]
pub fn delete_sync_preset(app: tauri::AppHandle, id: String) -> Vec<SyncPreset> {
    PRESETS.edit(&app, "a delete", |presets| delete_in(presets, &id))
}

/// Renames a preset in place; another preset with that name is replaced (the
/// dialog asks first). No-op for an unknown id or an empty name. Answers the list after.
#[tauri::command]
#[specta::specta]
pub fn rename_sync_preset(app: tauri::AppHandle, id: String, name: String) -> Vec<SyncPreset> {
    PRESETS.edit(&app, "a rename", |presets| rename_in(presets, &id, &name))
}

/// Move up / Move down: swaps a preset with its neighbor. No-op at that end of the
/// list or for an unknown id. Answers the list after.
#[tauri::command]
#[specta::specta]
pub fn move_sync_preset(app: tauri::AppHandle, id: String, direction: PresetMove) -> Vec<SyncPreset> {
    PRESETS.edit(&app, "a move", |presets| move_in(presets, &id, direction))
}

/// The settings the dialog last had, if any: the next ⌥⇧F5 opens with them.
#[tauri::command]
#[specta::specta]
pub fn get_sync_last_settings() -> Option<SyncLastSettings> {
    LAST_SETTINGS
        .entries(Some(1))
        .into_iter()
        .next()
        .map(|last| last.settings)
}

/// Remembers the settings the dialog closes with, for the next ⌥⇧F5.
#[tauri::command]
#[specta::specta]
pub fn save_sync_last_settings(app: tauri::AppHandle, settings: SyncLastSettings) {
    LAST_SETTINGS.add(&app, LastSync::new(settings), 1);
}
