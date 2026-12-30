//! The generic archive-edit driver: runs a pre-resolved [`Changeset`] as a
//! managed op (via [`super::engine::run_managed_edit`]), emits the terminal event,
//! and — for an into-archive move — deletes the local sources after the commit.
//! Also the thin in-archive delete route that builds a `{ delete }` changeset and
//! hands it to that driver. The create/rename instant-op forks and
//! `Operations::route_archive_delete` both feed this path.

use cmdr_fs::app_path::AppPathBuf;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use super::super::OperationEventSink;
use super::super::endings::{ItemEnding, ORIGINAL_KEPT};
use super::super::manager::{ManagedTaskGuard, OperationDescriptor, OperationSummaryText};
use super::super::packed_attributes::are_plain;
use super::super::packed_originals::{PackedOriginals, Verdict, judge_source_archive};
use super::super::state::{WriteOperationState, WriteSettledGuard};
use super::super::transfer::left_in_source::LeftInSource;
use super::super::types::{AppearedDuringMove, ReadOnlySide};
use super::super::types::{WriteOperationError, WriteOperationStartResult, WriteOperationType};
use super::edit_error::{EditError, terminal_status};
use super::engine::{MutatorHooks, emit_archive_terminal, run_managed_edit};
use super::leftovers::EditLeftovers;
use super::opened_zip::{apply_edit, open_for_edit};
use super::routing::{archive_and_inner, ensure_archive_writable, normalize_inner_path, read_only_error, zip_lane};
use crate::transfer::volume::{failed_path_text, leftover_folder_name};
use cmdr_archive::mutator::Changeset;
use cmdr_fs::volume::{LaneKey, RoutedKind, VolumeId};
use cmdr_operation_log::types::{ArchiveSubkind, ExecutionStatus, Initiator, OperationId};

/// Everything the driver needs to run one archive edit.
pub struct ArchiveEditRequest {
    /// Absolute path of the `.zip` being edited (on its parent drive).
    pub archive_path: AppPathBuf,
    /// The parent drive's volume id: the op's lane key comes from it (archive
    /// work shares the drive's serialization lane), and it's the id marked busy
    /// so the drive can't be ejected mid-edit. `"root"` for a local disk.
    pub parent_volume_id: VolumeId,
    /// The resolved batch of changes (conflicts already folded in).
    pub changeset: Changeset,
    /// Queue-window summary (e.g. the added item's name, "Delete note.txt").
    pub summary: OperationSummaryText,
    /// The confirming dialog's scan preview, when one fed this edit (an
    /// in-archive delete counts its entries first). This changeset is already
    /// planned, so the wait buys no reuse — it buys the preview an OWNER, so an
    /// abandoned walk stops instead of finishing for nobody.
    pub preview_id: Option<String>,
    /// The compress whose originals this delete removes (`WriteOperationConfig::packed_by`):
    /// the edit runs only while the archive is still the one that compress read.
    pub packed_by: Option<OperationId>,
    /// Who initiated the edit, for the journal row.
    pub initiator: Initiator,
}

/// The originals a compress read from inside an archive, whose delete is an edit
/// of that archive: they go only while the archive is still the one it read.
#[derive(Clone)]
struct OriginalsInArchive {
    state: Arc<WriteOperationState>,
    parent_volume_id: VolumeId,
    archive: AppPathBuf,
    packed_by: OperationId,
    /// Why its entries stayed, set when they did.
    kept: Arc<OnceLock<Kept>>,
}

/// Why the entries a compress read from inside an archive stayed there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// The archive holding them isn't provably the one the compress read.
    SourceChanged,
    /// The archive made from them isn't there as it was made.
    MadeArchiveUnconfirmed,
    /// This many of them wear, or hold an entry that wears, something that archive doesn't
    /// hold. The others went.
    NotHeld(usize),
}

