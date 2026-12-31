//! The dry run: what a copy or move WOULD do, without doing any of it.
//!
//! Same walk as a real scan (`scan_walker.rs`), plus per-file conflict
//! detection, so the caller can show "12 files, 3 conflicts" before anything is
//! written. ❗ It writes nothing and creates nothing, and `handle_dry_run` is
//! the whole entry point: it answers `Ok(true)` when the caller must stop
//! because the dry run has spoken for the operation.

use crate::rt::Instant;
use cmdr_fs::disk as fs;
use cmdr_operation_log::types::OperationId;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::cancellable::run_cancellable_scoped;
use super::conflict::{calculate_dest_path, create_conflict_info, sample_conflicts};
use super::error_classification::IoResultExt;
use super::event_sinks::OperationEventSink;
use super::state::WriteOperationState;
use super::types::{ConflictInfo, ScanProgressEvent, WriteOperationError, WriteOperationType};
use super::validation::is_symlink_loop;
use cmdr_fs::dir_read::hidden_loops::{Entering, FolderFacts, LoopGuard, Place};
use cmdr_fs::file_identity::{NodeStat, device_of};
use cmdr_fs::log_private::LogPrivate;
// ============================================================================
// Dry-run scanning (with conflict detection)
// ============================================================================

/// Result of a dry-run scan including conflicts.
pub(super) struct DryRunScanResult {
    pub file_count: usize,
    pub total_bytes: u64,
    pub conflicts: Vec<ConflictInfo>,
}

/// Performs a dry-run scan: scans sources, detects conflicts at destination.
/// Emits ScanProgressEvent during scanning with conflict counts.
///
/// Uses polling-based cancellation to remain responsive even when filesystem
/// operations block (for example, on stuck network drives).
#[allow(
    clippy::too_many_arguments,
    reason = "Recursive fn requires passing state through multiple levels"
)]
pub(super) fn dry_run_scan(
    sources: &[PathBuf],
    destination: &Path,
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    progress_interval: Duration,
) -> Result<DryRunScanResult, WriteOperationError> {
    run_cancellable_scoped(
        || {
            dry_run_scan_internal(
                sources,
                destination,
                state,
                events,
                operation_id,
                operation_type,
                progress_interval,
            )
        },
        state,
        "dry_run_scan",
        operation_id,
    )
}

/// Internal dry-run scan implementation (runs in background thread).
fn dry_run_scan_internal(
    sources: &[PathBuf],
    destination: &Path,
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    progress_interval: Duration,
) -> Result<DryRunScanResult, WriteOperationError> {
    let mut files_found = 0usize;
    let mut bytes_found = 0u64;
    let mut conflicts = Vec::new();
    let mut last_progress_time = crate::rt::now();
    let mut visited = HashSet::new();
    // The same sidecar rule the operation's own walk applies, so the preview
    // counts what the copy will write (`scan_walker.rs`, `WalkContext::sidecars`).
    let sidecars = cmdr_fs::apple_double::SidecarRule::new();

    for source in sources {
        // A source that would land on ITSELF is a request to duplicate it, and
        // both engines answer that by writing the whole subtree under a name
        // nobody holds (`transfer/DETAILS.md` § "Self-collision (duplicating in
        // place)"). Nothing in it can be in the way, so reporting its own files
        // as conflicts would describe work the copy never does. Asked per
        // top-level source, the altitude the engines ask it at: every LEAF of a
        // same-folder folder copy is its own self-collision, and a per-leaf
        // question would be answering about `docs/a.txt` instead of `docs/`. A move calls
        // less "itself" (`validation::is_already_in_place`).
        let itself = match operation_type {
            WriteOperationType::Move => super::validation::is_already_in_place,
            _ => super::validation::lands_on_itself,
        };
        let lands_on_itself =
            calculate_dest_path(source, source, destination).is_ok_and(|dest_path| itself(source, &dest_path));
        dry_run_scan_recursive(
            source,
            source,
            destination,
            &mut files_found,
            &mut bytes_found,
            &mut conflicts,
            state,
            events,
            operation_id,
            operation_type,
            &progress_interval,
            &mut last_progress_time,
            &mut visited,
            &sidecars,
            lands_on_itself,
        )?;
    }

    // Emit final scan progress
    events.emit_scan_progress(ScanProgressEvent {
        operation_id: operation_id.to_string(),
        operation_type,
        files_found,
        bytes_found,
        conflicts_found: conflicts.len(),
        current_path: None,
    });

    Ok(DryRunScanResult {
        file_count: files_found,
        total_bytes: bytes_found,
        conflicts,
    })
}

