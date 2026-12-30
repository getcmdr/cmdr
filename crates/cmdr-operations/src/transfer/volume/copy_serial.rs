//! The serial driver behind a volume-to-volume copy.
//!
//! One source at a time, taken when the batch is too small to be worth spawning
//! tasks (fewer than three sources) or when a backend reports
//! `max_concurrent_ops() == 1` (MTP always does). The window-driven counterpart
//! is `volume/copy_concurrent.rs`.
//!
//! The per-iteration scaffolding — cancellation check, pre-skip, conflict
//! detect/resolve, skip accounting, the paired progress emit — belongs to the
//! shared `drive_transfer_serial_async`, which the cross-volume move and the
//! local-FS copy also use. What lives here is only what a COPY does per source:
//! dispatch the conflict resolver, and stream the item via `copy_single_path`.
//!
//! Every closure below is bounded `for<'a> FnMut(…) -> Pin<Box<dyn Future + Send + 'a>>`,
//! so its future must be valid for ANY input lifetime including `'static`. That
//! is why nothing here borrows a caller reference: each closure clones an `Arc`
//! or an owned value into its environment instead.

use super::super::super::endings::NotLanded;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_operation_log::types::OperationId;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::super::super::event_sinks::OperationEventSink;
use super::super::super::journal;
use super::super::super::ledger::WrittenFile;
use super::super::super::state::WriteOperationState;
use super::super::super::types::{VolumeCopyConfig, WriteOperationPhase, WriteOperationType};
use super::super::transfer_driver::{
    DriverConfig, LeafProgressLedger, PostLoopIntent, PreSkips, SourceVerdict, TransferContext, TransferFut,
    TransferOutcome, drive_transfer_serial_async, emit_source_outcome,
};
use super::super::transfer_probe::{DriverPhase, OperationProbe, TaskRole, TaskRow};
use super::copy::CopyCells;
use super::failed_item::{Ends, Failed};
use super::free_folder_name::next_free_folder_name;
use super::links_last::{HeldSource, LinkPass, set_selected_links_aside};
use super::preflight::SourceFileFacts;
use super::preflight::SourceHint;
use super::refused_item::{NAME_REFUSED, RefusalSubject, name_refused_at, no_content_reason, skip_if_refused};
use super::strategy::copy_single_path;
use super::transfer_error::{PathRole, WriteFailure, failed_path_text, map_volume_error};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{Volume, VolumeId};

/// Everything the serial driver needs from its caller. The `Arc` fields are
/// clones of `copy_volumes_with_progress`'s own ledgers, so the caller keeps
/// reading them after the driver returns.
pub(super) struct SerialCopy<'a> {
    pub(super) events: Arc<dyn OperationEventSink>,
    pub(super) operation_id: &'a OperationId,
    pub(super) state: &'a Arc<WriteOperationState>,
    pub(super) source_volume: Arc<dyn Volume>,
    pub(super) source_paths: &'a [AppPathBuf],
    pub(super) dest_volume: Arc<dyn Volume>,
    pub(super) dest_path: &'a AppPath,
    pub(super) config: &'a VolumeCopyConfig,
    /// The operation's file-copy window. One source at a time up here, but a
    /// DIRECTORY source's subtree streams up to `transfer_concurrency` files at
    /// once through it — which is what makes `network.smbConcurrency` matter for
    /// the single-folder copy that lands on this driver.
    pub(super) file_window: super::merge_ctx::FileWindow,
    pub(super) total_files: usize,
    pub(super) total_bytes: u64,
    /// Files whose length shows only at their end, per source (`VolumePreflight`).
    pub(super) unknown_length_files: Vec<(AppPathBuf, usize)>,
    /// The sources the driver passes by up front, in one progress event rather than one by one.
    pub(super) pre_skips: &'a PreSkips,
    /// Taken by value: the driver hands it to its closures as an `Arc` and the
    /// caller never reads it again.
    pub(super) source_hints: HashMap<AppPathBuf, SourceHint>,
    pub(super) progress_interval: Duration,
    /// Real (source, dest) volume ids for the operation-log journal. `None` for
    /// the both-local shortcut and in tests that install no journal.
    pub(super) journal_volumes: &'a Option<(VolumeId, VolumeId)>,
    pub(super) op_probe: &'a Option<Arc<OperationProbe>>,
    pub(super) cells: CopyCells,
}

