//! Copy/move INTO a zip: the routing entry, source materialization (a remote
//! source is streamed into a scratch dir first, a local one is used in place),
//! and the managed-op driver that plans (`copy_into_plan.rs`) and applies inside
//! the op — against the real archive for a LOCAL parent, or the pulled-local
//! working copy for a REMOTE one.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use super::super::OperationEventSink;
use super::super::endings::NotLanded;
use super::super::held_by_archive::{HeldByArchive, PackedSource};
use super::super::manager::{ManagedTaskGuard, OperationDescriptor, OperationSummaryText};
use super::super::out_of_reach::note_unreached_paths;
use super::super::scratch_dir::ScratchDir;
use super::super::state::{WriteOperationState, WriteSettledGuard};
use super::super::transfer::left_in_source::LeftInSource;
use super::super::transfer::originals_progress::OriginalsProgress;
use super::super::transfer::volume::{
    CarriedSource, LeftInside, Pulled, Removals, Sparing, Swept, failed_path_text, label_of, leftover_folder_name,
    pull_path_to_local, source_not_removed, stamp_source, sweep_carried_source,
};
use super::super::types::ReadOnlySide;
use super::super::types::{
    ConflictResolution, TransferLeaves, WriteOperationError, WriteOperationStartResult, WriteOperationType,
};
use super::copy_into_plan::{CopyInto, Walked, build_copy_into_changeset, build_copy_into_changeset_interactive};
use super::edit_error::{EditError, terminal_status};
use super::engine::{EditLeftovers, MutatorHooks, emit_archive_terminal, run_managed_edit, settle_copied_in};
use super::fresh_listing::PlanProgress;
use super::opened_zip::{apply_edit, open_for_edit, still_the_same};
use super::routing::{archive_and_inner, ensure_archive_writable, normalize_inner_path, read_only_error};
use cmdr_archive::mutator::AttributesPrint;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{LaneKey, Volume, VolumeError};
use cmdr_operation_log::types::{ArchiveSubkind, ExecutionStatus, SkipReason};

