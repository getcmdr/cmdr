//! Unified volume copy operations.
//!
//! This module provides copy operations that work across different volume types.
//! It abstracts the differences between local and MTP volumes, providing a unified
//! interface for file copying regardless of source or destination type.
//!
//! Copy operation flow:
//! 1. Scan source files for count and total bytes
//! 2. Check destination space availability
//! 3. Scan for conflicts at destination
//! 4. Execute copy with progress reporting
//!
//! For cross-volume copies:
//! - Local → Local: Uses existing efficient file copy
//! - Local → MTP: Uses volume.import_from_local()
//! - MTP → Local: Uses volume.export_to_local()

use super::super::super::endings::{LeftOut, NotLanded};
use super::super::super::reversal::is_undone;
use crate::transfer::headed_folders::sources_that_still_go_on;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_operation_log::types::OperationId;
use std::collections::HashSet;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::super::super::conflict::ApplyToAll;
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::journal;
use super::super::super::refused_destination::hold_to_the_name_rules;
use super::super::super::state::{OperationIntent, WindDown, WriteOperationState};
use super::super::super::transfer_tree::{TreeLanding, TreeOrder};
use super::super::super::types::{
    CancelRollback, SpaceShortfall, VolumeCopyConfig, WriteCancelledEvent, WriteCompleteEvent, WriteOperationError,
    WriteOperationPhase, WriteOperationType, WriteProgressEvent,
};
use super::super::dest_name_index::DestNameIndex;
use super::super::transfer_driver::{LeafProgressLedger, PreSkips, build_pre_skip_set};
use super::super::volume_outage::through_outages;
use super::link_carry::LinkCarry;
use super::preflight::{SourceHint, scan_volume_sources, sources_in_tree_order};
use super::rest_space::{Sides, room_for_the_rest};
use super::source_check::check_transfer_source;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{DirectoryCreation, SpaceInfo, Volume, VolumeError};

use super::super::super::ledger::WrittenFile;
use super::cleanup::volume_rollback_with_progress;
use super::displaced_destination::DisplacedLedger;
use super::item_identity::is_the_same_item;
use super::listed_name::{TopLevel, lands_at};
use super::transfer_error::{PathRole, WriteFailure, failed_path_text};

/// How long a cancelled or rolled-back operation waits for its in-flight copy
/// tasks to wind down before abandoning them.
///
/// A healthy task observes the cancel within one chunk, so this only ever elapses
/// for one wedged in a backend call that is never going to return. When it does,
/// getting the user unstuck wins: the alternative is the 2026-07-31 outcome,
/// where the only way out of a stalled transfer was force-quitting the app. An
/// abandoned task's open handle is left to the server to reap (SMB does, on its
/// own idle timeout), and its staged partial is swept — or, if the wedged handle
/// blocks even that, left under a recognizable `.cmdr-tmp-*` name.
///
/// Deliberately generous: nothing healthy should ever reach it, so hitting it is
/// news, and it is logged as such.
const CANCEL_DRAIN_DEADLINE: Duration = Duration::from_secs(15);

/// The same wait once the hard-abort tier has fired (`state.backend_abort`).
///
/// A cooperative cancel can be generous because a task that hasn't answered yet
/// might still come back with its own cleanup done. An abort has already given up
/// on that: something is holding a deadline the app promised a person — today
/// that means "the app quits within two seconds" — and a second of grace is all
/// that's left to spend. Anything still running when it expires is abandoned
/// exactly as before, which staging makes safe.
const ABORT_DRAIN_DEADLINE: Duration = Duration::from_secs(1);

/// The op-wide cells `copy_volumes_with_progress` shares with whichever driver
/// runs (`copy_concurrent.rs` or `copy_serial.rs`). Each driver gets a clone,
/// so the post-loop keeps reading what the driver recorded.
// DEFAULT-OK: an operation starts with nothing written, created, or set aside, and no
// "…all" choice made, so every cell's zero value is the truth.
#[derive(Clone, Default)]
pub(super) struct CopyCells {
    /// "Apply to all" for conflicts, shared between the top-level conflict
    /// dispatch and every deep merge level (via `MergeCtx`), so a "…all" choice
    /// from any prompt applies everywhere.
    pub(super) apply_to_all_cell: Arc<std::sync::Mutex<ApplyToAll>>,
    /// The destination FILES the copy wrote, for rollback and cleanup. For a
    /// directory source these are the individual files streamed into the
    /// (possibly pre-existing) dest directory, NOT the directory root, so
    /// rollback never recursively deletes a merged directory and destroys
    /// dest-only files the user already had there.
    pub(super) copied_paths: Arc<std::sync::Mutex<Vec<WrittenFile<AppPathBuf>>>>,
    /// Destination directories this operation NEWLY created (create_directory
    /// returned Ok, not AlreadyExists), in creation order (shallowest first).
    /// Rollback removes these AFTER the files, deepest first, with a
    /// non-recursive empty-only delete, so a dir we created but which still
    /// holds a pre-existing sibling (or a kept-partial under cancel) survives.
    pub(super) created_dirs: Arc<std::sync::Mutex<Vec<AppPathBuf>>>,
    /// The ones among `created_dirs` made for a source that didn't get through:
    /// a Cancel takes those still empty back (`empty_folders.rs`).
    pub(super) unfinished_dirs: Arc<std::sync::Mutex<Vec<AppPathBuf>>>,
    /// What a cross-type Overwrite renamed aside to free a name, at any depth.
    /// Settled once the operation knows how it ended: dropped on success, put
    /// back by a rollback, and by a stop or a failure put back or kept beside
    /// the name (`displaced_destination.rs`).
    pub(super) displaced: Arc<DisplacedLedger>,
    /// Which symlinks this copy lands as symlinks (`link_carry.rs`).
    pub(super) links: Arc<LinkCarry>,
}

/// How long a wind-down waits for its in-flight tasks, chosen by whoever asked
/// for it rather than by a constant: `aborting` is the hard-abort tier being
/// live. Honors a test override.
pub(super) fn drain_deadline(aborting: bool) -> Duration {
    #[cfg(test)]
    if let Some(d) = wedge_test_support::drain_override(aborting) {
        return d;
    }
    if aborting {
        ABORT_DRAIN_DEADLINE
    } else {
        CANCEL_DRAIN_DEADLINE
    }
}

