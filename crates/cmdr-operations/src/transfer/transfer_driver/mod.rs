//! Shared per-source transfer driver for copy and move operations.
//!
//! # What this is
//!
//! After commit `32e6de03` (bulk-skip pre-known conflicts), four functions in
//! `crates/cmdr-operations/src/` ended up carrying the same scaffolding around different
//! transfer cores:
//!
//! - `volume/copy.rs::copy_volumes_with_progress` (cross-volume copy, async)
//! - `volume/move.rs::move_between_volumes` (cross-volume move, async)
//! - `volume/move.rs::move_within_same_volume` (same-volume rename, async)
//! - `copy.rs::copy_files_with_progress_inner` (local-FS copy, sync inside `spawn_blocking`)
//!
//! This driver owns that scaffolding once:
//!
//! - pre-known-conflicts bulk-skip prelude
//! - per-iter cancellation check (positioned BEFORE any destructive call)
//! - per-iter skip accounting (bumps `files_done` / `bytes_done` and emits throttled progress)
//! - post-loop bookkeeping (final progress event, completion event)
//! - paired `state.emit_progress_via_sink` + status-cache updates
//!
//! Each operation supplies a per-source `transfer_one` closure. The closure does
//! ONLY the per-source transfer work and reports back via `TransferOutcome`.
//!
//! # Data-safety contract
//!
//! The whole point of this abstraction is to enforce, in one place, that **the
//! `transfer_one` closure is NEVER invoked**:
//!
//! 1. for a source in the pre-known-conflicts bulk-skip set under `ConflictResolution::Skip`, nor
//! 2. after a top-level conflict resolution returned Skip (async driver only — the sync driver
//!    delegates this to the closure), nor
//! 3. after cancellation has been signaled on the operation state.
//!
//! The `transfer_driver_*_tests.rs` suites pin each of these properties so a
//! future refactor that violates the contract gets caught here, not by
//! structural inspection of four different functions.
//!
//! # Module layout
//!
//! - this file: the shared vocabulary (`TransferContext`, `TransferOutcome`, `TransferLoopOutcome`,
//!   `PostLoopIntent`, `DriverConfig`, `ConflictDecisionInput`, `ConflictDecision`), the three
//!   closure future shapes (`FetchFut`, `ResolveFut`, `TransferFut`) the async driver's `where`
//!   clause is written in, plus the `build_pre_skip_set` / `emit_progress_and_status` helpers.
//! - [`progress`]: the leaf-granular progress accounting (`LeafProgressLedger`,
//!   `SourceProgress`, `LeafProgress`), and [`estimate`] its arithmetic for a
//!   file whose length shows only at its end.
//! - [`sync_driver`]: [`drive_transfer_serial_sync`] for local-FS copy/move.
//! - [`async_driver`]: [`drive_transfer_serial_async`] for the volume ops.
//!
//! # Sync vs async: two sibling entry points
//!
//! The four operations split cleanly along sync/async lines:
//!
//! - `copy_files_with_progress_inner` runs inside `tokio::task::spawn_blocking` and uses
//!   synchronous `std::fs` I/O. Its loop is sync, and the closure captures `&mut CopyTransaction` +
//!   `&mut HashSet<PathBuf>` + `&mut SourceItemTracker`.
//! - The three volume ops are async (they `await` on the `Volume` trait's `Pin<Box<dyn
//!   Future>>`-returning methods).
//!
//! Trying to be generic over sync/async via boxed futures would force every
//! sync caller through an unnecessary `Pin<Box<dyn Future>>` allocation per
//! source and lose the closure's `&mut` capture clarity. Two siblings with
//! shared types is cleaner. See [`drive_transfer_serial_sync`] (for local
//! copy/move) and [`drive_transfer_serial_async`] (for volume ops).
//!
//! # Conflict resolution: closure-owned for sync, driver-owned for async
//!
//! The two paths differ in where conflict resolution lives, and that split is
//! load-bearing:
//!
//! - **Sync driver (`drive_transfer_serial_sync`)**: the closure handles conflict resolution.
//!   Local-FS conflicts are discovered mid-flight inside `copy_single_item` (a parent directory
//!   might be a regular file blocking `create_dir_all`; that's a per-file conflict the driver can't
//!   pre-detect via `dest.get_metadata` on the top-level source). The driver only guarantees the
//!   bulk-skip prelude and the data-safety check ordering.
//! - **Async driver (`drive_transfer_serial_async`)**: the driver owns top-level conflict detection
//!   (`dest_volume.get_metadata` per source) and dispatch to `resolve_volume_conflict`. Volume
//!   conflict resolution is uniform (Stop/Skip/Overwrite/Rename, all at the top-level path) which
//!   is why the driver can host it.
//!
//! This asymmetry is the same one the production code has today; the driver
//! just makes it explicit and enforces the data-safety contract for both
//! shapes.
//!
//! # What the driver does NOT do
//!
//! - **Scan phase**: scanning, disk-space check, and source-hint construction are pre-loop concerns
//!   owned by the caller. They produce the inputs the driver needs (`total_files`, `total_bytes`,
//!   `pre_skip_paths`).
//! - **`SourceItemTracker`**: local-FS-only. The sync driver's closure threads it through itself
//!   (it's `!Sync` and lives on the serial path only) and reports every `source_item_done`.
//!   The async driver reports the verdicts it decides itself (`DriverConfig::report_source_outcomes`).
//! - **`CopyTransaction`** (rollback bookkeeping): local-FS-only. The closure captures `&mut
//!   transaction`; the driver never sees it. On a non-Ok `TransferLoopOutcome.intent`, the caller
//!   decides whether to invoke `rollback_with_progress`.
//! - **Concurrent path**: deliberately out of scope. `copy_volumes_with_progress` keeps its
//!   concurrent window in `volume/copy_concurrent.rs` (only 1 of the 4 ops needs concurrency, so abstracting it
//!   would be a 1-of-4 abstraction, not a shared pattern — see plan § "Concurrent driver scope").