/// Scans a path for dry-run, detecting conflicts.
///
/// The folders the scan is inside sit on a `Vec`, outermost first, and one loop
/// runs them, depth first in listing order, each progress tick where a
/// recursion put it (a folder's after its children). ❌ Never a call per level:
/// a debug build's frame overflowed the 2 MiB thread it runs on short of the
/// ~511 levels a macOS path allows (#1541, `transfer/volume/DETAILS.md` § "The
/// walk keeps its depth on the heap").
#[allow(
    clippy::too_many_arguments,
    reason = "One walk's inputs and the tallies its caller reads back"
)]
fn dry_run_scan_recursive(
    path: &Path,
    source_root: &Path,
    dest_root: &Path,
    files_found: &mut usize,
    bytes_found: &mut u64,
    conflicts: &mut Vec<ConflictInfo>,
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    progress_interval: &Duration,
    last_progress_time: &mut Instant,
    visited: &mut HashSet<PathBuf>,
    sidecars: &cmdr_fs::apple_double::SidecarRule,
    // `true` when this subtree's top-level source lands on itself, so the whole
    // of it is a duplicate under a fresh name and none of it can clash. Decided
    // once by the caller and carried down, never re-asked per leaf.
    lands_on_itself: bool,
) -> Result<(), WriteOperationError> {
    let mut scan = DryRun {
        source_root,
        dest_root,
        files_found,
        bytes_found,
        conflicts,
        state,
        events,
        operation_id,
        operation_type,
        progress_interval,
        last_progress_time,
        visited,
        guard: LoopGuard::default(),
        lands_on_itself,
    };
    let mut inside: Vec<ScannedDir> = Vec::new();
    if let Some(dir) = scan.visit(path, None)? {
        inside.push(dir);
    }
    while let Some(dir) = inside.last_mut() {
        let next = dir.entries.by_ref().find(|entry| {
            entry
                .file_name()
                .is_none_or(|name| !sidecars.is_sidecar(&dir.path, dir.device, name))
        });
        match next {
            Some(entry) => {
                if let Some(child) = scan.visit(&entry, dir.place.as_ref())? {
                    inside.push(child);
                }
            }
            None => {
                let dir = inside.pop().expect("the folder that ended is on top");
                scan.tick_after(&dir.path);
            }
        }
    }
    Ok(())
}

/// What one dry run tallies into, and what steers it.
struct DryRun<'d> {
    source_root: &'d Path,
    dest_root: &'d Path,
    files_found: &'d mut usize,
    bytes_found: &'d mut u64,
    conflicts: &'d mut Vec<ConflictInfo>,
    state: &'d Arc<WriteOperationState>,
    events: &'d dyn OperationEventSink,
    operation_id: &'d OperationId,
    operation_type: WriteOperationType,
    progress_interval: &'d Duration,
    last_progress_time: &'d mut Instant,
    visited: &'d mut HashSet<PathBuf>,
    guard: LoopGuard,
    lands_on_itself: bool,
}

/// A folder the dry run is inside, and what is left of its listing.
struct ScannedDir {
    path: PathBuf,
    device: Option<cmdr_fs::file_identity::DeviceId>,
    /// Where it sits, on a mount that may list a link as a folder.
    place: Option<Place>,
    /// Drained when the folder opens, so its handle closes before the scan goes
    /// deeper: ❌ never a `ReadDir` (or a Unix `DirEntry`, which holds one) per
    /// level, one file descriptor per level against a soft limit often 256.
    entries: std::vec::IntoIter<PathBuf>,
}