impl OriginalsInArchive {
    fn of(
        state: &Arc<WriteOperationState>,
        parent_volume_id: &VolumeId,
        archive: &AppPathBuf,
        packed_by: Option<OperationId>,
    ) -> Option<Self> {
        Some(Self {
            state: Arc::clone(state),
            parent_volume_id: parent_volume_id.clone(),
            archive: archive.clone(),
            packed_by: packed_by?,
            kept: Arc::default(),
        })
    }

    /// Asked on the edit's blocking thread, which waits for the answer. An answer
    /// that can't come keeps the entries. Answers which of `deletes` go: none of them, or all
    /// but the ones that wear something the new archive doesn't hold.
    fn may_go(&self, deletes: &[String]) -> Vec<String> {
        // The browser build has no thread to wait on.
        let verdict = if cfg!(target_family = "wasm") {
            Err(Kept::SourceChanged)
        } else {
            let (answer, asked) = tokio::sync::oneshot::channel();
            let this = self.clone();
            self.state.scope().host().runtime().spawn(async move {
                // Nobody waiting means the edit is gone, and nothing gets deleted.
                let _ = answer.send(this.judge().await);
            });
            asked.blocking_recv().unwrap_or(Err(Kept::SourceChanged))
        };
        match verdict {
            Ok(wearing) => {
                let holds_one = |delete: &String| {
                    wearing.iter().any(|inner| {
                        inner
                            .strip_prefix(&**delete)
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                    })
                };
                let (stay, go): (Vec<_>, Vec<_>) = deletes.iter().cloned().partition(holds_one);
                if !stay.is_empty() {
                    self.kept.get_or_init(|| Kept::NotHeld(stay.len()));
                }
                go
            }
            Err(why) => {
                self.kept.get_or_init(|| why);
                Vec::new()
            }
        }
    }

    /// The inner paths of the entries that wear something the new archive doesn't hold, or why
    /// every entry stays.
    async fn judge(&self) -> Result<Vec<String>, Kept> {
        let scope = self.state.scope();
        // Plain `get`: the `.zip` file itself is a plain file on its parent drive.
        let parent = self.state.volume(&self.parent_volume_id);
        let packed = scope.stores().packed_originals().of(&self.packed_by);
        let (Some(parent), Some(packed)) = (parent, packed) else {
            return Err(Kept::SourceChanged);
        };
        let made_in_place = match packed.made_on(&self.state) {
            Some((made, volume)) => made.is_in_place_on(&*volume).await.unwrap_or(false),
            None => false,
        };
        if !made_in_place {
            return Err(Kept::MadeArchiveUnconfirmed);
        }
        match judge_source_archive(&self.state, &*parent, &packed, &self.archive).await {
            Verdict::Unchanged => self.entries_wearing(&packed).await.ok_or(Kept::SourceChanged),
            _ => Err(Kept::SourceChanged),
        }
    }

    /// `None` when the archive holding them couldn't say.
    async fn entries_wearing(&self, packed: &PackedOriginals) -> Option<Vec<String>> {
        let entries: Vec<AppPathBuf> = packed.everything().cloned().collect();
        let Some(first) = entries.first() else {
            return Some(Vec::new());
        };
        let volumes = self.state.scope().host().volumes();
        let holding = volumes.resolve(&self.parent_volume_id, first).await;
        // ❗ Only the archive itself can say: the drive under it has no such path, and "not
        // there" reads as nothing to lose.
        let holding = holding.volume.filter(|_| holding.routed == Some(RoutedKind::Archive))?;
        let plain = are_plain(&*holding, &entries).await.ok()?;
        entries
            .iter()
            .zip(plain)
            .filter(|(_, plain)| !plain)
            .map(|(entry, _)| normalize_inner_path(&archive_and_inner(entry)?.1))
            .collect()
    }

    fn kept(&self) -> Option<Kept> {
        self.kept.get().copied()
    }

