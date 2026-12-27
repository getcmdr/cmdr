//! Same-volume move: the native-`rename` path (a single Arc on both sides).
//!
//! A same-volume move transfers zero bytes — each top-level item is renamed
//! into the destination (MTP MoveObject is one USB command), directory clashes
//! rename-merge child by child. The cross-volume path and the move dispatcher
//! live in `volume::r#move`; this module holds the rename body, its background
//! task wrapper, and the per-item operation-log journaling.
//!
//! ❗ On a volume where an entry's rename isn't one call (`Volume::rename_work`:
//! an object store's folder or big file), the whole move runs through the
//! copy-then-delete engine instead (`moves_by_copy`, `DETAILS.md` § "A
//! same-volume move whose renames copy").

use super::super::super::endings::{ItemEnding, LeftOut, NotLanded, Stayed};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_operation_log::types::OperationId;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use super::super::super::conflict::ApplyToAll;
use super::super::super::ending_said::EndingSaid;
use super::super::super::event_sinks::OperationEventSink;
use super::super::super::journal;
use super::super::super::manager;
use super::super::super::refused_destination::refuse_unholdable_destination_on;
use super::super::super::state::WriteOperationState;
use super::super::super::transfer_sides::rename_stop_event;
use super::super::super::transfer_tree::{TreeLanding, TreeOrder, from_sources};
use super::super::super::types::{
    CancelRollback, SourceItemOutcome, VolumeCopyConfig, WriteCancelledEvent, WriteOperationError, WriteOperationPhase,
    WriteOperationStartResult, WriteOperationType, WriteSourceItemDoneEvent,
};
use super::super::transfer_driver::{
    ConflictDecision, ConflictDecisionInput, DriverConfig, PostLoopIntent, PreSkips, ResolveFut, SourceLeaves,
    SourceVerdict, TransferContext, TransferFut, TransferOutcome, build_pre_skip_set, drive_transfer_serial_async,
    emit_source_outcome,
};
use super::super::volume_outage::{OutageFailure, through_outages};
use super::conflict::{ClashOutcome, resolve_volume_conflict};
use super::cut_off_rename::{moved_source_is_a_folder, name_an_item_already_moved, rename_riding_out_drops};
use super::displaced_destination::{DisplacedDestination, displace_destination};
use super::item_identity::is_already_at;
use super::listed_name::{TopLevel, top_level};
use super::move_hints::{move_sources_in_order, top_level_move_hints};
use super::preflight::{SourceHint, entry_kind_through_outages};
use super::rename_carries::refuse_what_a_rename_carries;
use super::rename_merge::{RenameMergeCtx, rename_merge_directory};
use super::strategy::Replaces;
use super::transfer_error::{PathRole, PathedVolumeError, WriteFailure};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{EntryKind, RenameWork, Volume, VolumeError, VolumeId};
use cmdr_operation_log::types::{NotRollbackableReason, OpKind};

/// One item's rename landed: its row is done, and its verdict says whether the
/// source is gone. The caller answers that: a plain rename that returned `Ok`
/// took the item, and a rename-merge asks the volume, because it leaves the
/// source folder standing around any child it skipped (❌ never a probe per
/// plain rename: on an object store it's a billed request).
fn landed_whole(
    state: &WriteOperationState,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    source: &AppPath,
    source_removed: bool,
) {
    landed_with(state, events, operation_id, source, source_removed, 1);
}

/// [`landed_whole`] for one that counts as `items`.
fn landed_with(
    state: &WriteOperationState,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    source: &AppPath,
    source_removed: bool,
    items: usize,
) {
    let tree = state.transfer_tree.reporter();
    tree.complete_whole(tree.source(source));
    landed(state, items);
    emit_source_outcome(events, operation_id, source, SourceVerdict::Done, source_removed);
}

/// Records `items` picked items as where they were asked to go. A rename moves no bytes.
fn landed(state: &WriteOperationState, items: usize) {
    let stayed = Stayed::Nothing;
    state.settle(ItemEnding::Landed { bytes: 0, stayed }, items);
}