impl crate::Operations {
    /// Routes a copy/move INTO a zip (a source dropped onto an archive destination)
    /// to the managed edit driver as a SINGLE `{ add + mkdir }` changeset — the whole
    /// transfer becomes one archive rewrite, not one per file.
    ///
    /// The SOURCE may be LOCAL or REMOTE. A local-FS source gives real filesystem
    /// paths the changeset walks directly. A REMOTE source (MTP / SMB) has no local
    /// path, so its subtree is streamed into a scratch dir inside the op first, and
    /// the ordinary local ingest then runs against the pulled bytes (see
    /// [`materialize_sources`]). The archive PARENT is a separate axis: local or
    /// remote, `run_managed_edit` handles it independently, so all four
    /// source×parent combinations work.
    ///
    /// Conflicts (an added inner path that already exists) are resolved
    /// non-interactively from `conflict` against the archive's index (Skip drops the
    /// add; Overwrite deletes the existing entry then adds; Rename picks a unique
    /// name; Stop fails with `DestinationExists`; the conditional policies compare
    /// size/mtime). `source_paths` are relative to the source volume root, as
    /// `copy_between_volumes` passes them. For a MOVE, the top-level sources are
    /// deleted after the commit — but only when nothing was skipped, so a partial
    /// (conflict-skipped) move never deletes a source whose bytes didn't land.
    #[cfg(any(test, feature = "testing"))]
    #[allow(
        clippy::too_many_arguments,
        reason = "the cross-volume→archive seam threads the source handle, paths, dest, parent id, and policy; a struct would just shuffle them"
    )]
    pub async fn route_archive_copy_into(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume: Arc<dyn Volume>,
        source_paths: Vec<PathBuf>,
        dest_full_path: PathBuf,
        parent_volume_id: String,
        conflict: ConflictResolution,
        progress_interval_ms: u64,
        is_move: bool,
        compression_level: Option<i64>,
        preview_id: Option<String>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // A copy/move INTO an existing archive is a user-initiated zip-inner edit —
        // journaled but not rollbackable in v1. An MCP-initiated into-archive edit
        // supplies its own provenance via [`Self::route_archive_copy_into_with_provenance`]
        // (as compress does); this convenience wrapper defaults to `user`.
        // A test hands its paths as `std::path` values, read as the app paths they name; a
        // relative zip path names a place on the zip's parent volume (a share suite's `dir/a.zip`),
        // anchored under its root as a remote volume read the relative text.
        let dest = crate::testing::app_path_of(&dest_full_path);
        let dest = match self.host().volumes().get(&parent_volume_id) {
            Some(parent) if !dest.is_canonical() => {
                cmdr_fs::volume::anchor_at_root(parent.root(), &dest.wire()).unwrap_or_else(|_| dest.clone())
            }
            _ => dest,
        };
        self.route_archive_copy_into_with_provenance(
            events,
            source_volume,
            crate::testing::app_paths_of(&source_paths),
            dest,
            parent_volume_id,
            conflict,
            progress_interval_ms,
            is_move,
            compression_level,
            preview_id,
            super::super::journal::ArchiveProvenance::edit(cmdr_operation_log::types::Initiator::User),
            TransferLeaves::default(),
            false,
        )
        .await
    }

    /// Routes a transfer into an archive with explicit [`ArchiveProvenance`](super::super::journal::ArchiveProvenance), so
    /// the compress driver can supply `subkind = compress` + the net-new flag the
    /// journal can't derive.
    #[allow(
        clippy::too_many_arguments,
        reason = "same seam as route_archive_copy_into plus provenance"
    )]
    pub(crate) async fn route_archive_copy_into_with_provenance(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume: Arc<dyn Volume>,
        source_paths: Vec<AppPathBuf>,
        dest_full_path: AppPathBuf,
        parent_volume_id: String,
        conflict: ConflictResolution,
        progress_interval_ms: u64,
        is_move: bool,
        compression_level: Option<i64>,
        preview_id: Option<String>,
        prov: super::super::journal::ArchiveProvenance,
        leaves: TransferLeaves,
        accept_hidden_links: bool,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // A LOCAL source volume's root — `Some` skips the pull (the changeset walks
        // real paths); `None` (a remote source) triggers the in-op pull-to-scratch.
        let src_local_root = source_volume.local_path();

        // Confirmation already happened at the routing site (`dest_resolved.is_archive`
        // from the async, parent-aware `resolve`), so a pure string split is enough
        // here — and it works for a REMOTE dest zip, where the `std::fs` confirm would
        // wrongly return `None`.
        let (archive_path, dest_inner) = archive_and_inner(&dest_full_path)
            .ok_or_else(|| read_only_error(&dest_full_path, ReadOnlySide::Destination))?;
        ensure_archive_writable(self.host(), &parent_volume_id, &archive_path, ReadOnlySide::Destination).await?;
        // A destination folder whose name isn't text is no folder of the zip.
        let dest_inner = normalize_inner_path(&dest_inner).ok_or_else(|| WriteOperationError::DestinationNotFound {
            path: failed_path_text(&dest_full_path),
        })?;

        // Materialize sources AND plan+apply inside the managed op. The pull (remote
        // source) streams into a scratch dir; then the changeset is planned against
        // the working copy — the real archive for a LOCAL parent, or the pulled-local
        // copy for a REMOTE one. Planning must NOT run up front against `archive_path`:
        // for a REMOTE parent that path has no local file, so `LocalFileSource::open`
        // fails (MTP) or opens the OS mount the design routes around (direct SMB, hang
        // risk). A pre-resolved policy resolves non-interactively; Stop prompts per
        // file (the op is registered, so `resolve_write_conflict(op_id)` reaches the
        // oneshot).
        self.archive_copy_into_start(
            events,
            source_volume,
            source_paths,
            src_local_root,
            archive_path,
            dest_inner,
            parent_volume_id,
            conflict,
            is_move,
            progress_interval_ms,
            compression_level,
            preview_id,
            prov,
            leaves,
            accept_hidden_links,
        )
        .await
    }
}

/// What the zip got of each item's xattrs, by where the edit read the item.
type InTheZip = HashMap<PathBuf, AttributesPrint>;