impl DryRun<'_> {
    /// Everything one path costs before anything below it. A folder comes back
    /// to be walked; its tick waits for its end. `above` is where the folder
    /// listing it sits.
    fn visit(&mut self, path: &Path, above: Option<&Place>) -> Result<Option<ScannedDir>, WriteOperationError> {
        // Check cancellation
        if self.state.intent().is_cancelled() {
            return Err(WriteOperationError::Cancelled {
                message: "Operation cancelled by user".into(),
            });
        }

        // An `lstat`: a link is a leaf.
        let stat = NodeStat::lstat(path).with_path(path)?;
        let metadata = stat.metadata();
        let device = device_of(metadata);

        // Calculate destination path
        let dest_path = calculate_dest_path(path, self.source_root, self.dest_root)?;

        if metadata.is_symlink() || metadata.is_file() {
            *self.bytes_found += metadata.len();
            *self.files_found += 1;

            // Check for conflict
            if !self.lands_on_itself
                && (fs::exists(&dest_path) || fs::symlink_metadata(&dest_path).is_ok())
                && let Some(conflict) = create_conflict_info(path, &dest_path, metadata)
            {
                // Emit conflict event for streaming
                self.events.emit_scan_conflict(conflict.clone());
                self.conflicts.push(conflict);
            }
        } else if metadata.is_dir() {
            // Check for symlink loop before descending
            if is_symlink_loop(path, self.visited) {
                return Err(WriteOperationError::SymlinkLoop {
                    path: crate::wire_paths::engine_text(path),
                });
            }

            let place = match self.guard.enter(above, path, device, &FolderFacts::from(&stat)) {
                Entering::Into(place) => place,
                // The copy leaves it out too (`WalkContext::on_hidden_loop`).
                Entering::LoopsBack => return Ok(None),
                Entering::TooDeep => {
                    return Err(WriteOperationError::SymlinkLoop {
                        path: crate::wire_paths::engine_text(path),
                    });
                }
            };

            // Track this directory
            if let Ok(canonical) = fs::canonicalize(path) {
                self.visited.insert(canonical);
            }

            // Check if destination exists and is not a directory (type conflict)
            if !self.lands_on_itself
                && fs::exists(&dest_path)
                && !fs::is_dir(&dest_path)
                && let Some(conflict) = create_conflict_info(path, &dest_path, metadata)
            {
                self.events.emit_scan_conflict(conflict.clone());
                self.conflicts.push(conflict);
            }

            // Scan contents
            let entries: Vec<PathBuf> = cmdr_fs::dir_read::read_dir(path)
                .with_path(path)?
                .flatten()
                .map(|entry| entry.path())
                .collect();
            return Ok(Some(ScannedDir {
                path: path.to_path_buf(),
                device,
                place,
                entries: entries.into_iter(),
            }));
        } else {
            // Skip special files (sockets, FIFOs, char/block devices)
            log::debug!("dry_run_scan: skipping special file: {}", LogPrivate::path(path));
        }
        self.tick_after(path);
        Ok(None)
    }

    /// Emits progress periodically, once `path` (and everything below it) is scanned.
    fn tick_after(&mut self, path: &Path) {
        if crate::rt::since(*self.last_progress_time) >= *self.progress_interval {
            self.events.emit_scan_progress(ScanProgressEvent {
                operation_id: self.operation_id.to_string(),
                operation_type: self.operation_type,
                files_found: *self.files_found,
                bytes_found: *self.bytes_found,
                conflicts_found: self.conflicts.len(),
                current_path: path.file_name().map(|n| n.to_string_lossy().to_string()),
            });
            *self.last_progress_time = crate::rt::now();
        }
    }
}

/// Handles dry-run mode for copy/move operations.
/// Returns Ok(true) if dry-run was performed, Ok(false) if not dry-run mode.
#[allow(
    clippy::too_many_arguments,
    reason = "Dry-run requires all operation context parameters"
)]
pub(super) fn handle_dry_run(
    config_dry_run: bool,
    sources: &[PathBuf],
    destination: &Path,
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    progress_interval: Duration,
    max_conflicts_to_show: usize,
) -> Result<bool, WriteOperationError> {
    use super::types::DryRunResult;

    if !config_dry_run {
        return Ok(false);
    }

    let scan_result = dry_run_scan(
        sources,
        destination,
        state,
        events,
        operation_id,
        operation_type,
        progress_interval,
    )?;

    let conflicts_count = scan_result.conflicts.len();
    let (sampled_conflicts, conflicts_sampled) = sample_conflicts(scan_result.conflicts, max_conflicts_to_show);

    let result = DryRunResult {
        operation_id: operation_id.to_string(),
        operation_type,
        files_total: scan_result.file_count,
        bytes_total: scan_result.total_bytes,
        conflicts_total: conflicts_count,
        conflicts: sampled_conflicts,
        conflicts_sampled,
    };

    events.emit_dry_run_complete(result);
    Ok(true)
}