    /// What the completion says stayed: all `count` of them, unproven, since a
    /// changed archive doesn't say which entries changed.
    fn left(&self, count: usize, why: Kept) -> Option<AppearedDuringMove> {
        self.release();
        let mut left = LeftInSource::default();
        // Past 4 billion entries the sentence's number is off, and nothing else.
        let count = u32::try_from(count).unwrap_or(u32::MAX);
        let folder = leftover_folder_name(&self.archive, true);
        match why {
            Kept::NotHeld(kept) => {
                left.note_packed(folder, 0, 0, 0, u32::try_from(kept).unwrap_or(u32::MAX));
            }
            Kept::SourceChanged | Kept::MadeArchiveUnconfirmed => left.note_packed(folder, 0, 0, count, 0),
        }
        if why == Kept::MadeArchiveUnconfirmed {
            left.note_archive_unconfirmed();
        }
        left.appeared_during_move()
    }

    fn release(&self) {
        self.state.scope().stores().packed_originals().release(&self.packed_by);
    }
}

impl crate::Operations {
    /// Routes an in-archive delete (one or more entries inside the SAME zip) to the
    /// managed edit driver as a single `{ delete }` changeset. All sources must
    /// resolve to one archive (a multi-select can't span archives in one pane).
    /// `parent_volume_id` is the display drive id (`"root"` for a local zip).
    #[allow(
        clippy::too_many_arguments,
        reason = "the delete route forwards the selection, parent drive, relevant delete settings, and initiator without coupling archive edits to the full delete config"
    )]
    pub(crate) async fn route_archive_delete(
        &self,
        events: Arc<dyn OperationEventSink>,
        sources: &[AppPathBuf],
        parent_volume_id: &VolumeId,
        progress_interval_ms: u64,
        preview_id: Option<String>,
        packed_by: Option<OperationId>,
        initiator: Initiator,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        let first = sources.first().ok_or_else(|| WriteOperationError::IoError {
            path: String::new(),
            message: "no entries to delete".into(),
        })?;
        let (archive_path, _) =
            archive_and_inner(first).ok_or_else(|| read_only_error(first, ReadOnlySide::Destination))?;
        ensure_archive_writable(self.host(), parent_volume_id, &archive_path, ReadOnlySide::Destination).await?;

        let mut deletes = Vec::with_capacity(sources.len());
        for source in sources {
            let (source_archive, inner) =
                archive_and_inner(source).ok_or_else(|| read_only_error(source, ReadOnlySide::Destination))?;
            if source_archive != archive_path {
                return Err(WriteOperationError::IoError {
                    path: failed_path_text(source),
                    message: "can't delete entries from more than one archive at once".into(),
                });
            }
            // An entry name is text, so a source whose name isn't names no entry.
            deletes.push(
                normalize_inner_path(&inner).ok_or_else(|| WriteOperationError::SourceNotFound {
                    path: failed_path_text(source),
                })?,
            );
        }

        let parent = self.host().volumes().get(parent_volume_id);
        let items = crate::summary::zip_entry_items(
            parent.as_deref(),
            &archive_path,
            deletes.iter().map(String::as_str),
            WriteOperationType::Delete,
        );
        let summary_source = deletes.first().map(|d| d.rsplit('/').next().unwrap_or(d).to_string());
        let request = ArchiveEditRequest {
            archive_path,
            parent_volume_id: parent_volume_id.clone(),
            changeset: Changeset {
                deletes,
                ..Default::default()
            },
            summary: OperationSummaryText {
                source: summary_source,
                destination: None,
                items: Some(items),
            },
            preview_id,
            packed_by,
            initiator,
        };
        self.archive_edit_start(events, request, progress_interval_ms).await
    }

    /// Starts an archive edit as a managed operation, returning its id immediately
    /// (the queue row shows at once; the mutator runs when the parent lane is free).
    pub(crate) async fn archive_edit_start(
        &self,
        events: Arc<dyn OperationEventSink>,
        request: ArchiveEditRequest,
        progress_interval_ms: u64,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        self.archive_edit_start_as(
            cmdr_operation_log::new_operation_id(),
            events,
            request,
            progress_interval_ms,
        )
    }

    /// A rename already has an id credited to the caller before routing.
    pub(crate) fn archive_edit_start_as(
        &self,
        operation_id: OperationId,
        events: Arc<dyn OperationEventSink>,
        request: ArchiveEditRequest,
        progress_interval_ms: u64,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        let state = Arc::new(self.new_operation_state(Duration::from_millis(progress_interval_ms)));

        // Share the parent drive's lane so the op serializes against other work on
        // that device (falls back to the id itself if the volume isn't registered —
        // the mutator's own open will surface a real error on a truly-gone drive).
        let parent = state.scope().host().volumes().get(&request.parent_volume_id);
        let lane = parent
            .as_ref()
            .map(|v| v.lane_key())
            .unwrap_or_else(|| LaneKey::new(request.parent_volume_id.as_str()));

        let footprint =
            crate::manager::Footprint::editing(crate::manager::place_of(parent.as_deref(), &request.archive_path));
        let descriptor = OperationDescriptor {
            operation_id: operation_id.clone(),
            operation_type: WriteOperationType::ArchiveEdit,
            lanes: vec![lane, zip_lane(&request.archive_path)],
            // Mark the parent drive busy while editing (the manager drops `root`).
            volume_ids: vec![request.parent_volume_id.clone()],
            summary: request.summary,
            footprint,
            // A zip edit is a whole-archive temp+rename rewrite: it either lands or
            // it doesn't, so there's no half-written state to reverse.
            rollback_support: crate::types::RollbackSupport::ArchiveRewrite,
            preview_id: request.preview_id.clone(),
            reverses: None,
        };

        let events_for_op = Arc::clone(&events);
        let op_id_outer = operation_id.clone();
        let state_for_op = Arc::clone(&state);
        let progress_interval = Duration::from_millis(progress_interval_ms);
        let ArchiveEditRequest {
            archive_path,
            parent_volume_id,
            changeset,
            packed_by,
            initiator,
            ..
        } = request;

        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(async move {
                let events = events_for_op;
                let op_id = op_id_outer;
                let state = state_for_op;
                let task_guard = ManagedTaskGuard::new(ops.manager(), op_id.clone());
                // `write-settled` fires at end of scope (after the terminal event and
                // `on_settled`). `root` local edits carry no volume id (matches the
                // local-op convention).
                let settle_volume = (parent_volume_id.as_str() != "root").then(|| parent_volume_id.clone());
                let _settled = WriteSettledGuard::new(
                    Arc::clone(&events),
                    op_id.clone(),
                    WriteOperationType::ArchiveEdit,
                    settle_volume,
                );

                // A packed delete can lose every entry at the last check. Open
                // just before applying it, or on an earlier failure or cancel.
                let open = {
                    let scope = state.shared_scope();
                    let id = op_id.clone();
                    let parent = parent_volume_id.clone();
                    move || crate::journal::open_archive_op(&scope, &id, ArchiveSubkind::Edit, initiator, &parent)
                };
                let has_changes = !changeset.is_empty();
                if has_changes && packed_by.is_none() {
                    open();
                }
                let finalize = |status| {
                    if status != ExecutionStatus::Done && state.scope().journal().is_none() {
                        open();
                    }
                    crate::journal::finalize_archive_op(
                        state.scope(),
                        ArchiveSubkind::Edit,
                        false,
                        status,
                        &state.endings,
                    );
                };

                // Wait out the confirming dialog's scan; see
                // `cmdr_operations::start_write_operation`.
                if let crate::scan_bridge::ScanWait::Stopped(status) = crate::scan_bridge::await_claimed_preview(
                    &ops,
                    &*events,
                    &op_id,
                    WriteOperationType::ArchiveEdit,
                    &state,
                )
                .await
                {
                    finalize(status);
                    task_guard.disarm();
                    ops.manager().on_settled(&op_id);
                    return;
                }

                let hooks = Arc::new(MutatorHooks::new(
                    Arc::clone(&state),
                    Arc::clone(&events),
                    op_id.clone(),
                    WriteOperationType::ArchiveEdit,
                    progress_interval,
                ));

                let hooks_for_blocking = Arc::clone(&hooks);
                let originals = OriginalsInArchive::of(&state, &parent_volume_id, &archive_path, packed_by);
                let originals_for_blocking = originals.clone();
                let entries_to_delete = changeset.deletes.len();
                let only_deletes = entries_to_delete > 0
                    && changeset.adds.is_empty()
                    && changeset.mkdirs.is_empty()
                    && changeset.renames.is_empty();
                let result = if !has_changes {
                    // Even an empty apply would replace the zip.
                    Ok(())
                } else {
                    let open_for_apply = open.clone();
                    run_managed_edit(
                        &parent_volume_id,
                        archive_path.clone(),
                        Arc::clone(&state),
                        hooks.remote_commit(),
                        move |working: &Path| {
                            let mut changeset = changeset;
                            let zip = open_for_edit(working)?;
                            // Here, ❌ not before the edit starts: a remote archive's pull can
                            // take minutes, and this is the last moment before the entries go.
                            if let Some(originals) = &originals_for_blocking {
                                changeset.deletes = originals.may_go(&changeset.deletes);
                                if changeset.deletes.is_empty() {
                                    return Err(EditError::Cancelled);
                                }
                                open_for_apply();
                            }
                            apply_edit(working, zip, &changeset, &*hooks_for_blocking)
                        },
                    )
                    .await
                };

                let final_progress = hooks.latest_progress();
                let originals_kept = match originals.as_ref().and_then(OriginalsInArchive::kept) {
                    Some(Kept::NotHeld(kept)) => kept,
                    Some(_) => entries_to_delete,
                    None => 0,
                };
                let (result, left) = match originals {
                    Some(originals) => match originals.kept() {
                        // The rest of them went, or the edit has an ending of its own.
                        Some(Kept::NotHeld(kept)) if kept < entries_to_delete => {
                            let left = result.is_ok().then(|| originals.left(kept, Kept::NotHeld(kept)));
                            (result, left.flatten())
                        }
                        // Not a cancel: the entries stay, and the op says so.
                        Some(why) => (Ok(()), originals.left(entries_to_delete, why)),
                        None => {
                            if result.is_ok() {
                                originals.release();
                            }
                            (result, None)
                        }
                    },
                    None => (result, None),
                };
                let execution_status = terminal_status(&result);
                if result.is_ok() {
                    let bytes = final_progress.bytes_total;
                    let changed = match only_deletes {
                        true => ItemEnding::Removed { bytes },
                        false => ItemEnding::landed(bytes),
                    };
                    match only_deletes {
                        true => state.endings.plan_removal(final_progress.entries_changed, bytes),
                        false => state.endings.plan(final_progress.entries_changed, bytes),
                    }
                    state.settle(changed, final_progress.entries_changed);
                    state.settle(ORIGINAL_KEPT, originals_kept);
                }
                emit_archive_terminal(
                    events.as_ref(),
                    &state,
                    &op_id,
                    WriteOperationType::ArchiveEdit,
                    result,
                    EditLeftovers::of(&state, &parent_volume_id, left),
                    &final_progress,
                );

                finalize(execution_status);
                task_guard.disarm();
                ops.manager().on_settled(&op_id);
            })
        };

        self.manager().spawn_managed(descriptor, state, Box::new(deferred));

        Ok(WriteOperationStartResult {
            operation_id: operation_id.to_string(),
            operation_type: WriteOperationType::ArchiveEdit,
        })
    }
}
