//! Managed fresh-archive creation: plan source entries, stream one seedless ZIP
//! producer into a tracked destination stage, validate it, then publish it.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic, PathKind};
use std::borrow::Cow;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use cmdr_archive::mutator::{MutationHooks, MutationProgress};

use super::super::OperationEventSink;
use super::super::Operations;
use super::super::manager::{ManagedTaskGuard, OperationDescriptor, OperationSummaryText};
use super::super::packed_originals::{MadeArchive, PackedOriginals, look_at_archive_holding_the_sources};
use super::super::scratch_dir::ScratchDir;
use super::super::state::{WriteOperationState, WriteSettledGuard};
use super::super::summary::volume_items_at;
use super::super::transfer::StagedWrite;
use super::super::transfer::retry::WaitBudget;
use super::super::transfer::staged_write::announce_app_on;
use super::super::transfer::volume::{failed_path_text, label_of};
use super::super::transfer::volume_outage::StartedOn;
use super::super::transfer_tree::{TreeLanding, TreeOrder, from_archive_plan};
use super::super::types::{
    AskedAboutArchive, CompressFormat, CompressSettings, ConflictResolution, WriteOperationError,
    WriteOperationStartResult, WriteOperationType,
};
use super::super::unopenable_archive::may_ask;
use super::edit_error::{EditError, terminal_status};
use super::engine::{EditLeftovers, MutatorHooks, emit_archive_terminal};
use super::fresh_listing::PlanProgress;
use super::fresh_openable::{Asker, settle};
use super::fresh_pipeline::{ProducerRuns, continue_unless, operation_cancelled, pipeline_failure, volume_write_error};
use super::fresh_plan::{FreshPlan, PlannedEntry, plan_sources, validate_aliases};
use super::fresh_publish::{Published, Target, publish_stage};
use super::fresh_rows::CompressRows;
use super::fresh_sidecars::{HeldXattrs, SidecarWork};
use super::fresh_spool::PausableSpoolStream;
use super::fresh_validate::{refuse_unholdable_folder_of, validate_stage};
use super::left_out::LeftOut;
use super::off_thread::off_thread;
use super::outage_wait::{Next, StepError, clear_stage, first_or_again, wait_out};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{
    BackendKind, LaneKey, MutationEvent, StreamLength, StreamWriteProgress, Volume, VolumeError, VolumeId,
    VolumeReadStream, WriteMode,
};
use cmdr_operation_log::types::{ArchiveSubkind, ExecutionStatus, Initiator};