/// The sources materialized as LOCAL paths the changeset walk and mutator read
/// with `std::fs`. A local source volume is already local (no pull, no scratch);
/// a remote one is streamed into a scratch dir whose guard lives for the whole
/// op. For a MOVE, `carried` records what each ORIGINAL looked like before it was
/// read, so the removal after the commit takes the real user files, and only
/// the ones this move carried.
struct MaterializedSources {
    /// Absolute LOCAL paths, one per top-level source, in the caller's order.
    /// What the changeset walks and the mutator reads via `AddSource::LocalPath`.
    absolute: Vec<PathBuf>,
    /// The volume holding the originals, local or remote.
    source_volume: Arc<dyn Volume>,
    /// Each original's volume-relative path and what the move carried out of it.
    /// Empty on a copy, which removes nothing.
    carried: Vec<(AppPathBuf, CarriedSource)>,
    /// What the pull left out: a source whose name the zip can't take, or one that has no
    /// contents (a link whose target is gone), or as many such items inside a folder. A move
    /// then deletes no original.
    left_out: LeftInside,
    /// By a path in `absolute` or below one. Empty until the edit of a move is in place.
    in_the_zip: InTheZip,
    /// Keeps the pulled copies alive for the op; `None` for a local source.
    _scratch: Option<ScratchDir>,
}

/// How removing the originals ended, once the zip held them all.
enum OriginalsAfter {
    /// It went through every one (none, for a copy): what had to stay in the source.
    Removed(LeftInSource),
    /// A Cancel stopped it: how many originals still stand, whole or in part. The
    /// zip keeps everything.
    StillInPlace(u32),
}

impl MaterializedSources {
    /// Removes the ORIGINAL sources after an into-archive MOVE's rewrite durably
    /// commits (the move invariant: never delete a source before its bytes are
    /// safe). Removes exactly what the move carried, from the ledger stamped
    /// before the read, ❌ never the tree as it stands now: a file saved over or
    /// added in the source meanwhile exists only there, so it stays and the
    /// answer counts it. So does an original that wears something the archive
    /// doesn't hold, by what it wears right before it would go (#2311).
    ///
    /// A source that refuses to go (after the sweep waited out a dropped share)
    /// stops the sweep with `SourceNotRemoved`, exactly as a plain cross-volume
    /// move's does (`transfer/volume/held_sweeps.rs`): the edit committed, so
    /// the item is in both places, nothing is lost, and the person hears that
    /// rather than "moved" (#1695). The sources after it stay too.
    ///
    /// A Cancel stops it at the next delete, inside a folder too (#2277): "Cancel is
    /// not Rollback", so nothing goes after it and nothing comes back out of the
    /// zip. A Pause holds it at the same places.
    /// `landed_in` is the archive the copies went into.
    async fn delete_originals(
        &self,
        events: &dyn OperationEventSink,
        operation: (&str, WriteOperationType),
        state: &Arc<WriteOperationState>,
        landed_in: &AppPath,
    ) -> Result<OriginalsAfter, WriteOperationError> {
        let mut left = LeftInSource::default();
        // Nothing was left out, so the two lists pair up.
        let sources = self.carried.iter().zip(&self.absolute);
        let held = HeldByArchive::new(
            state,
            &self.in_the_zip,
            sources.map(|((original, carried), read_at)| PackedSource {
                original: original.clone(),
                read_at: read_at.clone(),
                is_folder: matches!(carried, CarriedSource::Folder(_)),
            }),
        );
        let nothing_skipped = HashSet::new();
        // The originals already gone through that still stand, for something in them had to stay.
        let mut spared = 0;
        // A stage of its own: the rewrite left the bar full, and all of this is still ahead.
        let mut progress = OriginalsProgress::open(events, state, operation, 0, self.carried.len());
        for (done, (path, carried)) in self.carried.iter().enumerate() {
            let swept = sweep_carried_source(
                state,
                &self.source_volume,
                path,
                carried,
                Sparing {
                    held: Some(&held),
                    skipped: &nothing_skipped,
                    locked: &crate::locked_sources::LockedPlan::none(),
                },
                // A zip edit has no undo, so nothing asks which files went.
                &Removals::default(),
            )
            .await
            .map_err(|e| {
                // `e.path` is the item that actually refused (a leaf inside
                // `path` when the source is a tree), the one the report names.
                log::warn!(
                    target: "archive_edit",
                    "couldn't remove {} of moved source {}: {}",
                    LogPrivate::path(&e.path),
                    LogPrivate::path(path),
                    LogError(&e.error)
                );
                source_not_removed(&e.path, landed_in, e.error)
            })?;
            let Swept::Through(kept) = swept else {
                let still_in_place = spared + (self.carried.len() - done);
                return Ok(OriginalsAfter::StillInPlace(
                    u32::try_from(still_in_place).unwrap_or(u32::MAX),
                ));
            };
            spared += usize::from(kept.appeared + kept.changed + kept.unproven + kept.unreached + kept.not_held > 0);
            left.note_packed(
                leftover_folder_name(path, matches!(carried, CarriedSource::Folder(_))),
                kept.appeared,
                kept.changed,
                kept.unproven,
                kept.not_held,
            );
            progress.tick(done + 1, || label_of(path));
        }
        progress.close(self.carried.len());
        Ok(OriginalsAfter::Removed(left))
    }
}

