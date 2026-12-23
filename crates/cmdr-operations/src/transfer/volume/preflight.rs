//! Shared preflight scan for volume copy and move.
//!
//! Both `copy_volumes_with_progress` and the two `volume::r#move` paths need the
//! same thing before the per-source loop runs: total file count, total byte
//! count, and a per-path `is_directory` / size map (the "hints" the loop reads
//! to skip re-probing each source). Previously only copy did this; move
//! shipped `bytes_total = 0` on every emit and built its own per-source
//! directory probe (`collect_known_directory_paths`). That hid the Size bar in
//! the progress dialog and forced extra USB round-trips on MTP.
//!
//! This module centralizes the scan. Callers pass the source paths, the
//! optional `preview_id` from a TransferDialog cache, and an event sink. The
//! helper:
//! - emits one `WriteProgressEvent` for `WriteOperationPhase::Scanning` so the
//!   FE sees the scan stage (even if it's fast),
//! - tries `take_cached_scan_result(preview_id)` first; on hit, the per-path
//!   results seed `source_hints` directly,
//! - on miss, falls through to `volume.scan_for_copy_batch` (so MTP's
//!   group-by-parent and SMB's pipelined-stat optimizations still kick in).
//!
//! The returned `VolumePreflight` carries everything downstream needs:
//! `total_files` / `total_bytes` to feed the driver, `source_hints` so the
//! per-iter loop can read `is_directory` and `size` without an extra trait
//! call, and `known_directory_paths` so `build_pre_skip_set` can exclude
//! top-level directories from the file-only bulk-skip.

use crate::rt::Instant;
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::Mutex;

use super::super::super::event_sinks::OperationEventSink;
use super::super::super::scan_cache::ScanPreviews;
use super::super::super::state::WriteOperationState;
use super::super::super::transfer_tree::{TreeModel, TreeOrder, TreeRecorder, from_per_path, sort_sources};
use super::super::super::types::{
    CancelRollback, VolumeCopyConfig, WriteCancelledEvent, WriteOperationError, WriteOperationPhase,
    WriteOperationType, WriteProgressEvent,
};
use super::super::transfer_driver::SourceLeaves;
use super::super::volume_outage::{OutageAnnounce, OutageEnd, through_outages, wait_while_out};
use super::folder_metadata::SourceFolderDates;
use super::link_carry::LinkCarry;
use super::scan_wait::ScanWait;
use super::transfer_error::{
    PathRole, PathedVolumeError, WriteFailure, failed_path_text, map_failure_after_wait, map_volume_error,
};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{
    EntryKind, ListingProgress, ScanBoundary, ScanRecorder, ScanStop, ScanStopSignal, Volume, VolumeError,
};

/// Per-source hint collected during the scan: whether the top-level path is a
/// directory and, for top-level files, the file size.
///
/// The per-iter copy/move loops reuse these to skip an `is_directory` probe
/// per file. For copy, the `size` value also feeds SMB's compound fast-path
/// (one-RTT CREATE+READ+CLOSE) when the file fits in one READ. For move it
/// feeds the per-source progress emit so the FE's Size bar advances in step
/// with the Files bar.
/// ❌ No `Default`, deliberately and permanently. `SourceHint::default()` would
/// claim `is_directory: false` — not "no information", but a confident claim
/// about the filesystem that nobody made. A `source_hints.get(p).copied()`
/// followed by `.unwrap_or_default()` reads as harmless and streams a directory
/// as a file, while defeating the cleanup guard that keeps a failed copy from
/// recursively deleting a merged destination. Absence is an `Option` all the way
/// to a caller that can probe or fail.
#[derive(Clone, Copy, Debug)]
pub(super) struct SourceHint {
    pub is_directory: bool,
    /// For a top-level file, its size, when the scan knows it exactly. `None`
    /// for a directory (the recursive total isn't tracked per-source — it lives
    /// in `VolumePreflight::total_bytes`) and for a file whose length shows only
    /// at its end (`Volume::unknown_length_files`), so a conflict's source size
    /// and "overwrite smaller" see an unknown, ❌ never a `0`.
    pub size: Option<u64>,
    /// What the scan counted for it: every file under a folder. What a skip of
    /// the whole source credits the bars ([`SourceHint::leaves_of`]).
    pub leaves: SourceLeaves,
    /// The top-level path's own modification date (Unix seconds), from the
    /// stat the scan already did. What a copied top-level FOLDER is dated with
    /// once its contents land (`folder_metadata.rs`); `None` leaves it the
    /// destination's own.
    pub modified_at: Option<u64>,
    /// Its creation date, from the same stat, for the same folder.
    pub created_at: Option<u64>,
}