/// How much room the destination folder's filesystem reports, or `None` when the
/// backend genuinely cannot answer.
///
/// ❗ **Asked about `dest_path`, ❌ never the volume as a whole**
/// (`Volume::get_space_info_at`). A phone over ADB mounts a read-only system
/// image at `/` that reports 0 free, and a volume-wide answer refused every copy
/// into its shared storage. Pinned by
/// `copy_space_tests.rs::a_copy_is_judged_by_the_filesystem_its_destination_folder_is_on`.
///
/// ❗ **`NotSupported` means "can't tell", ❌ never "no room".** `get_space_info`
/// is explicitly allowed to refuse: an SFTP server without
/// `statvfs@openssh.com` is the live case, so the honest answer is no answer.
/// Reading that refusal as a failure made every copy INTO an SFTP server die in
/// pre-flight, with a message that named neither the check nor
/// the reason — two correct decisions (an honest backend, a real check) colliding.
///
/// Any OTHER error still propagates: a destination that answered with a dead
/// mount or a permission refusal has told us something, and a copy that walked
/// past it would fail later and worse.
///
/// Both pre-flights go through here, so the tolerance can't drift between the
/// dialog's preview and the transfer that follows it.
/// `a_destination_that_cant_report_free_space_is_still_copyable_into` and its
/// sibling in `copy_space_tests.rs` hold both sides.
async fn dest_space_if_known(dest_volume: &dyn Volume, dest_path: &AppPath) -> Result<Option<SpaceInfo>, VolumeError> {
    match dest_volume.get_space_info_at(dest_path).await {
        Ok(info) => Ok(Some(info)),
        Err(VolumeError::NotSupported) => Ok(None),
        Err(other) => Err(other),
    }
}

/// The figure the free-space pre-flight compares against, or `None` when there
/// isn't one to compare against.
///
/// TWO different silences collapse here deliberately, because a copy owes them
/// the same answer:
///
/// - the backend refused to measure (`dest_space_if_known` gave `None`), and
/// - the backend measured and there is no ceiling ([`SpaceInfo::Unbounded`]),
///   which a Nextcloud account with no quota reports.
///
/// ❌ Neither may read as "no room". The first is ignorance; the second is the
/// one destination a copy is guaranteed to fit into. Pinned by
/// `copy_space_tests.rs::{a_destination_with_no_ceiling_accepts_a_copy_bigger_than_anything_it_holds, a_preview_of_a_destination_with_no_ceiling_carries_what_it_holds}`.
fn room_to_check(dest_space: Option<SpaceInfo>) -> Option<u64> {
    dest_space.and_then(|space| space.available_bytes())
}

/// The space at `dest_path` for a caller that plans several copies there and asks before the first
/// ([`dest_space_if_known`], a drop waited out). `None` is no answer, ❌ never "no room". A refusal
/// is no answer either: each copy asks about its own folder, and stops on it if it has to.
pub(crate) async fn space_at(
    state: &Arc<WriteOperationState>,
    dest_volume: &Arc<dyn Volume>,
    dest_path: &AppPath,
) -> Result<Option<SpaceInfo>, WriteOperationError> {
    let space = through_outages(state, &[dest_volume], || dest_space_if_known(&**dest_volume, dest_path)).await;
    match space {
        Ok(space) => Ok(space),
        Err(e) if e.transport_fault().is_some() || matches!(e, VolumeError::Cancelled(_)) => {
            Err(WriteFailure::from_volume(dest_path, PathRole::Destination, e).error)
        }
        Err(e) => {
            log::info!(target: "copy", "couldn't read the room at {}: {}", LogPrivate::dir_path(dest_path), cmdr_fs::log_error::LogError(&e));
            Ok(None)
        }
    }
}

/// The refusal for a destination folder that takes no writes, or `None` when it
/// takes them or its backend can't tell.
///
/// Asked BEFORE anything is created or measured, by the copy and both moves, so a
/// folder nothing can land in never reads as a full one: a phone's `/` is a
/// read-only system image reporting 0 free, and the space check alone told the
/// user it was out of room. `Unknown` goes ahead, ❌ never a refusal, the same
/// tolerance the space pre-flight gives `NotSupported`. The answer can go stale
/// before the first write, the one window this guard accepts: a write refused
/// later is still refused, with the backend's own error.
pub(super) async fn destination_refusal(dest_volume: &dyn Volume, dest_path: &AppPath) -> Option<WriteOperationError> {
    match dest_volume.write_access_at(dest_path).await {
        cmdr_fs::volume::WriteAccess::Unwritable { reason } => Some(WriteOperationError::DestinationNotWritable {
            path: failed_path_text(dest_path),
            reason,
        }),
        _ => None,
    }
}

/// Hard ceiling on the concurrent driver's sliding window, matching smb2's
/// `MAX_PIPELINE_WINDOW`. Measured against a QNAP over gigabit, both corpus
/// shapes plateau at a window of 12, so this is nowhere near binding on the
/// deciding target: `docs/notes/transfer-concurrency-window-bench-2026-08-02.md`.
const MAX_TRANSFER_CONCURRENCY: usize = 32;

/// How many top-level sources the concurrent driver keeps in flight for a
/// `source → dest` pair.
///
/// **A LOCAL volume's cap doesn't bound a REMOTE peer.** The two sides report
/// `max_concurrent_ops()` for completely different reasons:
/// `LocalPosixVolume`'s is `clamp(logical_cpus / 2, 4, 16)`, a CPU-core
/// heuristic guarding against spawning hundreds of tasks (the `.min(32)` below
/// guards that too); `SmbVolume`'s is the user's `network.smbConcurrency`, and
/// `MtpVolume`'s 1 is a single USB bulk transport. A plain `min()` over those
/// treats a guard-rail and a transport limit as the same kind of number, and
/// the guard-rail wins: 8 on a 16-core M3 Max, 4 on an 8-core Air, on every Mac
/// Cmdr ships to. So `network.smbConcurrency` — advertised as 1-32, default 10
/// — did nothing above 4-8, and an 8-core Mac copied 500 files to a NAS in
/// 4.700 s where its own setting asked for 3.522 s, spreads disjoint. Measured:
/// `docs/notes/transfer-concurrency-window-bench-2026-08-02.md`.
///
/// ❌ Do NOT "simplify" this back to a `min()`, and ❌ do not fix the same
/// defect by raising `LocalPosixVolume::max_concurrent_ops()` instead — that
/// number also governs local→local copies, which nothing has measured.
///
/// A remote cap always binds, in both directions, which is what keeps MTP's 1
/// routing a phone to the serial driver (`use_concurrent_path` needs
/// `concurrency > 1`).
///
/// This ONE number sizes both windows the operation has: the driver's top-level
/// source window and the `merge_ctx.rs::FileWindow` every merge walker copies
/// through. ❌ Don't give the subtree walk a width of its own — the two would
/// multiply on the same connection.
pub(crate) fn transfer_concurrency(source: &dyn Volume, dest: &dyn Volume) -> usize {
    let binding_cap = |volume: &dyn Volume| (!volume.operations_are_local()).then(|| volume.max_concurrent_ops());
    // Both local (or both remote): the smaller cap is the honest answer. One of
    // each: only the remote side's cap means anything.
    let pair = match (binding_cap(source), binding_cap(dest)) {
        (Some(src), Some(dst)) => src.min(dst),
        (Some(only), None) | (None, Some(only)) => only,
        (None, None) => source.max_concurrent_ops().min(dest.max_concurrent_ops()),
    };
    pair.min(MAX_TRANSFER_CONCURRENCY)
}

