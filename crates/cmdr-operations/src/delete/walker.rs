//! The local-FS delete: a depth-first scan, then `fs::remove_*` per entry.
//! The volume-aware twin is `volume_walker.rs`.

use cmdr_fs::disk as fs;
use cmdr_operation_log::types::OperationId;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::error_classification::IoResultExt;
use super::super::event_sinks::OperationEventSink;
use super::super::scan::scan_sources;
use super::super::scan_source_tracker::{FileVerdict, SourceItemTracker};
use super::super::state::WriteOperationState;
use super::super::types::{
    DryRunResult, SourceItemOutcome, WriteOperationConfig, WriteOperationError, WriteOperationPhase,
    WriteOperationType, WriteProgressEvent, WriteSourceItemDoneEvent,
};

use super::super::endings::ItemEnding;
use super::completed::{emit_deleted, emit_stopped};
use super::folder_stayed::{folder_stayed, is_not_empty};
use super::volume_loops::link_leads_back;

// ============================================================================
// Delete implementation
// ============================================================================

/// Refuses `leaf` where a folder on its way, up to the picked item, is a link that its mount gives
/// away: the walk went through it, and `leaf` is a file of the folder it leads to. `sure` holds the
/// folders asked about already, so each costs one `statfs`, and one small read on such a mount.
fn refuse_below_a_given_link(
    sources: &[PathBuf],
    sure: &mut HashSet<PathBuf>,
    leaf: &Path,
) -> Result<(), WriteOperationError> {
    let mut at = leaf;
    while let Some(folder) = at.parent().filter(|_| !sources.iter().any(|source| source == at)) {
        if sure.contains(folder) {
            break;
        }
        if cmdr_fs::dir_read::hidden_loops::gives_away_a_link(folder) {
            return Err(WriteOperationError::LinkActsOnTarget {
                path: crate::wire_paths::engine_text(folder),
            });
        }
        sure.insert(folder.to_path_buf());
        at = folder;
    }
    Ok(())
}

/// Whether every folder a preview walked is still one, or gone. Where a link took its place, the
/// list's paths are files of the folder it leads to.
fn still_folders(dirs: &[PathBuf]) -> bool {
    !(dirs.iter()).any(|dir| fs::symlink_metadata(dir).is_ok_and(|now| !now.is_dir()))
}

/// Removes one leaf of a local delete (a file, or a link as itself) and journals it. An item
/// already gone counts as done; a refusal is the delete's error.
fn remove_one_leaf(
    state: &WriteOperationState,
    operation_id: &OperationId,
    path: &Path,
    progress_bytes: u64,
) -> Result<(), WriteOperationError> {
    // Defensive: register with the downloads watcher's ignore set so a
    // future "deleted from Downloads" event source wouldn't surprise us.
    // No-ops outside ~/Downloads.
    state.scope().host().announce(path);
    // A lock the OS would delete through (Windows' read-only file) stops the delete
    // here, as Locked, the way the OS's own refusal stops it on macOS.
    if crate::local_disk::locked_against_removal(path) {
        return Err(WriteOperationError::FileLocked {
            path: crate::wire_paths::engine_text(path),
        });
    }
    // A leaf is a file or a link, the link removed as itself: a Windows folder link
    // needs `RemoveDirectoryW`, which `remove_file` isn't (#1386).
    match crate::local_disk::remove_leaf(path) {
        // Journal the deleted leaf so "when did I delete dog.jpg" is searchable.
        // Delete is never rollbackable (the op finalizes `permanent_delete`), so
        // these rows exist purely for search — one per leaf, deliberately.
        Ok(()) => super::super::journal::record_local_leaf(
            state.scope(),
            cmdr_operation_log::types::EntryType::File,
            path,
            None,
            Some(progress_bytes as i64),
            None,
            None,
            false,
            cmdr_operation_log::types::ItemOutcome::Done,
            None,
        ),
        // Gone between the scan and its unlink: its absence is what this delete
        // is for, so carry on (`already_gone.rs`). No journal row: we removed nothing.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            log::info!(
                target: "already_gone",
                "op={operation_id}: {} vanished before its unlink; counting it as done",
                cmdr_fs::log_private::LogPrivate::path(path)
            );
        }
        Err(error) => Err::<(), _>(error).with_path(path)?,
    }
    Ok(())
}

