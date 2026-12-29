//! Tauri commands for write operations (create, copy, move, delete, trash) and scan preview.

use crate::operations_host::{
    TauriScanPreviewSink, event_sink, operations, refuse_instant_not_installed, refuse_not_installed,
    refuse_scan_preview_not_installed, wire,
};
use crate::settled::broadcast_settled;
use cmdr_fs::volume::{VolumeId, root_volume_id, root_volume_id_ref};
use cmdr_operations::{
    ConflictId, ConflictResolution, ConflictResolutionOutcome, LockedSourcesAnswer, LockedSourcesAnswerOutcome,
    MUTATION_REPLY_DEADLINE, MutationError, MutationReply, MutationSettled, OperationEventSink, ScanPreviewPurpose,
    ScanPreviewRefusal, ScanPreviewStartResult, SourcesGoneAnswerOutcome, TrashRoutingAnswer, UndatedOriginalsAnswer,
    UndatedOriginalsOutcome, UnopenableArchiveAnswer, UnopenableArchiveAnswerOutcome, WriteOperationConfig,
    WriteOperationError, WriteOperationStartResult, reply_within, trash_routing_for_selection,
};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::time::Duration;

use crate::volume_registry::get_volume_manager;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::deadline::blocking_with_timeout;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::{Initiator, OperationId};

use super::expand_tilde;
use crate::commands::wire_path;

/// Creates a folder. Thin pass-through to the managed create op
/// (`Operations::create_directory_managed`): expand tilde (root only), answer within
/// `MUTATION_REPLY_DEADLINE`, and ship the typed `MutationError` the frontend
/// renders its words from. A create still running at the deadline answers
/// `StillRunning` and reports its end on `mutation-settled`
/// (`crates/cmdr-operations/src/mutation_reply.rs`).
#[tauri::command]
#[specta::specta]
pub async fn create_directory(
    app: tauri::AppHandle,
    volume_id: Option<String>,
    parent_path: String,
    name: String,
    initiator: Initiator,
) -> Result<MutationReply, MutationError> {
    let volume_id = volume_id.map(VolumeId::from_wire);
    create_directory_replying(
        volume_id,
        parent_path,
        name,
        initiator,
        broadcast_settled(app, wire::MutationSettled),
    )
    .await
}

/// [`create_directory`] with the settle delivery passed in.
async fn create_directory_replying(
    volume_id: Option<VolumeId>,
    parent_path: String,
    name: String,
    initiator: Initiator,
    on_settled: impl FnOnce(MutationSettled) + Send + 'static,
) -> Result<MutationReply, MutationError> {
    create_entry_replying(NewEntry::Folder, volume_id, parent_path, name, initiator, on_settled).await
}

/// Creates an empty file. Same shape as [`create_directory`].
#[tauri::command]
#[specta::specta]
pub async fn create_file(
    app: tauri::AppHandle,
    volume_id: Option<String>,
    parent_path: String,
    name: String,
    initiator: Initiator,
) -> Result<MutationReply, MutationError> {
    let volume_id = volume_id.map(VolumeId::from_wire);
    create_file_replying(
        volume_id,
        parent_path,
        name,
        initiator,
        broadcast_settled(app, wire::MutationSettled),
    )
    .await
}

/// [`create_file`] with the settle delivery passed in.
async fn create_file_replying(
    volume_id: Option<VolumeId>,
    parent_path: String,
    name: String,
    initiator: Initiator,
    on_settled: impl FnOnce(MutationSettled) + Send + 'static,
) -> Result<MutationReply, MutationError> {
    create_entry_replying(NewEntry::File, volume_id, parent_path, name, initiator, on_settled).await
}

/// Which create a new-entry command runs.
#[derive(Clone, Copy)]
enum NewEntry {
    Folder,
    File,
}

/// The one body behind [`create_directory_replying`] and [`create_file_replying`].
async fn create_entry_replying(
    kind: NewEntry,
    volume_id: Option<VolumeId>,
    parent_path: String,
    name: String,
    initiator: Initiator,
    on_settled: impl FnOnce(MutationSettled) + Send + 'static,
) -> Result<MutationReply, MutationError> {
    let engine = operations().map_err(refuse_instant_not_installed)?;
    let parent = wire_path::start_path(&expand_parent(volume_id.as_ref(), &parent_path))?;
    // Named up front, so a `StillRunning` reply can say which operation to watch and cancel.
    let operation_id = cmdr_operation_log::new_operation_id();
    let reply_id = Some(operation_id.clone());
    match kind {
        NewEntry::Folder => {
            let work = engine.create_directory_managed_as(operation_id, volume_id, parent, name, initiator);
            reply_within(MUTATION_REPLY_DEADLINE, reply_id, work, on_settled).await
        }
        NewEntry::File => {
            let work = engine.create_file_managed_as(operation_id, volume_id, parent, name, initiator);
            reply_within(MUTATION_REPLY_DEADLINE, reply_id, work, on_settled).await
        }
    }
}