impl SourceHint {
    /// What skipping the source whole credits the bars, off its hint. A source nobody scanned
    /// counts as one file of no known size: the skip still has to move the bar.
    pub(super) fn leaves_of(hint: Option<Self>) -> SourceLeaves {
        hint.map_or(SourceLeaves::one(0), |hint| hint.leaves)
    }

    /// What skipping all of `sources` up front credits.
    pub(super) fn leaves_of_all<'a>(
        sources: impl IntoIterator<Item = &'a AppPathBuf>,
        hints: &HashMap<AppPathBuf, Self>,
    ) -> SourceLeaves {
        sources
            .into_iter()
            .map(|source| Self::leaves_of(hints.get(source).copied()))
            .fold(SourceLeaves { files: 0, bytes: 0 }, |all, one| SourceLeaves {
                files: all.files + one.files,
                bytes: all.bytes + one.bytes,
            })
    }
}

/// `sources` in tree order, the order every volume driver starts them in
/// (`DETAILS.md` § "Processing order"). A source without a hint ranks as a
/// file: that's an ORDER only, the row the tree shows for it, ❌ never an
/// answer to "is it a directory?".
pub(super) fn sources_in_tree_order(
    sources: &[AppPathBuf],
    hints: &HashMap<AppPathBuf, SourceHint>,
    order: &TreeOrder,
) -> Vec<AppPathBuf> {
    let mut ordered = sources.to_vec();
    sort_sources(
        &mut ordered,
        AppPathBuf::as_app_path,
        |source| hints.get(source).is_some_and(|hint| hint.is_directory),
        order,
    );
    ordered
}

/// The order a MOVE starts `sources` in: tree order, except for renames that run as a move
/// (`target_names.rs`), which keep the order they were given. ❗ That order is their dependency
/// order (`rename/bulk/by_move.rs`): in a chain `a → b, b → c`, `b` has to be out of the way
/// before `a` takes its name, whatever the two sort like.
pub(super) fn move_sources_in_order(
    state: &WriteOperationState,
    sources: &[AppPathBuf],
    hints: &HashMap<AppPathBuf, SourceHint>,
) -> Vec<AppPathBuf> {
    if !state.target_names.is_empty() {
        return sources.to_vec();
    }
    sources_in_tree_order(sources, hints, &TreeOrder::active(state.scope().host()))
}

/// What the caller already knows about ONE source FILE, from the listing or scan
/// it did anyway.
///
/// The per-item sibling of [`SourceHint`], which describes a top-level source
/// the preflight scanned; this is what travels with any one file the engine is
/// about to write, deep children included. Bundled rather than passed as two
/// more arguments because both fields answer the same question — "what did
/// whoever picked this file already learn about it?" — and both are honest
/// `Option`s: absent means nobody looked, ❌ never a plausible default, the same
/// rule `SourceHint`'s missing `Default` enforces one struct up.
// DEFAULT-OK: every field is "nobody looked", which is exactly what a caller
// with no listing in hand has to say. Neither field can be misread as a claim.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SourceFileFacts {
    /// The file's size, when the caller stat'd it. Feeds
    /// `open_read_stream_with_hint`, which lets SMB take its one-round-trip
    /// compound read for a file that fits in one READ.
    pub size: Option<u64>,
    /// The source's modification and creation dates. A FILE's travel on its
    /// read stream instead; these are what a copied FOLDER gets once its
    /// contents land (`folder_metadata.rs`).
    pub folder_dates: SourceFolderDates,
}

impl SourceFileFacts {
    /// What a walker that already listed the source directory knows: every
    /// field, for free, off the entry in hand.
    pub(super) fn from_entry(entry: &cmdr_fs::entry::FileEntry) -> Self {
        Self {
            size: entry.size,
            folder_dates: SourceFolderDates::of_entry(entry),
        }
    }

    /// What a top-level dispatch knows off its [`SourceHint`]: the size for a
    /// FILE source, and the dates.
    pub(super) fn from_hint(hint: Option<SourceHint>) -> Self {
        Self {
            size: hint.and_then(|h| h.size),
            folder_dates: SourceFolderDates {
                modified_at: hint.and_then(|h| h.modified_at),
                created_at: hint.and_then(|h| h.created_at),
            },
        }
    }
}