pub(crate) fn delete_files_with_progress_inner(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    sources: &[PathBuf],
    config: &WriteOperationConfig,
) -> Result<(), WriteOperationError> {
    crate::share_links::still_as_asked_on_disk(state, sources)?;
    // Phase 1: Scan (or reuse cached preview results)
    let scan_result = if let Some(preview_id) = &config.preview_id {
        // Volume scans cache aggregate stats and list nothing; the per-file
        // delete loop needs the lists, so treat one as a miss and fall through to
        // a fresh local scan. So is a list that would lead through a link by now.
        let previews = state.scope().stores().previews();
        if let Some(cached) = previews
            .take_cached_delete_scan(preview_id, sources)
            .filter(|c| !(c.files.is_empty() && c.dirs.is_empty()) && still_folders(&c.dirs))
        {
            log::debug!(
                "delete_files_with_progress: reusing cached scan for operation_id={}, preview_id={}, files={}, bytes={}",
                operation_id,
                preview_id,
                cached.file_count,
                cached.total_bytes
            );
            cached
        } else {
            log::warn!(
                "preview_id={} cache miss despite frontend coordination, starting fresh scan for operation_id={}",
                preview_id,
                operation_id
            );
            scan_sources(sources, None, state, events, operation_id, WriteOperationType::Delete)?
        }
    } else {
        scan_sources(sources, None, state, events, operation_id, WriteOperationType::Delete)?
    };

    // A link back up its own path can't go: the mount calls it the folder it
    // leads to, and that one isn't empty. Refused whole, before anything is
    // removed, ❌ never a delete that reports itself done with the folder still there.
    if let Some(link) = scan_result.loops_left_out.first() {
        return Err(link_leads_back(link));
    }

    // Handle dry-run mode (delete has no conflicts)
    if config.dry_run {
        events.emit_dry_run_complete(DryRunResult {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::Delete,
            files_total: scan_result.file_count,
            // Delete frees the `du`-equivalent source footprint (a hardlinked
            // inode survives until its last link is removed), so report
            // `dedup_bytes`, not the write footprint.
            bytes_total: scan_result.dedup_bytes,
            conflicts_total: 0,
            conflicts: Vec::new(),
            conflicts_sampled: false,
        });
        return Ok(());
    }

    // What no path reaches stays, and every folder above it (`out_of_reach.rs`).
    crate::out_of_reach::note_unreached_paths(state, &scan_result.out_of_reach);

    // The scan's per-directory mount test may have run in a preview, before a
    // drive was mounted inside the selection; the list would then name the
    // drive's files. Asked again here, right before anything is removed.
    super::super::mount_boundary::refuse_deleting_a_mount(sources)?;

    // So may permissions have changed, and a delete that meets something it can't remove
    // has already removed every file before it.
    let files = scan_result.files.iter().map(|file| file.path.as_path());
    let items = files.chain(scan_result.dirs.iter().map(PathBuf::as_path));
    super::unwritable_folders::refuse_what_cannot_go(sources, items, &|| state.intent().is_cancelled())?;

    state
        .endings
        .plan_removal(scan_result.file_count, scan_result.dedup_bytes);

    // Phase 2: Delete files first (deepest first)
    let mut files_done = 0;
    let mut bytes_done = 0u64;
    let mut last_progress_time = crate::rt::now();

    // Emit initial Deleting-phase event with totals. Important when reusing a
    // cached preview: no scanning events were emitted by the BE, so the FE
    // still has scan-phase tallies on screen. This event flips the FE to the
    // active-phase UI with the correct denominator on file/byte progress.
    // The byte denominator is `dedup_bytes`: delete frees each inode once, and
    // the per-file numerator below sums `progress_bytes` (also dedup'd).
    state.emit_progress_via_sink(
        events,
        WriteProgressEvent::new(
            operation_id,
            WriteOperationType::Delete,
            WriteOperationPhase::Deleting,
            None,
            0,
            scan_result.file_count,
            0,
            scan_result.dedup_bytes,
        ),
    );
    state.scope().status().update(
        operation_id,
        WriteOperationPhase::Deleting,
        None,
        0,
        scan_result.file_count,
        0,
        scan_result.dedup_bytes,
    );

    let mut tracker = SourceItemTracker::new(&scan_result.files);

    let mut sure = HashSet::new();
    // Delete files
    for file_info in &scan_result.files {
        // The cooperative boundary, between files in the destructive phase.
        // Only the delete phase is gated; the scan recursion is not, so pausing
        // mid-scan can't freeze a half-counted "Scanning…".
        if state.stop_or_park_sync() {
            return Err(emit_stopped(
                events,
                state,
                operation_id,
                WriteOperationType::Delete,
                None,
            ));
        }

        // Use `progress_bytes` (dedup'd per file) so the numerator stays in
        // lockstep with the `dedup_bytes` denominator: a hardlinked inode is
        // freed once, on its last unlink. See `state.rs::FileInfo` and
        // `ScanResult::dedup_bytes`.
        let progress_bytes = file_info.progress_bytes;

        let removed = refuse_below_a_given_link(sources, &mut sure, &file_info.path)
            .and_then(|()| remove_one_leaf(state, operation_id, &file_info.path, progress_bytes));
        if let Err(error) = removed {
            let error = crate::share_links::name_the_way_out_on_disk(state, error);
            // The status cache is what the `write-error` reads for `progress_at_stop`, and
            // progress frames reach it only every `progress_interval`: without this, a
            // refusal inside the first frame said nothing was deleted while files were
            // already gone for good (ERR-RB2XQ, cmdr-reports#122).
            state.scope().status().update(
                operation_id,
                WriteOperationPhase::Deleting,
                None,
                files_done,
                scan_result.file_count,
                bytes_done,
                scan_result.dedup_bytes,
            );
            return Err(error);
        }

        files_done += 1;
        bytes_done += progress_bytes;
        state.settle(ItemEnding::Removed { bytes: progress_bytes }, 1);

        // Delete has no Skip: reaching here means the entry is unlinked, so
        // every file is a `CarriedOut` and the tracker's verdict is always
        // `Done`.
        if let Some(finished) = tracker.record(file_info, FileVerdict::CarriedOut) {
            let source_path = crate::wire_paths::engine_text(&finished.source_path);
            // Every file under this top-level item is unlinked, so what can keep it there is an
            // item no path reaches.
            let kept = state.stays_unreached_under(&source_path);
            events.emit_source_item_done(WriteSourceItemDoneEvent {
                operation_id: operation_id.to_string(),
                source_path,
                source_removed: !kept,
                outcome: if kept {
                    SourceItemOutcome::Skipped
                } else {
                    finished.outcome
                },
                skip_reason: None,
            });
        }

        // Emit progress
        if crate::rt::since(last_progress_time) >= state.progress_interval {
            let current_file = file_info.path.file_name().map(|n| n.to_string_lossy().to_string());
            state.emit_progress_via_sink(
                events,
                WriteProgressEvent::new(
                    operation_id,
                    WriteOperationType::Delete,
                    WriteOperationPhase::Deleting,
                    current_file.clone(),
                    files_done,
                    scan_result.file_count,
                    bytes_done,
                    scan_result.dedup_bytes,
                ),
            );
            state.scope().status().update(
                operation_id,
                WriteOperationPhase::Deleting,
                current_file,
                files_done,
                scan_result.file_count,
                bytes_done,
                scan_result.dedup_bytes,
            );
            last_progress_time = crate::rt::now();
        }
    }

    // The first folder that stayed for a reason nothing has told the person yet.
    let mut first_kept: Option<(&PathBuf, std::io::Error)> = None;
    // Delete directories (in reverse order - deepest first)
    for dir in scan_result.dirs.iter().rev() {
        // The cooperative boundary (delete phase, between dirs).
        if state.stop_or_park_sync() {
            return Err(emit_stopped(
                events,
                state,
                operation_id,
                WriteOperationType::Delete,
                None,
            ));
        }

        // Only remove if empty (files should already be deleted)
        state.scope().host().announce(dir);
        match fs::remove_dir(dir) {
            Ok(()) => state.endings.folder_removed(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) if state.stays_unreached_under(&crate::wire_paths::engine_text(dir)) => {}
            // The rest still goes; deepest first, so this one is the cause of any above it.
            Err(error) => _ = first_kept.get_or_insert((dir, error)),
        }
    }

    // A folder that's still there was never deleted, ❌ so this never ends as done: something
    // arrived in it meanwhile, or the OS wouldn't let it go.
    if let Some((dir, error)) = first_kept {
        state.scope().status().update(
            operation_id,
            WriteOperationPhase::Deleting,
            None,
            files_done,
            scan_result.file_count,
            bytes_done,
            scan_result.dedup_bytes,
        );
        let holds_items = is_not_empty(&error);
        return Err::<(), _>(error)
            .with_path(dir)
            .map_err(|cause| folder_stayed(crate::wire_paths::engine_text(dir), holds_items, cause));
    }

    // No fsync after a delete: a non-durable delete fails annoyance-class (a
    // deleted file can reappear after a crash → the user re-deletes; never data
    // loss), so targeted fsync isn't worth its cost — and dropping the old
    // whole-machine global sync (`sync(2)`) also removes the stall it caused on
    // unrelated apps (AGENTS.md principle #5). This is a deliberate, slight
    // reduction of an already-weak fire-and-forget guarantee, not an accident.
    // See `CLAUDE.md` § "Durability".

    emit_deleted(events, state, operation_id);

    Ok(())
}
