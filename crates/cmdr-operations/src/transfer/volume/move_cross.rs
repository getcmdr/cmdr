//! Cross-volume move: the copy-then-delete engine.
//!
//! `rename(2)` can't cross a volume boundary any more than it can cross a
//! filesystem, so a move between two volumes becomes a copy whose source only
//! goes once the destination is in place. Unlike the LOCAL cross-FS move there
//! is no staging tree: this engine copies one top-level source at a time and
//! deletes each original once a destination barrier covers its copy, one
//! barrier per batch of landed sources (`held_sweeps.rs`). A stop leaves every
//! file at its destination, at its source, or (landed but not yet proven) at
//! both, ❌ never neither.
//!
//! The dispatcher that routes here, and the same-volume rename it routes to
//! instead, are `volume::r#move` and `volume::move_same`. The three mirror the
//! local engines' shape in `crates/cmdr-operations/src/transfer/move_op/`.
//!
//! Semantics, flows, and decisions: `../DETAILS.md` § "Volume copy + move".

use super::super::super::endings::{LeftOut, NotLanded};
use crate::rt::Instant;
use crate::transfer::headed_folders::sources_that_still_go_on;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_operation_log::types::OperationId;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::super::conflict::ApplyToAll;
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::locked_sources::plan_locked_on_volume;
use super::super::super::refused_destination::hold_to_the_name_rules;
use super::super::super::share_links::{WayIn, refuse_picked_links, way_into};
use super::super::super::state::WriteOperationState;
use super::super::super::transfer_tree::TreeLanding;
use super::super::super::types::{
    AppearedDuringMove, CancelRollback, OriginalsStillInPlace, VolumeCopyConfig, WriteCancelledEvent,
    WriteCompleteEvent, WriteOperationError, WriteOperationPhase, WriteOperationType,
};
use super::super::left_in_source::LeftInSource;
use super::super::transfer_driver::{
    DriverConfig, FetchFut, LeafProgressLedger, PostLoopIntent, PreSkips, SourceLeaves, SourceVerdict, TransferContext,
    TransferFut, TransferOutcome, build_pre_skip_set, drive_transfer_serial_async, emit_source_outcome,
};
use super::super::volume_outage::{OutageFailure, through_outages};
use super::displaced_destination::DisplacedLedger;
use super::failed_item::{Ends, Failed};
use super::held_sweeps::HeldSweeps;
use super::link_carry::LinkCarry;
use super::merge_ctx::CreatedPaths;
use super::move_hints::move_sources_in_order;
use super::preflight::SourceFileFacts;
use super::preflight::{SourceHint, entry_kind_through_outages, refuse_moving_a_link_around, scan_volume_sources};
use super::refused_item::{NAME_REFUSED, RefusalSubject, name_refused_at, no_content_reason, skip_if_refused};
use super::rename_carries::refuse_a_split_rename;
use super::strategy::{copy_single_path, resolve_source_is_directory};
use super::transfer_error::{PathRole, PathedVolumeError, WriteFailure, failed_path_text, map_volume_error};
use super::undated_originals::UndatedOriginals;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