#[allow(
    clippy::too_many_arguments,
    reason = "the managed-operation seam carries both endpoints, lifecycle settings, and journal provenance"
)]
pub(super) async fn start(
    engine: &Operations,
    events: Arc<dyn OperationEventSink>,
    source_volume: Arc<dyn Volume>,
    source_paths: Vec<AppPathBuf>,
    archive_path: AppPathBuf,
    parent_volume_id: String,
    conflict: ConflictResolution,
    progress_interval_ms: u64,
    settings: CompressSettings,
    preview_id: Option<String>,
    net_new: bool,
    initiator: Initiator,
    os_junk: cmdr_fs::os_junk_files::OsJunkFiles,
    answers: Option<crate::types::StartAnswers>,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    // Plain `get`: a new `.zip` lands as a plain file on its parent drive.
    let (dest_volume, dest_lane) = match engine.host().volumes().get(&parent_volume_id) {
        Some(volume) => {
            let lane = volume.lane_key();
            (volume, lane)
        }
        None => (
            crate::local_disk::folder_volume("local", PathBuf::from("/"), engine.host().volume_host().clone())
                as Arc<dyn Volume>,
            LaneKey::new(parent_volume_id.clone()),
        ),
    };
    if !dest_volume.is_writable() {
        return Err(WriteOperationError::ReadOnlyDevice {
            path: failed_path_text(&archive_path),
            device_name: Some(dest_volume.name().to_string()),
            side: super::super::types::ReadOnlySide::Destination,
        });
    }
    validate_aliases(
        &engine.host().runtime(),
        &source_volume,
        &source_paths,
        &dest_volume,
        &archive_path,
    )
    .await?;

    let operation_id = cmdr_operation_log::new_operation_id();
    let registered_source = engine
        .host()
        .volumes()
        .find_by_root(source_volume.root())
        .filter(|(_, registered)| {
            registered.root() == source_volume.root() && registered.lane_key() == source_volume.lane_key()
        });
    let source_volume_id = registered_source
        .as_ref()
        .map_or_else(|| source_volume.lane_key().to_string(), |(id, _)| id.clone());
    let state = Arc::new(
        engine
            .new_operation_state(Duration::from_millis(progress_interval_ms))
            .with_journal_volumes(source_volume_id.clone(), parent_volume_id.clone())
            .leaving_out(os_junk)
            .answering(answers)
            .leaving_out_protected()
            .remembering_originals(settings.remember_originals_on.is_some()),
    );
    let mut lanes = vec![source_volume.lane_key(), dest_lane];
    lanes.dedup();
    let mut volume_ids = vec![parent_volume_id.clone()];
    if let Some((source_id, _)) = registered_source {
        volume_ids.push(source_id);
    }
    volume_ids.sort();
    volume_ids.dedup();
    let summary_source = source_paths.first().and_then(|path| label_of(path));
    let descriptor = OperationDescriptor {
        operation_id: operation_id.clone(),
        operation_type: WriteOperationType::Compress,
        lanes,
        volume_ids,
        summary: OperationSummaryText {
            source: summary_source,
            destination: Some(failed_path_text(&archive_path)),
            // The archive is where the items go, so the row reads "→ ~/x.zip".
            items: Some(volume_items_at(
                &*source_volume,
                &source_paths,
                None,
                Some((&*dest_volume, &*archive_path)),
            )),
        },
        // A new archive is this op's own file, so a rollback removes it; compressing
        // over an existing one is the same all-or-nothing rewrite as any zip edit.
        rollback_support: if net_new {
            crate::types::RollbackSupport::Supported
        } else {
            crate::types::RollbackSupport::ArchiveRewrite
        },
        preview_id,
        reverses: None,
    };

    let op_id_for_task = operation_id.clone();
    let state_for_task = Arc::clone(&state);
    let events_for_task = Arc::clone(&events);
    let deferred = move |ops: Operations| {
        Box::pin(async move {
            let op_id = op_id_for_task;
            let state = state_for_task;
            let events = events_for_task;
            let task_guard = ManagedTaskGuard::new(ops.manager(), op_id.clone());
            let settle_volume = (parent_volume_id != "root").then(|| parent_volume_id.clone());
            let _settled = WriteSettledGuard::new(
                Arc::clone(&events),
                op_id.to_string(),
                WriteOperationType::Compress,
                settle_volume,
            )
            .reporting_skips(&state.skips);
            // What the source keeps warm for this transfer, held until it settles
            // (`Volume::hold_for_transfer`).
            let _source_hold = source_volume.hold_for_transfer();
            let preview = ops.manager().claimed_preview_of(&op_id);

            if super::super::scan_bridge::await_claimed_preview(
                &ops,
                &*events,
                &op_id,
                WriteOperationType::Compress,
                &state,
            )
            .await
            .stopped()
            {
                task_guard.disarm();
                ops.manager().on_settled(&op_id);
                return;
            }

            let counted_before = preview.and_then(|id| files_the_dialog_counted(&state, &id, &source_paths));
            super::super::journal::open_compress_op(
                state.scope(),
                &op_id,
                initiator,
                &source_volume_id,
                &parent_volume_id,
                source_paths.len() as u64,
            );
            // What left while this waited its turn is told, and the rest goes on (`queued_sources.rs`).
            let source_paths = match crate::source_binding::retain_bound_sources_on(
                source_volume.as_ref(),
                &*events,
                op_id.as_str(),
                WriteOperationType::Compress,
                &state,
                None,
                source_paths,
            )
            .await
            {
                Ok(kept) => kept,
                // Its terminal event is out.
                Err(ended) => {
                    let status = super::super::journal::execution_status_from_error(ended.outcome().as_ref().err());
                    super::super::journal::finalize_archive_op(
                        state.scope(),
                        ArchiveSubkind::Compress,
                        net_new,
                        status,
                        &state.endings,
                    );
                    task_guard.disarm();
                    ops.manager().on_settled(&op_id);
                    return;
                }
            };
            let hooks = Arc::new(MutatorHooks::new(
                Arc::clone(&state),
                Arc::clone(&events),
                op_id.to_string(),
                WriteOperationType::Compress,
                Duration::from_millis(progress_interval_ms),
            ));
            if let Some(files) = counted_before {
                hooks.counted_before(files);
            }
            let asker = Asker {
                manager: Arc::clone(ops.manager()),
                events: Arc::clone(&events),
                state: Arc::clone(&state),
                operation_id: op_id.to_string(),
                may_ask: may_ask(&state, initiator),
                moves_originals: settings.remember_originals_on.is_some(),
            };
            let outcome = run(
                Arc::clone(&source_volume),
                source_paths,
                Target {
                    volume: Arc::clone(&dest_volume),
                    archive_path: archive_path.clone(),
                    replace_existing: !net_new,
                },
                conflict,
                Arc::clone(&hooks),
                settings,
                &asker,
            )
            .await;
            let execution_status = terminal_status(&outcome);
            // A person who was asked may have settled for a zip under another name.
            let (left_out, packed, asked, (archive_path, net_new), outcome) = match outcome {
                Ok(ran) => (ran.left_out, ran.packed, ran.asked, ran.made, Ok(())),
                Err(ended) => (LeftOut::default(), None, None, (archive_path, net_new), Err(ended)),
            };
            let final_progress = hooks.latest_progress();
            if execution_status == ExecutionStatus::Done {
                left_out.settle_beside(&final_progress, &state);
                // Split by the app path: Windows' `Path` read a POSIX server's `a\\b.zip` as
                // `b.zip` in a folder `a`.
                let archive_app: &AppPath = &archive_path;
                let parent = archive_app.parent().map(notified_parent);
                if let (Some(parent), Some(name)) = (parent, label_of(archive_app)) {
                    dest_volume
                        .notify_mutation(
                            &VolumeId::from_wire(parent_volume_id.as_str()),
                            &parent,
                            if net_new {
                                MutationEvent::Created(name)
                            } else {
                                MutationEvent::Modified(name)
                            },
                        )
                        .await;
                }
                let meta = dest_volume.get_metadata(archive_app).await.ok();
                // Before the terminal event, which starts the delete that asks for it.
                if let Some(mut packed) = packed {
                    packed.went_into(MadeArchive::new(&parent_volume_id, archive_app, meta.as_ref()));
                    state.scope().stores().packed_originals().keep(op_id.as_str(), packed);
                }
                super::super::journal::record_compress_archive(
                    state.scope(),
                    &parent_volume_id,
                    &archive_path,
                    meta.as_ref()
                        .and_then(|entry| entry.size)
                        .and_then(|size| i64::try_from(size).ok()),
                    meta.as_ref()
                        .and_then(|entry| entry.modified_at)
                        .and_then(|time| i64::try_from(time).ok()),
                    net_new,
                );
            }
            super::super::journal::finalize_archive_op(
                state.scope(),
                ArchiveSubkind::Compress,
                net_new,
                execution_status,
                &state.endings,
            );
            emit_archive_terminal(
                events.as_ref(),
                &state,
                op_id.as_str(),
                WriteOperationType::Compress,
                outcome,
                EditLeftovers::of(&state, &parent_volume_id, None)
                    .leaving_out(&left_out)
                    .without_reaching(&state, [])
                    .having_asked(asked),
                &final_progress,
            );
            task_guard.disarm();
            ops.manager().on_settled(&op_id);
        }) as Pin<Box<dyn Future<Output = ()> + Send>>
    };
    engine.manager().spawn_managed(descriptor, state, Box::new(deferred));
    Ok(WriteOperationStartResult {
        operation_id: operation_id.to_string(),
        operation_type: WriteOperationType::Compress,
    })
}