/// Internal function that performs the actual copy with progress reporting.
///
/// Exposed as `pub(crate)` under `cfg(test)` so integration tests in sibling
/// modules (for example the SMB concurrent-copy cross-contamination test in
/// `crates/cmdr-smb/src/volume/`) can drive the real copy pipeline with a
/// `CollectorEventSink` instead of spinning up a full Tauri app. In
/// production, the only caller is `copy_between_volumes` (`copy_start.rs`).
///
/// Takes `Arc<dyn OperationEventSink>` (not `&dyn`) because closures passed
/// to `drive_transfer_serial_async` are bounded
/// `for<'a> FnMut(...) -> Pin<Box<dyn Future + Send + 'a>>` — their returned
/// futures must be valid for any input lifetime including `'static`, so the
/// closures can't borrow outer-fn `&` args. `Arc::clone(&events)` into each
/// closure is the clean way out; the caller and tests already wrap the sink
/// in an Arc so the boundary is a no-op.
#[allow(
    clippy::too_many_arguments,
    reason = "Volume copy requires passing multiple context parameters"
)]
pub async fn copy_volumes_with_progress(
    events: Arc<dyn OperationEventSink>,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    source_volume: Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    dest_volume: Arc<dyn Volume>,
    dest_path: &AppPath,
    config: &VolumeCopyConfig,
) -> Result<(), WriteFailure> {
    log::debug!(
        "copy_volumes_with_progress: starting operation_id={}, {} sources",
        operation_id,
        source_paths.len()
    );

    // Phase -1: a volume this copy needs is already gone (a Retry while the NAS
    // is still down): wait for it before the first step fails on it
    // (`preflight::wait_for_gone_volumes`).
    state.destination.note(&dest_volume, dest_path);
    super::preflight::wait_for_gone_volumes(
        &*events,
        operation_id,
        WriteOperationType::Copy,
        state,
        &[&source_volume, &dest_volume],
    )
    .await?;
    journal::record_ways(state, (&*source_volume, source_paths), (&*dest_volume, dest_path)).await;

    // A Retry's items go into folders that were there: the ones whose folder went stay (`headed_folders.rs`).
    let still_go = sources_that_still_go_on(
        state,
        &config.leaves,
        (&source_volume, source_paths),
        (&dest_volume, dest_path),
    )
    .await
    .map_err(WriteFailure::synthetic)?;
    let source_paths = still_go.as_slice();

    // On one volume, none of them may be replaced by another (`picked_items.rs`).
    let on_this_volume = if Arc::ptr_eq(&source_volume, &dest_volume) {
        source_paths
    } else {
        &[]
    };
    state.picked.start_on_volume(on_this_volume);

    // The operation-log journal target (real source + dest volume ids), set by the
    // `copy_between_volumes` deferred. `None` for the both-local shortcut (journals
    // via `copy_files_start`) and in tests that don't install a journal — the
    // per-leaf record points below then no-op.
    let journal_volumes = state.journal_volumes.clone();

    // Phase 0: Reject copying a directory into its own descendant on the SAME
    // volume (e.g. copy `/A` into `/A/sub` on one share/device), failing closed
    // on a probe that doesn't answer (`preflight::refuse_destination_inside_source`).
    // The local-FS copy path rejects this via `validate_destination_not_inside_source`.
    // Cross-DEVICE copies can't hit it (different path spaces), so the guard
    // only runs when source and dest are the same volume.
    if Arc::ptr_eq(&source_volume, &dest_volume) {
        for source in source_paths {
            // The copied item lands under `dest_path` (e.g. `/A/sub/A` for
            // source `/A` into dest dir `/A/sub`), so an overlap means
            // `dest_path` is at or below the source.
            if at_or_under(dest_path, source) {
                super::preflight::refuse_destination_inside_source(state, &dest_volume, source, dest_path).await?;
            }
        }
    }

    // Phase 0.4: a destination folder that takes no writes is refused here,
    // before Phase 0.5 creates anything in it and before Phase 2 measures its
    // space (`destination_refusal`).
    if let Some(refusal) = destination_refusal(&*dest_volume, dest_path).await {
        return Err(WriteFailure::synthetic(refusal));
    }
    // Which names the destination refuses, asked once: the folder's own is held to
    // them here, every item's before its write (`landing.rs::name_at_destination`, the walk).
    hold_to_the_name_rules(state, &dest_volume, dest_path)
        .await
        .map_err(WriteFailure::synthetic)?;

    // Phase 0.5: Ensure the destination directory exists, creating it and any
    // missing ancestors on the dest volume (local, SMB, MTP, in-memory). This
    // mirrors the local-FS `ensure_destination_dir` so a copy into a
    // not-yet-existing folder just works on every backend. It runs AFTER the
    // dest-inside-source guard above so we never create a folder inside a
    // source. A merge into an already-existing dest is a no-op create. A drop
    // is waited out (`transfer/DETAILS.md` § the start-up steps after the gate).
    let dest_dir_creation = through_outages(state, &[&dest_volume], || dest_volume.create_directory_all(dest_path))
        .await
        .map_err(|e| WriteFailure::from_volume(dest_path, PathRole::Destination, e))?;

    // How many top-level sources ride at once, and whether the concurrent driver
    // runs at all. Both are decided before Phase 0.6 because the destination
    // pre-check index below is only worth building for the concurrent path.
    let concurrency = transfer_concurrency(&*source_volume, &*dest_volume);
    // ❗ A source whose links land last takes the serial driver whatever its width: that's
    // the one that holds them back and makes them (`links_last.rs`).
    let use_concurrent_path = source_paths.len() >= 3 && concurrency > 1 && !source_volume.links_land_last();
    // The operation's ONE file-copy window, shared by every merge walker under
    // either driver. It is what makes `network.smbConcurrency` mean something
    // for the commonest copy there is — one folder, selected in a pane, which
    // is a single source and therefore takes the SERIAL driver.
    let file_window = super::merge_ctx::FileWindow::new(concurrency);
    // Phase 0.5 created `dest_path` rather than finding it, so nothing the user
    // already had can be inside it and the concurrent loop's per-file conflict
    // probe below has nothing to find. See the comment at its call site for what
    // this does and does NOT license.
    let dest_dir_is_ours = dest_dir_creation == DirectoryCreation::Created;

    // Phase 0.6: clear `.cmdr-tmp-*` partials an earlier run's crash or force-quit
    // left here. Staging means an interrupted transfer leaves a recognizable temp
    // rather than a truncated file at a real name; this is what eventually takes
    // them away. One listing, age-gated so a live transfer's temp is never touched.
    let dest_listing = super::cleanup::reap_stale_transfer_temps(state, &dest_volume, dest_path).await;

    // That listing is also the answer to "which top-level names are already
    // taken?", which the concurrent spawn loop otherwise asks one
    // `get_metadata` round trip at a time — 74% of a 500-file NAS copy. Index it
    // once here and the loop consults memory instead of the wire.
    //
    // Gates, all three load-bearing:
    // - **Concurrent path only.** The serial driver keeps its own per-file
    //   probe, which is what keeps MTP (`max_concurrent_ops() == 1`, so
    //   `concurrency == 1`) away from this entirely: an MTP listing is
    //   pathologically expensive (~18 s for 1046 photos on a cold cache), so
    //   trading one cheap probe for one costly listing there is a large loss.
    // - **A merge only.** A destination directory this operation created can
    //   hold nothing, so it needs neither probe nor index.
    // - **A destination whose operations cost a round trip.** On a local volume
    //   `get_metadata` is a microsecond `stat`, and folding every name in a
    //   200k-entry folder to copy three files into it is the worse trade. Local
    //   destinations keep exactly the behavior they had.
    //
    // ❌ A listing we couldn't take is not an answer of "nothing is there":
    // `None` falls through to per-file probes rather than skipping them.
    let dest_index = (use_concurrent_path && !dest_dir_is_ours && !dest_volume.operations_are_local())
        .then(|| dest_listing.map(DestNameIndex::build))
        .flatten();

    // Which links land as links here, read before the scan so it counts each
    // selected one as the leaf it is (`link_carry.rs`).
    let links = Arc::new(LinkCarry::for_copy(state, &source_volume, source_paths, &dest_volume, dest_path).await);
    super::preflight::refuse_destination_behind_a_link(
        &source_volume,
        links.selected_followed(),
        &dest_volume,
        dest_path,
    )
    .await?;

    // Phase 1: Preflight scan (reuses the dialog's cached preview when one is
    // available). Populates `total_files`, `total_bytes`, and per-source
    // `is_directory` / `size` hints so the copy loop doesn't have to re-probe
    // each source. Shared with the move pipeline.
    let mut preflight = scan_volume_sources(
        &source_volume,
        source_paths,
        config,
        operation_id,
        WriteOperationType::Copy,
        state,
        &*events,
        &links,
        &HashSet::new(),
    )
    .await?;
    // What the person's filter left out is no part of anything below: no conflict, no row, no count.
    state.endings.left_out_by_filter(&preflight.left_out_by_filter);
    let sources_that_go = preflight.left_out_by_filter.left_of(source_paths);
    let source_paths = sources_that_go.as_slice();
    state
        .transfer_tree
        .install(preflight.tree.take(), TreeLanding::under(dest_path, &config.leaves));
    let total_files = preflight.total_files;
    // Every file of unknown length counts as nothing here, so the space check
    // below asks only for what it can know (`DETAILS.md` § "A source of
    // unknown length"); such a file that outgrows the room fails as a full disk
    // mid-write, its temp gone, never a partial at the real name.
    let total_bytes = preflight.total_bytes;
    let unknown_length_files = preflight.unknown_length_files.clone();
    let known_directory_paths = SourceHint::directories(&preflight.source_hints);
    // Both drivers take sources in the order given, so this is what makes them
    // start in tree order.
    let ordered_sources = sources_in_tree_order(
        source_paths,
        &preflight.source_hints,
        &TreeOrder::active(state.scope().host()),
    );
    let source_paths = ordered_sources.as_slice();
    let source_hints = preflight.source_hints;
    state.endings.plan(total_files, total_bytes);

    // Phase 2: Check destination space, where the destination can report it,
    // unless the person chose to copy anyway (`SpaceShortfall`). A drop is waited out.
    let dest_space = through_outages(state, &[&dest_volume], || dest_space_if_known(&*dest_volume, dest_path))
        .await
        .map_err(|e| WriteFailure::from_volume(dest_path, PathRole::Destination, e))?;
    if config.space_shortfall == SpaceShortfall::Refuse
        && let Some(available) = room_to_check(dest_space)
        && available < total_bytes
    {
        let sides = Sides {
            source: &source_volume,
            dest: &dest_volume,
            dest_path,
            leaves: &config.leaves,
        };
        let required = Box::pin(room_for_the_rest(state, sides, source_paths, (total_bytes, available))).await?;
        if available < required {
            return Err(WriteFailure::synthetic(WriteOperationError::InsufficientSpace {
                required,
                available,
                volume_name: Some(dest_volume.name().to_string()),
            }));
        }
    }

    // Phase 2.5: a disk image is compared with its own checksums before anything comes out of
    // it (`source_check.rs`). Last, so a copy that has no room never waits for it.
    check_transfer_source(
        &*source_volume,
        source_paths,
        &*events,
        operation_id,
        WriteOperationType::Copy,
        state,
    )
    .await?;

    // Phase 3: Copy files with progress
    // The CONCURRENT path's shared ledger: in-flight tasks roll their per-file
    // deltas into these and the post-loop reads them back. ❌ Nothing outside
    // that path may read them — the SERIAL path leaves them at zero and keeps
    // its running totals in `SerialOutcome` instead. (The stall watchdog used to
    // read `atomic_bytes_done` and so called every serial transfer stalled;
    // `transfer_probe.rs::OperationProbe::bytes_done` says what it reads now.)
    let files_done_atomic = Arc::new(AtomicUsize::new(0));
    let last_progress_mutex = Arc::new(std::sync::Mutex::new(crate::rt::now()));
    let files_done;
    let bytes_done;
    let progress_interval = Duration::from_millis(config.progress_interval_ms);
    // The concurrent path's byte ledger: every task mints its leaves from it,
    // so several sources streaming at once each hold their own share of the
    // in-flight total and `finished_bytes()` is what actually landed. The
    // serial path builds its own inside `copy_serial.rs`.
    let leaf_ledger = LeafProgressLedger::new(
        Arc::clone(&events),
        Arc::clone(state),
        operation_id.clone(),
        WriteOperationType::Copy,
        Arc::clone(&files_done_atomic),
        total_files,
        total_bytes,
        progress_interval,
    );
    leaf_ledger.expect_unknown_length_files(unknown_length_files.iter().cloned());

    // The concurrency window and the sequential fallback (F7, for 1-2 file
    // batches where spawning tasks isn't worth it, and backends that return 1
    // from `max_concurrent_ops`) were decided above Phase 0.6.
    log::debug!(
        "copy_volumes_with_progress: {} sources, concurrency={} (src={}, dst={}), path={}, dest dir {}, top-level pre-check from {}",
        source_paths.len(),
        concurrency,
        // allowed-log-private: a concurrency limit, not a volume
        source_volume.max_concurrent_ops(),
        // allowed-log-private: a concurrency limit, not a volume
        dest_volume.max_concurrent_ops(),
        if use_concurrent_path {
            "concurrent"
        } else {
            "sequential"
        },
        match dest_dir_creation {
            DirectoryCreation::Created => "created by this op",
            DirectoryCreation::AlreadyExisted => "pre-existing",
        },
        if dest_dir_is_ours {
            "nothing (the dest dir is ours)"
        } else if dest_index.is_some() {
            "one destination listing"
        } else {
            "a probe per source"
        },
    );

    // Emit initial copying phase event
    state.emit_progress_via_sink(
        &*events,
        WriteProgressEvent::new(
            operation_id,
            WriteOperationType::Copy,
            WriteOperationPhase::Copying,
            None,
            0,
            total_files,
            0,
            total_bytes,
        )
        .with_size_estimate(leaf_ledger.size_estimate_now()),
    );
    state.scope().status().update(
        operation_id,
        WriteOperationPhase::Copying,
        None,
        0,
        total_files,
        0,
        total_bytes,
    );
    leaf_ledger.publish_size_estimate();

    // Bulk-skip pre-known conflicts when the user chose Skip upfront. The FE's
    // `scan_for_conflicts` already found these; without this bulk pass, the
    // main loop would re-discover them one at a time via per-file
    // `dest_volume.get_metadata` stats, interleaved with the copies of
    // non-conflicting files, so the progress bar would only advance by 1 per
    // conflict instead of jumping to the full skipped count immediately.
    // Bulk-skip is **file-only**: a top-level directory's name matching a
    // pre-known conflict means only some of its children collide at dest, so
    // dropping the whole subtree would lose non-conflicting files. Top-level
    // directory paths come from `SourceHint::directories` (computed
    // from the batched scan's `is_directory` hints).
    let mut clashing: HashSet<AppPathBuf> = build_pre_skip_set(
        source_paths,
        config.conflict_resolution,
        &config.pre_known_conflicts,
        &known_directory_paths,
    );

    // A duplicate is never bulk-skipped. The pre-flight matches by NAME, so a
    // copy into the folder the sources already live in lists every one of them
    // as conflicting, and under `Skip` this prelude would drop them all and the
    // duplicate would silently do nothing. `resolve_volume_conflict` redirects
    // these to a free ` (N)` name instead of ever asking. Local twin:
    // `../copy/mod.rs`. `DETAILS.md` § "Self-collision (duplicating in place)".
    clashing.retain(|source| match lands_at(dest_path, source, &config.leaves, None) {
        TopLevel::At(lands_at) => !is_the_same_item(&source_volume, source, &dest_volume, &lands_at),
        TopLevel::Refused(_) => true,
    });

    let mut pre_skips = PreSkips::default();
    SourceHint::pass_by(&mut pre_skips, clashing, LeftOut::AlreadyThere, &source_hints);

    // The concurrent path keeps its own bulk-skip emit so its shared atomics
    // stay consistent; the serial path delegates the bulk-skip prelude to
    // `drive_transfer_serial_async` (which emits one progress event from its
    // own prelude).
    if use_concurrent_path && !pre_skips.is_empty() {
        let (bulk_files, bulk_bytes) = pre_skips.totals();
        let new_files = files_done_atomic.fetch_add(bulk_files, Ordering::Relaxed) + bulk_files;
        for source in source_paths {
            if let Some((why, leaves)) = pre_skips.get(source) {
                leaf_ledger.source_ended(source);
                state
                    .endings
                    .source_left_out_whole(NotLanded::LeftOut(why), leaves.is_folder, leaves.bytes);
            }
        }
        leaf_ledger.credit_finished(bulk_bytes);
        let new_bytes = leaf_ledger.finished_bytes();
        log::info!(
            "copy_volumes_with_progress: bulk-skipping {} pre-known conflicts ({} bytes) before main iteration",
            pre_skips.len(),
            bulk_bytes
        );
        // Tell the estimator: bulk-skip credit is past work, not throughput.
        // Unrecorded, the first per-task progress callback's delta against
        // `(0, 0)` pins `bytes_per_second` at GB/s level. Same pattern as the
        // driver's serial preludes.
        state.note_skipped(bulk_files, bulk_bytes);
        state.emit_progress_via_sink(
            &*events,
            WriteProgressEvent::new(
                operation_id,
                WriteOperationType::Copy,
                WriteOperationPhase::Copying,
                None,
                new_files,
                total_files,
                new_bytes,
                total_bytes,
            ),
        );
        state.scope().status().update(
            operation_id,
            WriteOperationPhase::Copying,
            None,
            new_files,
            total_files,
            new_bytes,
            total_bytes,
        );
    }

    let cells = CopyCells {
        links,
        ..CopyCells::default()
    };
    let (mut copy_error, went_through_all): (Option<WriteFailure>, bool);

    // Live in-flight table + stall watchdog, for BOTH paths. The concurrent
    // path needs it to explain a wedge across N tasks; the serial path needs it
    // because a user staring at a frozen bar during a one-directory copy is owed
    // the same answer, and `TransferActivity` (which the UI reads to stop showing
    // a confident ETA) is derived from this table. Dropping the guard at the end
    // of this function deregisters the operation and stops the watchdog.
    let probe_guard = super::super::transfer_probe::register_operation(
        operation_id,
        // Both drivers can hold `concurrency` file writes at once: the
        // concurrent one across top-level sources, the serial one across the
        // leaves of the subtree it is walking (`merge_ctx.rs::FileWindow`). So
        // the declared width is the same number either way.
        concurrency,
        total_files,
        // Both ends, so the watchdog can ask whether either connection has been
        // PROVEN dead before it acts on a stall, and how fast the source is
        // receiving while nothing lands (only SMB answers either; see
        // `Volume::connection_liveness`).
        super::super::transfer_probe::TransferEnds::new(Arc::clone(&source_volume), Arc::clone(&dest_volume)),
        Arc::clone(state),
        Arc::clone(&events),
    );
    let op_probe = Some(probe_guard.probe());

    if use_concurrent_path {
        // The sliding window of spawned tasks, in `volume/copy_concurrent.rs`.
        // Everything it needs is already on hand here; the ledger Arcs are cloned
        // in, so the post-loop below keeps reading the same counters.
        let driving = super::copy_concurrent::drive_transfer_concurrent(super::copy_concurrent::ConcurrentCopy {
            events: Arc::clone(&events),
            operation_id,
            state,
            source_volume: Arc::clone(&source_volume),
            source_paths,
            dest_volume: Arc::clone(&dest_volume),
            dest_path,
            config,
            concurrency,
            file_window: file_window.clone(),
            dest_dir_is_ours,
            dest_index: &dest_index,
            pre_skips: &pre_skips,
            source_hints: &source_hints,
            progress_interval,
            journal_volumes: &journal_volumes,
            op_probe: &op_probe,
            leaf_ledger: Arc::clone(&leaf_ledger),
            last_progress_mutex: Arc::clone(&last_progress_mutex),
            cells: cells.clone(),
        });
        let outcome = Box::pin(driving).await;
        copy_error = outcome.copy_error;
        went_through_all = outcome.went_through_all;
        // Sync counters for post-loop reporting.
        files_done = files_done_atomic.load(Ordering::Relaxed);
        bytes_done = leaf_ledger.finished_bytes();
    } else {
        // One source at a time, in `volume/copy_serial.rs`: too few sources to be
        // worth spawning tasks, or a backend that admits one operation at a time.
        let driving = super::copy_serial::drive_transfer_serial(super::copy_serial::SerialCopy {
            events: Arc::clone(&events),
            operation_id,
            state,
            source_volume: Arc::clone(&source_volume),
            source_paths,
            dest_volume: Arc::clone(&dest_volume),
            dest_path,
            config,
            file_window,
            total_files,
            total_bytes,
            unknown_length_files,
            pre_skips: &pre_skips,
            source_hints,
            progress_interval,
            journal_volumes: &journal_volumes,
            op_probe: &op_probe,
            cells: cells.clone(),
        });
        let outcome = Box::pin(driving).await;
        files_done = outcome.files_done;
        bytes_done = outcome.bytes_done;
        copy_error = outcome.copy_error;
        went_through_all = outcome.went_through_all;
    }
    let CopyCells {
        copied_paths,
        created_dirs,
        unfinished_dirs,
        displaced,
        ..
    } = cells;
    // What a cancel says landed, before a rollback takes any of it back.
    let landed = state.endings.landed();

    // Unwrap shared containers for post-loop logic.
    let mut copied_paths: Vec<WrittenFile<AppPathBuf>> = Arc::try_unwrap(copied_paths)
        .map(|m| m.into_inner().unwrap_or_default())
        .unwrap_or_else(|arc| arc.lock_ignore_poison().clone());
    let mut created_dirs: Vec<AppPathBuf> = Arc::try_unwrap(created_dirs)
        .map(|m| m.into_inner().unwrap_or_default())
        .unwrap_or_else(|arc| arc.lock_ignore_poison().clone());

    // Every ` (N)` placeholder a `Rename` reserved that no write landed on: a
    // leaf the driver abandoned at its drain deadline, or a solid-archive extract
    // that reserved up front and stopped partway. Whatever the ending, and
    // before the partial cleanup and rollback below, which would otherwise meet
    // an empty file nothing claims.
    super::naming::take_back_unfilled_reservations(&dest_volume, &state.claimed_names).await;

    // Post-loop: handle success, cancellation, or error
    let intent = state.intent().load();

    // A `VolumeError::Cancelled` from a per-task stream (the concurrent path's
    // `Err((dest, e))` arm) maps to `WriteOperationError::Cancelled` and ends up
    // here in `copy_error`; the serial driver reports its own as
    // `PostLoopIntent::Cancelled` (`PostLoopIntent::stopped_by`). That's not a transport failure: it's the cooperative
    // response to the user's cancel click. Reclassify it as cancellation so
    // the gate below emits `write-cancelled` instead of dropping the terminal
    // event entirely and wedging the FE dialog.
    if state.intent().is_cancelled()
        && matches!(
            copy_error.as_ref().map(|f| &f.error),
            Some(WriteOperationError::Cancelled { .. }),
        )
    {
        copy_error = None;
    }
    // A copy that got through everything but met an archive whose one stream is broken isn't finished:
    // what lies after the break is on its list (`sequential_extract.rs`).
    if copy_error.is_none() && !state.intent().is_cancelled() {
        copy_error = state.carry_on.broken_archive().map(WriteFailure::synthetic);
    }

    // Whatever the ending, remove the staged partials nothing else will: those of
    // tasks the driver abandoned mid-write (their futures were dropped), and an
    // attempt's temp whose delete the destination refused, which a copy that then
    // finished still left listed (`StagedWrite::abandon`). A temp that may be the
    // destination's only copy (its landing cleared the way) is already off this
    // list, recorded as a landing, so committed data is never in scope here.
    // Whatever the destination wouldn't let go of rides out on the cancel summary,
    // so a Rollback that couldn't clear the destination never reads as one that
    // did. A failure names the new files its stop kept (the ones its own error
    // doesn't already); a rollback drops the failure, so its summary names them
    // all. A finished copy has no summary to carry them: its background pass and
    // the reconnect sweep still take them.
    let reported_failure = copy_error
        .as_ref()
        .filter(|_| intent != OperationIntent::RollingBack)
        .map(|f| &f.error);
    let staged_leftovers = super::cleanup::clean_abandoned_staged_writes(&dest_volume, state, reported_failure).await;

    // A plain Cancel keeps the files it copied, but an empty folder of a source it
    // stopped in is only a shell that looks like a copy (#2661). After the partials,
    // which are inside those folders.
    if intent == OperationIntent::Stopped && copy_error.is_none() && !state.intent().leaves_done(went_through_all) {
        let unfinished = std::mem::take(&mut *unfinished_dirs.lock_ignore_poison());
        let taken_back = super::empty_folders::take_back_empty_folders(
            &dest_volume,
            state,
            unfinished,
            &created_dirs,
            &copied_paths,
        )
        .await;
        created_dirs.retain(|dir| !taken_back.contains(dir));
    }

    // Journal the directories the copy created as `dir` rows on the dest volume,
    // AFTER every file leaf (so their `seq` follows the contents and a reversal
    // removes files before their dirs). Mirrors the local copy's
    // `record_created_dirs`.
    //
    // Whatever the terminal state: a canceled or failed copy KEEPS the
    // directories still in this list, so a reversal from history needs them or it
    // puts every file back and leaves the destination's empty skeleton standing. A
    // rollback below removes them again, and what it does goes onto these rows
    // too, once the operation is finalized (`journal::record_own_rollback_on`).
    if let Some((_, dst_vol)) = journal_volumes.as_ref() {
        journal::record_created_dirs_on(state.scope(), dst_vol, &created_dirs);
    }

    if copy_error.is_none() && state.intent().leaves_done(went_through_all) {
        // What a landed replacement replaced goes; the rest comes back.
        displaced.discard_replaced(&dest_volume).await;

        // "Complete" means safe to eject: the destination's closing barrier
        // (one per device on the local disk, nothing on a remote backend). A
        // copy deletes nothing, so a refusal completes with the typed warning,
        // as the local engine's does (`durability::unconfirmed_copy`).
        let durability_unconfirmed = match dest_volume.flush_writes().await {
            Ok(cmdr_fs::volume::Flushed::OnTheDrive | cmdr_fs::volume::Flushed::ItsWord) => None,
            Err(e) => {
                log::warn!(
                    target: "write_durability",
                    "copy_volumes_with_progress: op={} completes without proof its output is durable ({})",
                    operation_id,
                    cmdr_fs::log_error::LogError(&e)
                );
                Some(super::super::super::types::DurabilityUnconfirmed {
                    volume_name: state.sides.as_ref().map(|sides| sides.destination.volume_name.clone()),
                })
            }
        };

        events.emit_complete(WriteCompleteEvent {
            metadata_left_behind: state.metadata_losses.left_behind(operation_id),
            durability_unconfirmed,
            out_of_reach: state.out_of_reach([]),
            unlisted_in_archive: source_volume.unlisted_files(),
            source_unchecked: source_volume.copies_go_unchecked(),
            not_transferred: state.left_behind(),
            ..state.endings.completion(operation_id, WriteOperationType::Copy)
        });

        return Ok(());
    }

    // Decide between rollback and cancel.
    if intent == OperationIntent::RollingBack {
        // User requested rollback: delete all copied files in reverse order with progress
        log::info!(
            "copy_volumes_with_progress: rolling back op={}, {} paths to delete",
            operation_id,
            copied_paths.len()
        );

        let mut reversal = volume_rollback_with_progress(
            &dest_volume,
            &mut copied_paths,
            &created_dirs,
            &*events,
            operation_id,
            &WindDown::of(state),
            files_done,
            bytes_done,
            total_files,
            total_bytes,
        )
        .await;
        // After the reversal, which is what frees the names they come home to.
        let recovered = displaced.restore_all(&dest_volume, state).await;
        let (outcome, decided) = (reversal.outcome(), reversal.take_decided());
        // The folders it made were never items of its own.
        let made: HashSet<&AppPathBuf> = created_dirs.iter().collect();
        let gone = decided
            .iter()
            .filter(|(path, result)| is_undone(*result) && !made.contains(path));
        state.endings.taken_back(gone.count());
        if let Some((_, dst_vol)) = journal_volumes.as_ref() {
            journal::record_own_rollback_on(state.scope(), dst_vol, outcome, decided);
        }

        events.emit_cancelled(WriteCancelledEvent {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::Copy,
            not_transferred: state.carry_on.not_transferred(),
            files_processed: landed,
            rollback: reversal
                .into_cancel_rollback()
                .with_staged_leftovers(staged_leftovers)
                .with_recovered(recovered),
        });
        // The rollback is how this operation ended, and `write-cancelled` said
        // so. A failure the person rolled back over (one that started a drain
        // they then clicked Rollback during, or a sibling's error that came in
        // after the click) ❌ must not follow it as a second terminal event.
        if let Some(failure) = copy_error.take() {
            log::info!(
                "copy_volumes_with_progress: op={operation_id} rolled back over a failure: detail={:?}",
                failure.error.log_detail()
            );
        }
    } else {
        // Stopped or error: keep completed files. A staged write never leaves a
        // partial at a final name (its temp went with the staged-write cleanup
        // above), so there's nothing at the destination's names to clean.
        let recovered = displaced.settle_interrupted(&dest_volume, state).await;
        if let Some(failure) = copy_error.take() {
            // The failure has to say where the user's entries went, and the
            // new files its stop kept: nothing else in the app tells them one
            // changed its name or waits for the server.
            let error = if recovered.is_empty() {
                failure.error
            } else {
                WriteOperationError::OriginalsKeptAside {
                    cause: Box::new(failure.error),
                    recovered,
                }
            };
            copy_error = Some(WriteFailure::synthetic(error.with_new_files_kept(&staged_leftovers)));
        } else {
            // Pure cancellation (Stopped)
            log::info!(
                "copy_volumes_with_progress: cancelled op={}, keeping {} copied files",
                operation_id,
                copied_paths.len()
            );
            events.emit_cancelled(WriteCancelledEvent {
                operation_id: operation_id.to_string(),
                operation_type: WriteOperationType::Copy,
                not_transferred: state.carry_on.not_transferred(),
                files_processed: landed,
                // A plain Stop keeps what it wrote, so there is no reversal to
                // report — but leftovers are still news, and this is the only
                // event that carries them.
                rollback: CancelRollback::none()
                    .with_staged_leftovers(staged_leftovers)
                    .with_recovered(recovered),
            });
        }
    }

    if let Some(err) = copy_error {
        return Err(err);
    }

    Err(WriteFailure::synthetic(WriteOperationError::cancelled()))
}