/// Makes the copy's sources available as LOCAL paths. A local source volume needs
/// no work (the absolute paths are `root.join(rel)`). A REMOTE source is streamed
/// into a fresh scratch dir through the shared copy engine's `copy_single_path`,
/// so the pull inherits its streaming (never whole-file-buffered), nested-tree
/// recursion, cancel, and pause — then the changeset walks real bytes with
/// `std::fs`. The pull emits no progress (this is the pull stage; the archive
/// rewrite drives the progress bar, matching the remote-PARENT flow).
async fn materialize_sources(
    source_volume: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    src_local_root: Option<AppPathBuf>,
    is_move: bool,
    state: &Arc<WriteOperationState>,
) -> Result<MaterializedSources, EditError> {
    // A move stamps its originals FIRST, before anything reads them, so a save
    // during the pull or the rewrite counts as a change too.
    let mut carried = Vec::new();
    if is_move {
        // A source that is or holds a mount point would have the drive's files
        // added to the zip and then deleted there. Refused before anything is
        // read, so the zip is never opened.
        crate::mount_boundary::refuse_moving_a_volume_mount(&**source_volume, source_paths, state)
            .await
            .map_err(EditError::Op)?;
        for src in source_paths {
            let stamped = stamp_source(state, source_volume, src).await.map_err(|e| {
                EditError::Op(WriteOperationError::ReadError {
                    path: failed_path_text(&e.path),
                    message: cmdr_fs::error_detail::ErrorDetail::of(e.error),
                })
            })?;
            carried.push((src.clone(), stamped));
        }
    }

    // A local source's paths as the native engine walks them (`os_key_under` the volume's root);
    // a source with no native spelling here is pulled through its volume like a remote one.
    let local_sources = src_local_root.as_ref().and_then(|root| {
        source_paths
            .iter()
            .map(|path| crate::wire_paths::os_key_under(root, path))
            .collect::<Option<Vec<_>>>()
    });
    if let Some(absolute) = local_sources {
        return Ok(MaterializedSources {
            absolute,
            source_volume: Arc::clone(source_volume),
            carried,
            left_out: LeftInside::default(),
            in_the_zip: HashMap::new(),
            _scratch: None,
        });
    }

    let scratch = ScratchDir::new("cmdr-archive-source-pull").map_err(|e| {
        EditError::Op(WriteOperationError::IoError {
            path: String::new(),
            message: cmdr_fs::error_detail::ErrorDetail::from_io(&e),
        })
    })?;
    let dest_volume: Arc<dyn Volume> = crate::local_disk::folder_volume(
        "archive-source-pull",
        scratch.path().to_path_buf(),
        state.scope().host().volume_host().clone(),
    );

    let mut absolute = Vec::with_capacity(source_paths.len());
    let mut refused: Vec<&AppPathBuf> = Vec::new();
    let mut left_out = LeftInside::default();
    for src in source_paths {
        // The entry takes the scratch file's name, so the scratch must hold the source's own
        // name as the app path splits it. On Windows it can't hold a POSIX server's ONE name
        // `x\a.txt` (it splits off `a.txt`, which an Overwrite then put over the zip's own
        // `a.txt`, and two such sources pulled onto one file before a move deleted both
        // originals). Such a source is refused, counted, and kept out of `carried`, so a
        // move never deletes an original it didn't copy; so is a name that isn't UTF-8, or
        // one a second source already pulled to. On macOS and Linux `x\a.txt` pulls whole.
        let windows = PathFlavor::HOST == PathFlavor::Windows;
        let name = cmdr_fs::app_path::PathArithmetic::file_name(&**src)
            .and_then(|name| name.native_text())
            .filter(|name| !(windows && name.contains('\\')));
        let dest_path = name.map(|name| crate::unique_name::sibling_in(scratch.path(), &name));
        // The scratch file as the scratch volume addresses it: the OS spelled it, so it
        // reads at the native row door, its text kept as given.
        let dest_app = dest_path
            .as_ref()
            .filter(|path| !absolute.contains(*path))
            .and_then(|path| crate::wire_paths::os_reported(path));
        let (Some(dest_path), Some(dest_app)) = (dest_path, dest_app) else {
            left_out.add(NotLanded::because(SkipReason::NameRefused), 1);
            refused.push(src);
            continue;
        };
        match pull_one_source(source_volume, src, &dest_volume, &dest_app, state).await? {
            Pulled::Landed(inside) => {
                left_out.add_all(&inside);
                absolute.push(dest_path);
            }
            Pulled::LeftOut(why) => {
                left_out.add(NotLanded::because(why), 1);
                refused.push(src);
            }
        }
    }
    carried.retain(|(path, _)| !refused.contains(&path));

    Ok(MaterializedSources {
        absolute,
        source_volume: Arc::clone(source_volume),
        carried,
        left_out,
        in_the_zip: HashMap::new(),
        _scratch: Some(scratch),
    })
}