/// Result of a preflight scan over a set of source paths.
///
/// `source_hints` is keyed by the caller's input path verbatim. A path missing
/// from the map means **unknown**, ❌ never "a file of size 0": the per-iter
/// loops resolve the type through `strategy::resolve_source_is_directory`
/// (which probes) and simply pass no size hint. `SourceHint` has no `Default`
/// precisely so an absent key can't be turned into a confident `is_directory:
/// false`. `DETAILS.md` § "A missing source hint means unknown".
#[derive(Debug)]
pub(super) struct VolumePreflight {
    pub total_files: usize,
    /// The scan's byte total, every file of unknown length counted as nothing.
    pub total_bytes: u64,
    /// Files whose length shows only at their end (`Volume::unknown_length_files`),
    /// counted per top-level source that holds any: `total_bytes` holds none of
    /// their bytes, and the transfer's progress is an estimate until each has
    /// settled or its source ended without it.
    pub unknown_length_files: Vec<(AppPathBuf, usize)>,
    pub source_hints: HashMap<AppPathBuf, SourceHint>,
    /// The transfer tree the scan recorded (or the cached preview built), for
    /// the caller to install with where its sources land. `None` after a tree
    /// bug (`transfer_tree::built`).
    pub tree: Option<TreeModel>,
}

impl VolumePreflight {
    /// Returns the set of top-level paths that are directories. Used by
    /// `transfer_driver::build_pre_skip_set` so directories matching a
    /// pre-known conflict name aren't bulk-skipped (a top-level dir match
    /// means only some children collide; dropping the subtree would lose
    /// non-conflicting files).
    pub(super) fn known_directory_paths(&self) -> HashSet<AppPathBuf> {
        self.source_hints
            .iter()
            .filter(|&(_path, hint)| hint.is_directory)
            .map(|(path, _hint)| path.clone())
            .collect()
    }
}