// A handful of driver surface items aren't wired up by today's three callers
// (`TransferOutcome::Skipped`, `DriverConfig::{conflict_resolution,
// pre_known_conflicts}`, `ConflictDecisionInput::{source_is_directory_hint,
// source_size_hint}`, and the unused `TransferContext` fields). They're load-
// bearing for the driver's contract and exercised by the
// `transfer_driver_*_tests.rs` suites
// (`TransferOutcome::Skipped` is constructed in test closures; the config
// fields feed `build_pre_skip_set` audits). Keep them as part of the public-
// to-the-module surface so adding a future caller doesn't require widening the
// driver in a separate commit.
#![allow(
    dead_code,
    reason = "Driver surface kept stable for future callers; exercised by the transfer_driver_*_tests.rs suites"
)]

use cmdr_operation_log::types::OperationId;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;

use super::volume::own_name;
use cmdr_fs::app_path::{AppPath, AppPathBuf};

use super::staged_write::Replaces;
use std::pin::Pin;
use std::sync::Arc;

use super::super::endings::{LeftOut, NotLanded};
use super::super::event_sinks::OperationEventSink;
use super::super::state::WriteOperationState;
use cmdr_operation_log::types::SkipReason;

use super::super::types::{
    ConflictResolution, SourceItemOutcome, TransferLeaves, WriteOperationError, WriteOperationPhase,
    WriteOperationType, WriteProgressEvent, WriteSourceItemDoneEvent,
};

mod async_driver;
mod estimate;
mod progress;
mod sync_driver;

pub(in crate::transfer) use async_driver::drive_transfer_serial_async;
pub(crate) use estimate::{FileEstimate, FileProgress};
#[cfg(test)]
pub(in crate::transfer) use progress::ObservedProgress;
pub(in crate::transfer) use progress::{LeafProgressLedger, SourceProgress};
pub(in crate::transfer) use sync_driver::drive_transfer_serial_sync;

// ============================================================================
// Core types
// ============================================================================

