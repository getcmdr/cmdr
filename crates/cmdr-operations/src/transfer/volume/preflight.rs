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
//! call, and `build_pre_skip_set` can exclude top-level directories from the
//! file-only bulk-skip (`SourceHint::directories`).

use super::super::super::endings::LeftOut;
use crate::rt::Instant;
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_operation_log::types::OperationId;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::Mutex;

use super::super::super::event_sinks::OperationEventSink;
use super::super::super::out_of_reach::or_picked_out_of_reach;
use super::super::super::scan_cache::LeftOutByFilter;
use super::super::super::state::WriteOperationState;
use super::super::super::transfer_tree::{TreeModel, TreeOrder, TreeRecorder, from_per_path, sort_sources};
use super::super::super::types::{
    CancelRollback, VolumeCopyConfig, WriteCancelledEvent, WriteOperationError, WriteOperationPhase,
    WriteOperationType, WriteProgressEvent,
};
use super::super::transfer_driver::{PreSkips, SourceLeaves};
use super::super::volume_outage::{OutageAnnounce, OutageEnd, through_outages, wait_while_out};
use super::folder_metadata::SourceFolderDates;
use super::link_carry::LinkCarry;
use super::replaced_by_link::share_one_namespace;
use super::scan_wait::ScanWait;
use super::transfer_error::{
    PathRole, PathedVolumeError, WriteFailure, failed_path_text, map_failure_after_wait, map_volume_error,
};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{
    EntryKind, ListingProgress, ScanBoundary, ScanLeavesOut, ScanRecorder, ScanStop, ScanStopSignal, UnreadableFolders,
    Volume, VolumeError,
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

    /// The top-level paths `hints` calls directories. Used by
    /// `transfer_driver::build_pre_skip_set` so directories matching a
    /// pre-known conflict name aren't bulk-skipped (a top-level dir match
    /// means only some children collide; dropping the subtree would lose
    /// non-conflicting files).
    pub(super) fn directories(hints: &HashMap<AppPathBuf, Self>) -> HashSet<AppPathBuf> {
        hints
            .iter()
            .filter(|&(_path, hint)| hint.is_directory)
            .map(|(path, _hint)| path.clone())
            .collect()
    }

    /// Passes all of `sources` by up front, for `why`, each with what its hint says it holds.
    pub(super) fn pass_by(
        skips: &mut PreSkips,
        sources: impl IntoIterator<Item = AppPathBuf>,
        why: LeftOut,
        hints: &HashMap<AppPathBuf, Self>,
    ) {
        for source in sources {
            let leaves = Self::leaves_of(hints.get(&source).copied());
            skips.add(source, why, leaves);
        }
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
    /// The source's modification and creation dates, as listed. A copied FOLDER gets
    /// them once its contents land (`folder_metadata.rs`). A FILE's travel on its read
    /// stream instead; the journal falls back to this one when no stream told it
    /// (`PipedFile::or_listed_at`).
    pub listed_dates: SourceFolderDates,
}

impl SourceFileFacts {
    /// What a walker that already listed the source directory knows: every
    /// field, for free, off the entry in hand.
    pub(super) fn from_entry(entry: &cmdr_fs::entry::FileEntry) -> Self {
        Self {
            size: entry.size,
            listed_dates: SourceFolderDates::of_entry(entry),
        }
    }

    /// What a top-level dispatch knows off its [`SourceHint`]: the size for a
    /// FILE source, and the dates.
    pub(super) fn from_hint(hint: Option<SourceHint>) -> Self {
        Self {
            size: hint.and_then(|h| h.size),
            listed_dates: SourceFolderDates {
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
    /// What "Only some files" left out (#707), in none of the totals. ❗ The caller goes on without
    /// its `selected` ones.
    pub left_out_by_filter: LeftOutByFilter<AppPathBuf>,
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
    operation_id: &OperationId,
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
            operation_id,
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
        return Err(cancelled_failure(events, operation_id, operation_type, state));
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
        .and_then(|preview_id| previews.take_cached_transfer_scan_at(preview_id, source_paths, state.leaves_out()))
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
        let left_out_by_filter = std::mem::take(&mut cached.left_out_by_filter);
        // The cache keys each source typed, as the tree and the hints take it.
        let per_path: Vec<(AppPathBuf, cmdr_fs::volume::CopyScanResult)> = std::mem::take(&mut cached.per_path);
        // A transfer's preview built the tree; anything else said only what
        // each source is, which makes a tree of opaque folders the drivers
        // fill in as they list.
        let tree = cached
            .tree
            .take()
            .or_else(|| from_per_path(&left_out_by_filter.left_of(source_paths), &per_path, &TreeOrder::active(state.scope().host())));
        let mut source_hints = HashMap::with_capacity(per_path.len());
        for (path, scan) in per_path {
            source_hints.insert(
                path,
                SourceHint {
                    is_directory: scan.top_level_is_directory,
                    size: (!scan.top_level_is_directory).then_some(scan.total_bytes),
                leaves: SourceLeaves::scanned(scan.top_level_is_directory, scan.file_count, scan.total_bytes),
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
            left_out_by_filter,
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
                operation_id,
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
    let leaves_out = ScanLeavesOut::from(state.leaves_out());
    let without_filtered_links = |sources: &[AppPathBuf]| -> Vec<AppPathBuf> {
        let left_out = links.filtered_out();
        sources
            .iter()
            .filter(|path| !left_out.contains(*path))
            .cloned()
            .collect()
    };
    // Every entry the scan counts also lands in the transfer's tree.
    let recorder = Arc::new(TreeRecorder::new(
        &without_filtered_links(source_paths),
        TreeOrder::active(state.scope().host()),
    ));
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
        .leaving_out(leaves_out.clone());
    // The walk of the transfer itself meets such a folder again, and is who lists it (`merge.rs`).
    let unreadable = Arc::new(UnreadableFolders::default());
    let boundary = match state.carry_on.is_on() {
        true => boundary.going_on_past(Arc::clone(&unreadable)),
        false => boundary,
    };
    // A carried link is one leaf with no bytes: nothing to walk, and walking what
    // it points at would count (and reserve room for) a tree this copy never writes.
    let to_walk: Vec<AppPathBuf> = source_paths
        .iter()
        .filter(|path| !links.is_selected(path) && !links.filtered_out().contains(*path) && !staying.contains(*path))
        .cloned()
        .collect();
    let scanned = volume.scan_for_copy_batch_with_boundary(&to_walk, &boundary).await;
    let batch = match scanned {
        Ok(mut batch) => {
            leaves_out.take_out_selected(&mut batch);
            batch
        }
        Err(e) => {
            // ❗ A stopped scan takes the operation's own cancel exit, so the
            // frontend gets the one `write-cancelled` it closes its dialog on.
            // Reported as a failure instead, it would reach the user as an error
            // about a share that was fine, over their own click.
            if matches!(e, VolumeError::Cancelled(_)) {
                return Err(cancelled_failure(events, operation_id, operation_type, state));
            }
            // A wait that ended without the share: the connection is the
            // cause, the folder it was listing the context.
            if let Some((path, lost)) = outages.lost_connection() {
                let error = map_failure_after_wait(&path, PathRole::Source, e, Some(lost));
                return Err(WriteFailure::synthetic(error));
            }
            let mut failure = match source_paths.first() {
                Some(path) => WriteFailure::from_volume(path, PathRole::Source, e),
                None => WriteFailure::synthetic(map_volume_error("", PathRole::Source, e)),
            };
            failure.error = or_picked_out_of_reach(state, volume.as_ref(), &to_walk, failure.error).await;
            return Err(failure);
        }
    };

    let mut left_out_by_filter = LeftOutByFilter {
        files: leaves_out.left_out_by_filter(),
        selected: leaves_out.selected_left_out(),
    };
    recorder.leaving_out(&left_out_by_filter.selected);
    left_out_by_filter.files += links.filtered_out().len();
    left_out_by_filter.selected.extend(links.filtered_out().iter().cloned());

    for folder in unreadable.met() {
        state.carry_on.note_uncounted(failed_path_text(&folder));
    }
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
            operation_id,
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
                leaves: SourceLeaves::scanned(scan.top_level_is_directory, scan.file_count, scan.total_bytes),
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
                leaves: SourceLeaves::scanned(true, 0, 0),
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
        left_out_by_filter,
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

/// Whether a top-level source merges as a directory: its hint, or with none,
/// the volume's own [`EntryKind`] answer. A link to a folder is a LEAF here
/// either way ([`TopLevelMoveHints`](super::move_hints::TopLevelMoveHints) holds the why), so the fallback is ❌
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

/// The dest-inside-source guard for the picked `links` a transfer FOLLOWS, whose own paths say
/// nothing about it: one that leads to the destination, or to a folder around it, is refused as
/// that folder would be. The walk would find its own copies in there and copy them again, one
/// level deeper each time, until a name is too long or the disk is full. ❌ `link_cycle.rs` can't
/// tell: it knows the folders the walk came through, and the copies are new ones.
///
/// Asks nothing unless a path on one volume means something on the other, and passes a link the
/// volume won't say the end of.
pub(super) async fn refuse_destination_behind_a_link(
    source_volume: &Arc<dyn Volume>,
    links: &[AppPathBuf],
    dest_volume: &Arc<dyn Volume>,
    destination: &AppPath,
) -> Result<(), WriteFailure> {
    if links.is_empty() || !share_one_namespace(source_volume, dest_volume) {
        return Ok(());
    }
    let Some(lands_in) = dest_volume.resolved_path(destination).await.known() else {
        return Ok(());
    };
    for link in links {
        if let Some(leads_to) = source_volume.resolved_path(link).await.known()
            && lands_in.starts_with(&leads_to)
        {
            return Err(WriteFailure::synthetic(WriteOperationError::DestinationInsideSource {
                source: failed_path_text(link),
                destination: failed_path_text(destination),
            }));
        }
    }
    Ok(())
}

/// [`refuse_destination_behind_a_link`] for a move, which follows every picked link.
pub(super) async fn refuse_moving_a_link_around(
    state: &Arc<WriteOperationState>,
    source_volume: &Arc<dyn Volume>,
    sources: &[AppPathBuf],
    dest_volume: &Arc<dyn Volume>,
    destination: &AppPath,
) -> Result<(), WriteFailure> {
    if !share_one_namespace(source_volume, dest_volume) {
        return Ok(());
    }
    let mut links = Vec::new();
    for source in sources {
        // A cancel ends the asking; the scan that follows ends the move for it.
        if state.stop_or_park_async().await {
            break;
        }
        if matches!(source_volume.read_link_target(source).await, Ok(Some(_))) {
            links.push(source.clone());
        }
    }
    refuse_destination_behind_a_link(source_volume, &links, dest_volume, destination).await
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
pub(crate) async fn wait_for_gone_volumes(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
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
        OutageEnd::Cancelled => Err(cancelled_failure(events, operation_id, operation_type, state)),
        OutageEnd::Back | OutageEnd::GaveUp { .. } | OutageEnd::NotWaitable => Ok(()),
    }
}

/// Emits `write-cancelled` and returns a `WriteFailure::Cancelled`. Used when
/// cancellation is observed before the per-source loop runs (so no driver-side
/// `PostLoopIntent::Cancelled` will fire for it). The outer wrappers of every
/// volume op rely on `write-cancelled` being emitted exactly once for the FE
/// to close the dialog cleanly; without this emit, the FE would only see a
/// silent failure followed by `write-settled`.
pub(super) fn cancelled_failure(
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    operation_type: WriteOperationType,
    state: &WriteOperationState,
) -> WriteFailure {
    events.emit_cancelled(WriteCancelledEvent {
        operation_id: operation_id.to_string(),
        operation_type,
        not_transferred: state.carry_on.not_transferred(),
        files_processed: 0,
        rollback: CancelRollback::none(),
    });
    WriteFailure::synthetic(WriteOperationError::Cancelled {
        message: "Operation cancelled by user".into(),
    })
}