/// Scans the source paths up front, reusing a cached preview when one is
/// available.
///
/// Emits one `WriteProgressEvent { phase: Scanning, … }` so the FE sees the scan
/// stage even on the fast cached-hit path, then a throttled tally as the walk
/// goes. This is the operation's OWN event channel: the scan-preview pipeline
/// emits its climbing tallies into the preview's, so an operation with no preview
/// to consume (a programmatic or MCP-started transfer) needs its own.
///
/// **Cancel and Pause reach INSIDE the walk.** The `ScanBoundary` handed to the
/// backend carries this operation's stop, so a scan over a cold share ends within
/// a round trip of the click and a paused one stands still. Whether that is per
/// entry or per round trip is the backend's own granularity
/// (`Volume::scan_for_copy_batch_with_boundary`); a stopped scan comes back as
/// `VolumeError::Cancelled` and leaves through the same one-`write-cancelled`
/// exit the pre-scan check uses.
#[allow(
    clippy::too_many_arguments,
    reason = "One scan's whole context: the volume, the sources, the config, who to report to, and which of the sources aren't walked."
)]
pub(super) async fn scan_volume_sources(
    volume: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    config: &VolumeCopyConfig,
    operation_id: &str,
    operation_type: WriteOperationType,
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    links: &LinkCarry,
    staying: &HashSet<AppPathBuf>,
) -> Result<VolumePreflight, WriteFailure> {
    // Emit the Scanning-phase progress event up front. The FE keys the dialog
    // stage indicator off `phase`, so this is what flips it from "starting"
    // to "Scanning".
    state.emit_progress_via_sink(
        events,
        WriteProgressEvent::new(
            operation_id.to_string(),
            operation_type,
            WriteOperationPhase::Scanning,
            None,
            0,
            0,
            0,
            0,
        ),
    );

    if state.work_stopped() {
        return Err(cancelled_failure(events, operation_id, operation_type));
    }
    // Cached preview from the TransferDialog: same scan results, no second
    // walk over the device. Unless it describes a different transfer: the local
    // preview walks with the local engines' stance, where a selected link is a
    // leaf worth its own few bytes, so where this transfer follows a link its
    // hint says "file" for a link to a folder, which streamed the folder as a
    // file and failed, and its totals miss everything behind the link. A source
    // volume's own scan is the mirror: it follows a selected link, which a
    // carried one isn't (`LinkCarry::disagrees_with_preview`).
    let previews = state.scope().stores().previews();
    if let Some(mut cached) = config
        .preview_id
        .as_deref()
        .and_then(|preview_id| previews.take_cached_transfer_scan_at(preview_id, source_paths, config.os_junk_files))
        .filter(|cached| {
            let describes_another_transfer = links.disagrees_with_preview(cached, source_paths);
            if describes_another_transfer {
                log::debug!(
                    "scan_volume_sources: op={} rescans: its preview counted a selected link differently from how this transfer takes it",
                    operation_id,
                );
            }
            !describes_another_transfer
        })
    {
        log::debug!(
            "scan_volume_sources: reused cached preview for op={}, files={}, bytes={}, per_path={}",
            operation_id,
            cached.file_count,
            cached.total_bytes,
            cached.per_path.len(),
        );
        // The cache keys each source typed, as the tree and the hints take it.
        let per_path: Vec<(AppPathBuf, cmdr_fs::volume::CopyScanResult)> = std::mem::take(&mut cached.per_path);
        // A transfer's preview built the tree; anything else said only what
        // each source is, which makes a tree of opaque folders the drivers
        // fill in as they list.
        let tree = cached
            .tree
            .take()
            .or_else(|| from_per_path(source_paths, &per_path, &TreeOrder::active(state.scope().host())));
        let mut source_hints = HashMap::with_capacity(per_path.len());
        for (path, scan) in per_path {
            source_hints.insert(
                path,
                SourceHint {
                    is_directory: scan.top_level_is_directory,
                    size: (!scan.top_level_is_directory).then_some(scan.total_bytes),
                leaves: SourceLeaves {
                    files: scan.file_count,
                    bytes: scan.total_bytes,
                },
                    modified_at: scan.top_level_modified_at,
                    created_at: scan.top_level_created_at,
                },
            );
        }
        note_carried_links(&mut source_hints, links);
        let unknown_length_files = unsize_unknown_lengths(volume, &mut source_hints).await;
        return Ok(VolumePreflight {
            total_files: cached.file_count,
            total_bytes: cached.total_bytes,
            unknown_length_files,
            source_hints,
            tree,
        });
    }

    log::debug!(
        "scan_volume_sources: scanning sources for op={} ({} paths)",
        operation_id,
        source_paths.len(),
    );

    // Throttled scan-tally emit: every per-listing callback from the volume
    // turns into a `Scanning`-phase `WriteProgressEvent` carrying running
    // tallies. Without this, the FE shows "Scanning... 0 / 0 / 0" for the
    // entire scan duration (which can be seconds on cold MTP / large SMB
    // trees) when no `preview_id` is available (programmatic / MCP-triggered
    // moves, copies started outside the dialog flow). The scan-preview
    // pipeline emits its own climbing tallies into the preview's event
    // channel, not the operation's, so the operation needs its own.
    //
    // The closure borrows `events` and `state` for the duration of the
    // trait-method call below — same scope as the function body, so no
    // `Arc`-ing or pointer gymnastics needed. Throttle interval comes from
    // the op state (default 200 ms in prod, 0 ms in tests).
    let last_scan_emit: Mutex<Instant> = Mutex::new(crate::rt::now());
    let progress_interval = state.progress_interval;
    let scan_progress = |progress: ListingProgress| {
        let mut last = last_scan_emit.lock_ignore_poison();
        if crate::rt::since(*last) < progress_interval {
            return;
        }
        *last = crate::rt::now();
        drop(last);
        state.emit_progress_via_sink(
            events,
            WriteProgressEvent::new(
                operation_id.to_string(),
                operation_type,
                WriteOperationPhase::Scanning,
                None,
                progress.files,
                0,
                progress.bytes,
                0,
            ),
        );
    };

    // Single pipelined batch scan. The default impl loops per-path for
    // backends where per-path I/O is cheap (local FS, in-memory). MTP groups
    // by parent dir; SMB pipelines stats over one session. Either way, one
    // call per operation here. `_with_progress` threads the throttled scan
    // callback through so the FE sees tallies climb during the walk.
    // The boundary carries BOTH halves into the backend's own walk: the throttled
    // tally above, and this operation's Cancel and Pause. ❗ Without the stop the
    // scan is uninterruptible — one call over every source, minutes of it on a
    // cold share — and Cancel is a button that does nothing for exactly as long
    // as it matters. `ScanStop` is `Arc`-held so a backend walking inside
    // `spawn_blocking` (the local one) can carry it across the closure.
    let stop = ScanStop::new(Arc::clone(state) as Arc<dyn ScanStopSignal>);
    // Every entry the scan counts also lands in the transfer's tree.
    let recorder = Arc::new(TreeRecorder::new(source_paths, TreeOrder::active(state.scope().host())));
    // A read the dropped share cut off waits for it and runs again, from the
    // directory it was listing (`scan_wait.rs`).
    let outages = ScanWait::new(
        state,
        volume,
        OutageAnnounce {
            sink: events,
            operation_id,
            operation_type,
        },
    );
    let boundary = ScanBoundary::new(Some(&scan_progress))
        .stopping_at(stop)
        .recording_to(Arc::clone(&recorder) as Arc<dyn ScanRecorder>)
        .waiting_out(&outages)
        .leaving_out(state.os_junk);
    // A carried link is one leaf with no bytes: nothing to walk, and walking what
    // it points at would count (and reserve room for) a tree this copy never writes.
    let to_walk: Vec<AppPathBuf> = source_paths
        .iter()
        .filter(|path| links.selected_target(path).is_none() && !staying.contains(*path))
        .cloned()
        .collect();
    let batch = volume
        .scan_for_copy_batch_with_boundary(&to_walk, &boundary)
        .await
        .map_err(|e| {
            // ❗ A stopped scan takes the operation's own cancel exit, so the
            // frontend gets the one `write-cancelled` it closes its dialog on.
            // Reported as a failure instead, it would reach the user as an error
            // about a share that was fine, over their own click.
            if matches!(e, VolumeError::Cancelled(_)) {
                return cancelled_failure(events, operation_id, operation_type);
            }
            // A wait that ended without the share: the connection is the
            // cause, the folder it was listing the context.
            if let Some((path, lost)) = outages.lost_connection() {
                return WriteFailure::synthetic(map_failure_after_wait(&path, PathRole::Source, e, Some(lost)));
            }
            match source_paths.first() {
                Some(path) => WriteFailure::from_volume(path, PathRole::Source, e),
                None => WriteFailure::synthetic(map_volume_error("", PathRole::Source, e)),
            }
        })?;

    for link in links.selected() {
        recorder.file(link, 0);
    }
    // A folder the move leaves where it is, unlisted (`folders_that_stay.rs`): its row alone.
    for folder in source_paths.iter().filter(|path| staying.contains(*path)) {
        recorder.dir(folder);
    }
    let total_files = batch.aggregate.file_count + links.selected().count();

    // Final Scanning event with the aggregate totals. Bypasses the throttle
    // so the FE's last-known scan-phase state lands on the real total before
    // the phase flips to Copying — without this, a fast scan whose per-
    // listing emits all got throttled would still flash the right number.
    state.emit_progress_via_sink(
        events,
        WriteProgressEvent::new(
            operation_id.to_string(),
            operation_type,
            WriteOperationPhase::Scanning,
            None,
            total_files,
            0,
            batch.aggregate.total_bytes,
            0,
        ),
    );

    let tree = recorder.finish();

    let mut source_hints = HashMap::with_capacity(batch.per_path.len());
    for (source_path, scan) in &batch.per_path {
        source_hints.insert(
            source_path.clone(),
            SourceHint {
                is_directory: scan.top_level_is_directory,
                size: (!scan.top_level_is_directory).then_some(scan.total_bytes),
                leaves: SourceLeaves {
                    files: scan.file_count,
                    bytes: scan.total_bytes,
                },
                modified_at: scan.top_level_modified_at,
                created_at: scan.top_level_created_at,
            },
        );
    }

    note_carried_links(&mut source_hints, links);
    for folder in staying {
        source_hints.insert(
            folder.clone(),
            SourceHint {
                is_directory: true,
                size: None,
                // Nothing of it was counted, so skipping it owes the bars nothing.
                leaves: SourceLeaves { files: 0, bytes: 0 },
                modified_at: None,
                created_at: None,
            },
        );
    }
    let unknown_length_files = unsize_unknown_lengths(volume, &mut source_hints).await;

    log::debug!(
        "scan_volume_sources: scan complete for op={}, files={}, dirs={}, bytes={}",
        operation_id,
        total_files,
        batch.aggregate.dir_count,
        batch.aggregate.total_bytes,
    );

    Ok(VolumePreflight {
        total_files,
        total_bytes: batch.aggregate.total_bytes,
        unknown_length_files,
        source_hints,
        tree,
    })
}