/// Internal cross-volume move body. Takes a sink for event emission so unit
/// tests can drive the full pipeline with a `CollectorEventSink` instead of
/// spinning up a Tauri app. The public `move_between_volumes` wraps this in
/// the `tokio::spawn` + state-cache lifecycle.
///
/// Takes `Arc<dyn OperationEventSink>` (not `&dyn`) so closures passed to
/// `drive_transfer_serial_async` can `Arc::clone(&events)` into their
/// environment without borrowing outer-fn refs (the driver's
/// `for<'a> FnMut(...) -> Pin<Box<dyn Future + Send + 'a>>` bound rejects
/// those — see `copy_volumes_with_progress` for the full rationale).
#[allow(
    clippy::too_many_arguments,
    reason = "Volume move requires passing multiple context parameters"
)]
pub async fn move_volumes_with_progress(
    events: Arc<dyn OperationEventSink>,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    source_volume: Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    dest_volume: Arc<dyn Volume>,
    dest_path: &AppPath,
    config: &VolumeCopyConfig,
) -> Result<(), WriteFailure> {
    // A volume this move needs is already gone (a Retry while the NAS is still
    // down): wait for it before the first step fails on it
    // (`preflight::wait_for_gone_volumes`).
    state.destination.note(&dest_volume, dest_path);
    super::preflight::wait_for_gone_volumes(
        &*events,
        operation_id,
        WriteOperationType::Move,
        state,
        &[&source_volume, &dest_volume],
    )
    .await?;
    crate::journal::record_ways(state, (&*source_volume, source_paths), (&*dest_volume, dest_path)).await;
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

    // A source that is or holds a mount point (on a `LocalVolume`) would
    // have the drive's files copied off it and then deleted there: refused
    // before the destination is touched.
    super::super::super::mount_boundary::refuse_moving_a_volume_mount(&*source_volume, source_paths, state)
        .await
        .map_err(WriteFailure::synthetic)?;

    // Asked again now that the move has its lanes: off a mounted share, never through a link
    // the mount hides (`share_links.rs`).
    let source_volume = match (state.source_volume_id(), source_volume.local_path()) {
        (Some(volume_id), Some(_)) => {
            let host = state.scope().host();
            match way_into(host, volume_id, source_paths, state.accepts_hidden_links())
                .await
                .map_err(WriteFailure::synthetic)?
            {
                WayIn::Direct { volume, .. } => volume,
                WayIn::AsAsked => {
                    refuse_picked_links(state, volume_id, &*source_volume, source_paths)
                        .await
                        .map_err(WriteFailure::synthetic)?;
                    source_volume
                }
            }
        }
        _ => source_volume,
    };

    // Two volumes, so none of them can stand where another lands (`picked_items.rs`).
    state.picked.start_on_volume(&[]);
    // Two volumes can still be one place, which every clash asks about (`same_place.rs`).
    state.same_places.ask_from_here();
    // What a stopped move left in both places goes at the end, once it's compared (`both_places.rs`).
    state.both_places.finish_from_here();

    // Phase 0: Ensure the destination directory exists, creating it and any
    // missing ancestors on the dest volume (local, SMB, MTP, in-memory), so a
    // cross-volume move into a not-yet-existing folder just works on every
    // backend (parity with the local-FS `ensure_destination_dir`). Source and
    // dest are different volumes here, so of the dest-inside-source guards only
    // the one for links applies, below. A move into an already-existing dest is a no-op create.
    // The move pipeline is serial across TOP-LEVEL sources, so it builds no
    // destination name index and has no use for the `DirectoryCreation` answer
    // that gates one (see `volume/copy.rs`, Phase 0.5). Its subtree walk still
    // fans out; that width is the `FileWindow`'s, further down.
    // A destination folder that takes no writes is refused first, before its
    // folder is created and before any source is touched
    // (`copy.rs::destination_refusal`).
    if let Some(refusal) = super::copy::destination_refusal(&*dest_volume, dest_path).await {
        return Err(WriteFailure::synthetic(refusal));
    }
    // Which names the destination refuses, asked once: the folder's own is held to
    // them here, every item's before its write (`landing.rs::name_at_destination`, the walk).
    hold_to_the_name_rules(state, &dest_volume, dest_path)
        .await
        .map_err(WriteFailure::synthetic)?;
    // A drop here is waited out, as the copy's Phase 0.5 does (`copy.rs`).
    through_outages(state, &[&dest_volume], || dest_volume.create_directory_all(dest_path))
        .await
        .map_err(|e| WriteFailure::from_volume(dest_path, PathRole::Destination, e))?;
    // Two volumes can show one disk, where a picked link may lead back around the destination.
    refuse_moving_a_link_around(state, &source_volume, source_paths, &dest_volume, dest_path).await?;

    // The folders that stay because a folder has their name, asked before the scan so nothing in
    // them is listed (`folders_that_stay.rs`). The driver passes them by like any source skipped
    // up front; the loop below still asks for each one that goes.
    let staying = if Arc::ptr_eq(&source_volume, &dest_volume) {
        super::folders_that_stay::folders_that_stay(state, &source_volume, source_paths, dest_path, config).await
    } else {
        HashSet::new()
    };
    for source in source_paths.iter().filter(|source| staying.contains(*source)) {
        super::conflict::note_folder_clash_skip(state, source);
    }
    if Arc::ptr_eq(&source_volume, &dest_volume) {
        let going: Vec<AppPathBuf> = source_paths
            .iter()
            .filter(|source| !staying.contains(*source))
            .cloned()
            .collect();
        refuse_a_split_rename(state, &source_volume, &going, dest_path).await?;
    }

    // Phase 1: Preflight scan. Same helper the copy pipeline uses; we need
    // it for `total_bytes` (so the FE's Size progress bar isn't pinned at
    // zero) and for per-source `is_directory` / `size` hints (which save an
    // `is_directory` probe per source inside the copy+delete loop on MTP).
    //
    // Copy+delete per file: on partial failure, already-moved files exist at
    // dest, remaining files stay at source. No data loss, but the move is
    // partial.
    let mut preflight = scan_volume_sources(
        &source_volume,
        source_paths,
        config,
        operation_id,
        WriteOperationType::Move,
        state,
        &*events,
        &LinkCarry::default(),
        &staying,
    )
    .await?;
    state
        .transfer_tree
        .install(preflight.tree.take(), TreeLanding::under(dest_path, &config.leaves));
    let total_files = preflight.total_files;
    let total_bytes = preflight.total_bytes;
    let unknown_length_files = preflight.unknown_length_files.clone();
    let known_directory_paths = SourceHint::directories(&preflight.source_hints);
    // The driver takes sources in the order given, so this is what makes it
    // start in tree order (a batch of renames keeps its own).
    let ordered_sources = move_sources_in_order(state, source_paths, &preflight.source_hints);
    let source_paths = ordered_sources.as_slice();
    let source_hints: Arc<HashMap<AppPathBuf, SourceHint>> = Arc::new(preflight.source_hints);
    // Beside the items that were in place already, which `move_same.rs` counted.
    state.endings.plan_more(total_files, total_bytes);

    // Asked before the first byte moves: the sweep deletes each original once
    // its copy lands, and a Locked one refuses, so the person decides now
    // whether to unlock them for it (`locked_sources.rs`).
    let going: Vec<AppPathBuf> = source_paths
        .iter()
        .filter(|source| !staying.contains(*source))
        .cloned()
        .collect();
    let Some(locked) = plan_locked_on_volume(&*events, operation_id, state, &source_volume, &going).await else {
        return Err(WriteFailure::synthetic(WriteOperationError::cancelled()));
    };
    let locked = Arc::new(locked);
    let links = Arc::new(LinkCarry::for_move(state, &source_volume, &dest_volume, dest_path));

    // Bulk-skip is **file-only** (a top-level directory matching a pre-known
    // conflict means only SOME of its children collide — dropping the whole
    // subtree would lose non-conflicting files).
    let clashing = build_pre_skip_set(
        source_paths,
        config.conflict_resolution,
        &config.pre_known_conflicts,
        &known_directory_paths,
    );
    // A Locked top-level item the person said to leave goes the same way, and stays for that even
    // where its name is taken too. One deeper down stays out of its folder's walk
    // (`MergeCtx::locked`).
    let left_locked = source_paths.iter().filter(|source| locked.skips_at(source)).cloned();
    let mut pre_skips = PreSkips::default();
    SourceHint::pass_by(
        &mut pre_skips,
        left_locked,
        LeftOut::Because(SkipReason::Locked),
        &source_hints,
    );
    // So does a folder that stays because a folder has its name.
    let taken = clashing.into_iter().chain(staying);
    SourceHint::pass_by(&mut pre_skips, taken, LeftOut::AlreadyThere, &source_hints);

    // Operation-wide leaf-file counter for the File progress bar, and what the
    // completion reports. The driver's own `files_done` counts TOP-LEVEL sources
    // (one folder = 1), but the bar's denominator is the preflight LEAF count,
    // so the bar reads from this shared counter, which `LeafProgress::complete`
    // bumps once per inner file and a top-level skip by the files the scan
    // counted for it (`DriverConfig::skip_ledger`). Seeded with the bulk-skipped leaves the
    // driver credits up front.
    let leaf_files_done = Arc::new(AtomicUsize::new(pre_skips.totals().0));
    // ONE ledger for the whole move, so the leaves a folder streams at once
    // each hold their own share of the in-flight byte total. Sources run one at
    // a time here, and the driver keeps its own running `bytes_done` across
    // them (it counts the skipped ones the leaves never see), so each iteration
    // reseeds the settled half below rather than letting the ledger accumulate
    // across sources.
    let leaf_ledger = LeafProgressLedger::new(
        Arc::clone(&events),
        Arc::clone(state),
        operation_id.clone(),
        WriteOperationType::Move,
        Arc::clone(&leaf_files_done),
        total_files,
        total_bytes,
        state.progress_interval,
    );
    leaf_ledger.expect_unknown_length_files(unknown_length_files);

    let driver_config = DriverConfig {
        operation_type: WriteOperationType::Move,
        phase: WriteOperationPhase::Copying,
        conflict_resolution: config.conflict_resolution,
        pre_known_conflicts: config.pre_known_conflicts.clone(),
        // Streaming path: the leaf ledger owns leaf-granular milestones.
        emit_per_source_milestone: false,
        skip_ledger: Some(Arc::clone(&leaf_ledger)),
        // Skips and failures from the driver, both `Done`s (copied, then
        // swept) from the closure below.
        report_source_outcomes: true,
        leaves: config.leaves.clone(),
    };

    // Per-source state shared with the driver's closures via interior
    // mutability. The conflict resolver's apply-to-all latch lives in a cell so
    // the closure stays `Fn`-shaped (the driver's `for<'a> FnMut(...) ->
    // Pin<Box<dyn Future + Send + 'a>>` bound rejects `&mut` captures of
    // outer-fn locals).
    let apply_to_all_cell: Arc<std::sync::Mutex<ApplyToAll>> = Arc::new(std::sync::Mutex::new(ApplyToAll::default()));

    // Closure captures: `config` and `operation_id` clone cheaply; `events`
    // is already an `Arc<dyn OperationEventSink>` on entry, so each closure
    // `Arc::clone(&events)`s into its environment. See
    // `volume::copy::copy_volumes_with_progress` for the full rationale.
    let config_owned: VolumeCopyConfig = config.clone();
    let operation_id_owned = operation_id.clone();

    // What the source sweeps left in place, across every top-level source, for
    // the completion event (`AppearedDuringMove`).
    let left_in_source: Arc<std::sync::Mutex<LeftInSource>> = Arc::default();

    // What a cross-type Overwrite renamed aside to free a name, at any depth.
    // Settled after the loop, once the move knows how it ended
    // (`displaced_destination.rs`).
    let displaced = Arc::new(DisplacedLedger::default());

    // The landed sources waiting for the destination's barrier before their
    // originals go: one barrier per interval and one at the end, ❌ never one
    // per source (`held_sweeps.rs`). Journals under the REAL volume ids, set by
    // the `move_between_volumes` deferred (`None` in tests and the both-local
    // shortcut, where it no-ops).
    let held_sweeps = Arc::new(HeldSweeps::new(
        Arc::clone(state),
        Arc::clone(&events),
        operation_id.clone(),
        Arc::clone(&source_volume),
        Arc::clone(&dest_volume),
        Arc::clone(&locked),
        Arc::clone(&left_in_source),
        Arc::clone(&displaced),
        state.journal_volumes.clone(),
        config.warned_of_lost_streams,
    ));

    // Live in-flight table + stall watchdog, the same registration
    // `volume/copy.rs` makes for both of its paths. Without it
    // `state.rs::enrich_progress` misses the lookup, every `write-progress`
    // event goes out with `activity: None`, and a wedged move shows a frozen bar
    // with a confident ETA and no stall notice at all — silent, on the one
    // operation that has the user's ONLY copy of the data in flight. Dropping
    // the guard when this function returns deregisters the operation and stops
    // the watchdog on its next tick.
    //
    // The width it declares is the FAN-OUT's, not the source loop's: one
    // top-level source rides at a time up here, but a DIRECTORY source's subtree
    // streams this many files at once through the `FileWindow` below, and the
    // dump's `in_flight=<open>/<width>` is the one output a wedge investigation
    // reads.
    let concurrency = super::copy::transfer_concurrency(&*source_volume, &*dest_volume);
    let probe_guard = super::super::transfer_probe::register_operation(
        operation_id,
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
    let op_probe = probe_guard.probe();

    // Phase 0.6: clear `.cmdr-tmp-*` partials a crash or force-quit left in this
    // destination, exactly as the copy path does before its own loop. A folder
    // somebody only ever MOVES into is as good an occasion to reap as one they
    // copy into, and it used to get no sweep at all. Age-gated, so a temp another
    // transfer is streaming into right now is never touched. The move pipeline
    // builds no destination name index, so the listing it returns has no second
    // customer here.
    super::cleanup::reap_stale_transfer_temps(state, &dest_volume, dest_path).await;

    let mut outcome = drive_transfer_serial_async(
        &*events,
        state,
        operation_id,
        source_paths,
        dest_path,
        total_files,
        total_bytes,
        &pre_skips,
        &driver_config,
        {
            let mut precheck = super::landing::top_level_precheck(
                state,
                &dest_volume,
                Some(Arc::clone(&op_probe)),
                super::landing::NewName::Respell,
            );
            let held_sweeps = Arc::clone(&held_sweeps);
            let one_volume = Arc::ptr_eq(&source_volume, &dest_volume);
            move |dest: &AppPath| -> FetchFut<'_> {
                // A chain of renames: the source that had this name landed already, and only
                // its sweep frees the name. Swept now, ❌ never met as a clash.
                let ours_to_free = one_volume && held_sweeps.holds(dest);
                let held_sweeps = Arc::clone(&held_sweeps);
                let asked = precheck(dest);
                Box::pin(async move {
                    if ours_to_free {
                        held_sweeps.sweep_held().await?;
                    }
                    asked.await
                })
            }
        },
        super::top_level_conflict::TopLevelConflicts {
            source_volume: Arc::clone(&source_volume),
            dest_volume: Arc::clone(&dest_volume),
            state: Arc::clone(state),
            events: Arc::clone(&events),
            apply_to_all: Arc::clone(&apply_to_all_cell),
            source_hints: Arc::clone(&source_hints),
            config: config_owned.clone(),
            operation_id: operation_id_owned.clone(),
            op_probe: Some(Arc::clone(&op_probe)),
            displaced: Arc::clone(&displaced),
            links: Arc::default(),
            log_label: "move_between_volumes",
        }
        .resolver(),
        {
            let source_volume = Arc::clone(&source_volume);
            let dest_volume = Arc::clone(&dest_volume);
            let state = Arc::clone(state);
            let events = Arc::clone(&events);
            let source_hints = Arc::clone(&source_hints);
            let operation_id = operation_id_owned.clone();
            let config_for_merge = config_owned.clone();
            let merge_apply_to_all = Arc::clone(&apply_to_all_cell);
            // A cross-volume move copies one source at a time, so a folder move
            // is the same single-source shape a folder copy is: without a window
            // its whole subtree streams one file at a time. Same width as the
            // copy driver's, and the same number the in-flight table declares.
            let file_window = super::merge_ctx::FileWindow::new(concurrency);
            let last_progress_time: Arc<std::sync::Mutex<Instant>> = Arc::new(std::sync::Mutex::new(crate::rt::now()));
            let leaf_ledger = Arc::clone(&leaf_ledger);
            let held_sweeps = Arc::clone(&held_sweeps);
            // The move keeps an in-flight table like the copy driver's, so a
            // frozen bar during a folder move gets the same "waiting on the
            // destination" answer: a row for the top-level source in hand, plus
            // one per leaf the window holds (`MergeCtx.op_probe`, below). The
            // counter only labels the source rows in a dump; sources run one at
            // a time here.
            let op_probe = Arc::clone(&op_probe);
            let source_index = Arc::new(AtomicUsize::new(0));
            let displaced = Arc::clone(&displaced);
            let locked = Arc::clone(&locked);
            let links = Arc::clone(&links);
            let last_source = source_paths.last().cloned();
            move |ctx: TransferContext<'_, AppPath>| -> TransferFut<'_> {
                let displaced = Arc::clone(&displaced);
                let locked = Arc::clone(&locked);
                let links = Arc::clone(&links);
                let op_probe = Arc::clone(&op_probe);
                let source_index = Arc::clone(&source_index);
                let source_volume = Arc::clone(&source_volume);
                let dest_volume = Arc::clone(&dest_volume);
                let state = Arc::clone(&state);
                let events = Arc::clone(&events);
                let source_hints = Arc::clone(&source_hints);
                let operation_id = operation_id.clone();
                let config_for_merge = config_for_merge.clone();
                let merge_apply_to_all = Arc::clone(&merge_apply_to_all);
                let file_window = file_window.clone();
                let leaf_ledger = Arc::clone(&leaf_ledger);
                let last_progress_time = Arc::clone(&last_progress_time);
                let held_sweeps = Arc::clone(&held_sweeps);
                let source_path = ctx.source_path.to_owned();
                let is_last = last_source.as_ref() == Some(&source_path);
                let dest_item_path = ctx
                    .dest_path
                    .expect("async driver always supplies dest_path")
                    .to_owned();
                // The destination folder can't hold this source's name: nothing is
                // written, and the refusal below asks about it, per item.
                let dest_name_refused = ctx.dest_name_refused;
                // `Swap` ⇒ `dest_item_path` is the user's original, which the
                // copy's landing replaces once its staged bytes are whole. That
                // landing is inside the copy, so the source is held for its
                // sweep only after it succeeded (a move must never delete the
                // source if the destination isn't fully in place).
                let replaces = ctx.replaces.clone();
                // Whether the driver's conflict resolution PICKED this
                // destination name (a `Rename`, an Overwrite that cleared it),
                // which is what the landing needs to tell its own placeholder
                // from a file nobody answered for.
                let landing = if ctx.dest_name_claimed {
                    super::strategy::LandingName::ClaimedByTheCaller
                } else {
                    super::strategy::LandingName::ExpectedFree
                };
                let dest_name_was_taken = ctx.dest_name_was_taken;
                let bytes_done_so_far = ctx.bytes_done_so_far;
                Box::pin(async move {
                    // Use the cached scan hint for type + size. A missing hint
                    // means UNKNOWN, so it falls back to a per-source
                    // `is_directory` probe (a cached preview without per-path
                    // data, or a future backend that doesn't populate it).
                    let hint = source_hints.get(&source_path).copied();
                    let source_is_dir =
                        match resolve_source_is_directory(&source_volume, &source_path, hint.map(|h| h.is_directory))
                            .await
                        {
                            Ok(is_dir) => is_dir,
                            Err(e) => {
                                return Err(map_volume_error(&failed_path_text(&source_path), PathRole::Source, e));
                            }
                        };
                    // An agent's move inside one volume leaves a folder that meets a
                    // same-named folder where it is, as the rename-merge does
                    // (`move_same.rs`): the question it was approved on says so. Only a real
                    // folder there counts, and "it isn't there" is an answer; anything else
                    // fails the item, ❌ never a guess that merges.
                    let one_volume = Arc::ptr_eq(&source_volume, &dest_volume);
                    if source_is_dir && one_volume && !dest_name_refused && state.skips_folder_merges() {
                        match entry_kind_through_outages(&state, &dest_volume, &dest_item_path, PathRole::Destination)
                            .await
                        {
                            Ok(EntryKind::Directory) => {
                                super::conflict::note_folder_clash_skip(&state, &source_path);
                                return Ok(TransferOutcome::Skipped {
                                    leaves: SourceHint::leaves_of(hint),
                                    why: NotLanded::ALREADY_THERE,
                                });
                            }
                            Ok(_) => {}
                            Err(e) if matches!(e.volume_error(), VolumeError::NotFound(_)) => {}
                            Err(e) => return Err(e.into_write_error()),
                        }
                    }
                    let source_facts = SourceFileFacts::from_hint(hint);
                    let source_size = source_facts.size;

                    // The driver's tally of every PRIOR source, which the leaves
                    // below add their own bytes on top of.
                    leaf_ledger.reseed_finished(bytes_done_so_far);
                    let leaf_progress = leaf_ledger.for_source(&source_path, last_progress_time);
                    // The copy phase's per-file ledger. Cross-volume move's own
                    // rollback reverses renames / cleans staging separately, but
                    // the operation-log capture harvests it below for the per-leaf
                    // journal rows. It also keeps the SOURCE ledger the sweep
                    // below removes from.
                    let created = CreatedPaths::recording_sources(state.os_junk);
                    // This source's row in the in-flight table, and the number
                    // every leaf row below it hangs off. Sources run one at a
                    // time here, so the counter labels the source rows in order.
                    let source_row =
                        super::super::transfer_probe::TaskRow::source(source_index.fetch_add(1, Ordering::Relaxed));

                    // Merge context: when a source folder lands on a same-named
                    // dest folder, deep file clashes inside honor the file policy
                    // (Stop-wait, latch, conditional reduce, type mismatches) —
                    // the same granularity the top-level move already has.
                    let merge_ctx = super::merge_ctx::MergeCtx {
                        events: &*events,
                        operation_id: &operation_id,
                        config: &config_for_merge,
                        state: &state,
                        apply_to_all: &merge_apply_to_all,
                        window: file_window,
                        displaced: &displaced,
                        // ❗ Every leaf the window holds opens a row of its OWN
                        // through this, numbered under `source_row`, and that is
                        // the invariant every `TaskProbe` field is built on:
                        // `arm_stall_abort` REPLACES the row's token per attempt
                        // and `set_bytes` STORES (never adds) that attempt's
                        // count. `None` here would leave every leaf reporting
                        // into the enclosing SOURCE's row through the task-local
                        // below, so concurrent writes would clobber one row's
                        // stall-abort token and byte count and the dump would
                        // name the folder instead of the file that wedged.
                        probe: Some(super::merge_ctx::MergeProbe {
                            operation: Arc::clone(&op_probe),
                            source_row,
                        }),
                        locked: Some(&locked),
                        links: (*links).as_ref(),
                        // A move's copy phase reads each source the usual way.
                        batch: None,
                        root_was_there: dest_name_was_taken,
                    };
                    // This driver streams the source ITSELF, so from here until
                    // the next iteration nothing else could be stuck: the phase
                    // points a reader straight at the rows below. It stands
                    // through the copy AND any batch of held sweeps a due
                    // barrier runs after it, which the row's own `Finalizing`
                    // phase separates.
                    op_probe.set_driver_phase_at(
                        super::super::transfer_probe::DriverPhase::TransferringSource,
                        Some(source_row),
                        &source_path,
                    );
                    // Held for this source's whole transfer, copy phase AND any
                    // held sweeps after it; dropping it clears the row. Mirrors
                    // `volume/copy_serial.rs`.
                    let task_probe = op_probe.begin_task(
                        source_row,
                        // A directory source walks and feeds the window; only a
                        // FILE source copies bytes on this row.
                        if source_is_dir {
                            super::super::transfer_probe::TaskRole::Walker
                        } else {
                            super::super::transfer_probe::TaskRole::File
                        },
                        &source_path,
                        &dest_item_path,
                    );
                    let probe = task_probe.probe();
                    // A FILE source's stamp, taken before a byte is read. A
                    // folder's children are stamped by the walk's own listing.
                    let stamp_before = if source_is_dir || dest_name_refused {
                        None
                    } else {
                        super::source_ledger::stamp_file(&state, &source_volume, &source_path).await
                    };
                    let copied = if dest_name_refused {
                        Err(name_refused_at(&dest_item_path))
                    } else {
                        let copy_fut = copy_single_path(
                            &source_volume,
                            &source_path,
                            Some(source_is_dir),
                            source_facts,
                            &dest_volume,
                            &dest_item_path,
                            &state,
                            &created,
                            &leaf_progress,
                            Some(&merge_ctx),
                            super::strategy::staging_for(&replaces, landing),
                        );
                        // Bind this source's probe as a task-local for the whole
                        // copy phase, so `stream_pipe_file` and `CheckpointStream`
                        // record their phases with no signature threading. Without
                        // it the row stays parked at `spawned`, `wait_reason` can
                        // never answer `Source` or `Destination`, and
                        // `stream_pipe_file` can't arm a stall-abort.
                        super::super::transfer_probe::CURRENT_TASK_PROBE
                            .scope(Arc::clone(&probe), copy_fut)
                            .await
                    };
                    let ends = Ends {
                        state: &state,
                        source: &source_volume,
                        destination: &dest_volume,
                    };
                    let failed = Failed {
                        source: &source_path,
                        dest: &dest_item_path,
                        is_folder: source_is_dir,
                        files: 1,
                        is_uncounted: false,
                        replaces: replaces.overwrites(),
                    };
                    let leaves = SourceHint::leaves_of(hint);
                    let bytes = match copied {
                        Ok(b) => b,
                        // A file with no bytes and no way to land as itself: one
                        // counted skip, before the sweep, so its only copy stays.
                        Err(e) if !source_is_dir && let Some(reason) = no_content_reason(&e) => {
                            return Ok(TransferOutcome::Skipped {
                                leaves: SourceHint::leaves_of(hint),
                                why: NotLanded::because(reason),
                            });
                        }
                        // Listed, and the rest goes on (`failed_item.rs`). Returns BEFORE the
                        // sweep, like a Skip, so the source stays whole.
                        Err(e) if leaves_out_failed_source(&ends, failed, leaves, &created, &e).await => {
                            return Ok(TransferOutcome::Skipped {
                                leaves,
                                why: NotLanded::FAILED,
                            });
                        }
                        // The destination refused this source's OWN name (a
                        // deep one is its walker's to ask about) and nothing of
                        // it landed. A Skip returns BEFORE the sweep, so the
                        // source stays whole: its only copy.
                        Err(e) if created.files.lock_ignore_poison().is_empty() => {
                            let subject = RefusalSubject {
                                source: &source_path,
                                dest: &dest_item_path,
                                source_size,
                                source_is_directory: source_is_dir,
                            };
                            match skip_if_refused(&merge_ctx, &subject, e).await {
                                Ok(()) => {
                                    return Ok(TransferOutcome::Skipped {
                                        leaves: SourceHint::leaves_of(hint),
                                        why: NAME_REFUSED,
                                    });
                                }
                                Err(e) => return Err(copy_phase_failed(e, &source_path, &dest_item_path)),
                            }
                        }
                        Err(e) => return Err(copy_phase_failed(e, &source_path, &dest_item_path)),
                    };
                    // Past the last byte. Set directly on the handle rather than
                    // through the task-local, whose scope ended with the copy:
                    // a batch of source sweeps may run below, a move's most
                    // dangerous stretch, and a dump taken during it must not
                    // still claim the task is streaming.
                    probe.set_phase(super::super::transfer_probe::TaskPhase::Finalizing);
                    // Overwrote iff the top-level Overwrite replaced a file (a
                    // swap, or in place) OR a deep-merge child did. Feeds move
                    // eligibility.
                    let source_overwrote = replaces.overwrites() || created.any_overwrote();

                    // What stays when the source goes is the user's only copy
                    // of something: a child the merge skipped (the conditional
                    // policies reduce to Skip per file, so "Overwrite all
                    // smaller / older" hits this constantly), an item that
                    // appeared while the folder copied, or an original saved
                    // over after the copy read it (`source_sweep.rs`).
                    let skipped = created.skipped_source_paths();
                    // The copy landed, so the item is done with for now; the
                    // sweep speaks again, and its word is the last
                    // (`../../DETAILS.md` § "Per-source outcomes"). A folder
                    // whose every file was declined landed nothing: a skip.
                    let landed_nothing =
                        source_is_dir && !skipped.is_empty() && created.files.lock_ignore_poison().is_empty();
                    if landed_nothing {
                        state.endings.source_left_out(true);
                    } else if source_is_dir && created.left_for_a_reason() {
                        state.endings.folder_kept();
                    }
                    let verdict = if created.any_failed() {
                        SourceVerdict::Failed
                    } else if landed_nothing {
                        SourceVerdict::Skipped(created.skip_reason())
                    } else {
                        SourceVerdict::Done
                    };
                    emit_source_outcome(&*events, &operation_id, &source_path, verdict, false);
                    // Held until the destination's barrier confirms its copy:
                    // until then the original is the only copy proven on a disk
                    // (`held_sweeps.rs`). The sweep removes the LEDGER the copy
                    // kept, ❌ never what's on disk now (`source_sweep.rs`).
                    held_sweeps.hold(super::held_source::HeldSource {
                        carried: if source_is_dir {
                            super::source_ledger::CarriedSource::Folder(created.take_source_ledger())
                        } else {
                            super::source_ledger::CarriedSource::File(stamp_before)
                        },
                        source: source_path.clone(),
                        is_dir: source_is_dir,
                        skipped,
                        // The original's own name after an overwrite, a
                        // folder's destination root otherwise.
                        landed: dest_item_path.clone(),
                        verdict,
                        created_files: std::mem::take(&mut *created.files.lock_ignore_poison()),
                        created_dirs: std::mem::take(&mut *created.dirs.lock_ignore_poison()),
                        landed_from: created.take_landed_from(),
                        bytes,
                        source_modified: created.source_modified(),
                        overwrote: source_overwrote,
                        files_gone: 0,
                    });
                    // One barrier per interval, covering every source held since
                    // the last one, ❌ never one per source (#1148). The last source
                    // waits for the closing sweep, which has a stage of its own:
                    // here its originals would go under the copy's full bar.
                    if !is_last {
                        held_sweeps.sweep_if_due().await?;
                    }

                    // Per-file milestone emit (bumped `files_done = N`,
                    // bumped `bytes_done`) now lives in the driver's
                    // `Transferred` arm — fires uniformly across copy + move
                    // and pins the FE's files-axis even when the chunked
                    // emits absorbed the throttle window. See
                    // `transfer_driver.rs::drive_transfer_serial_async`.
                    Ok(TransferOutcome::Transferred { bytes })
                })
            }
        },
    )
    .await;

    // Every source is done (or the loop bailed); the held sweeps, the
    // abandoned-temp sweep, and the terminal emits below are all that is left.
    // Mirrors `ConcurrentDriver::finish` and `copy_serial.rs`.
    op_probe.set_driver_phase(
        super::super::transfer_probe::DriverPhase::PostLoop,
        "post-loop bookkeeping",
    );
    // The closing barrier and the sweeps it proves, before `displaced` below so
    // it sees what moved in full (`held_sweeps.rs`). A cancel keeps every source
    // still held, in both places. A failure elsewhere still finishes the landed
    // copies it had nothing to do with, best effort: the loop's own error stays
    // the one reported, and a barrier or sweep that refuses here keeps its
    // sources. A failure that IS a held source's (`SourceNotRemoved`) isn't
    // retried, so what it reports stays true.
    match &outcome.intent {
        PostLoopIntent::Completed => {
            if let Err(e) = held_sweeps.sweep_everything_left(source_paths).await {
                outcome.intent = PostLoopIntent::stopped_by(e);
            }
        }
        PostLoopIntent::Cancelled | PostLoopIntent::Failed(WriteOperationError::SourceNotRemoved { .. }) => {}
        PostLoopIntent::Failed(_) => {
            // The refusal itself is logged where it happened, path and all.
            if held_sweeps.sweep_the_rest().await.is_err() {
                log::warn!(
                    target: "move",
                    "move_between_volumes: {} landed sources stay in both places after the move failed",
                    held_sweeps.unswept()
                );
            }
        }
    }

    // Of what landed, the originals the sweeps kept: saved over since, or not theirs to take.
    // One that stopped keeps every one it hadn't swept too.
    if matches!(outcome.intent, PostLoopIntent::Completed) {
        let originals_kept = left_in_source.lock_ignore_poison().originals_kept();
        state.endings.originals_stayed(originals_kept);
    } else {
        state.endings.only_went(held_sweeps.gone_files());
    }

    // Remove any staged `.cmdr-tmp-*` partial whose write didn't finish. The
    // serial driver's own error path usually cleans up as it goes; this covers
    // whatever it couldn't reach. A temp whose write COMPLETED is already off the
    // list, so committed data is never in scope.
    // Whatever the destination wouldn't let go of rides out on the cancel event
    // below, so a cancel that left scratch behind never reports a clear
    // destination.
    let failure = match &outcome.intent {
        PostLoopIntent::Failed(err) => Some(err),
        PostLoopIntent::Completed | PostLoopIntent::Cancelled => None,
    };
    let staged_leftovers = super::cleanup::clean_abandoned_staged_writes(&dest_volume, state, failure).await;
    // Every ` (N)` placeholder a `Rename` reserved that no write landed on
    // (`naming.rs::take_back_unfilled_reservations`).
    super::naming::take_back_unfilled_reservations(&dest_volume, &state.claimed_names).await;

    // Every replacement is in on success, so what they replaced goes. Otherwise
    // what a finished source replaced goes too, and the rest come home (or stay
    // beside a half-moved folder under a ` (recovered)` name).
    let recovered = match outcome.intent {
        PostLoopIntent::Completed => {
            displaced.discard_replaced(&dest_volume).await;
            Vec::new()
        }
        PostLoopIntent::Cancelled | PostLoopIntent::Failed(_) => {
            displaced.settle_interrupted(&dest_volume, state).await
        }
    };

    match outcome.intent {
        PostLoopIntent::Completed => {
            // ❗ Kept before the event goes out, since the answer to it may come right away.
            let undated = held_sweeps.undated_originals();
            let undated_count = undated.as_ref().map_or(0, UndatedOriginals::file_count);
            if let Some(undated) = undated {
                if let Some(journal) = state.scope().journal() {
                    journal.note_originals_kept(undated_count);
                }
                state.scope().stores().undated_originals().keep(operation_id, undated);
            }
            // After the question above, which goes by whether an original is the only one wearing something.
            if !config.warned_of_lost_streams {
                state.metadata_losses.streams_stayed_with_their_originals();
            }
            let appeared_during_move = left_in_source.lock_ignore_poison().appeared_during_move();
            events.emit_complete(WriteCompleteEvent {
                appeared_during_move: appeared_during_move.map(|left| AppearedDuringMove {
                    undated_count: u32::try_from(undated_count).unwrap_or(u32::MAX),
                    ..left
                }),
                metadata_left_behind: state.metadata_losses.left_behind(operation_id),
                locked_kept: locked.kept(),
                out_of_reach: state.out_of_reach(source_paths.iter().map(|source| failed_path_text(source))),
                unlisted_in_archive: source_volume.unlisted_files(),
                not_transferred: state.left_behind(),
                ..state.endings.completion(operation_id, WriteOperationType::Move)
            });
            Ok(())
        }
        PostLoopIntent::Cancelled => {
            // Move has no rollback (it's copy+delete-source per file);
            // cancelling leaves whatever's already at dest alone and stops
            // further work. Emit `write-cancelled` here so the FE sees the
            // cancel for the move path too (mirrors
            // `copy_volumes_with_progress`); without it the outer wrapper
            // would only log the cancel and the dialog would never close.
            // A cross-volume move has no reversal to report, but a staged
            // partial, a renamed original, or a landed source whose original the
            // stop kept is still news.
            let mut rollback = CancelRollback::none()
                .with_staged_leftovers(staged_leftovers)
                .with_recovered(recovered);
            if let Some(still_in_place) =
                held_sweeps.still_in_place(source_paths.len(), state.endings.left_some_in_both_places())
            {
                rollback = rollback.with_originals_still_in_place(OriginalsStillInPlace::counted(
                    still_in_place,
                    state.endings.moved(),
                    state.endings.files_still_in_place(),
                ));
            }
            events.emit_cancelled(WriteCancelledEvent {
                operation_id: operation_id.to_string(),
                operation_type: WriteOperationType::Move,
                not_transferred: state.carry_on.not_transferred(),
                files_processed: state.endings.moved(),
                rollback,
            });
            Err(WriteFailure::synthetic(WriteOperationError::cancelled()))
        }
        PostLoopIntent::Failed(err) => {
            // `err` is already the typed `WriteOperationError` the FE renders
            // from. It also has to say where any entry kept aside went, and
            // the new files the stop kept.
            let err = if recovered.is_empty() {
                err
            } else {
                WriteOperationError::OriginalsKeptAside {
                    cause: Box::new(err),
                    recovered,
                }
            };
            Err(WriteFailure::synthetic(err.with_new_files_kept(&staged_leftovers)))
        }
    }
}