/// Streams one remote source (a file or a whole subtree) into the local scratch
/// dir through the copy engine's `pull_path_to_local` seam, so the pull inherits
/// its streaming (never whole-file-buffered), nested-tree recursion, cancel, and
/// pause. A cancel surfaces as `EditError::Cancelled`; any other fault surfaces
/// typed. The pull is silent — the archive rewrite stage drives the progress bar.
async fn pull_one_source(
    source_volume: &Arc<dyn Volume>,
    source_path: &AppPath,
    dest_volume: &Arc<dyn Volume>,
    dest_path: &AppPath,
    state: &Arc<WriteOperationState>,
) -> Result<Pulled, EditError> {
    let unreadable = |e: VolumeError| {
        EditError::Op(WriteOperationError::ReadError {
            path: failed_path_text(source_path),
            message: cmdr_fs::error_detail::ErrorDetail::of(e),
        })
    };
    let is_directory = match source_volume.is_directory(source_path).await {
        Ok(is_directory) => is_directory,
        // A backend whose stat follows links says "nothing there" of a link whose target
        // is gone: the pull below tells that apart from a source that left.
        Err(VolumeError::NotFound(_)) => false,
        Err(e) => return Err(unreadable(e)),
    };

    match pull_path_to_local(source_volume, source_path, is_directory, dest_volume, dest_path, state).await {
        Ok(pulled) => Ok(pulled),
        Err(VolumeError::Cancelled(_)) => Err(EditError::Cancelled),
        Err(e) => Err(unreadable(e)),
    }
}