/// Asks the source which of the scanned files have a length that shows only at
/// their end (a single `.gz`), answered from what it already holds. A top-level
/// FILE among them has its hint's size taken back to unknown: the scan counted
/// it as nothing, which a conflict would show as `0` and "overwrite smaller"
/// would compare. Returns how many there are per top-level source that holds
/// any, for the ledger (`LeafProgressLedger::expect_unknown_length_files`).
async fn unsize_unknown_lengths(
    volume: &Arc<dyn Volume>,
    source_hints: &mut HashMap<AppPathBuf, SourceHint>,
) -> Vec<(AppPathBuf, usize)> {
    // Asked in path order, ❌ never the map's: a `HashMap` reseeds per map, so
    // the same copy would ask its source in a different order each run.
    let mut paths: Vec<AppPathBuf> = source_hints.keys().cloned().collect();
    paths.sort_unstable();
    let mut sources = Vec::new();
    for path in paths {
        let unknown = volume.unknown_length_files(&path).await;
        if unknown == 0 {
            continue;
        }
        if let Some(hint) = source_hints.get_mut(&path)
            && !hint.is_directory
        {
            hint.size = None;
        }
        sources.push((path, unknown));
    }
    sources
}

/// A carried link's hint: a file to every loop and conflict check, whatever the
/// scan or a preview made of it, since this copy never looks behind it.
fn note_carried_links(source_hints: &mut HashMap<AppPathBuf, SourceHint>, links: &LinkCarry) {
    for link in links.selected() {
        source_hints.insert(
            link.clone(),
            SourceHint {
                is_directory: false,
                size: Some(0),
                leaves: SourceLeaves::one(0),
                modified_at: None,
                created_at: None,
            },
        );
    }
}