/// Expands tilde for local (`root`) parents only; volume paths are
/// volume-relative and must never be tilde-expanded.
fn expand_parent(volume_id: Option<&VolumeId>, parent_path: &str) -> String {
    if volume_id.is_none_or(|id| id == root_volume_id_ref()) {
        expand_tilde(parent_path)
    } else {
        parent_path.to_string()
    }
}

// ============================================================================
// Write operations (copy, move, delete)
// ============================================================================

/// Sources a local start takes: each tilde expanded, then read at the command edge.
fn tilde_expanded_checked(sources: &[String]) -> Result<Vec<AppPathBuf>, WriteOperationError> {
    let expanded: Vec<String> = sources.iter().map(|s| expand_tilde(s)).collect();
    Ok(wire_path::start_paths(expanded.iter().map(String::as_str))?)
}

/// A same-`root` destination, the Move dialog's VOLUME-RELATIVE box text, as the app
/// path the start takes, anchored on the boot volume's root (`wire_path::start_destination`):
/// on Windows that root is `C:/`, so `/Users/x` is `C:/Users/x`; on macOS and Linux it's `/`,
/// and the path is the one sent. With no boot volume registered (a test), the text as sent,
/// tilde expanded. A `..` in it was resolved before this (`wire_path::transfer_destination`).
pub(super) fn same_root_destination(text: &str) -> Result<AppPathBuf, WriteOperationError> {
    same_root_destination_on(get_volume_manager().get(cmdr_fs::volume::DEFAULT_VOLUME_ID), text)
}

/// [`same_root_destination`] on a given boot volume (`~` expanded on a local root, as a
/// copy's destination is).
fn same_root_destination_on(root: Option<Arc<dyn Volume>>, text: &str) -> Result<AppPathBuf, WriteOperationError> {
    let Some(root) = root else {
        return Ok(wire_path::start_path(&expand_tilde(text))?);
    };
    let expanded = if root.local_path().is_some() {
        expand_tilde(text)
    } else {
        text.to_owned()
    };
    Ok(wire_path::start_destination(root.root(), &expanded)?)
}

/// Recursively deletes files and directories. Same events as `move_between_volumes`.
/// When `volume_id` is provided and is not "root", routes through the Volume trait.
#[tauri::command]
#[specta::specta]
pub async fn delete_files(
    sources: Vec<String>,
    volume_id: Option<String>,
    config: Option<WriteOperationConfig>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    let volume_id = volume_id.map(VolumeId::from_wire);
    let events: Arc<dyn OperationEventSink> = event_sink().map_err(refuse_not_installed)?;
    delete_files_with(events, sources, volume_id, config, initiator).await
}

/// [`delete_files`] with the sink passed in.
async fn delete_files_with(
    events: Arc<dyn OperationEventSink>,
    sources: Vec<String>,
    volume_id: Option<VolumeId>,
    config: Option<WriteOperationConfig>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    // Before `install` there is no engine to start on: refuse, never write.
    let engine = operations().map_err(refuse_not_installed)?;
    let is_local = volume_id.as_ref().is_none_or(|id| id == root_volume_id_ref());
    // Read at the command edge (`wire_path`): `x/link/` names the link, and a `..`
    // refuses the whole delete before anything goes.
    let sources = if is_local {
        tilde_expanded_checked(&sources)?
    } else {
        wire_path::start_paths(sources.iter().map(String::as_str))?
    };
    let config = config.unwrap_or_default();

    // Deleting an entry INSIDE an archive routes to the managed archive-edit
    // driver inside `delete_files_start` (a `{ delete }` changeset), so no
    // rejection here. The `.zip` file itself deletes on the normal path.
    engine
        .delete_files_start(events, sources, config, volume_id, initiator, None)
        .await
}

/// Moves files to macOS Trash. Same events as `move_between_volumes` but with `operationType: trash`.
#[tauri::command]
#[specta::specta]
pub async fn trash_files(
    sources: Vec<String>,
    item_sizes: Option<Vec<u64>>,
    config: Option<WriteOperationConfig>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    // Before `install` there is no engine to start on: refuse, never write.
    let engine = operations().map_err(refuse_not_installed)?;
    let sources = tilde_expanded_checked(&sources)?;
    let config = config.unwrap_or_default();

    // A path inside a routed namespace (an archive, a repo's `.git` trees, a restic view)
    // is refused once, by `trash_files_start`, on the source side.
    let events: Arc<dyn OperationEventSink> = event_sink().map_err(refuse_not_installed)?;
    engine
        .trash_files_start(
            events, sources, item_sizes, config, initiator,
            // No source binding: the user picked these in the pane they are looking at.
            None,
        )
        .await
}