impl crate::Operations {
    /// Starts a copy/move INTO a zip as a managed op. Inside the op's deferred (so
    /// the dialog opened the instant we returned the id), two stages run: (1)
    /// materialize the sources locally — a no-op for a local source, a streamed pull
    /// into a scratch dir for a remote one; (2) plan AND apply the changeset against
    /// the working copy `run_managed_edit` hands the closure — the real archive for a
    /// LOCAL parent, the pulled-local copy for a REMOTE one. Planning inside the op is
    /// what lets a remote edit plan against the pulled bytes (never the unopenable
    /// remote path) and lets a Stop collision emit a `write-conflict` and block on the
    /// op's registered oneshot. A pre-resolved policy resolves each collision without
    /// prompting; Stop prompts per file. Dir-vs-dir collisions merge silently.
    #[allow(
        clippy::too_many_arguments,
        reason = "the copy-into seam threads the source volume, paths, locality, dest, parent id, policy, and move flag; a struct would just shuffle them"
    )]
    async fn archive_copy_into_start(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume: Arc<dyn Volume>,
        source_paths: Vec<AppPathBuf>,
        src_local_root: Option<AppPathBuf>,
        archive_path: AppPathBuf,
        dest_inner: String,
        parent_volume_id: String,
        conflict: ConflictResolution,
        is_move: bool,
        progress_interval_ms: u64,
        compression_level: Option<i64>,
        preview_id: Option<String>,
        prov: super::super::journal::ArchiveProvenance,
        leaves: TransferLeaves,
        accept_hidden_links: bool,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        let operation_id = cmdr_operation_log::new_operation_id();
        let operation_type = if prov.subkind == ArchiveSubkind::Compress {
            WriteOperationType::Compress
        } else {
            WriteOperationType::ArchiveEdit
        };
        let state = Arc::new(self.new_operation_state(Duration::from_millis(progress_interval_ms)));
        // A document gets only the person's own entries (no `__MACOSX` sidecar), by the
        // format the host registered it with: an added Docs & packs name included.
        let document = super::routing::is_document_container(self.host(), &parent_volume_id, &archive_path).await;

        let lane = state
            .scope()
            .host()
            .volumes()
            .get(&parent_volume_id)
            .map(|v| v.lane_key())
            .unwrap_or_else(|| LaneKey::new(parent_volume_id.clone()));
        let summary_source = source_paths.first().and_then(|p| label_of(p));
        let descriptor = OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type,
            lanes: vec![lane],
            volume_ids: vec![parent_volume_id.clone()],
            summary: OperationSummaryText {
                source: summary_source,
                destination: None,
                items: None,
            },
            // A zip edit is a whole-archive temp+rename rewrite: it either lands or
            // it doesn't, so there's no half-written state to reverse.
            rollback_support: crate::types::RollbackSupport::ArchiveRewrite,
            preview_id,
            reverses: None,
        };

        let events_for_op = Arc::clone(&events);
        let op_id_outer = operation_id.clone();
        let state_for_op = Arc::clone(&state);
        let progress_interval = Duration::from_millis(progress_interval_ms);

        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(async move {
                let events = events_for_op;
                let op_id = op_id_outer;
                let state = state_for_op;
                let task_guard = ManagedTaskGuard::new(ops.manager(), op_id.clone());
                let settle_volume = (parent_volume_id != "root").then(|| parent_volume_id.clone());
                let _settled =
                    WriteSettledGuard::new(Arc::clone(&events), op_id.to_string(), operation_type, settle_volume);
                // What the source keeps warm for this transfer, held until it settles
                // (`Volume::hold_for_transfer`).
                let _source_hold = source_volume.hold_for_transfer();

                // Wait out the confirming dialog's scan. The changeset planner
                // walks the sources itself, so this buys serialization rather than
                // reuse: without it, ⌥F5's sampling preview and this walk would run
                // down the same tree at once, which is what costs on MTP and SMB.
                if crate::scan_bridge::await_claimed_preview(&ops, &*events, &op_id, operation_type, &state)
                    .await
                    .stopped()
                {
                    task_guard.disarm();
                    ops.manager().on_settled(&op_id);
                    return;
                }

                // Open the journal row when the op actually starts. Archive edits
                // spawn directly (not through `start_write_operation`), so this is
                // their own open/finalize bracket, mirroring the generic one.
                super::super::journal::open_archive_op(
                    state.scope(),
                    &op_id,
                    prov.subkind,
                    prov.initiator,
                    &parent_volume_id,
                );

                // What left while this waited its turn is told, and the rest goes on (`queued_sources.rs`).
                let source_paths = match crate::source_binding::retain_bound_sources_on(
                    source_volume.as_ref(),
                    &*events,
                    op_id.as_str(),
                    operation_type,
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
                            prov.subkind,
                            prov.net_new,
                            status,
                            &state.endings,
                        );
                        task_guard.disarm();
                        ops.manager().on_settled(&op_id);
                        return;
                    }
                };

                let hooks = MutatorHooks::new(
                    Arc::clone(&state),
                    Arc::clone(&events),
                    op_id.to_string(),
                    operation_type,
                    progress_interval,
                );
                let hooks = Arc::new(if is_move { hooks.noting_sidecars() } else { hooks });

                // Materialize sources (pull if remote), then plan+apply against the
                // archive. One `Result<_, EditError>` funnels into a single
                // terminal emit below. A cancel/fault in the PULL returns before
                // `run_managed_edit` ever opens the zip, so the archive stays untouched.
                let outcome: Result<OriginalsAfter, EditError> = async {
                    // A move deletes what it packs, so it asks once more now that it has its lanes.
                    if is_move && source_volume.local_path().is_some() {
                        crate::share_links::still_as_asked(
                            &state,
                            cmdr_fs::volume::DEFAULT_VOLUME_ID,
                            &source_paths,
                            accept_hidden_links,
                        )
                        .await
                        .map_err(EditError::Op)?;
                    }
                    let materialized =
                        materialize_sources(&source_volume, &source_paths, src_local_root, is_move, &state).await?;
                    let absolute_sources = materialized.absolute.clone();
                    let left_out = materialized.left_out.clone();

                    let (in_the_zip, left_out) = run_managed_edit(
                        &parent_volume_id,
                        archive_path.clone(),
                        Arc::clone(&state),
                        hooks.remote_commit(),
                        {
                            let events_for_blocking = Arc::clone(&events);
                            let state_for_blocking = Arc::clone(&state);
                            let op_id_for_blocking = op_id.clone();
                            let hooks_for_blocking = Arc::clone(&hooks);
                            let dest_inner = dest_inner.clone();
                            let archive_app = archive_path.clone();
                            // The first half: `Some` when the originals may go, with what the zip got of
                            // their xattrs.
                            move |working: &Path| -> Result<(Option<InTheZip>, usize), EditError> {
                                let zip = open_for_edit(working)?;
                                // The walk's own tick. It names no folder: a remote source is
                                // walked in its scratch copy, a path nobody picked.
                                let on_walked = |walked: Walked| {
                                    hooks_for_blocking.emit_scan_progress(
                                        PlanProgress {
                                            files: walked.files,
                                            dirs: walked.dirs,
                                            bytes: walked.bytes,
                                            current_dir: &archive_app,
                                        },
                                        None,
                                        false,
                                    );
                                };
                                let request = CopyInto {
                                    archive_path: working,
                                    absolute_sources: &absolute_sources,
                                    dest_inner: &dest_inner,
                                    leaves: &leaves,
                                    on_walked: &on_walked,
                                    stop_or_park: &|| state_for_blocking.stop_or_park_sync(),
                                };
                                // Stop → interactive per-file prompts; any pre-resolved
                                // policy → non-interactive. Both plan against `working`
                                // (the pulled-local copy for a remote parent), never the
                                // raw remote path.
                                let mut plan = if matches!(conflict, ConflictResolution::Stop) {
                                    build_copy_into_changeset_interactive(
                                        request,
                                        &*events_for_blocking,
                                        op_id_for_blocking.as_str(),
                                        &state_for_blocking,
                                    )?
                                } else {
                                    build_copy_into_changeset(request, conflict)?
                                };
                                // The user's compression level governs every newly added
                                // entry in this edit (the mutator clamps it to 1..=9).
                                plan.changeset.compression_level = compression_level;
                                // A document or app package takes no `__MACOSX` sidecar.
                                plan.changeset.document = document;
                                // What no path reaches stays out, and the completion names it.
                                note_unreached_paths(&state_for_blocking, &plan.unreached);
                                // What the pull left out is a skip too: a move deletes no original.
                                let endings = &state_for_blocking.endings;
                                left_out.record_into(endings);
                                endings.record_left_out(&plan.left_out);
                                let stays_out = left_out.total() + plan.left_out.total() + plan.unreached.len();
                                let should_delete = is_move && stays_out == 0;
                                if plan.changeset.is_empty() {
                                    // Everything was skipped, or merged into folders the zip
                                    // has: no rewrite, and on a server no upload.
                                    if should_delete {
                                        still_the_same(working, &zip)?;
                                    }
                                    hooks_for_blocking.note_unchanged(should_delete);
                                    return Ok((should_delete.then(HashMap::new), stays_out));
                                }
                                apply_edit(working, zip, &plan.changeset, &hooks_for_blocking)?;
                                let in_the_zip =
                                    should_delete.then(|| hooks_for_blocking.held_by_source(&plan.changeset));
                                Ok((in_the_zip, stays_out))
                            }
                        },
                    )
                    .await?;
                    let should_delete_sources = in_the_zip.is_some();
                    // The zip has them from here on, whatever becomes of the originals.
                    let originals_stay = is_move && !should_delete_sources;
                    settle_copied_in(&state, &hooks.latest_progress(), left_out, originals_stay);
                    let materialized = MaterializedSources {
                        in_the_zip: in_the_zip.unwrap_or_default(),
                        ..materialized
                    };

                    let left = if should_delete_sources {
                        materialized
                            .delete_originals(events.as_ref(), (op_id.as_str(), operation_type), &state, &archive_path)
                            .await
                            .map_err(EditError::Op)?
                    } else {
                        OriginalsAfter::Removed(LeftInSource::default())
                    };
                    Ok(left)
                }
                .await;

                // What another archive the sources come from can't show, so the completion says it
                // didn't come along. A copy inside one archive leaves nothing behind.
                let unlisted_in_source = if *source_volume.root() == *archive_path {
                    0
                } else {
                    source_volume.unlisted_files()
                };

                let final_progress = hooks.latest_progress();
                // A Cancel after the commit ends as a cancel, with the count that says the
                // zip already has everything.
                let (outcome, still_in_place) = match outcome {
                    Ok(OriginalsAfter::StillInPlace(count)) => (Err(EditError::Cancelled), Some(count)),
                    Ok(OriginalsAfter::Removed(left)) => (Ok(left), None),
                    Err(e) => (Err(e), None),
                };
                let execution_status = terminal_status(&outcome);
                let appeared_during_move = outcome.as_ref().ok().and_then(LeftInSource::appeared_during_move);
                emit_archive_terminal(
                    events.as_ref(),
                    &state,
                    op_id.as_str(),
                    operation_type,
                    outcome.map(|_| ()),
                    EditLeftovers::of(&state, &parent_volume_id, appeared_during_move)
                        .with_originals(still_in_place)
                        .with_unlisted_in_source(unlisted_in_source)
                        .without_reaching(
                            &state,
                            // A move that leaves anything out deletes no original.
                            source_paths
                                .iter()
                                .filter(|_| is_move)
                                .map(|source| failed_path_text(source)),
                        ),
                    &final_progress,
                );

                // Finalize the journal row. Compress records the created archive as
                // its single `rollback_unit` item (the rollback deletes it if still
                // net-new and unchanged), then finalizes with the driver's subkind +
                // net-new flag so eligibility is computed from what the driver knows
                // A plain into-archive edit records no item — it's not
                // rollbackable in v1 — just the header's terminal state.
                if prov.subkind == ArchiveSubkind::Compress && execution_status == ExecutionStatus::Done {
                    // Snapshot the finished archive (size + mtime) for the rollback drift
                    // recheck; best-effort and local-only (a remote archive snapshots
                    // as `None`, so its rollback rechecks existence only).
                    let (size, mtime) = archive_path
                        .native_if_any()
                        .and_then(|native| cmdr_fs::disk::symlink_metadata(native).ok())
                        .map(|m| (Some(m.len() as i64), super::super::journal::mtime_secs(&m)))
                        .unwrap_or((None, None));
                    super::super::journal::record_compress_archive(
                        state.scope(),
                        &parent_volume_id,
                        &archive_path,
                        size,
                        mtime,
                        prov.net_new,
                    );
                }
                super::super::journal::finalize_archive_op(
                    state.scope(),
                    prov.subkind,
                    prov.net_new,
                    execution_status,
                    &state.endings,
                );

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
}