/// Top-level-only source hints for the same-volume move fast path.
///
/// Unlike [`VolumePreflight`], this carries no recursive byte total — a
/// same-volume move is a rename and transfers zero bytes, so there's nothing to
/// drive a Size bar. We collect ONLY the per-top-level-item `is_directory` /
/// size hints (for the conflict resolver and `known_directory_paths`), at the
/// cost of one listing per distinct parent — O(top-level items), never a
/// subtree walk.
///
/// ❗ `is_directory` here means "merges as a directory": a REAL one, ❌ never a
/// link to one. A rename moves a link as the link, so a link meeting a
/// same-named folder is a type clash, and a merge that took it for a folder
/// would list the link's TARGET and rename its children out of a folder the
/// user never selected (#140).
pub(super) struct TopLevelMoveHints {
    pub source_hints: HashMap<AppPathBuf, SourceHint>,
}

impl TopLevelMoveHints {
    /// Top-level paths that are directories — same role as
    /// [`VolumePreflight::known_directory_paths`] (keeps bulk-skip file-only).
    pub(super) fn known_directory_paths(&self) -> HashSet<AppPathBuf> {
        self.source_hints
            .iter()
            .filter(|&(_path, hint)| hint.is_directory)
            .map(|(path, _hint)| path.clone())
            .collect()
    }
}