/// Per-call future shape for [`drive_transfer_serial_async`]'s `dest_meta_fetcher`
/// closure.
///
/// The three aliases below name the shapes the async driver's own `where` clause
/// spells out, so an operation writing one of these closures can say what it
/// returns instead of restating a `Pin<Box<dyn Future<Output = …> + Send + 'a>>`.
///
/// ❗ They live HERE, with the driver whose contract they are, and ❌ not in any
/// one operation's module. Three operations write these closures — the
/// cross-volume copy, the cross-volume move, and the same-volume rename — and
/// parking the aliases in whichever module happened to need them first is what
/// welded `volume::r#move`, `volume::move_cross`, and `volume::move_same` into
/// one module cycle: the dispatcher imported the two engines, and both engines
/// imported the dispatcher back for these three lines.
///
/// ❗ The `Result` is the data-safety half. `Ok(NameAtDest::Free)` means the
/// destination SAID the name is free; an `Err` means it wouldn't say, and the
/// driver fails that item rather than writing. ❌ Never fold the two together: a
/// flaky link then becomes a silent overwrite under a Skip or Stop policy,
/// because no resolver runs, no policy is consulted, and the landing clears
/// whatever the probe was asked about.
pub(super) type FetchFut<'a> = Pin<Box<dyn Future<Output = Result<NameAtDest, WriteOperationError>> + Send + 'a>>;

/// What the destination holds at one top-level name, as the async driver's
/// `dest_meta_fetcher` answers it. Both arms carry the path to use from then on,
/// which need not be the one the driver asked about: a name the destination
/// holds under another Unicode spelling is taken by THAT entry, and a free name
/// may be respelled for the destination (`volume/landing.rs`).
#[derive(Debug)]
pub(super) enum NameAtDest {
    /// Nothing holds the name: the new entry goes here.
    Free(AppPathBuf),
    /// The entry at `path` holds it, `size` bytes big (`0` when the backend
    /// reports none). The resolver decides what happens to it.
    Taken { path: AppPathBuf, size: u64 },
}

/// Per-call future shape for [`drive_transfer_serial_async`]'s `conflict_resolver`
/// closure. See [`FetchFut`] for why these live with the driver.
pub(super) type ResolveFut<'a> =
    Pin<Box<dyn Future<Output = Result<ConflictDecision, WriteOperationError>> + Send + 'a>>;

/// Per-call future shape for [`drive_transfer_serial_async`]'s `transfer_one`
/// closure. See [`FetchFut`] for why these live with the driver.
pub(super) type TransferFut<'a> =
    Pin<Box<dyn Future<Output = Result<TransferOutcome, WriteOperationError>> + Send + 'a>>;

/// Per-iteration context passed to the `transfer_one` closure.
///
/// Carries everything the closure needs that the driver shouldn't care about.
/// Operation-specific mutable state (transaction, created_dirs, tracker, partials
/// list) is CAPTURED by the closure itself, not passed through this struct.
/// That way, the driver doesn't grow new fields every time a new operation
/// joins.
///
/// `P` is how the driver spells a path: the sync driver's local engines hand
/// `std::path` values, the async driver's volume engines app paths.
pub(super) struct TransferContext<'a, P: ?Sized = Path> {
    /// Event sink for emitting progress / conflict / source-item-done events
    /// from within the closure (used by sync local-copy for mid-flight conflict
    /// events and for `source_item_done`).
    pub events: &'a dyn OperationEventSink,
    /// Operation state (cancellation flag, ETA estimator, conflict channel).
    pub state: &'a Arc<WriteOperationState>,
    pub operation_id: &'a OperationId,
    pub operation_type: WriteOperationType,
    /// The source path the driver is asking the closure to transfer. For the
    /// async driver this is the **top-level** source path (post conflict
    /// resolution); for the sync driver this is whatever path the caller
    /// passed in `sources` (typically also a top-level path, sometimes a
    /// per-file `FileInfo.path` if the caller pre-flattened).
    pub source_path: &'a P,
    /// The destination path the driver is asking the closure to write to. For
    /// the async driver this is the path that came out of conflict resolution
    /// (so it may differ from the source's own name in `dest_root` under
    /// Rename). For the sync driver this is `None` (the closure derives the
    /// destination from its own destination root + `source_path`).
    pub dest_path: Option<&'a P>,
    /// The destination folder can't hold the source's name at all (a drive
    /// folder and a POSIX server's `a\b.txt`, `volume/landing.rs::TopLevel`), so
    /// `dest_path` is display text only: the closure writes nothing and asks
    /// about the item, per item, as for any refused name. No resolver ran.
    /// `false` for the sync driver.
    pub dest_name_refused: bool,
    /// What the write does to a file at the destination name. `dest_path` is
    /// always the name the file lands at, so under `Replaces::Swap` it's the
    /// user's original, which the closure's staged write replaces in its
    /// landing (`staged_write.rs`). Only the async driver sets anything but
    /// `Nothing`, from `ConflictDecision::Proceed`.
    pub replaces: &'a Replaces,
    /// Whether `dest_path` holds a placeholder this operation put on disk: a
    /// `Rename` pick that reserved its name (`O_EXCL`, local destinations only).
    ///
    /// The streaming closures pass it to the staging layer, which needs it to
    /// tell its own `Rename` placeholder from someone else's file when the
    /// landing rename says `AlreadyExists` (`staged_write.rs::LandingName`).
    /// ❗ A pick that reserved nothing (every remote backend), or a cross-type
    /// Overwrite that moved the destination aside, saw a FREE name, so `false`:
    /// whatever is there at landing is someone else's. `false` for the sync
    /// driver, which resolves no conflicts of its own.
    pub dest_name_claimed: bool,
    /// Whether something stood at the name and the resolver settled it, so it asked what
    /// it is. `false` for a name that looked free: a folder found there after all came
    /// since, and may be a link (`volume/merge.rs`). `false` for the sync driver.
    pub dest_name_was_taken: bool,
    /// Cumulative files processed BEFORE this iteration. Lets the closure
    /// compute `effective_bytes_done` for intra-file progress callbacks
    /// without having to thread the counter through itself. Snapshotted by the
    /// driver at the start of each iteration.
    pub files_done_so_far: usize,
    /// Cumulative bytes processed BEFORE this iteration. See `files_done_so_far`.
    pub bytes_done_so_far: u64,
    /// Total file count for the operation (post bulk-skip subtraction is NOT
    /// applied — this is the original total so progress fractions stay
    /// consistent with what the user saw at scan time).
    pub total_files: usize,
    /// Total bytes for the operation. See `total_files`.
    pub total_bytes: u64,
}

