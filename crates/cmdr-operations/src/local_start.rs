//! Starting a copy, move, delete, or trash on the local filesystem: the four
//! local starters and the managed spawn they share (`start_write_operation`).
//! The same-`root` move, delete, and trash reach them through
//! `write_start.rs`, which asks the host for its local disk first. Each is an
//! [`Operations`] method.

use cmdr_operation_log::types::OperationId;
use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::volume::LeftOutFiles;
use cmdr_fs::volume::{LaneKey, VolumeId, root_volume_id, root_volume_id_ref};
use cmdr_operation_log::rollback::ItemResult;
use cmdr_operation_log::types::Initiator;

use super::delete::already_gone::{self, AlreadyGoneSink};
use super::delete::delete_files_with_progress_inner;
use super::delete::packed_trash;
use super::delete::trash::trash_files_with_progress;
use super::ending_said::EndingSaid;
use super::host::{OperationVolumes, SinkDecorator};
use super::manager::{self, Footprint, OperationDescriptor, OperationSummaryText, local_place, local_places};
use super::preflight::{Preflight, read_sources, refuse_missing};
use super::refused_destination::refuse_unholdable_destination;
use super::reversal::{OnDisk, remove_local_dir_if_empty};
use super::source_binding::{ExpectedSources, retain_bound_sources, retain_bound_sources_with_sizes};
use super::state::{WriteOperationState, WriteSettledGuard};
use super::transfer::copy::copy_files_with_progress_inner;
use super::transfer::headed_folders::{MakesFolders, sources_that_still_go};
use super::transfer::move_op::{gather_move_sources, move_gathered};
use super::types::{
    ConflictResolution, RollbackSupport, StartAnswers, WriteErrorEvent, WriteOperationConfig, WriteOperationError,
    WriteOperationStartResult, WriteOperationType,
};
use super::validation::{
    ensure_destination_dir, validate_destination_not_inside_sources, validate_destination_writable,
    validate_landings_are_distinct,
};
use super::{
    OperationEventSink, Operations, StartClock, journal, path_summary, rename_probe, scan_bridge, transfer_sides,
    transfer_summary,
};

// ============================================================================
// The starters
// ============================================================================

