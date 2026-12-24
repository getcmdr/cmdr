//! The tag editor's commands (the ⌃T popover and its rename dialog): pass-throughs to
//! `file_system::tag_editor` and the engine's `start_tag_rename`. Off macOS they answer
//! "nothing to do".

use cmdr_listing::ListingId;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use cmdr_fs::deadline::TimedOut;
use cmdr_fs::entry::TagRef;
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_operation_log::types::Initiator;
use cmdr_operations::{OperationEventSink, TagRenameConfig, WriteOperationError, WriteOperationStartResult};
use tokio_util::sync::CancellationToken;

use crate::file_system::tag_editor::{
    SystemTagColorNames, TagEditRefusal, TagEditReply, TagEditRequest, TagRenameCountRefusal, TagRenameCountReply,
    TagRenameRequest, TagsOnSelection, engine_reach, engine_rename,
};
use crate::ignore_poison::IgnorePoison;
use crate::operations_host::{event_sink, operations, refuse_not_installed};

/// Every name macOS gives the seven system color tags, in every language it ships: per color
/// index 1-7 (slot 0 is gray), so a tag Finder wrote as "Piros" draws as the red dot whatever the
/// app's language, plus red's name on this Mac today. Empty off macOS, or where Finder's table
/// moved.
#[tauri::command]
#[specta::specta]
pub fn get_system_tag_color_names() -> SystemTagColorNames {
    crate::file_system::tag_editor::system_color_names()
}

/// The rename counts in flight, by request id, for `cancel_tag_rename_count`.
static COUNTS_IN_FLIGHT: LazyLock<Mutex<HashMap<String, CancellationToken>>> = LazyLock::new(Mutex::default);

/// Counts what `request` would rename on `volume_id`, reading without writing: how many items
/// carry the old name, how many already carry the new one (a merge), and the color a merge
/// takes. `request_id` names the count, which `cancel_tag_rename_count` stops (a Spotlight
/// search included: its process is killed).
///
/// # Errors
///
/// [`TagRenameCountRefusal`] says why there's no number, so the dialog can say so honestly.
#[tauri::command]
#[specta::specta]
pub async fn count_tag_rename(
    volume_id: String,
    request: TagRenameRequest,
    request_id: String,
) -> Result<TagRenameCountReply, TagRenameCountRefusal> {
    let engine = operations().map_err(|_| TagRenameCountRefusal::CouldNotCount)?;
    let rename = engine_rename(&request).map_err(|_| TagRenameCountRefusal::NotSearchableHere)?;
    let cancel = CancellationToken::new();
    COUNTS_IN_FLIGHT
        .lock_ignore_poison()
        .insert(request_id.clone(), cancel.clone());
    let counted = crate::file_system::tag_editor::count_rename(engine, &volume_id, &request, &rename, &cancel).await;
    COUNTS_IN_FLIGHT.lock_ignore_poison().remove(&request_id);
    counted
}

/// Stops the count `request_id` (the dialog closed, or the person picked another scope). An
/// unknown id is a no-op: the count had already ended.
#[tauri::command]
#[specta::specta]
pub fn cancel_tag_rename_count(request_id: String) {
    if let Some(cancel) = COUNTS_IN_FLIGHT.lock_ignore_poison().remove(&request_id) {
        cancel.cancel();
    }
}

/// Starts renaming a tag on `volume_id` (`cmdr_operations::Operations::start_tag_rename`):
/// queued on the volume's lane, with progress, Stop, and an Undo through the history like
/// any write operation. A name Finder can't hold refuses as `invalid_name`; a scope nothing
/// can search (Spotlight off a local disk) as `attributes_unavailable`.
#[tauri::command]
#[specta::specta]
pub async fn start_tag_rename(
    volume_id: String,
    request: TagRenameRequest,
    progress_interval_ms: u64,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    let engine = operations().map_err(refuse_not_installed)?;
    let config = rename_config(volume_id.clone(), request, progress_interval_ms).await?;
    let events: Arc<dyn OperationEventSink> = event_sink().map_err(refuse_not_installed)?;
    engine.start_tag_rename(events, volume_id, config, initiator).await
}

/// The engine's config for `request`, or the typed refusal a start makes.
pub(crate) async fn rename_config(
    volume_id: String,
    request: TagRenameRequest,
    progress_interval_ms: u64,
) -> Result<TagRenameConfig, WriteOperationError> {
    let rename = engine_rename(&request).map_err(|_| WriteOperationError::InvalidName {
        path: request.to.clone(),
        message: ErrorDetail::path(request.to.clone()),
    })?;
    // No cancel here: the dialog's count already searched, and the deadline bounds this one.
    let reach = engine_reach(&volume_id, &request, &CancellationToken::new())
        .await
        .map_err(|_| WriteOperationError::AttributesUnavailable {
            path: request.folder.clone(),
            reason: cmdr_fs::metadata::AttributesUnavailable::NotSupportedHere,
        })?;
    Ok(TagRenameConfig {
        rename,
        reach,
        progress_interval_ms,
    })
}

/// What `paths` (rows of `listing_id`) carry: each tag once, with how many items carry it,
/// for the popover's tri-state rows. `timed_out` answers an empty summary.
#[tauri::command]
#[specta::specta]
pub async fn get_tags_on_selection(listing_id: String, paths: Vec<String>) -> TimedOut<TagsOnSelection> {
    crate::file_system::tag_editor::summarize_for_command(ListingId::from_wire(listing_id), paths).await
}

/// Applies the popover's staged `edits` to `paths`: one write per item, preserving every
/// other tag, journaled as ONE operation the history (and the toast's Undo) puts back. Items
/// whose tags can't be read are left alone and reported through `tags-skipped`.
#[tauri::command]
#[specta::specta]
pub async fn edit_tags(
    app: tauri::AppHandle,
    listing_id: String,
    paths: Vec<String>,
    edits: Vec<TagEditRequest>,
) -> Result<TimedOut<TagEditReply>, TagEditRefusal> {
    crate::file_system::tag_editor::edit_for_command(app, ListingId::from_wire(listing_id), paths, edits).await
}

/// The names the popover suggests: tags Cmdr has shown or written, Finder's own list
/// (read-only), and the seven colors.
#[tauri::command]
#[specta::specta]
pub fn get_tag_suggestions() -> Vec<TagRef> {
    crate::file_system::tag_editor::suggestions_for_command()
}