/// What one top-level source counts for in the operation's totals: what a skip of the whole
/// source credits the bars, so both still reach their ends. A folder is every file the scan
/// found under it, ❌ never one file and no bytes (#2248). The number of items REPORTED as
/// skipped stays one per source.
// DEFAULT-OK: nothing counted, `NONE`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct SourceLeaves {
    pub files: usize,
    pub bytes: u64,
    /// Whether it's a folder. The bars take its bytes, the completion doesn't
    /// (`Endings::source_left_out_whole`).
    pub is_folder: bool,
}

impl SourceLeaves {
    /// Nothing: a source no total counts.
    pub(super) const NONE: Self = Self::scanned(false, 0, 0);

    /// What a scan counted for one source.
    pub(super) const fn scanned(is_folder: bool, files: usize, bytes: u64) -> Self {
        Self {
            files,
            bytes,
            is_folder,
        }
    }

    /// One file, or one whole item where the operation counts items (a same-volume rename).
    pub(super) const fn one(bytes: u64) -> Self {
        Self::scanned(false, 1, bytes)
    }
}

/// The sources a volume driver passes by without a look: why each stays, and what the bars get
/// for it.
// DEFAULT-OK: nothing to pass by.
#[derive(Debug, Default)]
pub(super) struct PreSkips(HashMap<AppPathBuf, (LeftOut, SourceLeaves)>);

impl PreSkips {
    /// Passes `source` by. The first reason stands: a Locked item whose name is taken as well
    /// stays whatever its name does.
    pub(super) fn add(&mut self, source: AppPathBuf, why: LeftOut, leaves: SourceLeaves) {
        self.0.entry(source).or_insert((why, leaves));
    }