impl Operations {
    /// Spawns a write operation in the background with state management and panic handling.
    ///
    /// Creates `WriteOperationState`, registers the operation, spawns `tokio::spawn` +
    /// `spawn_blocking`, and handles cleanup and panic recovery. Callers do validation
    /// and logging before calling this, then pass a closure for the actual work.
    #[allow(
        clippy::too_many_arguments,
        reason = "the managed-spawn entry point threads lane keys + summary + volume ids alongside the handler; bundling them would just shuffle fields into a struct at every call site"
    )]
    pub(super) async fn start_write_operation<F>(
        &self,
        events: Arc<dyn OperationEventSink>,
        operation_type: WriteOperationType,
        initiator: Initiator,
        progress_interval_ms: u64,
        volume_ids: Vec<VolumeId>,
        lanes: Vec<LaneKey>,
        summary: OperationSummaryText,
        footprint: Footprint,
        // The confirming dialog's scan preview, claimed at registration so the op
        // awaits the walk instead of racing a second one down the same tree.
        preview_id: Option<String>,
        // The provisional planned total (the top-level source count) journaled at
        // `open`; finalize refines it to the scanned total. Never 0 for a real op, so
        // the alpha dialog never renders "Copy 0 items" (the header-aggregate rider).
        item_count: u64,
        // The transfer's two volumes, captured here because a drive that vanishes
        // can't be named afterwards (`transfer_sides.rs`). `None` for an operation
        // with only one side (a delete, a trash).
        sides: Option<transfer_sides::TransferSides>,
        // A one-sided op's volume and its root, when it isn't `root`
        // ([`one_local_side`]): its journal rows name it. `None` for a transfer.
        one_side: Option<(VolumeId, PathBuf)>,
        // What a copy or move does with a name already taken at the destination,
        // as the snapshot reports it (`conflict_policy_cell.rs`). `None` for an
        // operation with no destination to clash at.
        conflict_policy: Option<ConflictResolution>,
        // Which files a copy or move leaves out (`WriteOperationState::leaves_out`).
        leaves_out: LeftOutFiles,
        // What it answers by itself, nobody being there to ask (`WriteOperationState::answers`).
        answers: Option<StartAnswers>,
        handler: F,
    ) -> Result<WriteOperationStartResult, WriteOperationError>
    where
        F: FnOnce(
                Arc<dyn OperationEventSink>,
                OperationId,
                Arc<WriteOperationState>,
            ) -> Result<(), WriteOperationError>
            + Send
            + 'static,
    {
        let operation_id = cmdr_operation_log::new_operation_id();
        let mut state = self
            .new_operation_state(Duration::from_millis(progress_interval_ms))
            .with_sides(sides)
            .leaving_out(leaves_out)
            .answering(answers);
        // An agent's copy and staged move leave a protected child behind; a same-filesystem move
        // and a trash take folders whole, so they walk them first and refuse on one instead
        // (`WriteOperationState::rename_must_not_carry`).
        if matches!(
            operation_type,
            WriteOperationType::Copy | WriteOperationType::Move | WriteOperationType::Trash
        ) {
            state = state.leaving_out_protected();
        }
        if matches!(operation_type, WriteOperationType::Copy | WriteOperationType::Move) {
            state = state.carrying_on_like_its_engine();
        }
        if let Some(policy) = conflict_policy {
            state = state.with_conflict_policy(policy);
        }
        let state = Arc::new(state);

        let descriptor = OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type,
            lanes,
            volume_ids,
            summary,
            footprint,
            rollback_support: local_rollback_support(operation_type),
            preview_id,
            reverses: None,
        };

        let events_for_op = Arc::clone(&events);
        let operation_id_for_op = operation_id.clone();
        let state_for_op = Arc::clone(&state);

        // Deferred start: the manager spawns this only once the op's lanes are
        // free. It owns the op end-to-end — settle guard, the blocking handler,
        // the terminal-event safety net — and ends by calling `on_settled` (which
        // frees lanes, cleans caches, and admits the next op). The `ManagedTaskGuard`
        // is the panic safety net: if the task unwinds before `on_settled`, its Drop
        // still frees the lanes + caches (but never spawns).
        let deferred = move |ops: Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(async move {
                let events = events_for_op;
                let op_id = operation_id_for_op;
                let state = state_for_op;
                let task_guard = manager::ManagedTaskGuard::new(ops.manager(), op_id.clone());
                // RAII guard: emits `write-settled` when this task exits, no matter
                // how (handler success, error, cancel, or panic via JoinError). FE
                // gates the "Cancelling…" dialog close on this event so the user
                // can't dispatch a new op against a still-tearing-down volume.
                let settled_guard = WriteSettledGuard::new(Arc::clone(&events), op_id.clone(), operation_type, None);
                // A copy or move names what it left out; a delete or trash keeps no list.
                let _settled_guard = match operation_type {
                    WriteOperationType::Copy | WriteOperationType::Move => settled_guard.reporting_skips(&state),
                    _ => settled_guard,
                };

                // Wait out the confirming dialog's scan before any journal row or
                // any I/O: an op that never got past its scan wrote nothing, so
                // there's nothing to journal and its terminal event is already out.
                if scan_bridge::await_claimed_preview(&ops, &*events, &op_id, operation_type, &state)
                    .await
                    .stopped()
                {
                    task_guard.disarm();
                    ops.manager().on_settled(&op_id);
                    return;
                }

                // Open the journal row when the op actually starts (not at
                // registration), so a queued op that's canceled before admission
                // never journals. A local copy/move lands its destination on the
                // local FS ("root"); a delete/trash has no destination volume.
                // Only a copy, move, delete, or trash reaches here, and each has its kind.
                let op_kind = journal::op_kind_of(operation_type).unwrap_or(cmdr_operation_log::types::OpKind::Copy);
                let dest_volume_id = match operation_type {
                    WriteOperationType::Copy | WriteOperationType::Move => Some(root_volume_id_ref()),
                    _ => None,
                };
                if let (Some(sides), Some(_)) = (&state.sides, dest_volume_id) {
                    use super::types::TransferRole;
                    let (source, destination) =
                        (sides.side(TransferRole::Source), sides.side(TransferRole::Destination));
                    state.scope().journal_local_sides(
                        (&source.volume_id, &source.root),
                        (&destination.volume_id, &destination.root),
                    );
                } else if let Some((volume_id, root)) = &one_side {
                    state.scope().journal_local_sides((volume_id, root), (volume_id, root));
                }
                journal::open_local_op(state.scope(), &op_id, op_kind, initiator, item_count, dest_volume_id);

                let op_id_for_blocking = op_id.clone();
                let errored = Arc::new(AtomicBool::new(false));
                let (events_heard, ending) = EndingSaid::over(Arc::clone(&events));
                let events_for_handler: Arc<dyn OperationEventSink> = Arc::new(ErrorHeard {
                    inner: events_heard,
                    errored: Arc::clone(&errored),
                });
                // Kept out of the handler's move so the safety net below can still
                // read the operation's captured sides: a transfer that returned an
                // error without emitting one itself gets the vanished drive named
                // here, the same way the engines do.
                let state_for_net = Arc::clone(&state);
                let result = ops
                    .host()
                    .runtime()
                    .spawn_blocking(move || handler(events_for_handler, op_id_for_blocking, state))
                    .await;

                // Journal the terminal state BEFORE cache cleanup (finalize computes
                // eligibility + the completeness downgrade from what actually
                // happened). A failed/canceled op stays rollbackable for the items it
                // reached.
                let execution_status = match &result {
                    Ok(Ok(())) => cmdr_operation_log::types::ExecutionStatus::Done,
                    Ok(Err(WriteOperationError::Cancelled { .. })) => {
                        cmdr_operation_log::types::ExecutionStatus::Canceled
                    }
                    _ => cmdr_operation_log::types::ExecutionStatus::Failed,
                };
                match &result {
                    Ok(ended) => state_for_net.endings.failed_with(ended.as_ref().err()),
                    // It died in the middle of who knows what.
                    Err(_) => state_for_net.endings.something_unaccounted(),
                }
                let execution_status = journal::with_what_stayed(&state_for_net, execution_status);
                let scope = state_for_net.scope();
                journal::finalize_op_recorded(scope, op_kind, execution_status, &state_for_net.endings);

                match result {
                    Ok(Ok(())) => {} // Handler already emitted write-complete or write-cancelled
                    Ok(Err(ref e)) if matches!(e, WriteOperationError::Cancelled { .. }) => {
                        // The handler emitted write-cancelled, or stopped while it still prepared.
                        ending.say_cancelled(&op_id, operation_type, state_for_net.carry_on.not_transferred());
                    }
                    Ok(Err(_)) if errored.load(Ordering::Relaxed) => {
                        // Handler already emitted write-error (trash, copy): one per failure.
                    }
                    Ok(Err(e)) => {
                        // Handler error (validation, I/O, etc.): emit write-error as safety net
                        // A move that copies first says its own, so one that reaches here renamed.
                        events.emit_error(if operation_type == WriteOperationType::Move {
                            transfer_sides::rename_stop_event(&op_id, &state_for_net, e)
                        } else {
                            transfer_sides::transfer_stop_event(&op_id, operation_type, &state_for_net, e, None)
                        });
                    }
                    Err(join_error) => {
                        // Panic/abort in spawn_blocking
                        events.emit_error(WriteErrorEvent::new(
                            &op_id,
                            operation_type,
                            WriteOperationError::IoError {
                                path: String::new(),
                                message: format!("Task failed: {}", join_error).into(),
                            },
                        ));
                    }
                }

                // Happy-path dequeue: free lanes, clean caches, admit next. Order:
                // terminal event → `on_settled` (cache removal) → `write-settled`
                // via the settle guard's Drop at end of scope. Disarm the panic
                // guard first so its Drop doesn't redo the (now-done) cleanup.
                task_guard.disarm();
                ops.manager().on_settled(&op_id);
            })
        };

        self.manager().spawn_managed(descriptor, state, Box::new(deferred));

        Ok(WriteOperationStartResult {
            operation_id: operation_id.to_string(),
            operation_type,
        })
    }

    /// Starts a copy operation in the background.
    ///
    /// `volume_ids` lists the volumes this copy touches (source + destination), so
    /// an ejectable USB / DMG / SMB volume is marked busy while the copy runs. Pass
    /// an empty `Vec` for a same-`root` local copy (root is never ejectable).
    ///
    /// `lanes` are the operation-manager lanes this op occupies. Pass `None` to
    /// derive them from `volume_ids` (the plain local-copy command path); the
    /// both-local branch of `copy_between_volumes` passes the real
    /// `Volume::lane_key()`s of the two volumes.
    ///
    /// `expected_sources` is the caller's source binding, or `None` for the ordinary
    /// user-started case. `source_binding.rs`.
    #[allow(
        clippy::too_many_arguments,
        reason = "the manager's context alongside the op's own inputs"
    )]
    pub(crate) async fn copy_files_start(
        &self,
        events: Arc<dyn OperationEventSink>,
        sources: Vec<PathBuf>,
        destination: PathBuf,
        config: WriteOperationConfig,
        volume_ids: Vec<VolumeId>,
        lanes: Option<Vec<LaneKey>>,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
        sides: Option<transfer_sides::TransferSides>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // An agent's answers decide every policy that would ask a person
        // (`WriteOperationConfig::held_to_its_answers`).
        let config = config.held_to_its_answers();
        log::info!(
            "copy_files_start: sources={}, destination={:?}, dry_run={}",
            LogPrivate::path_list(&sources),
            LogPrivate::dir_path(&destination),
            config.dry_run
        );

        let lanes = lanes.unwrap_or_else(|| local_lanes(&volume_ids));
        let summary = transfer_summary(&sources, &destination, config.source_kinds, sides.as_ref());
        let footprint = Footprint::transfer(local_places(&sources), false, local_place(&destination))
            .landing_as(sources.iter().map(|source| config.leaves.chosen_text(source)));
        self.start_write_operation(
            events,
            WriteOperationType::Copy,
            initiator,
            config.progress_interval_ms,
            volume_ids,
            lanes,
            summary,
            footprint,
            config.preview_id.clone(),
            sources.len() as u64,
            sides,
            None,
            Some(config.conflict_resolution),
            LeftOutFiles::of_copy(config.os_junk_files, &config.only_files),
            config.answers.clone(),
            move |events, op_id, state| {
                state.note_hidden_links_accepted(config.accept_hidden_links);
                state.goes_on_from(&config.already_gone, &config.landed_before);
                let sources = match retain_bound_sources(
                    &*events,
                    &op_id,
                    WriteOperationType::Copy,
                    &state,
                    expected_sources.as_ref(),
                    sources,
                ) {
                    Ok(sources) => sources,
                    Err(ended) => return ended.outcome(),
                };
                // The one read of each source (`preflight.rs`): cancellable, and reporting.
                let mut preflight = Preflight::new(&*events, &op_id, WriteOperationType::Copy, &state, sources.len());
                let entries = read_sources(&sources, Some(&mut preflight))?;
                refuse_missing(&entries)?;
                validate_landings_are_distinct(&sources, &config.leaves)?;
                let makes = MakesFolders::Itself;
                let sources = sources_that_still_go(&state, &config.leaves, sources, &destination, makes)?;
                // Guard against copying a folder into itself BEFORE creating anything:
                // the dest may not exist yet, and the guard resolves it via its nearest
                // existing ancestor.
                validate_destination_not_inside_sources(&entries, &destination)?;
                drop(entries);
                refuse_unholdable_destination(&state.destination_names, &destination)?;
                // Create the destination folder (and any missing ancestors) when it
                // doesn't exist, so a copy into a brand-new folder just works.
                let made = ensure_destination_dir(&destination)?;
                validate_destination_writable(&destination)?;
                let ended = copy_files_with_progress_inner(&*events, &op_id, &state, &sources, &destination, &config);
                // A cancelled copy that landed nothing leaves no folder it made for it either.
                if matches!(ended, Err(WriteOperationError::Cancelled { .. })) {
                    take_back_empty(&made);
                }
                ended
            },
        )
        .await
    }

    /// Starts a local move in the background, its leaves already validated by
    /// the start that reached it (`start_volume_move`'s both-local branch in
    /// `move_between_volumes`, or the engine's cells through the test-only entry).
    ///
    /// Uses instant rename() for same-filesystem moves.
    /// Uses atomic staging pattern for cross-filesystem moves.
    #[allow(
        clippy::too_many_arguments,
        reason = "the manager's context alongside the op's own inputs"
    )]
    pub(crate) async fn local_move_start(
        &self,
        mut clock: StartClock,
        events: Arc<dyn OperationEventSink>,
        sources: Vec<PathBuf>,
        destination: PathBuf,
        config: WriteOperationConfig,
        volume_ids: Vec<VolumeId>,
        lanes: Option<Vec<LaneKey>>,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
        sides: Option<transfer_sides::TransferSides>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        let config = config.held_to_its_answers();
        log::info!(
            "move_files_start: sources={}, destination={:?}, dry_run={}",
            LogPrivate::path_list(&sources),
            LogPrivate::dir_path(&destination),
            config.dry_run
        );
        clock.lap("the start's log line");

        let config = self
            .free_preview_a_rename_never_reads(config, &sources, &destination)
            .await;
        clock.lap("the rename probe");
        let lanes = lanes.unwrap_or_else(|| local_lanes(&volume_ids));
        let summary = transfer_summary(&sources, &destination, config.source_kinds, sides.as_ref());
        let footprint = Footprint::transfer(local_places(&sources), true, local_place(&destination))
            .landing_as(sources.iter().map(|source| config.leaves.chosen_text(source)));
        let mut op_clock = clock.clone();
        let started = self
            .start_write_operation(
                events,
                WriteOperationType::Move,
                initiator,
                config.progress_interval_ms,
                volume_ids,
                lanes,
                summary,
                footprint,
                config.preview_id.clone(),
                sources.len() as u64,
                sides,
                None,
                Some(config.conflict_resolution),
                config.os_junk_files.into(),
                config.answers.clone(),
                move |events, op_id, state| {
                    op_clock.lap("admission, the preview wait, and the journal row");
                    state.note_hidden_links_accepted(config.accept_hidden_links);
                    state.goes_on_from(&config.already_gone, &config.landed_before);
                    let sources = match retain_bound_sources(
                        &*events,
                        &op_id,
                        WriteOperationType::Move,
                        &state,
                        expected_sources.as_ref(),
                        sources,
                    ) {
                        Ok(sources) => sources,
                        Err(ended) => return ended.outcome(),
                    };
                    op_clock.lap("the source binding");
                    // The one read of each source (`preflight.rs`), with what only a move asks
                    // of it: cancellable, and reporting.
                    let mut preflight =
                        Preflight::new(&*events, &op_id, WriteOperationType::Move, &state, sources.len());
                    let mut gathered =
                        gather_move_sources(&sources, &destination, &config.leaves, Some(&mut preflight))?;
                    op_clock.lap("the pre-flight pass");
                    refuse_missing(gathered.iter().map(|source| &source.entry))?;
                    validate_landings_are_distinct(&sources, &config.leaves)?;
                    let asked = sources.len();
                    let going = sources_that_still_go(&state, &config.leaves, sources, &destination, MakesFolders::No)?;
                    if going.len() < asked {
                        let going: HashSet<PathBuf> = going.into_iter().collect();
                        gathered.retain(|source| going.contains(&source.entry.path));
                    }
                    // Guard against moving a folder into itself BEFORE creating anything:
                    // the dest may not exist yet, and the guard resolves it via its nearest
                    // existing ancestor.
                    validate_destination_not_inside_sources(gathered.iter().map(|source| &source.entry), &destination)?;
                    refuse_unholdable_destination(&state.destination_names, &destination)?;
                    // Create the destination folder (and any missing ancestors) when it
                    // doesn't exist, so a move into a brand-new folder just works.
                    ensure_destination_dir(&destination)?;
                    validate_destination_writable(&destination)?;
                    op_clock.lap("the destination checks");
                    move_gathered(op_clock, &*events, &op_id, &state, gathered, &destination, &config)
                },
            )
            .await;
        clock.lap("registering the operation");
        started
    }

    /// Frees the scan preview a local move was handed when the move will rename in
    /// place (`rename_probe.rs`): the same-filesystem engine builds its tree from the
    /// sources and never reads one, so waiting on its walk only delays the rename (#1949).
    /// Asked of the folders holding the sources, before registration, so nothing has
    /// claimed it yet. A hint, ❌ never the engine's choice: a move that turns out to cross
    /// filesystems finds no preview and walks for itself.
    async fn free_preview_a_rename_never_reads(
        &self,
        mut config: WriteOperationConfig,
        sources: &[PathBuf],
        destination: &Path,
    ) -> WriteOperationConfig {
        let Some(preview_id) = config.preview_id.clone() else {
            return config;
        };
        let folders = rename_probe::holding_folders(sources);
        let destination = destination.to_path_buf();
        let renames = self
            .host()
            .runtime()
            .spawn_blocking(move || rename_probe::folders_share_destination_filesystem(&folders, &destination))
            .await
            .unwrap_or(false);
        if renames {
            log::debug!("move renames in place; freeing scan preview {preview_id} it would never read");
            self.cancel_scan_preview(&preview_id);
            config.preview_id = None;
        }
        config
    }

    /// The local half of [`Self::delete_files_start`]: a delete on the local
    /// disk, after the start's archive and routed-path checks.
    pub(super) async fn local_delete_start(
        &self,
        events: Arc<dyn OperationEventSink>,
        sources: Vec<PathBuf>,
        config: WriteOperationConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        let config = config.held_to_its_answers();
        {
            // Local same-`root` delete: no ejectable volume involved.
            let summary = path_summary(&sources, None, config.source_kinds);
            let footprint = Footprint::changing(local_places(&sources));
            self.start_write_operation(
                events,
                WriteOperationType::Delete,
                initiator,
                config.progress_interval_ms,
                vec![],
                vec![LaneKey::new(cmdr_fs::volume::DEFAULT_VOLUME_ID)],
                summary,
                footprint,
                config.preview_id.clone(),
                sources.len() as u64,
                // One side only: a delete has no destination volume.
                None,
                sources
                    .first()
                    .and_then(|first| one_local_side(self.host().volumes(), first)),
                None,
                OsJunkFiles::Include.into(),
                config.answers.clone(),
                move |events, op_id, state| {
                    state.note_hidden_links_accepted(config.accept_hidden_links);
                    // The one read of each source (`preflight.rs`): cancellable, and reporting.
                    let mut preflight =
                        Preflight::new(&*events, &op_id, WriteOperationType::Delete, &state, sources.len());
                    let entries = read_sources(&sources, Some(&mut preflight))?;
                    // An item that's already gone is done (`delete/already_gone.rs`).
                    let split = already_gone::split_local(&state, &*events, &op_id, &sources, &entries);
                    if split.kept.is_empty() && !sources.is_empty() {
                        let gone = split.already_gone;
                        already_gone::complete_all_gone(&state, &*events, &op_id, WriteOperationType::Delete, gone);
                        return Ok(());
                    }
                    // One still there that can't be read refuses the batch, before anything goes.
                    refuse_missing(split.kept.iter().filter_map(|position| entries.get(*position)))?;
                    drop(entries);
                    let sources = split.select(&sources);
                    let events = AlreadyGoneSink::new(&*events, split.already_gone);
                    let sources = match retain_bound_sources(
                        &events,
                        &op_id,
                        WriteOperationType::Delete,
                        &state,
                        expected_sources.as_ref(),
                        sources,
                    ) {
                        Ok(sources) => sources,
                        Err(ended) => return ended.outcome(),
                    };
                    delete_files_with_progress_inner(&events, &op_id, &state, &sources, &config)
                },
            )
            .await
        }
    }

    /// The local half of [`Self::trash_files_start`]: the OS trash, after the
    /// start freed its preview and checked for routed paths.
    pub(super) async fn local_trash_start(
        &self,
        events: Arc<dyn OperationEventSink>,
        sources: Vec<PathBuf>,
        item_sizes: Option<Vec<u64>>,
        config: WriteOperationConfig,
        initiator: Initiator,
        expected_sources: Option<ExpectedSources>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // Finder's one-time prompt is a person's: an agent's trash never asks it.
        let config = config.held_to_its_answers();
        // Trash always targets the local macOS Trash; no ejectable volume involved.
        let summary = path_summary(&sources, None, config.source_kinds);
        let footprint = Footprint::changing(local_places(&sources));
        let finder = crate::delete::trash::FinderFallback::from_config(config.ask_finder_to_trash);
        self.start_write_operation(
            events,
            WriteOperationType::Trash,
            initiator,
            config.progress_interval_ms,
            vec![],
            vec![LaneKey::new(cmdr_fs::volume::DEFAULT_VOLUME_ID)],
            summary,
            footprint,
            None,
            sources.len() as u64,
            // One side only: trash lands in the OS trash of the source's own drive.
            None,
            sources
                .first()
                .and_then(|first| one_local_side(self.host().volumes(), first)),
            None,
            OsJunkFiles::Include.into(),
            config.answers.clone(),
            move |events, op_id, state| {
                // The one read of each source (`preflight.rs`): cancellable, and reporting.
                let mut preflight = Preflight::new(&*events, &op_id, WriteOperationType::Trash, &state, sources.len());
                let entries = read_sources(&sources, Some(&mut preflight))?;
                // An item that's already gone is done (`delete/already_gone.rs`).
                let split = already_gone::split_local(&state, &*events, &op_id, &sources, &entries);
                if split.kept.is_empty() && !sources.is_empty() {
                    let gone = split.already_gone;
                    already_gone::complete_all_gone(&state, &*events, &op_id, WriteOperationType::Trash, gone);
                    return Ok(());
                }
                // One still there that can't be read refuses the batch, before anything goes.
                refuse_missing(split.kept.iter().filter_map(|position| entries.get(*position)))?;
                drop(entries);
                let sources = split.select(&sources);
                let item_sizes = item_sizes.map(|sizes| split.select(&sizes));
                let events = AlreadyGoneSink::new(&*events, split.already_gone);
                let (sources, item_sizes) = match retain_bound_sources_with_sizes(
                    &events,
                    &op_id,
                    WriteOperationType::Trash,
                    &state,
                    expected_sources.as_ref(),
                    sources,
                    item_sizes,
                ) {
                    Ok(kept) => kept,
                    Err(ended) => return ended.outcome(),
                };
                // An agent's trash takes every folder whole, like a rename: it walks them first and
                // refuses on a protected entry the person's yes didn't cover, before anything goes
                // (`crate::carried_protected`).
                if let Some((protected, agreed)) = state.rename_must_not_carry() {
                    let cancelled = || state.intent().is_cancelled();
                    let walking = crate::carried_protected::Walking::Against(agreed);
                    let carried =
                        crate::carried_protected::carried_local(protected, walking, &sources, None, &cancelled)?;
                    if let Some(carried) = carried.into_iter().next() {
                        return Err(carried.refusal());
                    }
                }
                // The originals of a compress: only what's still as it was packed goes
                // (`delete/packed_trash.rs`).
                if let Some(packed_by) = &config.packed_by {
                    let packed_by = OperationId::from_wire(packed_by.as_str());
                    return packed_trash::trash_originals(&events, &op_id, &state, sources, &packed_by, finder);
                }
                trash_files_with_progress(&events, &op_id, &state, &sources, item_sizes.as_deref(), finder)
            },
        )
        .await
    }
}