/// Collects top-level `is_directory` / size hints for a same-volume move WITHOUT
/// walking any subtree — the move is a rename, so a deep walk (which
/// `scan_for_copy` / `scan_for_copy_batch` do to count bytes) would be pure
/// waste, and it's exactly the 30–40 s "Verifying before move…" the fast path
/// exists to kill.
///
/// Consumes a cached TransferDialog preview when present, but trusts it only
/// for FILES: a copy scan answers "does this stream as a folder", and a link to
/// a folder does, so a preview can't tell a link from a directory. Every source
/// the preview didn't settle as a file (a directory, or a path it has no row
/// for) is read from its parent listing, whose `FileEntry` carries both flags.
/// Sources are grouped by PARENT and each distinct parent is listed ONCE
/// (`list_directory` is one round-trip per parent: a single pipelined op on
/// SMB, one parent listing on MTP). Cost is O(distinct parents), never
/// O(subtree).
pub(super) async fn top_level_move_hints(
    state: &Arc<WriteOperationState>,
    previews: &ScanPreviews,
    volume: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    config: &VolumeCopyConfig,
) -> Result<TopLevelMoveHints, WriteOperationError> {
    let mut source_hints = HashMap::with_capacity(source_paths.len());
    let mut from_listing: Vec<&AppPathBuf> = source_paths.iter().collect();
    // The preview store keys its scans typed, as the dialog's start held them: each
    // answer is filed under the source it names, and one this move didn't ask for is
    // left out.
    if let Some(cached) = config
        .preview_id
        .as_deref()
        .and_then(|preview_id| previews.take_cached_transfer_scan_at(preview_id, source_paths, config.os_junk_files))
    {
        for (typed, scan) in cached.per_path {
            if !source_paths.contains(&typed) {
                continue;
            }
            if !scan.top_level_is_directory {
                source_hints.insert(
                    typed,
                    SourceHint {
                        is_directory: false,
                        size: Some(scan.total_bytes),
                        // A rename counts items and moves no bytes.
                        leaves: SourceLeaves::one(0),
                        modified_at: scan.top_level_modified_at,
                        created_at: scan.top_level_created_at,
                    },
                );
            }
        }
        from_listing.retain(|path| !source_hints.contains_key(*path));
    }

    // Group what's left by parent and list each parent once, indexing entries
    // by name for an O(1) per-source lookup. Split by the app path: on Windows
    // `Path` read a POSIX volume's `/share/a\b.txt` as `b.txt` in `/share/a`,
    // so the move listed a folder that may not be there (failing the move) or
    // took the hint of `/share/a/b.txt`, another entry.
    let mut by_parent: HashMap<AppPathBuf, Vec<(&AppPathBuf, String)>> = HashMap::new();
    for path in from_listing {
        // A source with no listed name of its own (a root, a trailing `..`, a name
        // that isn't UTF-8) gets no hint: the move asks `entry_kind` of it.
        let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(AppName::native_text)) else {
            continue;
        };
        by_parent
            .entry(parent.to_owned())
            .or_default()
            .push((path, name.into_owned()));
    }

    for (parent, paths) in by_parent {
        // A listing is safe to run twice, so a dropped share is waited for like
        // every other transfer step (cmdr-reports#112), and a give-up reads as
        // the lost connection, the parent as context.
        let entries = through_outages(state, &[volume], || async {
            volume
                .list_directory(&parent, None)
                .await
                .map_err(|e| PathedVolumeError::new(PathRole::Source, &parent, e))
        })
        .await
        .map_err(|failure| WriteFailure::from(failure).error)?;
        let by_name: HashMap<std::borrow::Cow<'_, str>, &cmdr_fs::entry::FileEntry> =
            entries.iter().map(|e| (e.name.wire(), e)).collect();
        for (path, name) in paths {
            let name = name.as_str();
            // A folder the listing can't vouch for (a Samba share lists a link
            // as one) gets no hint, so the move asks `entry_kind` of it
            // (`crate::hidden_links`, #613).
            if let Some(entry) = by_name
                .get(name)
                .filter(|entry| !crate::hidden_links::listed_folder_may_be_a_link(volume.as_ref(), entry))
            {
                let is_directory = super::rename_merge::merges_as_a_directory(entry);
                let size = if is_directory { None } else { entry.size };
                source_hints.insert(
                    path.clone(),
                    SourceHint {
                        is_directory,
                        size,
                        leaves: SourceLeaves::one(0),
                        modified_at: entry.modified_at,
                        created_at: entry.created_at,
                    },
                );
            }
            // A source missing from its parent listing surfaces later as a
            // per-source rename error; leave it out of the hint map (the loop
            // falls back to a trait probe for it).
        }
    }
    Ok(TopLevelMoveHints { source_hints })
}

/// Whether a top-level source merges as a directory: its hint, or with none,
/// the volume's own [`EntryKind`] answer. A link to a folder is a LEAF here
/// either way ([`TopLevelMoveHints`] holds the why), so the fallback is ❌
/// never `Volume::is_directory`: some backends follow the link to answer it.
pub(super) async fn source_merges_as_a_directory(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    source: &AppPath,
    hint: Option<SourceHint>,
) -> Result<bool, WriteOperationError> {
    match hint {
        Some(hint) => Ok(hint.is_directory),
        None => entry_kind_through_outages(state, volume, source, PathRole::Source)
            .await
            .map(|kind| kind == EntryKind::Directory)
            .map_err(|failure| WriteFailure::from(failure).error),
    }
}