async fn run(
    source_volume: Arc<dyn Volume>,
    source_paths: Vec<AppPathBuf>,
    mut target: Target,
    conflict: ConflictResolution,
    hooks: Arc<MutatorHooks>,
    mut settings: CompressSettings,
    asker: &Asker,
) -> Result<Ran, EditError> {
    let state = Arc::clone(&asker.state);
    refuse_unholdable_folder_of(&target.archive_path, &target.volume, &state).await?;
    let report_walk = |tick: PlanProgress<'_>| hooks.emit_scan_progress(tick, Some(tick.current_dir), false);
    let read_from = crate::rt::wall_now();
    let source_archive =
        look_at_archive_holding_the_sources(&state, settings.remember_originals_on.as_deref(), &source_paths).await;
    let plan = plan_sources(
        &source_volume,
        &source_paths,
        conflict,
        &state,
        &*asker.events,
        &asker.operation_id,
        &target.archive_path,
        &report_walk,
    )
    .await?;
    let plan = Arc::new(plan);
    let openable = settle(&plan, &mut settings, &mut target, asker).await?;
    // Through the mount of a share, replacing a link writes over the archive it leads to.
    if target.replace_existing {
        let volume_id = state.dest_volume_id().unwrap_or(cmdr_fs::volume::DEFAULT_VOLUME_ID);
        let replaced = std::slice::from_ref(&target.archive_path);
        crate::share_links::refuse_picked_links(&state, volume_id, &*target.volume, replaced)
            .await
            .map_err(EditError::Op)?;
    }
    // Before the packing, so a big list drains to the journal while the bytes stream. A
    // compress that replaces an archive is never undone, so its originals serve nobody.
    if !target.replace_existing
        && let Some((source_volume_id, _)) = &state.journal_volumes
    {
        super::super::journal::record_packed_originals(
            state.scope(),
            source_volume_id,
            plan.entries.iter().map(PlannedEntry::packed_original),
        );
    }
    // The plan's entries are the compress's rows: entry names are already
    // relative to the selection's parent. Each entry's row pairs with the
    // entry index `produce` reports (`CompressRows`).
    // A tree bug builds none: no rows, and the compress runs as it would without them.
    let (tree, entry_rows) = {
        let (plan, order) = (Arc::clone(&plan), TreeOrder::active(state.scope().host()));
        off_thread(&state, &target.archive_path, move |_| {
            from_archive_plan(
                plan.entries
                    .iter()
                    .map(|entry| (entry.name.as_str(), entry.is_directory, entry.size)),
                &order,
            )
        })
        .await?
        .unzip()
    };
    state.transfer_tree.install(tree, TreeLanding::nowhere());
    let rows = CompressRows::new(
        state.transfer_tree.reporter(),
        entry_rows
            .unwrap_or_default()
            .into_iter()
            .zip(plan.entries.iter().map(|entry| entry.is_directory))
            .collect(),
    );
    let planned_dirs = plan.entries.iter().filter(|entry| entry.is_directory).count();
    hooks.emit_scan_progress(
        PlanProgress {
            files: plan.entries.len() - planned_dirs,
            dirs: planned_dirs,
            bytes: plan.source_bytes,
            current_dir: &target.archive_path,
        },
        None,
        true,
    );
    // A 7z needs `Seek` (its start header is written last), so it always goes
    // through the local spool, whatever the destination.
    let direct = settings.format == CompressFormat::Zip
        && matches!(
            target.volume.backend_kind(),
            BackendKind::Local | BackendKind::Smb | BackendKind::Sftp | BackendKind::Adb
        )
        && target.volume.supports_unknown_length_writes();
    if !direct {
        hooks.number_steps_as_zip_then_upload();
    }
    let readers = settings.sidecars;
    let runs = ProducerRuns {
        state: Arc::clone(&state),
        hooks: Arc::clone(&hooks),
        rows: Arc::new(rows),
        total_entries: plan.entries.len(),
        total_bytes: plan.source_bytes,
        settings,
        sidecars: SidecarWork {
            readers,
            names: openable.sidecar_names(),
            held: (state.remembers_originals && !openable.made_anyway()).then(HeldXattrs::default),
        },
        openable,
    };
    state.endings.plan(runs.total_entries, runs.total_bytes);
    MutationHooks::on_progress(
        &*hooks,
        MutationProgress {
            entries_total: runs.total_entries,
            entries_changed: runs.total_entries,
            bytes_total: runs.total_bytes,
            ..Default::default()
        },
    );

    if direct {
        produce_direct(&plan, &target, &state, &runs).await?;
    } else {
        produce_via_spool(&plan, &target, &state, &hooks, &runs).await?;
    }
    // Not when the sidecars put it past the limit on the way, either.
    let held = runs.sidecars.held.as_ref().filter(|_| !runs.openable.made_anyway());
    let packed = held.map(|held| {
        let held = held.lock_ignore_poison();
        let mut packed = PackedOriginals::of(
            &*source_volume,
            state.os_junk,
            read_from,
            source_archive,
            plan.entries
                .iter()
                .enumerate()
                .map(|(index, entry)| (entry.packed_original(), held.get(&index).copied())),
        );
        for &index in &*plan.grown.lock_ignore_poison() {
            packed.holds_only_the_start_of(&plan.entries[index].original);
        }
        packed
    });
    Ok(Ran {
        left_out: plan.left_out.clone(),
        packed,
        asked: runs.openable.asked(),
        made: (target.archive_path, !target.replace_existing),
    })
}