/// Removes `levels` (deepest first) up to the first one that holds something.
fn take_back_empty(levels: &[PathBuf]) {
    for level in levels {
        if !matches!(remove_local_dir_if_empty(level, &OnDisk), ItemResult::Reversed) {
            return;
        }
    }
}

/// The volume a one-sided local op (a delete, a trash) journals under when it's not the
/// local disk's `root`: the registered volume whose root is the nearest ancestor of
/// `source`, with that root. `None` while `root`'s own root holds `source`, so on a Mac
/// (`root` is `/`) every row keeps naming `root`; on Windows `root` is the system drive
/// alone, and a trash on `D:` journaled under it filed `D:`'s rows under `C:` (#1433).
pub(crate) fn one_local_side(volumes: &dyn OperationVolumes, source: &Path) -> Option<(VolumeId, PathBuf)> {
    let local_root = volumes.get(&root_volume_id());
    if local_root.is_some_and(|root| source.starts_with(&*root.root().wire())) {
        return None;
    }
    source.ancestors().find_map(|ancestor| {
        let (id, _) = volumes.find_by_root(&crate::wire_paths::engine_app(ancestor).ok()?)?;
        (id.as_str() != cmdr_fs::volume::DEFAULT_VOLUME_ID).then(|| (id, ancestor.to_path_buf()))
    })
}