/// Whether the move goes on without a source whose copy failed as a whole, so it stays where it is.
/// The folders its walk made first get their rows here: only a held source's do on its sweep.
async fn leaves_out_failed_source(
    ends: &Ends<'_>,
    failed: Failed<'_>,
    leaves: SourceLeaves,
    created: &CreatedPaths,
    error: &PathedVolumeError,
) -> bool {
    let landed_any = !created.files.lock_ignore_poison().is_empty();
    if !ends.leaves_out_source(failed, leaves, landed_any, error).await {
        return false;
    }
    let made = std::mem::take(&mut *created.dirs.lock_ignore_poison());
    if let Some((_, dest_id)) = ends.state.journal_volumes.as_ref() {
        crate::journal::record_created_dirs_on(ends.state.scope(), dest_id, &made);
    }
    true
}

/// A move's copy phase that failed, logged and reported at the path the walker
/// actually failed on, which for a directory source is an item deep inside it,
/// on the side that refused: ❌ never `source_path`, the top-level item, which
/// tells the user nothing they can act on.
fn copy_phase_failed(e: PathedVolumeError, source_path: &AppPath, dest_item_path: &AppPath) -> WriteOperationError {
    log::warn!(
        target: "move",
        "move_between_volumes: copy phase failed for {} on the {:?} (under {} -> {}): {}",
        LogPrivate::path(&e.path),
        e.role,
        LogPrivate::path(source_path),
        LogPrivate::path(dest_item_path),
        LogError(&e.error)
    );
    WriteFailure::from(e).error
}