    pub(super) fn get(&self, source: &AppPath) -> Option<(LeftOut, SourceLeaves)> {
        self.0.get(source).copied()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    /// The files and bytes they hold together.
    pub(super) fn totals(&self) -> (usize, u64) {
        let leaves = || self.0.values().map(|(_, leaves)| leaves);
        (leaves().map(|l| l.files).sum(), leaves().map(|l| l.bytes).sum())
    }
}

/// What the closure returns for a single per-source iteration.
///
/// Outcomes drive the driver's progress accounting and post-loop intent.
#[derive(Debug)]
pub(super) enum TransferOutcome {
    /// Source transferred successfully; `bytes` were written.
    Transferred { bytes: u64 },
    /// Source was skipped by closure-side logic (mid-flight conflict resolved
    /// as Skip, same-inode self-copy detected, etc.). The driver credits
    /// `leaves` to both bars so they reflect the skip immediately, and the async one records why
    /// (the sync driver's closure has done so itself).
    Skipped { leaves: SourceLeaves, why: NotLanded },
}

/// Driver's return value to the caller.
///
/// Carries the bars' final counters plus an `intent` so the caller can decide
/// whether to commit, roll back, or surface an error. ❌ Never what the completion
/// says: that's the operation's `Endings`.
///
/// ❗ The async driver's `files_done` counts TOP-LEVEL sources, so a single
/// folder of 36 files ends at 1 (`DETAILS.md` § "The completion counts leaves").
#[derive(Debug)]
pub(super) struct TransferLoopOutcome {
    pub files_done: usize,
    pub bytes_done: u64,
    pub intent: PostLoopIntent,
}

/// Why the loop ended. The caller branches on this to decide
/// rollback/commit/cancel emission.
#[derive(Debug)]
pub(super) enum PostLoopIntent {
    /// All sources processed (closure returned `Ok` for every non-skipped one).
    Completed,
    /// Cancellation was observed mid-loop. The caller inspects
    /// `state.intent().load()` to distinguish `Stopped` vs `RollingBack`.
    Cancelled,
    /// The closure returned an error for a source. The driver short-circuits;
    /// the caller decides whether to rollback.
    Failed(WriteOperationError),
}

impl PostLoopIntent {
    /// How a loop that stopped on `error` ended. A `Cancelled` is the cooperative
    /// answer to the person's cancel, wherever in the iteration it surfaced (a
    /// dropped conflict slot, a backend that honoured `backend_cancel` mid-probe,
    /// the transfer itself), so it ends the loop as [`PostLoopIntent::Cancelled`].
    /// ❌ Never `Failed`: a cancel that reaches the caller as a failure gets no
    /// `write-cancelled` from the engines that branch on this intent, and the
    /// progress dialog waits forever on a prompt nothing will answer.
    pub(super) fn stopped_by(error: WriteOperationError) -> Self {
        match error {
            WriteOperationError::Cancelled { .. } => Self::Cancelled,
            other => Self::Failed(other),
        }
    }
}

// ============================================================================
// Shared helpers
// ============================================================================

/// Builds the pre-known-conflicts bulk-skip set.
///
/// Returns the subset of `sources` whose **filenames** appear in
/// `config_pre_known_conflicts`, when `config_resolution == Skip`. Empty for
/// any other resolution. Exposed for the driver tests so they can audit it
/// independently of the loop (per plan's "Open questions" section).
///
/// **Top-level directories are excluded from the bulk-skip set** even when
/// their filenames match. A bulk-skip drops the whole subtree, which is
/// correct only when the top-level source is a single file; for a top-level
/// directory, only some children may actually conflict at dest, and the
/// non-conflicting ones still need to copy. The caller is responsible for
/// passing the set of top-level paths it has identified as directories via
/// `known_directory_paths`; the helper falls through to the per-iter
/// resolution path for those (which handles individual child conflicts).
pub(super) fn build_pre_skip_set(
    sources: &[AppPathBuf],
    config_resolution: ConflictResolution,
    config_pre_known_conflicts: &[String],
    known_directory_paths: &HashSet<AppPathBuf>,
) -> HashSet<AppPathBuf> {
    if config_resolution != ConflictResolution::Skip || config_pre_known_conflicts.is_empty() {
        return HashSet::new();
    }
    let names: HashSet<&str> = config_pre_known_conflicts.iter().map(String::as_str).collect();
    sources
        .iter()
        .filter(|p| {
            if known_directory_paths.contains(*p) {
                return false;
            }
            // The source's own last name (`listed_name.rs::own_name`: a POSIX server's `a\b.txt` is
            // one name on Windows too), as the native text the conflict list names it by.
            own_name(p).is_some_and(|own| own.native_text().is_some_and(|text| names.contains(&*text)))
        })
        .cloned()
        .collect()
}

/// Emits a paired `write-progress` event AND status-cache update,
/// so callers can't forget one or the other. Always go through this from the
/// driver.
#[allow(
    clippy::too_many_arguments,
    reason = "These are the natural fields of a progress event; bundling adds ceremony without cleaning anything up"
)]
pub(super) fn emit_progress_and_status(
    events: &dyn OperationEventSink,
    state: &Arc<WriteOperationState>,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    phase: WriteOperationPhase,
    current_file: Option<String>,
    files_done: usize,
    files_total: usize,
    bytes_done: u64,
    bytes_total: u64,
) {
    state.emit_progress_via_sink(
        events,
        WriteProgressEvent::new(
            operation_id,
            operation_type,
            phase,
            current_file.clone(),
            files_done,
            files_total,
            bytes_done,
            bytes_total,
        ),
    );
    state.scope().status().update(
        operation_id,
        phase,
        current_file,
        files_done,
        files_total,
        bytes_done,
        bytes_total,
    );
}