/// How many files the dialog's count found, when it finished, and lets go of the rest of what it
/// found: the walk reads everything again (`DETAILS.md` § "Compress"), and a big selection's
/// count takes a lot of memory.
fn files_the_dialog_counted(state: &WriteOperationState, preview_id: &str, source_paths: &[AppPathBuf]) -> Option<u64> {
    let stores = state.scope().stores();
    let counted = stores
        .previews()
        .take_cached_transfer_scan_at(preview_id, source_paths, state.os_junk)?;
    let files = counted.file_count as u64;
    // Freeing millions of rows takes a while too.
    drop(state.scope().host().runtime().spawn_blocking(move || drop(counted)));
    Some(files)
}

/// How a compress that published its archive went.
struct Ran {
    left_out: LeftOut,
    /// What it packed, when it will move its sources. ❗ `None` for an archive Cmdr can't open
    /// too: nothing read it back in full, so a delete that names this compress keeps them all.
    packed: Option<PackedOriginals>,
    /// How it went on after asking about its archive.
    asked: Option<AskedAboutArchive>,
    /// The archive it made, and whether that was a new one.
    made: (AppPathBuf, bool),
}

/// Generates the archive straight into a tracked stage on the destination,
/// validates it there, and publishes it.
///
/// A dropped share (the destination, or a remote source) is waited for: the
/// producer can't resume mid-stream, so once the share is back the stage goes
/// and the plan runs again into a fresh one. A publish the drop cut off settles
/// first ([`publish_stage`]), and runs the plan again only when nothing proves
/// it published.
async fn produce_direct(
    plan: &FreshPlan,
    target: &Target,
    state: &Arc<WriteOperationState>,
    runs: &ProducerRuns,
) -> Result<(), EditError> {
    let dest_volume = &target.volume;
    let volumes = [&plan.source_volume, dest_volume];
    let budget = WaitBudget::new();
    loop {
        let started_on = StartedOn::now(&volumes);
        let stage = begin_stage(
            state,
            dest_volume.as_ref(),
            &target.archive_path,
            target.replace_existing,
        );
        let stage_path = stage.target_app().to_owned();
        let end = runs
            .produce_into(plan, Arc::clone(dest_volume), stage_path.clone())
            .await;
        let checked = match (&end.written, &end.produced) {
            (Ok(written), Ok(produced)) => {
                let written = *written;
                validate_stage(
                    dest_volume,
                    &stage_path,
                    written,
                    *produced,
                    runs.openable.reads_back_as(plan),
                    runs.read_back(),
                )
                .await
                .map(|()| written)
            }
            _ => Err(pipeline_failure(end, plan, &stage_path, state)),
        };
        let written = match checked {
            Ok(written) => written,
            Err(failed) => {
                let next = wait_out(state, failed, &volumes, &started_on, &budget, &target.archive_path).await;
                // The stage goes once the share can take the delete, so after
                // the wait; one it can't take stays recorded for the sweep.
                clear_stage(state, stage, dest_volume, &next).await;
                match next {
                    Next::Again => continue,
                    Next::Stop(ended) => return Err(ended),
                }
            }
        };
        if state.stop_or_park_async().await {
            stage.abandon(dest_volume).await;
            return Err(EditError::Cancelled);
        }
        match publish_stage(stage, target, written, state, &budget).await {
            Published::Yes => return Ok(()),
            Published::RunAgain => continue,
            Published::Ended(ended) => return Err(ended),
        }
    }
}