impl crate::Operations {
    /// Moves files within the same volume using native `Volume::rename`.
    ///
    /// For MTP, this uses MTP MoveObject: a single USB command per file.
    /// Runs as a background task with operation registration, progress events, and cancellation.
    #[allow(
        clippy::too_many_arguments,
        reason = "both volumes travel with their ids, and the source binding is a separate input from the config on purpose (a bound op and a user-started one must share one config); a bag struct would shuffle the same fields"
    )]
    pub(super) async fn move_within_same_volume(
        &self,
        events: Arc<dyn OperationEventSink>,
        volume_id: VolumeId,
        volume: Arc<dyn Volume>,
        source_paths: Vec<AppPathBuf>,
        dest_path: AppPathBuf,
        items: crate::types::OperationItems,
        config: VolumeCopyConfig,
        target_names: super::super::super::target_names::TargetNames,
        initiator: cmdr_operation_log::types::Initiator,
        expected_sources: Option<crate::source_binding::ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        let operation_id = cmdr_operation_log::new_operation_id();

        log::info!(
            "move_within_same_volume: operation_id={}, volume={}, {} sources, dest={}",
            operation_id,
            LogPrivate::volume(volume.name()),
            source_paths.len(),
            LogPrivate::dir_path(&dest_path)
        );

        let progress_interval_ms = config.progress_interval_ms;

        // A same-volume move journals under the one volume id as both source and dest;
        // the per-item record point in `_with_progress` reads it off the state.
        let state = Arc::new(
            self.new_operation_state(Duration::from_millis(progress_interval_ms))
                .with_journal_volumes(volume_id.clone(), volume_id.clone())
                .with_target_names(target_names)
                .with_conflict_policy(config.conflict_resolution)
                .answering(config.answers.clone())
                .leaving_out_protected(),
        );
        state.note_hidden_links_accepted(config.accept_hidden_links);
        let journal_volume_id = volume_id.clone();

        // Same-volume move: a single lane (the volume's own).
        let lane = volume.lane_key();
        let settled_volume_id = volume_id.clone();
        let summary = manager::OperationSummaryText {
            source: Some(volume.name().to_string()),
            destination: Some(volume.name().to_string()),
            items: Some(items),
        };
        let descriptor = manager::OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: WriteOperationType::Move,
            lanes: vec![lane],
            volume_ids: vec![volume_id],
            summary,
            // A same-volume move is a server-side rename-merge with no rollback:
            // it stops without reversing and reports `rolled_back: false`. Also
            // true where the volume's renames copy (`moves_by_copy`), decided only
            // once the task runs, so this verdict can't wait for it.
            rollback_support: crate::types::RollbackSupport::SameVolumeMove,
            preview_id: config.preview_id.clone(),
            reverses: None,
        };

        let events_for_op = Arc::clone(&events);
        let op_id_outer = operation_id.clone();
        let state_for_op = Arc::clone(&state);
        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(async move {
                let (events, ending) = EndingSaid::over(events_for_op);
                let op_id = op_id_outer;
                let state = state_for_op;
                let task_guard = manager::ManagedTaskGuard::new(ops.manager(), op_id.clone());
                let _settled_guard = crate::state::WriteSettledGuard::new(
                    Arc::clone(&events),
                    op_id.clone(),
                    WriteOperationType::Move,
                    Some(settled_volume_id),
                )
                .reporting_skips(&state.skips);

                // Wait out the confirming dialog's scan before journaling or
                // touching either device; see `cmdr_operations::start_write_operation`.
                if crate::scan_bridge::await_claimed_preview(&ops, &*events, &op_id, WriteOperationType::Move, &state)
                    .await
                    .stopped()
                {
                    task_guard.disarm();
                    ops.manager().on_settled(&op_id);
                    return;
                }

                // Journal the same-volume move under the REAL volume id. The top-level
                // rename rows + search leaves land inside `_with_progress`.
                journal::open_volume_op(
                    state.scope(),
                    &op_id,
                    OpKind::Move,
                    initiator,
                    &journal_volume_id,
                    Some(&journal_volume_id),
                    source_paths.len() as u64,
                );

                // Hold the operation to what its caller was promised, at the latest
                // moment there is: an approved operation can sit queued behind a long
                // transfer, so the check belongs after admission, not at approval.
                // `../../source_binding.rs`.
                let bound = crate::source_binding::retain_bound_sources_on(
                    volume.as_ref(),
                    &*events,
                    &op_id,
                    WriteOperationType::Move,
                    &state,
                    expected_sources.as_ref(),
                    source_paths,
                )
                .await;

                // The check that ended the operation already sent its terminal event; how it
                // ended (nothing left to do, or cancelled) is the journal's to say below.
                let result: Result<(), WriteOperationError> = match bound {
                    Err(ended) => ended.outcome(),
                    Ok(source_paths) => {
                        // A picked link its mount gives away: a rename there takes what it leads to.
                        let links = crate::share_links::refuse_picked_links(
                            &state,
                            &journal_volume_id,
                            &*volume,
                            &source_paths,
                        );
                        match links.await {
                            Err(refusal) => Err(refusal),
                            Ok(()) => {
                                move_within_same_volume_with_progress(
                                    Arc::clone(&events),
                                    &op_id,
                                    &state,
                                    volume,
                                    &source_paths,
                                    &dest_path,
                                    &config,
                                )
                                .await
                            }
                        }
                    }
                };

                let failed = result.as_ref().err();
                journal::finalize_transfer(state.scope(), OpKind::Move, failed, &state.endings);

                match result {
                    Ok(()) => {}
                    Err(ref e) if matches!(e, WriteOperationError::Cancelled { .. }) => {
                        log::info!("move_within_same_volume: operation {} cancelled", op_id);
                        ending.say_cancelled(&op_id, WriteOperationType::Move);
                    }
                    Err(e) => {
                        log::warn!(target: "move", "move operation {} failed: detail={:?}", op_id, e.log_detail());
                        events.emit_error(rename_stop_event(&op_id, &state, e));
                    }
                }

                task_guard.disarm();
                ops.manager().on_settled(&op_id);
            })
        };

        self.manager().spawn_managed(descriptor, state, Box::new(deferred));

        Ok(WriteOperationStartResult {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::Move,
        })
    }
}

