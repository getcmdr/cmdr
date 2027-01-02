//! Turning a walk into a `ScanResult`: what a copy, move, or delete is about to
//! act on, and how big it is.
//!
//! The walk itself is `scan_walker.rs`, and the per-source bookkeeping over
//! the result is `scan_source_tracker.rs`. What stays here is the two entry points that produce
//! totals: `scan_sources` (local, over a list of top-level sources) and
//! `scan_subtree_with_oracle` (one subtree, cache-fed where a watcher can
//! vouch for it).

use cmdr_operation_log::types::OperationId;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::cancellable::run_cancellable_scoped;
use super::endings::NotLanded;
use super::error_classification::refused_by_the_source;
use super::event_sinks::OperationEventSink;
use super::mount_boundary::refused_at;
use super::protected_check::{self, Unchecked, Verdict};
use super::scan_cache::UnreadableFolder;
use super::scan_walker::{FilterWatch, WalkContext, walk_dir_recursive};
use super::transfer::volume::{PathRole, failed_path_text, map_volume_error};
use cmdr_fs::apple_double::SidecarRule;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_operation_log::types::SkipReason;

use super::state::{ScanResult, WriteOperationState};
use super::types::{
    MountedVolumeAction, SkipCause, WriteOperationError, WriteOperationPhase, WriteOperationType, WriteProgressEvent,
};

/// Scans source paths recursively, returns file list and totals.
/// Files come back in walk order: each source depth first, in the order given.
/// A transfer reorders them into its tree's order
/// (`ScanResult::order_by_transfer_tree`); a delete keeps walk order.
///
/// Uses polling-based cancellation to remain responsive even when filesystem
/// operations block (for example, on stuck network drives).
///
/// `landing` is the folder a transfer lands its sources in: an agent's copy or
/// move judges each entry there too (`ProtectedEntries::lands_in`), so a
/// folder merging into an existing tree can't land its children in autostart or
/// protected ground. `None` for a delete.
pub(super) fn scan_sources(
    sources: &[PathBuf],
    landing: Option<&Path>,
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
) -> Result<ScanResult, WriteOperationError> {
    let progress_interval = state.progress_interval;

    run_cancellable_scoped(
        || {
            scan_sources_internal(
                sources,
                landing,
                state,
                events,
                operation_id,
                operation_type,
                progress_interval,
            )
        },
        state,
        "scan",
        operation_id,
    )
}