/// The same-volume dest-inside-source guard, for a `source` the destination
/// sits at or under (the caller compares the paths, by prefix as `Path` does:
/// no `canonicalize`, since these aren't local paths): a FOLDER there is refused
/// with `DestinationInsideSource`, because the walk re-lists each folder live
/// and would re-discover what it just wrote until the volume fills.
///
/// Fails CLOSED (#1693): the probe rides out a dropped share
/// ([`through_outages`]), and any answer but "a file" stops the operation. An
/// error the wait can't cure (a refused stat, a session that stayed down, a
/// source that's gone) is the operation's own failure, typed and on the source,
/// so Retry runs the guard again; ❌ never read as "not a folder", which let
/// `/A` copy into `/A/sub` about 65 levels deep on SMB and never settle on S3.
/// A missing source refuses too: creating the destination would bring the
/// source's path into being as a folder, and the walk would copy it into
/// itself. `Volume::is_directory` follows a link, which only widens the
/// refusal (a link to a folder that holds the destination is refused as well).
pub(super) async fn refuse_destination_inside_source(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    source: &AppPath,
    destination: &AppPath,
) -> Result<(), WriteFailure> {
    let is_directory = through_outages(state, &[volume], || async {
        volume
            .is_directory(source)
            .await
            .map_err(|e| PathedVolumeError::new(PathRole::Source, source, e))
    })
    .await
    .map_err(WriteFailure::from)?;
    if is_directory {
        return Err(WriteFailure::synthetic(WriteOperationError::DestinationInsideSource {
            source: failed_path_text(source),
            destination: failed_path_text(destination),
        }));
    }
    Ok(())
}

/// `Volume::entry_kind` of `path` (on `role`'s side), riding out a dropped
/// share like every read a transfer makes: a stat is safe to run twice, so a
/// drop under it waits for the share and asks again (`../volume_outage.rs`).
/// A same-volume move's per-item probes go through here, ❌ never bare: a
/// busy NAS dropping its session under one failed the whole item as a device
/// that left.
pub(super) async fn entry_kind_through_outages(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    path: &AppPath,
    role: PathRole,
) -> Result<EntryKind, PathedVolumeError> {
    through_outages(state, &[volume], || async {
        volume
            .entry_kind(path)
            .await
            .map_err(|e| PathedVolumeError::new(role, path, e))
    })
    .await
}

/// The start gate: a volume this transfer needs is gone already, so the
/// transfer waits for it to come back before its first step, which would
/// otherwise fail on it at once.
///
/// Who meets it: a Retry while the NAS is still down (a click that would
/// otherwise fail in a second, with nothing dialing the share), and a job
/// admitted while another waits out the same outage was cancelled. A job queued
/// behind one that already GAVE UP on this outage looks once and carries on
/// (`../volume_outage.rs` § the lane's outage record), so the queue fails
/// promptly behind a NAS that's really gone.
///
/// Only a cancel stops the transfer here. Whatever else the wait ends in, the
/// transfer carries on, and a volume still gone fails its first step exactly as
/// it did before the gate existed.
pub(super) async fn wait_for_gone_volumes(
    events: &dyn OperationEventSink,
    operation_id: &str,
    operation_type: WriteOperationType,
    state: &Arc<WriteOperationState>,
    volumes: &[&Arc<dyn Volume>],
) -> Result<(), WriteFailure> {
    let announce = OutageAnnounce {
        sink: events,
        operation_id,
        operation_type,
    };
    match wait_while_out(state, volumes, Some(&announce)).await {
        OutageEnd::Cancelled => Err(cancelled_failure(events, operation_id, operation_type)),
        OutageEnd::Back | OutageEnd::GaveUp { .. } | OutageEnd::NotWaitable => Ok(()),
    }
}

/// Emits `write-cancelled` and returns a `WriteFailure::Cancelled`. Used when
/// cancellation is observed before the per-source loop runs (so no driver-side
/// `PostLoopIntent::Cancelled` will fire for it). The outer wrappers of every
/// volume op rely on `write-cancelled` being emitted exactly once for the FE
/// to close the dialog cleanly; without this emit, the FE would only see a
/// silent failure followed by `write-settled`.
fn cancelled_failure(
    events: &dyn OperationEventSink,
    operation_id: &str,
    operation_type: WriteOperationType,
) -> WriteFailure {
    events.emit_cancelled(WriteCancelledEvent {
        operation_id: operation_id.to_string(),
        operation_type,
        files_processed: 0,
        rollback: CancelRollback::none(),
    });
    WriteFailure::synthetic(WriteOperationError::Cancelled {
        message: "Operation cancelled by user".into(),
    })
}