/// What the driver leaves for the caller's post-loop bookkeeping.
pub(super) struct SerialOutcome {
    /// The files bar's counter, a skipped folder's files and all.
    pub(super) files_done: usize,
    pub(super) bytes_done: u64,
    /// The failure, if any. The caller's post-loop owns rollback and cleanup.
    pub(super) copy_error: Option<WriteFailure>,
    /// Whether every source was gone through, so a Stop that came after has nothing to stop.
    pub(super) went_through_all: bool,
}

/// Runs every source through the shared serial driver, one at a time.
pub(super) async fn drive_transfer_serial(ctx: SerialCopy<'_>) -> SerialOutcome {
    let SerialCopy {
        events,
        operation_id,
        state,
        source_volume,
        source_paths,
        dest_volume,
        dest_path,
        config,
        file_window,
        total_files,
        total_bytes,
        unknown_length_files,
        pre_skips,
        mut source_hints,
        progress_interval,
        journal_volumes,
        op_probe,
        cells:
            CopyCells {
                apply_to_all_cell,
                copied_paths,
                created_dirs,
                unfinished_dirs,
                displaced,
                links,
            },
    } = ctx;

    let mut copy_error: Option<WriteFailure> = None;

    // Operation-wide leaf-file counter for the File progress bar, and what the
    // completion reports: the driver's `files_done` counts top-level sources,
    // but the bar's denominator is the preflight LEAF count, so
    // `LeafProgress::complete` bumps this once per inner file and a top-level
    // skip by the files the scan counted for it (`DriverConfig::skip_ledger`).
    let leaf_files_done = Arc::new(AtomicUsize::new(pre_skips.totals().0));
    // ONE ledger for the whole copy, so the leaves a folder streams at once
    // each hold their own share of the in-flight byte total. The driver keeps
    // its own running `bytes_done` across sources (it counts the skipped ones
    // the leaves never see), so each iteration reseeds the settled half below.
    let leaf_ledger = LeafProgressLedger::new(
        Arc::clone(&events),
        Arc::clone(state),
        operation_id.clone(),
        WriteOperationType::Copy,
        Arc::clone(&leaf_files_done),
        total_files,
        total_bytes,
        progress_interval,
    );
    leaf_ledger.expect_unknown_length_files(unknown_length_files);

    let driver_config = DriverConfig {
        operation_type: WriteOperationType::Copy,
        phase: WriteOperationPhase::Copying,
        conflict_resolution: config.conflict_resolution,
        pre_known_conflicts: config.pre_known_conflicts.clone(),
        // Streaming path: the leaf ledger owns leaf-granular milestones.
        emit_per_source_milestone: false,
        skip_ledger: Some(Arc::clone(&leaf_ledger)),
        // Skips and failures from the driver, `Done` from the closure below.
        report_source_outcomes: true,
        leaves: config.leaves.clone(),
    };
    // The driver bounds its closures as
    // `for<'a> FnMut(...) -> Pin<Box<dyn Future + Send + 'a>>` — the
    // returned future must be valid for any input lifetime `'a`,
    // including `'static`. Outer-fn `&` arg captures yield futures
    // bounded by those args' lifetimes, which the for-all bound
    // rejects. `config` and `operation_id` clone cheaply; `events` is
    // already an `Arc<dyn OperationEventSink>` on entry, so each
    // closure `Arc::clone(&events)`s into its environment.
    let config_owned: VolumeCopyConfig = config.clone();
    let operation_id_owned = operation_id.clone();
    // Per-source mutable state shared with the driver's closures via
    // interior mutability. Avoids `&mut` captures (which would force
    // `AsyncFnMut` semantics; the driver bounds the closures as plain
    // `FnMut` returning `Pin<Box<dyn Future + Send>>`).
    // Reuse the op-wide latch cell created above; the serial driver and the
    // deep merge share it so a "…all" choice propagates across both.
    let apply_to_all_cell = Arc::clone(&apply_to_all_cell);
    // A stranger's archive has its links made last (`links_last.rs`): the ones selected
    // here never reach the driver, and a folder with links in it is held below.
    let (sources_first, selected_links) = set_selected_links_aside(&source_volume, source_paths, pre_skips).await;
    let source_paths = sources_first.as_slice();
    let held_for_links: Arc<std::sync::Mutex<Vec<HeldSource>>> = Arc::default();
    let copied_paths_for_closure = Arc::clone(&copied_paths);
    let created_dirs_for_closure = Arc::clone(&created_dirs);
    let unfinished_dirs_for_closure = Arc::clone(&unfinished_dirs);
    let source_hints_arc: Arc<HashMap<AppPathBuf, SourceHint>> = Arc::new(std::mem::take(&mut source_hints));
    // Several selected FILES of one sequential archive read from one decode
    // pass (each still runs as its own source below); `None` otherwise.
    let batch = super::sequential_batch::SequentialBatch::for_sources(&source_volume, source_paths, &source_hints_arc);
    // The batched files start in the order the pass decodes them, each in a
    // batched file's slot (folders keep theirs), so none is one the pass already
    // went by. Each still reports, journals, and asks its conflict as itself, in
    // the order it runs. `volume/DETAILS.md` § "One-pass sequential extract".
    let batch_ordered: Vec<AppPathBuf>;
    let source_paths = match batch.as_deref() {
        Some(batch) => {
            batch_ordered = batch.in_stream_order(source_paths).await;
            &batch_ordered[..]
        }
        None => source_paths,
    };

    let outcome = drive_transfer_serial_async(
        &*events,
        state,
        operation_id,
        source_paths,
        dest_path,
        total_files,
        total_bytes,
        pre_skips,
        &driver_config,
        super::landing::top_level_precheck(state, &dest_volume, op_probe.clone(), super::landing::NewName::Respell),
        super::top_level_conflict::TopLevelConflicts {
            source_volume: Arc::clone(&source_volume),
            dest_volume: Arc::clone(&dest_volume),
            state: Arc::clone(state),
            events: Arc::clone(&events),
            apply_to_all: Arc::clone(&apply_to_all_cell),
            source_hints: Arc::clone(&source_hints_arc),
            config: config_owned.clone(),
            operation_id: operation_id_owned.clone(),
            op_probe: op_probe.clone(),
            displaced: Arc::clone(&displaced),
            links: Arc::clone(&links),
            log_label: "copy_volumes_with_progress",
        }
        .resolver(),
        {
            let source_volume = Arc::clone(&source_volume);
            let dest_volume = Arc::clone(&dest_volume);
            let state = Arc::clone(state);
            let events = Arc::clone(&events);
            let copied_paths = Arc::clone(&copied_paths_for_closure);
            let created_dirs = Arc::clone(&created_dirs_for_closure);
            let unfinished_dirs = Arc::clone(&unfinished_dirs_for_closure);
            let source_hints = Arc::clone(&source_hints_arc);
            let operation_id = operation_id_owned.clone();
            let config_for_merge = config_owned.clone();
            let merge_apply_to_all = Arc::clone(&apply_to_all_cell);
            let leaf_ledger = Arc::clone(&leaf_ledger);
            let journal_volumes = journal_volumes.clone();
            // The serial path registers its one in-flight source too, so a
            // frozen bar during a directory copy gets the same "waiting on
            // the destination" answer a batch copy does. The counter only
            // labels rows in a dump; sources run one at a time here.
            let op_probe_serial = op_probe.clone();
            let serial_source_index = Arc::new(AtomicUsize::new(0));
            let file_window = file_window.clone();
            let displaced = Arc::clone(&displaced);
            let links = Arc::clone(&links);
            let held_for_links = Arc::clone(&held_for_links);
            let batch = batch.clone();
            move |ctx: TransferContext<'_, AppPath>| -> TransferFut<'_> {
                let displaced = Arc::clone(&displaced);
                let links = Arc::clone(&links);
                let held_for_links = Arc::clone(&held_for_links);
                let batch = batch.clone();
                let op_probe_serial = op_probe_serial.clone();
                let file_window = file_window.clone();
                let serial_source_index = Arc::clone(&serial_source_index);
                let source_volume = Arc::clone(&source_volume);
                let dest_volume = Arc::clone(&dest_volume);
                let state = Arc::clone(&state);
                let events = Arc::clone(&events);
                let copied_paths = Arc::clone(&copied_paths);
                let created_dirs = Arc::clone(&created_dirs);
                let unfinished_dirs = Arc::clone(&unfinished_dirs);
                let source_hints = Arc::clone(&source_hints);
                let operation_id = operation_id.clone();
                let config_for_merge = config_for_merge.clone();
                let merge_apply_to_all = Arc::clone(&merge_apply_to_all);
                let leaf_ledger = Arc::clone(&leaf_ledger);
                let journal_volumes = journal_volumes.clone();
                let source_path = ctx.source_path.to_owned();
                let mut dest_item_path = ctx
                    .dest_path
                    .expect("async driver always supplies dest_path")
                    .to_owned();
                // The destination folder can't hold this source's name: nothing is
                // written, and the refusal below asks about it, per item.
                let dest_name_refused = ctx.dest_name_refused;
                // `Swap` ⇒ `dest_item_path` is the user's original, which the
                // write's landing replaces once its staged bytes are whole.
                let replaces = ctx.replaces.clone();
                // Whether this destination name holds the placeholder the
                // driver's `Rename` pick reserved, which is all the landing may
                // clear there.
                let landing = if ctx.dest_name_claimed {
                    super::strategy::LandingName::ClaimedByTheCaller
                } else {
                    super::strategy::LandingName::ExpectedFree
                };
                let dest_name_was_taken = ctx.dest_name_was_taken;
                let bytes_done_so_far = ctx.bytes_done_so_far;
                Box::pin(async move {
                    log::debug!(
                        "copy_volumes_with_progress: copying {} -> {}",
                        LogPrivate::path(&source_path),
                        LogPrivate::path(&dest_item_path)
                    );
                    // No hint means UNKNOWN, not "file": a local scan preview
                    // completes with an empty `per_path`, so this map can be
                    // empty for a real directory source. Resolve it ONCE here —
                    // `copy_single_path` needs it to pick the streaming branch,
                    // and the ledger/cleanup branches below need the same
                    // answer, or a failed directory copy sweeps the merged dest
                    // ROOT and takes the user's dest-only files with it.
                    let hint = source_hints.get(&source_path).copied();
                    let source_is_dir = match super::strategy::resolve_source_is_directory(
                        &source_volume,
                        &source_path,
                        hint.map(|h| h.is_directory),
                    )
                    .await
                    {
                        Ok(is_dir) => is_dir,
                        Err(e) => {
                            return Err(map_volume_error(&failed_path_text(&source_path), PathRole::Source, e));
                        }
                    };
                    let source_facts = SourceFileFacts::from_hint(hint);
                    let source_size = source_facts.size;

                    // Per-file intra-progress: a fresh per-source
                    // throttle mutex (the serial-path closure outlives
                    // a single iteration but the previous file's last-
                    // emit instant doesn't carry meaning across files).
                    let last_emit = Arc::new(std::sync::Mutex::new(crate::rt::now()));
                    // The driver's tally of every PRIOR source, which the leaves
                    // below add their own bytes on top of.
                    leaf_ledger.reseed_finished(bytes_done_so_far);
                    let leaf_progress = leaf_ledger.for_source(&source_path, last_emit);

                    // Per-source rollback ledger: the files this transfer
                    // streams and the dirs it newly creates inside a
                    // directory source.
                    let created = super::merge_ctx::CreatedPaths::default();

                    // This source's row in the in-flight table, and the number
                    // every row below it hangs off.
                    let source_row = TaskRow::source(serial_source_index.fetch_add(1, Ordering::Relaxed));

                    // Merge context: deep file clashes inside a merged
                    // directory honor the file policy via the resolver,
                    // sharing the op-wide apply-to-all latch with the
                    // top-level dispatch.
                    let merge_ctx = super::merge_ctx::MergeCtx {
                        events: &*events,
                        operation_id: &operation_id,
                        config: &config_for_merge,
                        state: &state,
                        apply_to_all: &merge_apply_to_all,
                        source_hints: &source_hints,
                        // A DIRECTORY source streams its subtree through the
                        // op-wide window even here, where the driver itself runs
                        // one source at a time. That is the whole point: one
                        // folder is one source, so without this the commonest
                        // copy there is stays strictly one file at a time.
                        window: file_window.clone(),
                        displaced: &displaced,
                        // Every leaf of this source's subtree numbers itself
                        // under the source's own row, below.
                        probe: op_probe_serial.as_ref().map(|probe| super::merge_ctx::MergeProbe {
                            operation: Arc::clone(probe),
                            source_row,
                        }),
                        locked: None,
                        links: Some(&links),
                        batch: batch.as_deref(),
                        root_was_there: dest_name_was_taken,
                    };

                    let staging = super::strategy::staging_for(&replaces, landing);

                    // This driver STREAMS the source itself rather than handing
                    // it to a window, so from here until the next iteration
                    // there is nothing else it could be stuck in: whatever is
                    // wrong is in the rows below, and the phase says to go read
                    // them. It stays set through the whole of `copy_single_path`
                    // — which for a directory source is the entire subtree.
                    if let Some(probe) = op_probe_serial.as_ref() {
                        probe.set_driver_phase_at(DriverPhase::TransferringSource, Some(source_row), &source_path);
                    }
                    // Held for this source's whole transfer; dropping it
                    // clears the row. Mirrors the concurrent path.
                    let task_probe = op_probe_serial.as_ref().map(|probe| {
                        probe.begin_task(
                            source_row,
                            // A directory source walks and hands its files to
                            // the window; only a FILE source copies bytes here.
                            if source_is_dir {
                                TaskRole::Walker
                            } else {
                                TaskRole::File
                            },
                            &source_path,
                            &dest_item_path,
                        )
                    });
                    let probe_handle = task_probe
                        .as_ref()
                        .map(super::super::transfer_probe::TaskProbeHandle::probe);

                    let mut names_taken = 0;
                    let copy_result = loop {
                        if state.root_must_be_new() {
                            state.transfer_tree.reporter().only_source_lands_at(&dest_item_path);
                        }
                        if dest_name_refused {
                            break Err(name_refused_at(&dest_item_path));
                        }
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
                            staging,
                        );
                        // Bind this source's probe as a task-local for the whole
                        // copy, so `stream_pipe_file` and `CheckpointStream`
                        // record their phases with no signature threading.
                        let copied = match probe_handle.clone() {
                            Some(probe) => {
                                super::super::transfer_probe::CURRENT_TASK_PROBE
                                    .scope(probe, copy_fut)
                                    .await
                            }
                            None => copy_fut.await,
                        };
                        if !created.take_root_is_taken() {
                            break copied;
                        }
                        // Somebody took the name of a folder that must be new since the
                        // driver looked, and nothing was written yet.
                        names_taken += 1;
                        match next_free_folder_name(&state, &dest_volume, &dest_item_path, names_taken).await? {
                            Some(next) => dest_item_path = next,
                            None => break copied,
                        }
                    };
                    match copy_result {
                        Ok(bytes_copied) => {
                            // Overwrote iff a top-level file→file Overwrite
                            // replaced a file (a swap or in place), OR a
                            // deep-merge child replaced a dest file.
                            let source_overwrote = replaces.overwrites() || created.any_overwrote();
                            // Links still to make: the source isn't done, so the
                            // pass at the end reports it, once they're in.
                            let waits_for_links = created.has_waiting_links();
                            // A folder that landed no file and left something
                            // out is a skip, the way the local engine reports
                            // one (`DETAILS.md` § "Per-source outcomes").
                            let landed_nothing = source_is_dir
                                && created.left_anything_out()
                                && created.files.lock_ignore_poison().is_empty();
                            if landed_nothing && !waits_for_links {
                                state.endings.source_left_out(true);
                            }
                            let verdict = if waits_for_links {
                                SourceVerdict::Done
                            } else if created.any_failed() {
                                SourceVerdict::Failed
                            } else if landed_nothing {
                                SourceVerdict::Skipped(created.skip_reason())
                            } else {
                                SourceVerdict::Done
                            };
                            // The original's own name after an overwrite.
                            let landed_path = dest_item_path.clone();
                            // A carried link joined the ledger like a walked leaf.
                            let by_leaves = source_is_dir || !created.files.lock_ignore_poison().is_empty();
                            // Whatever this source set aside is now fully replaced.
                            if !waits_for_links {
                                displaced.landed_under(&dest_item_path);
                            }
                            // For a DIRECTORY source, record the individual
                            // files and newly-created subdirs the op wrote —
                            // never the directory root — so rollback can't
                            // recursively delete a merged directory and
                            // destroy dest-only files. For a FILE source,
                            // record the landed path; never a temp.
                            if by_leaves {
                                let files = created.hand_over_landed();
                                let dirs = std::mem::take(&mut *created.dirs.lock_ignore_poison());
                                // Journal the per-leaf rows under the REAL volume
                                // ids (dir source: rebased from `landed_path`, the
                                // dest dir root). Created dirs journal post-loop.
                                if let Some((src_vol, dst_vol)) = journal_volumes.as_ref() {
                                    let landed = crate::journal_landed::LandedReadBack::read_back(
                                        state.scope(),
                                        &*dest_volume,
                                        &landed_path,
                                        true,
                                        &files,
                                    )
                                    .await;
                                    journal::record_volume_transfer_source(
                                        state.scope(),
                                        src_vol,
                                        source_volume.namer(),
                                        &source_path,
                                        dst_vol,
                                        &landed_path,
                                        true,
                                        &files,
                                        None,
                                        None,
                                        &landed,
                                        source_overwrote,
                                        &created.take_landed_from(),
                                    );
                                }
                                copied_paths.lock_ignore_poison().extend(files);
                                created_dirs.lock_ignore_poison().extend(dirs);
                            } else {
                                if let Some((src_vol, dst_vol)) = journal_volumes.as_ref() {
                                    let landed = crate::journal_landed::LandedReadBack::read_back(
                                        state.scope(),
                                        &*dest_volume,
                                        &landed_path,
                                        false,
                                        &[],
                                    )
                                    .await;
                                    journal::record_volume_transfer_source(
                                        state.scope(),
                                        src_vol,
                                        source_volume.namer(),
                                        &source_path,
                                        dst_vol,
                                        &landed_path,
                                        false,
                                        &[],
                                        Some(bytes_copied as i64),
                                        created.source_modified(),
                                        &landed,
                                        source_overwrote,
                                        &created.take_landed_from(),
                                    );
                                }
                                copied_paths
                                    .lock_ignore_poison()
                                    .push(WrittenFile::volume_at(landed_path, bytes_copied));
                            }
                            if waits_for_links {
                                held_for_links.lock_ignore_poison().push(HeldSource::folder(
                                    source_path,
                                    dest_item_path,
                                    created,
                                    leaf_progress,
                                ));
                                return Ok(TransferOutcome::Transferred { bytes: bytes_copied });
                            }
                            // A source that left nothing out is fully extracted, so
                            // the out-of-zip move op may drop it.
                            if !created.left_anything_out() {
                                events.note_source_landed_clean(&source_path);
                            }
                            // A copy leaves its source exactly where it was.
                            emit_source_outcome(&*events, &operation_id, &source_path, verdict, false);
                            Ok(TransferOutcome::Transferred { bytes: bytes_copied })
                        }
                        Err(e) => {
                            // The destination refused this source's OWN name
                            // (a deep one is its walker's to ask about), and
                            // nothing of it landed: ask, and a Skip is the
                            // driver's to count, like a conflict Skip. So is a file
                            // with no bytes and no way to land as itself.
                            if !source_is_dir
                                && created.files.lock_ignore_poison().is_empty()
                                && let Some(reason) = no_content_reason(&e)
                            {
                                return Ok(TransferOutcome::Skipped {
                                    leaves: SourceHint::leaves_of(hint),
                                    why: NotLanded::because(reason),
                                });
                            }
                            // Listed, and the rest goes on (`failed_item.rs`): the driver's to
                            // count as well.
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
                            let landed_any = !created.files.lock_ignore_poison().is_empty();
                            if ends.leaves_out_source(failed, leaves, landed_any, &e).await {
                                let dirs = std::mem::take(&mut *created.dirs.lock_ignore_poison());
                                created_dirs.lock_ignore_poison().extend(dirs);
                                return Ok(TransferOutcome::Skipped {
                                    leaves,
                                    why: NotLanded::FAILED,
                                });
                            }
                            let e = if created.files.lock_ignore_poison().is_empty() {
                                let subject = RefusalSubject {
                                    source: &source_path,
                                    dest: &dest_item_path,
                                    source_size,
                                    source_is_directory: source_is_dir,
                                };
                                match skip_if_refused(&merge_ctx, &subject, e).await {
                                    Ok(()) => {
                                        let dirs = std::mem::take(&mut *created.dirs.lock_ignore_poison());
                                        created_dirs.lock_ignore_poison().extend(dirs);
                                        return Ok(TransferOutcome::Skipped {
                                            leaves: SourceHint::leaves_of(hint),
                                            why: NAME_REFUSED,
                                        });
                                    }
                                    Err(e) => e,
                                }
                            } else {
                                e
                            };
                            // For a DIRECTORY source interrupted mid-stream
                            // (cancel/rollback/error while still copying its
                            // children), hand the per-file ledger to the
                            // post-loop bookkeeping just like the success
                            // arm — record the individual files this op
                            // streamed and the subdirs it newly created, never
                            // the dest directory ROOT: on a merge that root
                            // holds pre-existing dest-only files. The recorded
                            // files roll back per-file (RollingBack); created
                            // dirs are pruned empty-only, so a dir still
                            // holding a sentinel survives.
                            if source_is_dir {
                                let files = std::mem::take(&mut *created.files.lock_ignore_poison());
                                let unfinished = created.dirs_to_fill();
                                let dirs = std::mem::take(&mut *created.dirs.lock_ignore_poison());
                                // Journal the children this source DID finish.
                                // They're committed files at the destination that
                                // a cancel keeps, and the journal is the only
                                // record a reversal from history has. Without
                                // this they existed on disk and nowhere in the
                                // ledger. `dest_item_path` is the dest dir root
                                // for a directory source (safe-replace is
                                // file→file only), which is what the leaf sources
                                // rebase off.
                                if let Some((src_vol, dst_vol)) = journal_volumes.as_ref() {
                                    journal::record_volume_transfer_source(
                                        state.scope(),
                                        src_vol,
                                        source_volume.namer(),
                                        &source_path,
                                        dst_vol,
                                        &dest_item_path,
                                        true,
                                        &files,
                                        None,
                                        None,
                                        // A stopped source reads nothing back:
                                        // a stop never waits on the share.
                                        &crate::journal_landed::LandedReadBack::default(),
                                        created.any_overwrote(),
                                        &created.take_landed_from(),
                                    );
                                }
                                copied_paths.lock_ignore_poison().extend(files);
                                unfinished_dirs.lock_ignore_poison().extend(unfinished);
                                created_dirs.lock_ignore_poison().extend(dirs);
                            }
                            // Report the path the walker actually failed on (for a
                            // directory source, a file deep inside), on the side
                            // that refused, ❌ never the top-level `source_path`
                            // the user selected.
                            Err(WriteFailure::from(e).error)
                        }
                    }
                })
            }
        },
    )
    .await;

    // The links, now that no byte of this copy is still to come. Whether the driver got
    // through or not, a held source's skips and rows are the pass's to record.
    let went_through_the_rest = matches!(outcome.intent, PostLoopIntent::Completed);
    leaf_ledger.reseed_finished(outcome.bytes_done);
    let pass = LinkPass {
        events: &*events,
        operation_id,
        state,
        source_volume: &source_volume,
        dest_volume: &dest_volume,
        dest_root: dest_path,
        config,
        apply_to_all: &apply_to_all_cell,
        links: &links,
        journal_volumes,
        leaf_ledger: &leaf_ledger,
        displaced: &displaced,
        copied_paths: &copied_paths,
        op_probe: op_probe.as_ref(),
    };
    let mut held = std::mem::take(&mut *held_for_links.lock_ignore_poison());
    held.extend(pass.hold_selected(selected_links, &source_hints_arc));
    let links_made = pass.run(held, went_through_the_rest).await;

    // Every source is done (or the loop bailed). What runs from here is the
    // caller's cleanup, rollback, and finalize, which can be slow on its own —
    // a rollback re-verifies and deletes per file over the wire. Mirrors
    // `ConcurrentDriver::finish`.
    if let Some(probe) = op_probe.as_ref() {
        probe.set_driver_phase(DriverPhase::PostLoop, "post-loop bookkeeping");
    }

    // `apply_to_all_resolution` and `source_hints` are subsumed by the
    // driver and never read post-loop — silenced with `_ =` rather than
    // assigned back to dead locals (which `#[deny(unused_assignments)]`
    // would flag).
    // ApplyToAll is `Copy + Default`; replace with default to drop the
    // latch (this is the legacy `.take()` shape preserved for symmetry).
    let _ = std::mem::take(&mut *apply_to_all_cell.lock_ignore_poison());
    let _ = source_hints_arc;

    // The ledger's count, ❌ never `outcome.files_done` (top-level sources).
    let files_done = leaf_files_done.load(Ordering::Relaxed);
    let bytes_done = outcome.bytes_done + links_made.bytes_done;
    let went_through_all = went_through_the_rest && !links_made.left_links;
    match outcome.intent {
        PostLoopIntent::Completed | PostLoopIntent::Cancelled => {
            // Both drop into the post-loop branch below, which keys off
            // `state.intent().load()` for rollback vs cancel cleanup
            // and off `copy_error.is_none()` for the success arm.
        }
        PostLoopIntent::Failed(err) => {
            // `err` is already the typed `WriteOperationError` the FE renders from.
            copy_error = Some(WriteFailure::synthetic(err));
        }
    }
    copy_error = copy_error.or(links_made.error);

    SerialOutcome {
        files_done,
        bytes_done,
        copy_error,
        went_through_all,
    }
}