/// Hears whether the handler emitted its own `write-error`, so the safety net stays quiet: a second
/// one is a second WARN, retained failure, and frontend event for one failure. Forwards every
/// event unchanged.
struct ErrorHeard {
    inner: Arc<dyn OperationEventSink>,
    errored: Arc<AtomicBool>,
}

impl SinkDecorator for ErrorHeard {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        self.errored.store(true, Ordering::Relaxed);
        self.inner.emit_error(event);
    }
}

/// A local copy/move writes NEW files it can delete again on rollback
/// (`CopyTransaction` / `MoveTransaction`); a delete or trash has nothing to put
/// back. Only those four reach `start_write_operation`, but the match stays
/// exhaustive so a new operation type has to decide.
fn local_rollback_support(operation_type: WriteOperationType) -> RollbackSupport {
    match operation_type {
        WriteOperationType::Copy | WriteOperationType::Move => RollbackSupport::Supported,
        WriteOperationType::Delete | WriteOperationType::Trash => RollbackSupport::NothingToPutBack,
        WriteOperationType::Rename
        | WriteOperationType::CreateFolder
        | WriteOperationType::CreateFile
        | WriteOperationType::Tag => RollbackSupport::InstantChange,
        WriteOperationType::ArchiveEdit | WriteOperationType::Compress => RollbackSupport::ArchiveRewrite,
        WriteOperationType::Sync => RollbackSupport::Synchronize,
        WriteOperationType::Attributes => RollbackSupport::AttributeChange,
        WriteOperationType::Edit => RollbackSupport::WholeFileSave,
    }
}

/// Lane keys for a local-FS op when the caller didn't supply explicit ones.
/// A pure same-`root` op gets the single `root` lane (where a delete or trash reserves
/// too); a local→removable copy (which carries the ejectable volume's id in `volume_ids`)
/// gets a lane per distinct id. Each id is an opaque whole (no substring parsing).
fn local_lanes(volume_ids: &[VolumeId]) -> Vec<LaneKey> {
    if volume_ids.is_empty() {
        vec![LaneKey::new(cmdr_fs::volume::DEFAULT_VOLUME_ID)]
    } else {
        volume_ids.iter().map(|id| LaneKey::new(id.as_str())).collect()
    }
}