/// Generates the archive into a private local spool, validates it there, then
/// uploads it to a tracked stage on the destination, validates that, and
/// publishes it.
///
/// A dropped remote source re-runs the plan into the spool. A dropped
/// destination uploads the spool again once it's back, ❌ without producing
/// the archive again; a publish the drop cut off settles first.
async fn produce_via_spool(
    plan: &FreshPlan,
    target: &Target,
    state: &Arc<WriteOperationState>,
    hooks: &Arc<MutatorHooks>,
    runs: &ProducerRuns,
) -> Result<(), EditError> {
    let archive_path = &target.archive_path;
    let seven_z = runs.format() == CompressFormat::SevenZ;
    let scratch = ScratchDir::new("cmdr-fresh-zip").map_err(|error| io_write_error(archive_path, error))?;
    // allowed-std-join: the local scratch dir
    let spool_full = scratch.path().join(if seven_z { "archive.7z" } else { "archive.zip" });
    // The spool as the spool volume addresses it: the OS spelled it, so it reads at the
    // native row door, its text kept as given.
    let spool_path = crate::wire_paths::os_reported(&spool_full).ok_or_else(|| {
        io_write_error(
            archive_path,
            std::io::Error::other("the scratch folder has no path the local disk reads"),
        )
    })?;
    let spool_volume: Arc<dyn Volume> = crate::local_disk::folder_volume(
        "fresh-zip-spool",
        scratch.path().to_path_buf(),
        state.scope().host().volume_host().clone(),
    );
    let source_volumes = [&plan.source_volume];
    let budget = WaitBudget::new();
    let produced = loop {
        let started_on = StartedOn::now(&source_volumes);
        // A run after an outage starts on an empty spool: the producer writes
        // it `CreateNew`.
        if let Err(error) = cmdr_fs::disk::remove_file(&spool_full)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(io_write_error(&spool_path, error));
        }
        let end = if seven_z {
            runs.produce_7z_into(plan, spool_full.clone()).await
        } else {
            runs.produce_into(plan, Arc::clone(&spool_volume), spool_path.clone())
                .await
        };
        let failed = match (&end.written, &end.produced) {
            (Ok(written), Ok(produced)) => {
                match validate_stage(
                    &spool_volume,
                    &spool_path,
                    *written,
                    *produced,
                    runs.openable.reads_back_as(plan),
                    runs.read_back(),
                )
                .await
                {
                    Ok(()) => break *produced,
                    Err(failed) => failed,
                }
            }
            _ => pipeline_failure(end, plan, &spool_path, state),
        };
        match wait_out(state, failed, &source_volumes, &started_on, &budget, archive_path).await {
            Next::Again => {}
            Next::Stop(ended) => return Err(ended),
        }
    };

    let dest_volume = &target.volume;
    let dest_volumes = [dest_volume];
    loop {
        let started_on = StartedOn::now(&dest_volumes);
        let stage = begin_stage(state, dest_volume.as_ref(), archive_path, target.replace_existing);
        let stage_path = stage.target_app().to_owned();
        let uploading = upload_spool(
            &spool_volume,
            &spool_path,
            &stage,
            dest_volume,
            produced,
            state,
            hooks,
            runs,
        );
        let checked = match first_or_again(state, &budget, uploading).await? {
            Ok(uploaded) => validate_stage(
                dest_volume,
                &stage_path,
                uploaded,
                produced,
                runs.openable.reads_back_as(plan),
                runs.read_back(),
            )
            .await
            .map(|()| uploaded),
            Err(failed) => Err(failed),
        };
        let uploaded = match checked {
            Ok(uploaded) => uploaded,
            Err(failed) => {
                let next = wait_out(state, failed, &dest_volumes, &started_on, &budget, archive_path).await;
                clear_stage(state, stage, dest_volume, &next).await;
                match next {
                    Next::Again => continue,
                    Next::Stop(ended) => return Err(ended),
                }
            }
        };
        if state.stop_or_park_async().await {
            stage.abandon(dest_volume).await;
            return Err(EditError::Cancelled);
        }
        match publish_stage(stage, target, uploaded, state, &budget).await {
            Published::Yes => return Ok(()),
            Published::RunAgain => continue,
            Published::Ended(ended) => return Err(ended),
        }
    }
}