// The move suite is split by subject: cross-volume (`tests`), same-volume
// rename, cancel, failure/error-naming, progress reporting, and folder merge.
// Shared fixtures and doubles live in `test_support`, which they all reach
// through `super::test_support`.
//
// The whole cluster hangs off THIS module rather than the dispatcher next door,
// including the same-volume suite: they reach the engine's vocabulary through
// `use super::*`, and `test_support` has to stay one module so its fixtures are
// one type everywhere. `super::super` is `volume` either way, so the paths that
// cross to a sibling engine are unchanged.
/// A same-volume move whose entries rename by copy, and renames that run as
/// moves.
#[cfg(test)]
#[path = "move_by_copy_tests.rs"]
mod by_copy_tests;
#[cfg(test)]
#[path = "move_cancel_tests.rs"]
mod cancel_tests;
#[cfg(test)]
#[path = "move_failure_tests.rs"]
mod failure_tests;
/// A folder's originals on a server go side by side (#2542).
#[cfg(test)]
#[path = "move_group_tests.rs"]
mod group_tests;
/// One device barrier per batch of landed sources, and what a stop keeps
/// (#1148).
#[cfg(test)]
#[path = "move_held_sweep_tests.rs"]
mod held_sweep_tests;
/// An original saved while the others are being removed (#2531).
#[cfg(test)]
#[path = "move_last_look_tests.rs"]
mod last_look_tests;
/// A move off a local source holding Locked items (#408).
#[cfg(all(test, target_os = "macos"))]
#[path = "move_locked_tests.rs"]
mod locked_tests;
#[cfg(test)]
#[path = "move_merge_tests.rs"]
mod merge_tests;
/// Files whose real date shows only once they're opened (#2538).
#[cfg(test)]
#[path = "move_mounted_dates_tests.rs"]
mod mounted_dates_tests;
// Both drivers' in-flight tables, pinned side by side: a folder fans out the
// same way whether it is moved or copied, so the table it renders is one
// subject rather than two.
/// An agent's move whose destination share drops as a landing is checked (#2594).
#[cfg(test)]
#[path = "agent_move_outage_tests.rs"]
mod agent_move_outage_tests;
/// A copy and a move that leave OS junk files out (#314, #1305).
#[cfg(test)]
#[path = "move_os_junk_tests.rs"]
mod os_junk_tests;
/// A source share that drops during the source sweep is waited for, then swept
/// again from what it shows.
#[cfg(test)]
#[path = "move_outage_tests.rs"]
mod outage_tests;
#[cfg(test)]
#[path = "probe_row_tests.rs"]
mod probe_row_tests;
#[cfg(test)]
#[path = "move_progress_tests.rs"]
mod progress_tests;
/// A same-volume move whose share drops during its preflight listing or under a
/// rename waits for it (cmdr-reports#112, #131).
#[cfg(test)]
#[path = "move_same_outage_tests.rs"]
mod same_outage_tests;
/// What a same-volume Overwrite leaves behind when its replacing rename refuses.
#[cfg(test)]
#[path = "move_same_overwrite_tests.rs"]
mod same_overwrite_tests;
#[cfg(test)]
#[path = "move_same_tests.rs"]
mod same_tests;
/// What the source sweep does with an original saved over, or an item that
/// appeared, while its folder copied.
#[cfg(test)]
#[path = "move_source_drift_tests.rs"]
mod source_drift_tests;
/// A Cancel or a Pause while the source sweep is inside a folder, and the undo of a move it
/// stopped there.
#[cfg(test)]
#[path = "move_sweep_stop_tests.rs"]
mod sweep_stop_tests;
#[cfg(test)]
#[path = "move_test_support.rs"]
mod test_support;
#[cfg(test)]
#[path = "move_tests.rs"]
mod tests;
/// A move onto its own source, reached through another volume.
#[cfg(test)]
#[path = "move_two_routes_tests.rs"]
mod two_routes_tests;
/// A local drive on either side that leaves before or during the source sweep.
#[cfg(test)]
#[path = "move_vanished_tests.rs"]
mod vanished_tests;

#[cfg(test)]
#[path = "named_move_tests.rs"]
mod named_move_tests;