/// Internal scan implementation (runs in background thread).
///
/// Its `ScanResult::per_path` is empty BY CONTRACT, and that's safe here for one
/// reason: this result is returned straight to its caller and never inserted
/// into the preview cache (`insert_scan_result` has exactly two production call
/// sites, both in `scan_preview.rs`), so no consumer can read the empty map and
/// mistake it for "these sources are files". ❌ Don't fill it to match
/// `run_scan_preview`'s shape: that costs a per-source counter bracket on the
/// local copy/move/delete hot path for a field nobody reads. If this result ever
/// starts crossing the cache, it has to collect `per_path` first.
fn scan_sources_internal(
    sources: &[PathBuf],
    landing: Option<&Path>,
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    progress_interval: Duration,
) -> Result<ScanResult, WriteOperationError> {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    // Write footprint (every file at full size) and `du`-equivalent source
    // footprint (each inode once). See `walk_dir_recursive`.
    let mut total_bytes = 0u64;
    let mut dedup_bytes = 0u64;
    let mut last_progress_time = crate::rt::now();
    let mut visited = HashSet::new();
    // Shared across all sources in this scan so a file hardlinked between
    // separate source roots still only contributes its bytes once, matching
    // what the indexer does for dir_stats aggregation.
    let mut seen_inodes: HashSet<u64> = HashSet::new();

    // Index-derived expected totals: the denominator the FE renders the
    // scan-phase progress bar against while the foolproof scan runs. `None`
    // when any source isn't in the index; the FE falls back to tallies only.
    let expected = state.scope().host().index().expected_totals(sources);
    log::debug!(
        "scan: op={} index expected={}",
        operation_id,
        expected
            .map(|e| format!("{} files / {} bytes", e.files, e.bytes))
            .unwrap_or_else(|| "(not available)".to_string())
    );

    // The operation owns this walk, so it knows its own gate: no claim to
    // resolve and no watchdog (that bounds a PREVIEW, not an operation's scan).
    let pause = super::scan_bridge::ScanPause::for_operation(Arc::clone(state));
    let sidecars = match operation_type {
        WriteOperationType::Delete => SidecarRule::listing_all(),
        _ => SidecarRule::new(),
    };
    let refuse_mounted_volume = |path: &Path| refused_at(path, MountedVolumeAction::Delete);
    // An agent's copy or move leaves out what the host protects, where it sits and
    // where it would land, each named in its skip list
    // (`WriteOperationState::protected`). The source being walked sets where its
    // entries land: `landing` joined with the path under the source's parent.
    let walking_from: std::cell::Cell<Option<&Path>> = std::cell::Cell::new(None);
    // ❗ One nobody can look at ends the scan, before anything moved: ❌ never let through, and
    // ❌ never called protected (`crate::protected_check`).
    let not_checked: std::cell::RefCell<Option<WriteOperationError>> = std::cell::RefCell::new(None);
    let leave_out_protected = |path: &Path, is_directory: bool| {
        let Some(protected) = state.protected.as_deref() else {
            return false;
        };
        if not_checked.borrow().is_some() {
            return true;
        }
        // A path with no app spelling can't be judged, so it stays out: fail closed.
        let landed_at = |path: &Path| crate::wire_paths::engine_app(path).ok();
        let lands = landing.zip(walking_from.get()).and_then(|(landing, from)| {
            // allowed-std-join: the local walk's native destination and a path under its source
            path.strip_prefix(from).ok().map(|under| landing.join(under))
        });
        // Judged against what the person agreed to, and only where it merges into a folder that
        // was there before (the scan runs before anything is created, so a folder there now was).
        let folder_existed = || {
            lands
                .as_deref()
                .and_then(Path::parent)
                .is_some_and(|folder| cmdr_fs::disk::symlink_metadata(folder).is_ok())
        };
        let ask = || {
            let app = crate::wire_paths::engine_app(path).ok()?;
            let landing = match &lands {
                Some(lands) => Some(landed_at(lands)?),
                None => None,
            };
            Some(match &landing {
                Some(landing) => protected_check::judge(protected, &app, is_directory, Some(landing), |at, grounds| {
                    state.landing_stays_out(at, grounds, folder_existed)
                }),
                None => protected_check::judge_where_it_sits(protected, &app, is_directory),
            })
        };
        let verdict = protected_check::ask_patiently(
            || state.intent().is_cancelled(),
            |verdict| {
                matches!(
                    verdict,
                    Some(Verdict::CantTell {
                        why: Unchecked::NoAnswer,
                        ..
                    })
                )
            },
            ask,
        );
        let left_out = match verdict {
            Some(Verdict::Goes) => false,
            Some(Verdict::StaysOut) | None => true,
            Some(Verdict::CantTell { end, at, why }) => {
                let role = match end {
                    protected_check::End::Source => PathRole::Source,
                    protected_check::End::Destination => PathRole::Destination,
                };
                let error = protected_check::no_answer(&at, why);
                *not_checked.borrow_mut() = Some(map_volume_error(&failed_path_text(&at), role, error));
                return true;
            }
        };
        if left_out {
            let shown = crate::wire_paths::engine_text(path);
            match is_directory {
                true => state.skips.record_folder(shown, SkipCause::Protected, None),
                false => state.skips.record(shown, SkipCause::Protected),
            }
            // Never in the scan's list, so the engine that copies it can't say it.
            state.settle(NotLanded::because(SkipReason::Protected).ending(0), 1);
        }
        left_out
    };
    let loops_left_out = std::cell::RefCell::new(Vec::new());
    let special_left_out = std::cell::RefCell::new(Vec::new());
    let out_of_reach = std::cell::RefCell::new(Vec::new());
    let filter = FilterWatch::new(state.copy_filter.clone());
    let unreadable = std::cell::RefCell::new(Vec::new());
    let ctx = WalkContext {
        // ❗ Only the rights to it, by the OS's own code: any other failure may be the whole drive's.
        on_unreadable_folder: &|path, error| {
            let no_rights = matches!(
                OsErrorClass::of_io(error),
                Some(OsErrorClass::AccessDenied | OsErrorClass::NotPermitted)
            );
            let is_left_out = no_rights && state.carry_on.is_on();
            if is_left_out {
                unreadable.borrow_mut().push(UnreadableFolder {
                    path: path.to_path_buf(),
                    error: refused_by_the_source(error, crate::wire_paths::engine_text(path)),
                });
            }
            is_left_out
        },
        on_out_of_reach: &|path| out_of_reach.borrow_mut().push(path.to_path_buf()),
        sidecars: &sidecars,
        os_junk: state.os_junk,
        filter: Some(&filter),
        protected: state
            .protected
            .is_some()
            .then_some(&leave_out_protected as &dyn Fn(&Path, bool) -> bool),
        progress_interval,
        is_cancelled: &|| state.intent().is_cancelled(),
        park_while_paused: &|| pause.park_while_paused(),
        on_io_error: &|path, e| WriteOperationError::IoError {
            path: crate::wire_paths::engine_text(path),
            message: cmdr_fs::error_detail::ErrorDetail::from_io(&e),
        },
        on_cancelled: &|| WriteOperationError::cancelled(),
        on_symlink_loop: &|path| WriteOperationError::SymlinkLoop {
            path: crate::wire_paths::engine_text(path),
        },
        on_hidden_loop: &|path| loops_left_out.borrow_mut().push(path.to_path_buf()),
        on_special_file: &|path| special_left_out.borrow_mut().push(path.to_path_buf()),
        on_mount_boundary: (operation_type == WriteOperationType::Delete).then_some(&refuse_mounted_volume),
        on_progress: &|files_done, dirs_done, bytes_done, current_file, current_dir| {
            log::debug!(
                "scan: emitting write-progress op={} phase=scanning files_found={} dirs_found={} bytes_found={}",
                operation_id,
                files_done,
                dirs_done,
                bytes_done
            );
            state.emit_progress_via_sink(
                events,
                WriteProgressEvent::new(
                    operation_id,
                    operation_type,
                    WriteOperationPhase::Scanning,
                    current_file.clone(),
                    files_done,
                    0,
                    bytes_done,
                    0,
                )
                .with_scan_meta(current_dir, dirs_done, expected),
            );
            state.scope().status().update(
                operation_id,
                WriteOperationPhase::Scanning,
                current_file,
                files_done,
                0,
                bytes_done,
                0,
            );
        },
        // The real copy/move/delete scan never samples for a compress estimate.
        on_file: None,
        // The online-only tally belongs to the confirmation dialog's PREVIEW: by
        // the time this walk runs the routing is already decided.
        online_only: None,
        listings: state.scope().host().listings(),
    };

    // Local FS scan goes through `LocalVolume`, which is always registered as
    // the `"root"` volume. Passing it threads the oracle through: when the source
    // (or any subdirectory we recurse into) is open in a pane with a live FSEvents
    // watcher, the walker skips the disk read for that level.
    let volume_id = Some(cmdr_fs::volume::root_volume_id_ref());

    for source in sources {
        let source_root = source.parent().unwrap_or(source);
        walking_from.set(Some(source_root));
        walk_dir_recursive(
            source,
            source_root,
            &mut files,
            &mut dirs,
            &mut total_bytes,
            &mut dedup_bytes,
            &mut last_progress_time,
            &mut visited,
            &mut seen_inodes,
            volume_id,
            &ctx,
        )?;
        if let Some(error) = not_checked.take() {
            return Err(error);
        }
    }

    // Emit final scanning progress. The scan-phase bar reports the dedup'd
    // running total (matches the inode-dedup'd index estimate); the final
    // snapshot does the same so it lands exactly on the estimate.
    log::debug!(
        "scan: emitting final write-progress op={} phase=scanning files={} write_bytes={} dedup_bytes={}",
        operation_id,
        files.len(),
        total_bytes,
        dedup_bytes
    );
    state.emit_progress_via_sink(
        events,
        WriteProgressEvent::new(
            operation_id,
            operation_type,
            WriteOperationPhase::Scanning,
            None,
            files.len(),
            files.len(),
            dedup_bytes,
            dedup_bytes,
        )
        .with_scan_meta(None, dirs.len(), expected),
    );

    Ok(ScanResult {
        file_count: files.len(),
        files,
        dirs,
        total_bytes,
        dedup_bytes,
        per_path: Vec::new(),
        tree: None,
        loops_left_out: loops_left_out.into_inner(),
        special_left_out: special_left_out.into_inner(),
        out_of_reach: out_of_reach.into_inner(),
        left_out_by_filter: filter.into_left_out(),
        unreadable: unreadable.into_inner(),
    })
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "scan_sidecar_tests.rs"]
mod sidecar_tests;