/// Uploads the validated spool to the stage on its known-length axis.
#[allow(
    clippy::too_many_arguments,
    reason = "one upload of the spool: both ends, the stage, its size, and the progress it reports"
)]
async fn upload_spool(
    spool_volume: &Arc<dyn Volume>,
    spool_path: &AppPath,
    stage: &StagedWrite,
    dest_volume: &Arc<dyn Volume>,
    produced: u64,
    state: &Arc<WriteOperationState>,
    hooks: &Arc<MutatorHooks>,
    runs: &ProducerRuns,
) -> Result<u64, StepError> {
    let stream = spool_volume
        .open_read_stream(spool_path)
        .await
        .map_err(|error| StepError::Ended(volume_read_error(spool_path, error)))?;
    let stream: Box<dyn VolumeReadStream> = Box::new(PausableSpoolStream {
        inner: stream,
        state: Arc::clone(state),
    });
    let cancellation = runs.cancellation();
    let transfer_observer = hooks.remote_progress_observer();
    transfer_observer(super::remote_tail::RemoteCommitProgress::Transferring {
        bytes_done: 0,
        bytes_total: produced,
    });
    let callback = |tick: StreamWriteProgress| {
        if tick.bytes_written >= produced {
            transfer_observer(super::remote_tail::RemoteCommitProgress::Finishing);
        } else {
            transfer_observer(super::remote_tail::RemoteCommitProgress::Transferring {
                bytes_done: tick.bytes_written,
                bytes_total: produced,
            });
        }
        continue_unless(&cancellation)
    };
    let stage_path = stage.target_app();
    let written = match dest_volume
        .write_from_stream(
            stage_path,
            WriteMode::CreateNew,
            StreamLength::Known(produced),
            stream,
            &callback,
        )
        .await
    {
        // The stage's device barrier before it's reported whole
        // (`Volume::flush_writes`; nothing on a remote backend).
        Ok(written) => dest_volume.flush_writes().await.map(|()| written),
        Err(error) => Err(error),
    };
    match written {
        Ok(written) => {
            transfer_observer(super::remote_tail::RemoteCommitProgress::Finishing);
            Ok(written.bytes)
        }
        // Classify without parking: a paused op whose upload failed reports
        // that failure now, not after someone presses Resume.
        Err(_) if operation_cancelled(state) => Err(StepError::Ended(EditError::Cancelled)),
        Err(error) => Err(StepError::fault(error.clone(), volume_write_error(stage_path, error))),
    }
}