// The copy suite is one file per contract, and `tests` (`copy_tests/`) is the
// general one rather than the default: a new test goes to the sibling whose
// contract it pins, and only here when it pins none of them, in the
// `copy_tests/` child named after its subject. Every sibling shares
// `make_state` / `make_volumes` from `tests` (`super::tests`). Tests for a
// symbol another module owns go to THAT module's suite. What each file holds:
// `volume/DETAILS.md` § Files. The network-gated benches live with the
// SMB suites (`tests/backend_suites/`).
#[cfg(test)]
#[path = "copy_cancel_tests.rs"]
mod cancel_tests;
#[cfg(test)]
#[path = "copy_concurrent_tests.rs"]
mod concurrent_tests;
#[cfg(test)]
#[path = "copy_crashsafe_tests.rs"]
mod crashsafe_tests;
/// A cross-type Overwrite sets the destination aside until the operation ends.
#[cfg(test)]
#[path = "cross_type_aside_tests.rs"]
mod cross_type_aside_tests;
/// A copy out of a disk image: the check before it, what it keeps, and what it says.
#[cfg(test)]
#[path = "copy_disk_image_tests.rs"]
mod disk_image_tests;
/// Extract keeps what AppleDouble sidecars carry (macOS: the xattrs are read back).
#[cfg(all(test, target_os = "macos"))]
#[path = "copy_extract_apple_double_tests.rs"]
mod extract_apple_double_tests;
#[cfg(test)]
#[path = "copy_extract_out_tests.rs"]
mod extract_out_tests;
#[cfg(test)]
#[path = "copy_extract_whole_tests.rs"]
mod extract_whole_tests;
#[cfg(test)]
#[path = "copy_failure_drain_tests.rs"]
mod failure_drain_tests;
#[cfg(test)]
#[path = "look_alike_tests.rs"]
mod look_alike_tests;
#[cfg(test)]
#[path = "merge_case_fold_tests.rs"]
mod merge_case_fold_tests;
#[cfg(test)]
#[path = "merge_dir_vs_dir_tests.rs"]
mod merge_dir_vs_dir_tests;
#[cfg(test)]
#[path = "merge_dispatch_mutex_tests.rs"]
mod merge_dispatch_mutex_tests;
#[cfg(test)]
#[path = "merge_pause_tests.rs"]
mod merge_pause_tests;
#[cfg(test)]
#[path = "merge_tests.rs"]
mod merge_tests;
#[cfg(test)]
#[path = "merge_window_tests.rs"]
mod merge_window_tests;