// ============================================================================
// Configuration passed in by the caller
// ============================================================================

/// Driver-relevant slice of the operation config. The driver doesn't care
/// about all of `WriteOperationConfig` / `VolumeCopyConfig`; this struct
/// picks out exactly what it needs so callers can construct one from either.
#[derive(Debug, Clone)]
pub(super) struct DriverConfig {
    pub operation_type: WriteOperationType,
    pub phase: WriteOperationPhase,
    /// Used by [`build_pre_skip_set`]. The list of filenames that the FE
    /// already discovered as conflicts (only consulted when `resolution`
    /// is `Skip`).
    pub conflict_resolution: ConflictResolution,
    pub pre_known_conflicts: Vec<String>,
    /// Whether the ASYNC driver emits a per-source milestone in its
    /// `Transferred` arm (top-level-source granular). `true` for paths whose
    /// `transfer_one` closure does NOT emit its own progress — the same-volume
    /// rename-merge, which moves a whole source with one `rename` and no
    /// streaming, so the driver milestone is its ONLY Copying event. `false`
    /// for the streaming paths (cross-volume copy/move): their
    /// `SerialLeafProgress::on_leaf_complete` already emits LEAF-granular
    /// milestones, and a top-level-granular driver milestone would visibly
    /// regress the File bar at the end of a directory source (e.g. 9/9 → 1/9).
    /// Ignored by the sync driver, whose closure always owns its emits.
    pub emit_per_source_milestone: bool,
    /// Where the ASYNC driver credits a top-level source it skips mid-loop.
    /// `Some` for the streaming paths, whose file bar reads the leaf ledger's
    /// counter: the skip goes through the ledger (and its ordered emit), ❌
    /// never the driver's own count of SOURCES, which once stepped a folder's
    /// "3 / 4" back to "2 / 4" (#702). `None` where the driver's counts are
    /// the operation's (the same-volume rename-merge). Ignored by the sync
    /// driver.
    pub skip_ledger: Option<Arc<LeafProgressLedger>>,
    /// Whether the ASYNC driver reports the per-source verdicts IT decides on
    /// `source_item_done`: `Skipped` for a bulk pre-skip, a top-level
    /// Skip, or a closure's `Skipped`, and `Failed` for a closure's error (❌
    /// never a cancel). The closure reports `Done` itself, because only it
    /// knows whether anything landed and whether the source is gone. `true`
    /// for every volume transfer (the cross-volume copy and move, and the
    /// same-volume rename). Ignored by the sync driver, whose closure reports
    /// every verdict.
    pub report_source_outcomes: bool,
    /// The name each top-level source lands as. The ASYNC driver asks it
    /// before the landing probe, so a conflict is checked at the name the item
    /// lands under. Ignored by the sync driver: the local copy lands through
    /// its landings (`named_destination.rs`).
    pub leaves: TransferLeaves,
}

/// How a top-level source ended, as its `source_item_done` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SourceVerdict {
    /// Carried out.
    Done,
    /// Left out whole, with the typed reason where the engine knows one.
    Skipped(Option<SkipReason>),
    /// It didn't make it, or not all of it did.
    Failed,
}

impl SourceVerdict {
    /// A source left out whole.
    pub(super) fn left_out(why: NotLanded) -> Self {
        match why {
            NotLanded::FAILED => Self::Failed,
            why => Self::Skipped(why.reason()),
        }
    }
}