/// Whether any of `sources` can't be renamed in one call on `volume`, which
/// sends the whole move through the copy-then-delete engine. Asks each entry
/// (`Volume::rename_work`); a volume that renames everything in one call
/// answers with no I/O. A read, so a dropped share is waited for
/// (`through_outages`), like the hint listings after it.
async fn moves_by_copy(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    sources: &[AppPathBuf],
) -> Result<bool, WriteOperationError> {
    for source in sources {
        let work = through_outages(state, &[volume], || async {
            volume
                .rename_work(source)
                .await
                .map_err(|e| PathedVolumeError::new(PathRole::Source, source, e))
        })
        .await
        .map_err(|failure| WriteFailure::from(failure).error)?;
        if work == RenameWork::CopyThenDelete {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The date of a moved link, for its row: a listing gives it no size, so nothing else there says
/// it's still the link that moved. `None` for anything else, and on a server whose stat answers for
/// what a link leads to.
async fn moved_link_date(volume: &dyn Volume, link: &AppPath) -> Option<i64> {
    let entry = volume.get_metadata(link).await.ok().filter(|entry| entry.is_symlink)?;
    entry.modified_at.and_then(|secs| i64::try_from(secs).ok())
}

/// Journal one moved top-level item of a same-volume move: the `rollback_unit`
/// row (one rename-back reverses the whole subtree) plus the buffered `search_only`
/// leaves. `overwrote` is the OR of the top-level file→file overwrite (recorded in
/// `overwritten_sources` by the resolver) and any deep-merge overwrite (via
/// `merge_overwrote`) — either makes the move `not_rollbackable`. No-ops without a
/// journal target.
#[allow(clippy::too_many_arguments, reason = "the fields of one journaled moved item")]
fn journal_same_volume_moved_item(
    scope: &crate::scope::OpScope,
    journal_volumes: Option<&(VolumeId, VolumeId)>,
    overwritten_sources: &std::sync::Mutex<HashSet<AppPathBuf>>,
    merge_overwrote: &std::sync::atomic::AtomicBool,
    entry_type: cmdr_operation_log::types::EntryType,
    source: &AppPath,
    dest: &AppPath,
    (size, date): (Option<i64>, Option<i64>),
    buffered: Option<&super::super::super::journal_search::BufferedLeaves>,
) {
    let Some((src_vol, dst_vol)) = journal_volumes else {
        return;
    };
    let overwrote = merge_overwrote.load(std::sync::atomic::Ordering::Relaxed)
        || overwritten_sources.lock_ignore_poison().contains(source);
    // Split by the app path, so a POSIX server's `a\b.txt` journals as the one name it
    // is on Windows too (#1381).
    journal::record_volume_leaf(
        scope,
        entry_type,
        src_vol,
        source,
        Some((dst_vol, dest)),
        size,
        date,
        overwrote,
        cmdr_operation_log::types::ItemOutcome::Done,
    );
    if let Some(buf) = buffered {
        super::super::super::journal_search::persist_and_note_at(scope, src_vol, source, dst_vol, Some(dest), buf);
    }
}

/// Internal same-volume rename body. Takes a sink for event emission so unit
/// tests can drive the full pipeline with a `CollectorEventSink` instead of
/// spinning up a Tauri app.
///
/// Takes `Arc<dyn OperationEventSink>` (not `&dyn`) so closures passed to
/// `drive_transfer_serial_async` can `Arc::clone(&events)` into their
/// environment without borrowing outer-fn refs (the driver's
/// `for<'a> FnMut(...) -> Pin<Box<dyn Future + Send + 'a>>` bound rejects
/// those — see `copy_volumes_with_progress` for the full rationale).
#[allow(
    clippy::too_many_arguments,
    reason = "Same-volume move requires passing multiple context parameters"
)]
pub async fn move_within_same_volume_with_progress(
    events: Arc<dyn OperationEventSink>,
    operation_id: &OperationId,
    state: &Arc<WriteOperationState>,
    volume: Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    dest_path: &AppPath,
    config: &VolumeCopyConfig,
) -> Result<(), WriteOperationError> {
    // The share is already gone (a Retry while the NAS is still down): wait for
    // it before the first step fails on it (`preflight::wait_for_gone_volumes`).
    super::preflight::wait_for_gone_volumes(&*events, operation_id, WriteOperationType::Move, state, &[&volume])
        .await
        .map_err(|failure| failure.error)?;

    // None of them may be replaced by another (`picked_items.rs`).
    state.picked.start_on_volume(source_paths);

    // Dest-inside-source guard: the rename-merge is recursive, so moving `/A`
    // into `/A/sub` would re-discover and re-rename the content it just moved.
    // Shared with copy, and fail-closed (`preflight::refuse_destination_inside_source`).
    let dest_app = dest_path;
    for source in source_paths {
        if super::copy::at_or_under(dest_path, source) {
            super::preflight::refuse_destination_inside_source(state, &volume, source, dest_app)
                .await
                .map_err(|failure| failure.error)?;
        }
    }

    // Ensure the destination directory exists before the rename. Each item is
    // renamed to `dest_path.join(name)`, so `dest_path` itself must be a real
    // directory; creating it (and any missing ancestors) recursively lets a
    // same-volume move into a brand-new folder just work, matching copy and the
    // local-FS path. A merge into an existing dest is a no-op create, so the
    // server-side-rename fast path is untouched when the dest already exists.
    // A destination folder that takes no writes is refused first, with the reason
    // its backend gave, before the folder is created or anything renamed
    // (`copy.rs::destination_refusal`).
    if let Some(refusal) = super::copy::destination_refusal(&*volume, dest_app).await {
        return Err(refusal);
    }
    // So is one the drive would make under another name. Only the folder: the items keep names
    // this volume already stores.
    refuse_unholdable_destination_on(state, &volume, dest_app).await?;
    // Safe to run twice (a folder already there is an answer), so a dropped
    // share is waited for like the reads around it.
    through_outages(state, &[&volume], || async {
        volume
            .create_directory_all(dest_app)
            .await
            .map_err(|e| PathedVolumeError::new(PathRole::Destination, dest_app, e))
    })
    .await
    .map_err(|failure| WriteFailure::from(failure).error)?;

    // An item asked to move into the folder it already lives in is already where
    // it was asked to go: nothing to rename, and it reports itself done. Dropped
    // HERE, before the driver, so nothing below can see one — a folder would
    // otherwise reach `rename_merge_directory`, which threads the destination
    // down through its recursion and would rename every leaf onto itself or
    // shuffle it aside to `name (1)`. One volume by construction on this path,
    // so only the same-parent-plus-folded-leaf half of the identity question is
    // left to ask. An explicit leaf (`TransferLeaves`) is the one asked about.
    // `../DETAILS.md` § "Self-collision (duplicating in place)".
    // A rename to other capitals is asked too, where that names another item
    // (`item_identity::is_already_at`).
    let mut already_in_place = Vec::new();
    let mut remaining = Vec::new();
    for source in source_paths {
        // Joined and split by the app path: a chosen `a\b.txt` is one name (#1491).
        let leaf = super::copy::chosen_leaf(&config.leaves, source).or_else(|| state.target_names.chosen_for(source));
        // A source with no name of its own (a root) lands as nothing in the folder.
        let in_place = match top_level(dest_app, source, leaf) {
            TopLevel::At(lands) if lands != *dest_app => is_already_at(state, &volume, source, &lands).await?,
            _ => false,
        };
        if in_place {
            &mut already_in_place
        } else {
            &mut remaining
        }
        .push(source.clone());
    }
    for source in &already_in_place {
        log::info!(
            "move_within_same_volume: {} is already in the destination, nothing to do",
            LogPrivate::path(source)
        );
        events.emit_source_item_done(WriteSourceItemDoneEvent {
            operation_id: operation_id.to_string(),
            source_path: super::transfer_error::failed_path_text(source),
            // Nothing moved, so the source is exactly where it always was.
            source_removed: false,
            outcome: SourceItemOutcome::Done,
            skip_reason: None,
        });
    }
    let already_in_place = already_in_place.len();
    state.endings.plan_more(already_in_place, 0);
    state.settle(ItemEnding::InPlace, already_in_place);
    let source_paths = &remaining[..];

    // ❗ An entry whose rename isn't one call here (an object store's folder or
    // big file, `Volume::rename_work`) is never handed to `rename`: the whole
    // move runs through the copy-then-delete engine on this one volume, which
    // copies server-side where the backend can and deletes the sources only
    // after their copies landed. The worst a crash leaves is duplicates.
    if moves_by_copy(state, &volume, source_paths).await? {
        log::info!(
            "move_within_same_volume: volumeName={:?} renames by copy, so op={operation_id} copies then deletes", // allowed-pluralize-noun: `{:?}` is the volume's name, and "renames" is a verb
            LogPrivate::volume(volume.name())
        );
        return Box::pin(super::move_cross::move_volumes_with_progress(
            events,
            operation_id,
            state,
            Arc::clone(&volume),
            source_paths,
            Arc::clone(&volume),
            dest_app,
            config,
        ))
        .await
        .map_err(|failure| failure.error);
    }

    refuse_what_a_rename_carries(state, &volume, source_paths, dest_app)
        .await
        .map_err(|failure| failure.error)?;

    // Top-level hints, NOT a deep pre-flight scan. A same-volume move is a
    // rename — it transfers zero bytes, so there's no Size bar to feed (the FE
    // hides it on `bytes_total == 0`). We need only the per-source
    // `is_directory` / size hints (for the conflict resolver and
    // `known_directory_paths`) and a file count, both of which a single
    // pipelined batch stat of the TOP-LEVEL items supplies — O(top-level
    // items), never a subtree walk. A cached TransferDialog preview is consumed
    // for free when present; otherwise `scan_for_copy_batch` runs one batch
    // (SMB pipelines the stats; MTP groups by parent). `files_total` is the
    // count of selected top-level items (each counts 1 when its rename / merge
    // completes); `bytes_total` is 0.
    let top_level =
        top_level_move_hints(state, state.scope().stores().previews(), &volume, source_paths, config).await?;
    // Dropped items wrote nothing, but the person asked for them, so they belong
    // in what the dialog counts down.
    let total_files = source_paths.len() + already_in_place;
    let total_bytes = 0u64;
    state.endings.plan_more(source_paths.len(), total_bytes);
    let known_directory_paths = top_level.known_directory_paths();
    let ordered_sources = move_sources_in_order(state, source_paths, &top_level.source_hints);
    let source_paths = ordered_sources.as_slice();
    let source_hints: Arc<HashMap<AppPathBuf, SourceHint>> = Arc::new(top_level.source_hints);
    // A rename takes each item whole and walks nothing, so the tree is the
    // items themselves, the same unit the counts above use (`from_sources`).
    state.transfer_tree.install(
        from_sources::<AppPath>(
            source_paths,
            |source| source_hints.get(source).is_some_and(|hint| hint.is_directory),
            &TreeOrder::active(state.scope().host()),
        ),
        TreeLanding::under(dest_path, &config.leaves),
    );

    // Operation-log journaling for the same-volume move: the one volume id (as both
    // source and dest) plus the set of top-level sources whose conflict resolution
    // overwrote an existing dest file. The resolver runs BEFORE the transfer closure
    // (in a separate driver callback), so the overwrite verdict crosses to the
    // record point through this shared set. `None` journal target ⇒ no journaling.
    let journal_volumes = state.journal_volumes.clone();
    let overwritten_sources: Arc<std::sync::Mutex<HashSet<AppPathBuf>>> =
        Arc::new(std::sync::Mutex::new(HashSet::new()));
    // Its twin, and for the same reason: a file→file Overwrite renames the
    // destination ASIDE in the resolver, and the rename that replaces it happens
    // in the transfer closure, so the entry has to cross between them. Keyed by
    // SOURCE path, which is one per item. Whatever is still in here after the
    // loop belongs to an item that never reached its rename, and goes home.
    // Ordered, so those restores run in path order: a `HashMap` reseeds per map,
    // and two orphans would go home in a different order each run, which a
    // replayed call sequence can't tell from a different bug.
    let displaced_dests: Arc<std::sync::Mutex<BTreeMap<AppPathBuf, DisplacedDestination>>> =
        Arc::new(std::sync::Mutex::new(BTreeMap::new()));

    // Bulk-skip is file-only. Top-level directory matches are excluded so
    // their non-conflicting children still move.
    let clashing = build_pre_skip_set(
        source_paths,
        config.conflict_resolution,
        &config.pre_known_conflicts,
        &known_directory_paths,
    );
    // A rename moves no bytes (`total_bytes == 0`), so bulk-skipped sources
    // credit 0 bytes too — only the file counter tracks progress on this path.
    let mut pre_skips = PreSkips::default();
    SourceHint::pass_by(&mut pre_skips, clashing, LeftOut::AlreadyThere, &source_hints);

    let driver_config = DriverConfig {
        operation_type: WriteOperationType::Move,
        phase: WriteOperationPhase::Copying,
        conflict_resolution: config.conflict_resolution,
        pre_known_conflicts: config.pre_known_conflicts.clone(),
        // Rename-merge: no streaming, so the driver milestone is the only emit.
        emit_per_source_milestone: true,
        skip_ledger: None,
        // Skips and failures from the driver, `Done` from `landed_whole`.
        report_source_outcomes: true,
        leaves: config.leaves.clone(),
    };

    // Interior mutability shapes the apply-to-all latch into a Mutex cell so
    // the conflict resolver stays `Fn`-shaped (the driver's
    // `for<'a> FnMut(...) -> Pin<Box<dyn Future + Send + 'a>>` bound rejects
    // `&mut` captures of outer-fn locals).
    let apply_to_all_cell: Arc<std::sync::Mutex<ApplyToAll>> = Arc::new(std::sync::Mutex::new(ApplyToAll::default()));

    let config_owned: VolumeCopyConfig = config.clone();
    let operation_id_owned = operation_id.clone();

    let outcome =
        drive_transfer_serial_async(
            &*events,
            state,
            operation_id,
            source_paths,
            dest_app,
            total_files,
            total_bytes,
            &pre_skips,
            &driver_config,
            // A same-volume move keeps the entry it moves, name and all.
            super::landing::top_level_precheck(state, &volume, None, super::landing::NewName::Keep),
            {
                let volume = Arc::clone(&volume);
                let state = Arc::clone(state);
                let events = Arc::clone(&events);
                let apply_to_all = Arc::clone(&apply_to_all_cell);
                let source_hints = Arc::clone(&source_hints);
                let config = config_owned.clone();
                let operation_id = operation_id_owned.clone();
                let overwritten_sources = Arc::clone(&overwritten_sources);
                let displaced_dests = Arc::clone(&displaced_dests);
                move |input: ConflictDecisionInput<'_>| -> ResolveFut<'_> {
                    let volume = Arc::clone(&volume);
                    let state = Arc::clone(&state);
                    let events = Arc::clone(&events);
                    let apply_to_all = Arc::clone(&apply_to_all);
                    let source_hints = Arc::clone(&source_hints);
                    let config = config.clone();
                    let overwritten_sources = Arc::clone(&overwritten_sources);
                    let displaced_dests = Arc::clone(&displaced_dests);
                    let operation_id = operation_id.clone();
                    let (source_app, initial_dest_app) =
                        (input.source_path.to_owned(), input.initial_dest_path.to_owned());
                    let dest_size_hint = input.dest_size_hint;
                    Box::pin(async move {
                        log::debug!(
                            "move_within_same_volume: conflict detected at {}",
                            LogPrivate::path(&initial_dest_app)
                        );
                        let source_hint = source_hints.get(&source_app).copied();
                        let source_size_hint = source_hint.and_then(|h| h.size);
                        // Always `Some`: the resolver's own fallback probe is
                        // `Volume::is_directory`, which some backends answer by
                        // following a link, and a link meeting a folder must reach
                        // it as the type clash it is.
                        let source_is_directory_hint = Some(
                            moved_source_is_a_folder(&state, &volume, &source_app, &initial_dest_app, source_hint)
                                .await?,
                        );
                        // Same volume on both sides; pass `&volume` twice.
                        let resolved = resolve_volume_conflict(
                            &volume,
                            &source_app,
                            &volume,
                            &initial_dest_app,
                            &config,
                            &*events,
                            &operation_id,
                            &state,
                            &apply_to_all,
                            source_size_hint,
                            dest_size_hint,
                            source_is_directory_hint,
                            None,
                        )
                        .await;
                        let resolved = resolved.map_err(|e| e.into_write_error())?;
                        Ok(match resolved {
                            ClashOutcome::Leave(why) => {
                                log::debug!(
                                    "move_within_same_volume: skipping {} due to conflict resolution",
                                    LogPrivate::path(&source_app)
                                );
                                // A rename moves no bytes (the byte axis stays at 0),
                                // so a skip credits 0 bytes — the file counter alone
                                // tracks progress on this path.
                                ConflictDecision::Skip {
                                    leaves: SourceHint::leaves_of(source_hint),
                                    why,
                                }
                            }
                            ClashOutcome::Land(rc) => {
                                // Same-volume move replaces by renaming the SOURCE
                                // onto the name, so it never needs the cross-volume
                                // temp for the new bytes. It does need the name free:
                                // `rename(force=false)` can't replace, and MTP's
                                // `force = true` doesn't delete an existing dest
                                // either. When the resolver hands back a
                                // file→file Overwrite (`Replaces::replaced_file`) the
                                // original goes ASIDE here and the rename lands in the
                                // closure. For dir-merge / Rename there's none and the
                                // resolved path is used as-is.
                                match rc.replaces.replaced_file(&rc.write_path) {
                                    Some(orig) => {
                                        // A file→file overwrite: record it so the journal
                                        // finalizes this move `not_rollbackable` (the
                                        // replaced original is gone).
                                        overwritten_sources.lock_ignore_poison().insert(source_app.clone());
                                        // ❗ Renamed ASIDE, never deleted. The rename
                                        // that replaces it is a separate call the
                                        // backend can refuse, and a delete makes that
                                        // refusal fatal to the user's file.
                                        if let Some(displaced) =
                                            displace_destination(&state, &volume, &rc.write_path, false)
                                                .await
                                                .map_err(|e| e.into_write_error())?
                                        {
                                            displaced_dests
                                                .lock_ignore_poison()
                                                .insert(source_app.clone(), displaced);
                                        }
                                        ConflictDecision::Proceed {
                                            dest_path: orig,
                                            replaces: Replaces::Nothing,
                                            dest_name_claimed: false,
                                        }
                                    }
                                    None => {
                                        // A `Rename` on a local-FS volume reserves the
                                        // new name with a zero-byte placeholder
                                        // (`naming.rs`), which `rename(force=false)`
                                        // would refuse. It's this op's own file, so it
                                        // goes, ❗ only while it's still EMPTY: one
                                        // someone wrote into is theirs, stays, and
                                        // the no-replace rename refuses it as a clash.
                                        if rc.reserved_placeholder {
                                            super::naming::take_back_reservation(
                                                &volume,
                                                &rc.write_path,
                                                &state.claimed_names,
                                            )
                                            .await;
                                        }
                                        // A cross-type Overwrite's aside: the rename
                                        // in the closure answers for it too.
                                        if let Some(displaced) = rc.displaced {
                                            overwritten_sources.lock_ignore_poison().insert(source_app.clone());
                                            displaced_dests
                                                .lock_ignore_poison()
                                                .insert(source_app.clone(), displaced);
                                        }
                                        ConflictDecision::Proceed {
                                            dest_path: rc.write_path,
                                            replaces: Replaces::Nothing,
                                            dest_name_claimed: false,
                                        }
                                    }
                                }
                            }
                        })
                    })
                }
            },
            {
                let volume = Arc::clone(&volume);
                let source_hints = Arc::clone(&source_hints);
                let state = Arc::clone(state);
                let events = Arc::clone(&events);
                let apply_to_all = Arc::clone(&apply_to_all_cell);
                let config_for_merge = config_owned.clone();
                let operation_id = operation_id_owned.clone();
                let journal_volumes = journal_volumes.clone();
                let overwritten_sources = Arc::clone(&overwritten_sources);
                let displaced_dests = Arc::clone(&displaced_dests);
                move |ctx: TransferContext<'_, AppPath>| -> TransferFut<'_> {
                    let volume = Arc::clone(&volume);
                    let source_hints = Arc::clone(&source_hints);
                    let state = Arc::clone(&state);
                    let events = Arc::clone(&events);
                    let apply_to_all = Arc::clone(&apply_to_all);
                    let config_for_merge = config_for_merge.clone();
                    let operation_id = operation_id.clone();
                    let journal_volumes = journal_volumes.clone();
                    let overwritten_sources = Arc::clone(&overwritten_sources);
                    let displaced_dests = Arc::clone(&displaced_dests);
                    // Both item paths as the driver hands them.
                    let source_app = ctx.source_path.to_owned();
                    let dest_item_app = ctx
                        .dest_path
                        .expect("async driver always supplies dest_path")
                        .to_owned();
                    // A same-volume name always joins (a drive volume lists no `\`); failed, never written, if not.
                    let dest_name_refused = ctx.dest_name_refused;
                    Box::pin(async move {
                        if dest_name_refused {
                            return Err(super::refused_item::name_refused_at(&dest_item_app).into_write_error());
                        }
                        // Source type from the top-level hint; falls back to the
                        // volume's `entry_kind` only when no hint reached us (a
                        // source missing from its parent listing). A rename moves zero
                        // bytes, so the byte axis stays at 0 throughout — no size
                        // lookup needed. ❌ Not `.unwrap_or(false)`: a guessed `false`
                        // sends a folder-onto-folder collision through
                        // `resolve_volume_conflict` instead of `rename_merge_directory`
                        // and mislabels the journal row's entry type. And ❌ not
                        // `resolve_source_is_directory` either: its probe follows a
                        // link on some backends, and a link here moves as the link.
                        let hint = source_hints.get(&source_app).copied();
                        let source_is_dir =
                            moved_source_is_a_folder(&state, &volume, &source_app, &dest_item_app, hint).await?;

                        // Operation-log: a same-volume move is a same-FS-style move, so
                        // the top-level item is the `rollback_unit` row and the subtree's
                        // descendants are `search_only` leaves. Enumerate them from the
                        // drive index BEFORE the rename (the reconciler prunes the moved
                        // subtree on its FSEvent); persist only after the item succeeds.
                        // A volume with no index downgrades to `index_absent`. `None`
                        // journal target (tests) skips all of this.
                        let entry_type = if source_is_dir {
                            cmdr_operation_log::types::EntryType::Dir
                        } else {
                            cmdr_operation_log::types::EntryType::File
                        };
                        let row_size = hint.and_then(|h| h.size).and_then(|size| i64::try_from(size).ok());
                        let buffered_leaves = journal_volumes.as_ref().filter(|_| source_is_dir).map(|(src_vol, _)| {
                            super::super::super::journal_search::enumerate_subtree_for_search_at(
                                state.scope().host().index(),
                                src_vol,
                                &source_app,
                                super::super::super::journal_search::SEARCH_LEAF_CAP,
                            )
                        });
                        // Deep-merge overwrites cross to this record point through the
                        // merge ctx's flag; a top-level file→file overwrite through the
                        // resolver's `overwritten_sources` set.
                        let merge_overwrote = std::sync::atomic::AtomicBool::new(false);

                        // Dir-vs-dir collision: the resolver short-circuited to a
                        // merge (no prompt for the folder), handing back the existing
                        // dest dir as the target. A flat `rename` would fail
                        // `AlreadyExists`, so walk the source level by level and
                        // rename each child into the merged destination instead.
                        // Files / cross-type clashes inside follow the file policy.
                        // Same rule for the destination: the guard on the whole
                        // rename-merge branch can't be decided on a guess either.
                        // "It isn't there" IS an answer (no collision, so a plain
                        // rename); anything else fails the item. A LINK at the
                        // destination is a leaf like any other, ❌ never merged
                        // through: the files would land in its target.
                        let dest_item_is_dir =
                            match entry_kind_through_outages(&state, &volume, &dest_item_app, PathRole::Destination)
                                .await
                            {
                                Ok(kind) => kind == EntryKind::Directory,
                                Err(e) if matches!(e.volume_error(), VolumeError::NotFound(_)) => false,
                                Err(e) => return Err(e.into_write_error()),
                            };
                        if source_is_dir && dest_item_is_dir && state.skips_folder_merges() {
                            // An agent's move leaves the folder where it is: the merge below
                            // would end the undo (`DirectoryMerge`), and the resolver can't have
                            // seen a folder born after its look. Skipped as the clash it is.
                            super::conflict::note_folder_clash_skip(&state, &source_app);
                            return Ok(TransferOutcome::Skipped {
                                leaves: SourceLeaves::scanned(true, 1, 0),
                                why: NotLanded::ALREADY_THERE,
                            });
                        }
                        if source_is_dir && dest_item_is_dir {
                            let moved_any = std::sync::atomic::AtomicBool::new(false);
                            let renamed = std::sync::atomic::AtomicUsize::new(0);
                            let left_any = std::sync::atomic::AtomicBool::new(false);
                            let merge_ctx = RenameMergeCtx {
                                volume: &volume,
                                events: &*events,
                                operation_id: &operation_id,
                                config: &config_for_merge,
                                state: &state,
                                apply_to_all: &apply_to_all,
                                overwrote: &merge_overwrote,
                                moved_any: &moved_any,
                                renamed: &renamed,
                                left_any: &left_any,
                            };
                            // Register both halves of every deep child rename with
                            // the downloads watcher's ignore set. No-ops on
                            // non-local volumes.
                            let note = |from: &AppPath, to: &AppPath| {
                                state.scope().host().announce_app_on(&*volume, from);
                                state.scope().host().announce_app_on(&*volume, to);
                            };
                            let explained_before = state.endings.left_for_a_reason();
                            let merged = rename_merge_directory(&merge_ctx, &source_app, &dest_item_app, &note).await;
                            // One that stopped partway moved children no row names. As the local
                            // twin in `move_op/same_fs.rs`.
                            if merged.is_err() && moved_any.load(std::sync::atomic::Ordering::Relaxed) {
                                journal::note_not_rollbackable(state.scope(), NotRollbackableReason::DirectoryMerge);
                                let renamed = renamed.load(std::sync::atomic::Ordering::Relaxed);
                                state.endings.merge_broke_off(renamed);
                            }
                            merged?;
                            // Every child stayed, so the folder moved nothing: it's skipped, like one
                            // refused whole. The merge counted each child.
                            if left_any.load(std::sync::atomic::Ordering::Relaxed)
                                && !moved_any.load(std::sync::atomic::Ordering::Relaxed)
                            {
                                let tree = state.transfer_tree.reporter();
                                tree.skip_whole(tree.source(&source_app));
                                state.endings.source_left_out(true);
                                let verdict = SourceVerdict::Skipped(None);
                                emit_source_outcome(&*events, &operation_id, &source_app, verdict, false);
                                return Ok(TransferOutcome::Transferred { bytes: 0 });
                            }
                            // The row below names the PRE-EXISTING destination folder,
                            // which also holds files this operation never touched, so
                            // renaming it back would carry them off to the source. The
                            // disqualifying condition is "merged", not "overwrote
                            // something" — a merge that overwrote nothing fails the
                            // same way. Mirrors the local path in `move_op.rs`;
                            // rationale in `crates/cmdr-operation-log/DETAILS.md` § "Why a
                            // directory merge isn't reversible".
                            journal::note_not_rollbackable(state.scope(), NotRollbackableReason::DirectoryMerge);
                            journal_same_volume_moved_item(
                                state.scope(),
                                journal_volumes.as_ref(),
                                &overwritten_sources,
                                &merge_overwrote,
                                entry_type,
                                &source_app,
                                &dest_item_app,
                                (row_size, None),
                                buffered_leaves.as_ref(),
                            );
                            // Only a NotFound says it's gone: `exists` reads any
                            // failure as "gone" on most backends, and "we couldn't
                            // look" is no evidence (`../../DETAILS.md` §
                            // "Per-source outcomes").
                            let source_removed = matches!(
                                entry_kind_through_outages(&state, &volume, &source_app, PathRole::Source).await,
                                Err(e) if matches!(e.volume_error(), VolumeError::NotFound(_))
                            );
                            // A folder that still stands for a reason of its own isn't one that moved, so
                            // what counts is the items of it that did.
                            let kept = !source_removed && state.endings.left_for_a_reason() > explained_before;
                            let items = if kept {
                                state.endings.folder_kept();
                                let items = renamed.load(std::sync::atomic::Ordering::Relaxed);
                                state.endings.came_apart(items);
                                items
                            } else {
                                1
                            };
                            landed_with(&state, &*events, &operation_id, &source_app, source_removed, items);
                            // A rename moves no bytes: the item counts 1 (driver's
                            // milestone), the byte axis stays at 0.
                            return Ok(TransferOutcome::Transferred { bytes: 0 });
                        }

                        // Register both halves with the downloads watcher's
                        // ignore set when the volume is local-FS-backed.
                        // No-ops otherwise. Same rationale as `commands/rename.rs`:
                        // suppress both the arrival and the move-out.
                        state.scope().host().announce_app_on(&*volume, &source_app);
                        state.scope().host().announce_app_on(&*volume, &dest_item_app);

                        // The file this rename is replacing, if any, is sitting
                        // under its `.cmdr-temp-<uuid>` aside waiting to hear whether
                        // the rename landed.
                        let displaced = displaced_dests.lock_ignore_poison().remove(&source_app);
                        // A rename whose reply a dropped session swallowed is
                        // settled from both ends once the share is back
                        // (`cut_off_rename.rs`, ERR-QYM6X), ❌ never failed blind.
                        if let Err(e) = rename_riding_out_drops(&state, &volume, &source_app, &dest_item_app).await {
                            let cause =
                                name_an_item_already_moved(&*volume, &source_app, &dest_item_app, e.into_write_error())
                                    .await;
                            let Some(displaced) = displaced else { return Err(cause) };
                            return Err(match displaced.restore(&volume).await {
                                // Home, and the move simply failed.
                                None => cause,
                                // It couldn't go home, so the failure has to say
                                // where their file actually is.
                                Some(kept) => WriteOperationError::OriginalsKeptAside {
                                    cause: Box::new(cause),
                                    recovered: vec![kept.of(&*dest_item_app)],
                                },
                            });
                        }
                        if let Some(displaced) = displaced {
                            displaced.discard(&volume).await;
                        }

                        let row_date = match row_size {
                            None if !source_is_dir && journal_volumes.is_some() => {
                                moved_link_date(&*volume, &dest_item_app).await
                            }
                            _ => None,
                        };
                        journal_same_volume_moved_item(
                            state.scope(),
                            journal_volumes.as_ref(),
                            &overwritten_sources,
                            &merge_overwrote,
                            entry_type,
                            &source_app,
                            &dest_item_app,
                            (row_size, row_date),
                            buffered_leaves.as_ref(),
                        );

                        // The rename returned `Ok`: the item left its source whole.
                        landed_whole(&state, &*events, &operation_id, &source_app, true);
                        // Per-file milestone emit (bumped `files_done`) lives in the
                        // driver's `Transferred` arm. A rename moves no bytes, so the
                        // byte axis stays at 0.
                        Ok(TransferOutcome::Transferred { bytes: 0 })
                    })
                }
            },
        )
        .await;

    // Anything still in here belongs to an item whose replacing rename never
    // ran (a cancel, or a failure between the resolver and the rename), so the
    // user's file is sitting under an aside name with nothing left to replace
    // it. It goes home.
    let orphaned: Vec<DisplacedDestination> = std::mem::take(&mut *displaced_dests.lock_ignore_poison())
        .into_values()
        .collect();
    for displaced in orphaned {
        displaced.restore(&volume).await;
    }

    match outcome.intent {
        PostLoopIntent::Completed => {
            events.emit_complete(state.endings.completion(operation_id, WriteOperationType::Move));
            Ok(())
        }
        PostLoopIntent::Cancelled => {
            // Same-volume rename has no rollback; emit `write-cancelled`
            // so the FE closes the dialog. The outer wrapper only logs
            // the typed `Cancelled` error otherwise.
            events.emit_cancelled(WriteCancelledEvent {
                operation_id: operation_id.to_string(),
                operation_type: WriteOperationType::Move,
                files_processed: state.endings.landed(),
                rollback: CancelRollback::none(),
            });
            Err(WriteOperationError::Cancelled {
                message: "Operation cancelled by user".into(),
            })
        }
        PostLoopIntent::Failed(err) => Err(err),
    }
}