/// Paths come from the pane the user is looking at, so this is a read-tier
/// question. The work is a `canonicalize` plus an `lstat` per selected item; the
/// timeout only bites when one of them sits on a hung mount.
const TRASH_ROUTING_TIMEOUT: Duration = Duration::from_secs(2);

/// Answers whether an F8 over `sources` has to run as a permanent delete because
/// the selection holds online-only content in a cloud-storage folder, which a
/// trash would download before it could move.
///
/// Asked before the confirmation dialog opens, so the dialog can say why it's
/// asking about a delete. A timeout degrades to `Trash`, which is today's
/// behavior: the attempt goes to the OS and a refusal speaks for itself. The
/// answer's `folder_may_hold_online_only` says the dialog's own scan walk still
/// has to finish the question; see `delete/cloud_trash.rs`.
#[tauri::command]
#[specta::specta]
pub async fn trash_routing_for_paths(sources: Vec<String>) -> TrashRoutingAnswer {
    let sources: Vec<PathBuf> = sources.iter().map(|s| PathBuf::from(expand_tilde(s))).collect();
    blocking_with_timeout(TRASH_ROUTING_TIMEOUT, TrashRoutingAnswer::TRASH, move || {
        trash_routing_for_selection(&sources)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub fn cancel_write_operation(operation_id: String, rollback: bool) {
    // Before `install` nothing is registered to cancel.
    if let Ok(engine) = operations() {
        engine.cancel_write_operation(&OperationId::from_wire(operation_id), rollback);
    }
}

// ============================================================================
// Scan preview (for Copy dialog live stats)
// ============================================================================

/// Scans source files for Copy dialog stats. Results are cached for reuse by the actual copy.
/// Emits scan-preview-progress, scan-preview-complete, scan-preview-error, scan-preview-cancelled.
///
/// When `source_volume_id` is provided and is not "root", the scan uses the Volume trait
/// (enabling MTP and other non-local volumes). Otherwise, uses `std::fs` for local scanning.
#[allow(clippy::too_many_arguments, reason = "Tauri commands require top-level arguments")]
#[tauri::command]
#[specta::specta]
pub async fn start_scan_preview(
    app: tauri::AppHandle,
    // The dialog's own, so its Cancel frees the preview before this answers.
    preview_id: String,
    sources: Vec<String>,
    source_volume_id: Option<String>,
    progress_interval_ms: Option<u64>,
    // Which dialog this walk serves: a transfer's also builds its live tree,
    // a compress's samples a compressed-size estimate (local sources only).
    purpose: ScanPreviewPurpose,
    // What the transfer will leave out, so the totals match what it writes
    // (`cmdr_fs::os_junk_files`). `None` (a delete) is `Include`.
    os_junk_files: Option<cmdr_fs::os_junk_files::OsJunkFiles>,
    // The files a copy takes, by name ("Only some files"). `None` takes all.
    only_files: Option<cmdr_fs::name_filter::NameFilter>,
) -> Result<ScanPreviewStartResult, ScanPreviewRefusal> {
    let (received, count) = (std::time::Instant::now(), sources.len()); // after the IPC hop (#1952)
    let volume_id = source_volume_id.map_or_else(root_volume_id, VolumeId::from_wire);
    let is_local = volume_id == *root_volume_id_ref();
    let sources: Vec<AppPathBuf> = sources // a `..` row (a logged sender bug) has nothing to preview
        .iter()
        .filter_map(|row| wire_path::pre_check_path(row, is_local).ok())
        .collect();

    let progress_interval = progress_interval_ms.unwrap_or(500);
    let events = Arc::new(TauriScanPreviewSink::new(app));
    let Ok(engine) = operations() else {
        return Ok(refuse_scan_preview_not_installed(&*events, preview_id));
    };
    // The engine picks the volume that reads the sources, routed ones included.
    let started = engine
        .start_scan_preview(
            events,
            preview_id,
            sources,
            volume_id,
            progress_interval,
            purpose,
            cmdr_fs::volume::LeftOutFiles::of_copy(os_junk_files.unwrap_or_default(), &only_files.unwrap_or_default()),
        )
        .await;
    let took = received.elapsed();
    log::debug!("scan preview command: started {took:.1?} after receipt, paths: {count}");
    started
}

#[tauri::command]
#[specta::specta]
pub fn cancel_scan_preview(preview_id: String) {
    // Before `install` there's no walk to cancel.
    if let Ok(engine) = operations() {
        engine.cancel_scan_preview(&preview_id);
    }
}

/// In Stop mode, the operation pauses on conflict and waits for this call to
/// proceed. The `write-conflict` event reaches every webview, so several
/// surfaces can be showing the same prompt; the returned outcome tells this
/// caller whether ITS answer is the one the operation acted on, so a surface
/// that lost the race takes its prompt down instead of hanging on it.
///
/// `conflict_id` names the clash being answered (it arrives on the event). An
/// answer for a clash the operation has already moved past is refused as
/// `stale_answer` rather than applied to whatever it is parked on now.
#[tauri::command]
#[specta::specta]
pub fn resolve_write_conflict(
    operation_id: String,
    conflict_id: ConflictId,
    resolution: ConflictResolution,
    apply_to_all: bool,
) -> ConflictResolutionOutcome {
    operations().map_or(ConflictResolutionOutcome::UnknownOperation, |engine| {
        engine.resolve_write_conflict(
            &OperationId::from_wire(operation_id),
            conflict_id,
            resolution,
            apply_to_all,
        )
    })
}

/// Compares the two files of the clash `operation_id` is parked on again, after
/// a `write-conflict-compared` said one of them couldn't be read. `true` when the
/// comparison started; its progress and verdict then arrive as events. `false`
/// when there is nothing to compare again: the clash is over, or it was never
/// compared, or its verdict is final.
#[tauri::command]
#[specta::specta]
pub fn retry_conflict_compare(operation_id: String, conflict_id: ConflictId) -> bool {
    operations().is_ok_and(|engine| engine.retry_conflict_compare(&OperationId::from_wire(operation_id), conflict_id))
}

/// Carries a queued operation on without the sources that left while it waited
/// (the person's "Move the rest"). It asked through `write-sources-gone`;
/// cancelling instead is the ordinary `cancel_operation`. The outcome says
/// whether this answer is the one that reached it.
#[tauri::command]
#[specta::specta]
pub fn continue_without_gone_sources(operation_id: String) -> SourcesGoneAnswerOutcome {
    operations().map_or(SourcesGoneAnswerOutcome::UnknownOperation, |engine| {
        engine.continue_without_gone_sources(&OperationId::from_wire(operation_id))
    })
}

/// Answers a move that asked, through `write-locked-sources`, whether to unlock
/// its Locked items: Move anyway or Skip them. Cancelling instead is the ordinary
/// `cancel_operation`. The outcome says whether this answer is the one that
/// reached it.
#[tauri::command]
#[specta::specta]
pub fn answer_locked_sources(operation_id: String, answer: LockedSourcesAnswer) -> LockedSourcesAnswerOutcome {
    operations().map_or(LockedSourcesAnswerOutcome::UnknownOperation, |engine| {
        engine.answer_locked_sources(&OperationId::from_wire(operation_id), answer)
    })
}

/// Answers a compress that asked, through `write-unopenable-archive`, whether to
/// make an archive Cmdr couldn't open afterwards: Make it anyway, or a zip instead
/// where the question offered one. Cancelling instead is the ordinary
/// `cancel_operation`. The outcome says whether this answer is the one that
/// reached it.
#[tauri::command]
#[specta::specta]
pub fn answer_unopenable_archive(
    operation_id: String,
    answer: UnopenableArchiveAnswer,
) -> UnopenableArchiveAnswerOutcome {
    operations().map_or(UnopenableArchiveAnswerOutcome::UnknownOperation, |engine| {
        engine.answer_unopenable_archive(&OperationId::from_wire(operation_id), answer)
    })
}

/// Answers what becomes of the originals a finished move left because their device
/// gives no dates (`AppearedDuringMove::undated_count` on its `write-complete`):
/// they stay, or a delete of its own looks at each once more and takes the ones
/// that still match their copies. The answer names the move and nothing else:
/// which files those are is the engine's own record.
#[tauri::command]
#[specta::specta]
pub fn answer_undated_originals(operation_id: String, answer: UndatedOriginalsAnswer) -> UndatedOriginalsOutcome {
    let (Ok(engine), Ok(events)) = (operations(), event_sink()) else {
        return UndatedOriginalsOutcome::NothingWaits;
    };
    engine.answer_undated_originals(events, &OperationId::from_wire(operation_id), answer)
}

#[cfg(test)]
#[path = "write_ops_wire_path_test.rs"]
mod write_ops_wire_path_test;

#[cfg(test)]
#[path = "write_ops_destination_test.rs"]
mod write_ops_destination_test;

#[cfg(test)]
#[path = "write_ops_test.rs"]
mod tests;