#[cfg(test)]
#[path = "copy_landing_race_tests.rs"]
mod landing_race_tests;
/// What a deep merge does with the ` (N)` name it reserved for a child.
#[cfg(test)]
#[path = "merge_placeholder_tests.rs"]
mod merge_placeholder_tests;
#[cfg(test)]
#[path = "copy_native_delegation_tests.rs"]
mod native_delegation_tests;
#[cfg(test)]
#[path = "copy_new_root_tests.rs"]
mod new_root_tests;
#[cfg(test)]
#[path = "copy_outage_tests.rs"]
mod outage_tests;
#[cfg(test)]
#[path = "copy_precheck_tests.rs"]
mod precheck_tests;
#[cfg(test)]
#[path = "copy_prescan_reuse_tests.rs"]
mod prescan_reuse_tests;
#[cfg(test)]
#[path = "copy_resume_tests.rs"]
mod resume_tests;
#[cfg(test)]
#[path = "copy_retry_tests.rs"]
mod retry_tests;
#[cfg(test)]
#[path = "copy_rollback_saved_tests.rs"]
mod rollback_saved_tests;
#[cfg(test)]
#[path = "copy_rollback_tests.rs"]
mod rollback_tests;
#[cfg(test)]
#[path = "silent_server_tests.rs"]
mod silent_server_tests;
#[cfg(test)]
#[path = "copy_source_hint_tests.rs"]
mod source_hint_tests;
#[cfg(test)]
#[path = "copy_space_tests.rs"]
mod space_tests;
#[cfg(test)]
#[path = "copy_staged_write_tests.rs"]
mod staged_write_tests;
#[cfg(test)]
#[path = "synced_folder_tests.rs"]
mod synced_folder_tests;
#[cfg(test)]
#[path = "copy_tests/mod.rs"]
mod tests;
#[cfg(test)]
#[path = "copy_tree_order_tests.rs"]
mod tree_order_tests;
#[cfg(test)]
#[path = "copy_tree_rows_tests.rs"]
mod tree_rows_tests;
#[cfg(test)]
#[path = "copy_wedge_test_support.rs"]
pub(super) mod wedge_test_support;
/// Whether `dest` is `source` or sits under it, for the same-volume
/// dest-inside-source guard (`preflight::refuse_destination_inside_source`), shared by
/// copy and the same-volume move. Compared name by name under one root, as `Path` compares
/// components: a guard refuses at least what it did, a volume-relative row-spelled value (a share
/// suite's `A/sub`) included, which the app path's own `starts_with` places under nothing.
pub(super) fn at_or_under(dest: &AppPath, source: &AppPath) -> bool {
    if dest.root() != source.root() {
        return false;
    }
    let mut under = dest.names();
    source.names().all(|name| under.next() == Some(name))
}

#[cfg(test)]
#[path = "copy_window_tests.rs"]
mod window_tests;