/// One `source_item_done`: how a top-level source ended. The LAST one a
/// source gets is its verdict (`../../../DETAILS.md` § "Per-source outcomes").
pub(super) fn emit_source_outcome(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    source: &AppPath,
    verdict: SourceVerdict,
    source_removed: bool,
) {
    let (outcome, skip_reason) = match verdict {
        SourceVerdict::Done => (SourceItemOutcome::Done, None),
        SourceVerdict::Skipped(reason) => (SourceItemOutcome::Skipped, reason),
        SourceVerdict::Failed => (SourceItemOutcome::Failed, None),
    };
    events.emit_source_item_done(WriteSourceItemDoneEvent {
        operation_id: operation_id.to_string(),
        source_path: super::volume::failed_path_text(source),
        source_removed,
        outcome,
        skip_reason,
    });
}

// ============================================================================
// Async-driver conflict-resolution vocabulary
// ============================================================================

/// What the async driver hands the caller's resolver callback when it detects
/// a top-level dest conflict.
pub(super) struct ConflictDecisionInput<'a> {
    pub source_path: &'a AppPath,
    pub initial_dest_path: &'a AppPath,
    /// Pre-fetched dest metadata so the resolver doesn't re-stat (the driver
    /// already paid the `get_metadata` cost to discover the conflict).
    pub dest_size_hint: Option<u64>,
    /// Hint for the resolver: is the top-level source a directory? Saves the
    /// resolver from re-probing.
    pub source_is_directory_hint: Option<bool>,
    /// Hint for the resolver: top-level source size for files. Saves an MTP
    /// parent-listing on the conflict dialog path (see `resolve_volume_conflict`).
    pub source_size_hint: Option<u64>,
}

/// Conflict-resolution outcome the resolver hands back to the driver.
#[derive(Debug)]
pub(super) enum ConflictDecision {
    /// Skip this source. Driver credits `leaves` to both bars via skip
    /// accounting and continues. The `transfer_one` closure is NOT invoked.
    /// `leaves` is what the caller's pre-flight scan counted for the source
    /// (`source_hints`); a same-volume move has no scan and counts items.
    /// Without it, the bars would end short of their totals. `why` is what the completion and
    /// the source's verdict say.
    Skip { leaves: SourceLeaves, why: LeftOut },
    /// Proceed with the given (possibly rewritten) destination path. Driver
    /// calls `transfer_one` with `dest_path = Some(this)`.
    ///
    /// `replaces` carries the file→file Overwrite contract, and `dest_path` is
    /// the original's own name under both replacing shapes: under
    /// `Replaces::Swap` the closure's staged write lands delete-first over it,
    /// under `InPlace` the write goes there directly on a whole-publishing
    /// destination. The driver passes both through `TransferContext`
    /// unchanged; only the closure acts on them, so the driver stays agnostic
    /// to the replace mechanism.
    ///
    /// `dest_name_claimed`: `dest_path` holds a placeholder THIS operation put
    /// on disk (a `Rename` pick's reservation, `ResolvedConflict::
    /// reserved_placeholder`), which is all a landing may ever clear there
    /// (`TransferContext::dest_name_claimed`).
    Proceed {
        dest_path: AppPathBuf,
        replaces: Replaces,
        dest_name_claimed: bool,
    },
}

// The test files stay at the `transfer/` level through `../`. They're
// still submodules of `transfer_driver` via these declarations, so their
// `super::super::super::…` paths reach `cmdr-operations` as before.
#[cfg(test)]
#[path = "../transfer_driver_async_pause_tests.rs"]
mod async_pause_tests;
#[cfg(test)]
#[path = "../transfer_driver_async_tests.rs"]
mod async_tests;
#[cfg(test)]
#[path = "../transfer_driver_concurrent_tests.rs"]
mod concurrent_tests;
#[cfg(test)]
#[path = "../transfer_driver_pre_skip_tests.rs"]
mod pre_skip_tests;
#[cfg(test)]
#[path = "../transfer_driver_sync_tests.rs"]
mod sync_tests;
#[cfg(test)]
#[path = "../transfer_driver_test_support.rs"]
mod test_support;