/// Stages the archive on its destination, announcing the archive and its temp
/// before either exists.
fn begin_stage(
    state: &Arc<WriteOperationState>,
    dest_volume: &dyn Volume,
    archive_path: &AppPath,
    replace_existing: bool,
) -> StagedWrite {
    let archive = announce_app_on(state.scope().host(), dest_volume, archive_path);
    StagedWrite::begin_generated(state, dest_volume, archive, replace_existing)
}

fn volume_read_error(path: &AppPath, error: VolumeError) -> EditError {
    EditError::Op(WriteOperationError::ReadError {
        path: failed_path_text(path),
        message: cmdr_fs::error_detail::ErrorDetail::of(error),
    })
}

fn io_write_error(path: &AppPath, error: std::io::Error) -> EditError {
    EditError::Op(super::super::error_classification::classify_io_error(
        &error,
        failed_path_text(path),
    ))
}

/// The folder a new archive's change is told to: its parent, or for an archive at a scheme
/// root the root without its trailing `/` (`sftp://h`, the spelling the panes were always
/// told, read at the listed-row door, which keeps it as given).
fn notified_parent(parent: &AppPath) -> Cow<'_, AppPath> {
    if !(parent.is_root() && parent.kind() == PathKind::Scheme) {
        return Cow::Borrowed(parent);
    }
    let text = parent.wire();
    match AppPath::from_listed_row(text.trim_end_matches('/')) {
        Ok(trimmed) => Cow::Owned(trimmed.into_owned()),
        Err(_) => Cow::Borrowed(parent),
    }
}

#[cfg(test)]
#[path = "fresh_compress_outage_tests.rs"]
mod outage_tests;
#[cfg(test)]
#[path = "fresh_compress_tests.rs"]
mod tests;
