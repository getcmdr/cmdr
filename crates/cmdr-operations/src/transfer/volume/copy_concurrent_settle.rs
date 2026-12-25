//! Recording what came back out of the concurrent driver's window: a source that landed, was
//! left out, failed, or panicked, and the ledger of one that never came back.
//!
//! Runs on the driver, one task at a time. What each source wrote moves from its own ledger to
//! the operation's here, so a rollback and the journal see it. The driver itself is
//! `copy_concurrent.rs`; what the tasks hand back is `copy_concurrent_task.rs`'s.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::super::super::journal;
use super::super::super::ledger::WrittenFile;
use super::super::super::types::WriteOperationError;
use super::super::transfer_driver::{SourceVerdict, emit_source_outcome};
use super::copy_concurrent_context::ConcurrentCopy;
use super::copy_concurrent_task::{CopyTaskEnd, CopyTaskFailure, CopyTaskSuccess};
use super::listed_name::label_of;
use super::merge_ctx::CreatedPaths;
use super::transfer_error::{WriteFailure, failed_path_text};
use crate::rt::task::Id as TaskId;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::rt::JoinError;
use cmdr_fs::volume::VolumeError;

/// What one task per top-level source item hands back (`copy_concurrent_task.rs`).
pub(super) type CopyTaskOutput = Result<CopyTaskEnd, Box<CopyTaskFailure>>;

/// One task out of the window: its result, or why it has none (a panic, or the
/// driver's own abort).
pub(super) type Joined = Result<(TaskId, CopyTaskOutput), JoinError>;

/// What the window's settled tasks left for the caller, and which are still
/// out.
///
/// Kept apart from the rest of the driver so a task that lands while a source
/// is being prepared is recorded on the spot: preparing borrows `ctx` for as
/// long as it waits, and recording needs only that same `ctx`, read-only,
/// beside this.
// DEFAULT-OK: the empty value is the truth before the first task settles: no
// failure, nothing in flight.
#[derive(Default)]
pub(super) struct Settlements {
    /// Handed back to the caller's post-loop; see `ConcurrentOutcome`.
    pub(super) copy_error: Option<WriteFailure>,
    /// A handle on every in-flight task's own rollback ledger, keyed by its
    /// task and dropped when the task settles. What's left at
    /// `ConcurrentDriver::finish` belongs to tasks the driver aborted, whose
    /// hand-over at the end of `run_copy_task` never ran. In spawn order, so
    /// the journal rows they hand over come out in the user's order.
    pub(super) unsettled: Vec<(TaskId, UnsettledSource)>,
}

/// One in-flight source's ledger, as the driver holds it.
pub(super) struct UnsettledSource {
    pub(super) source_path: AppPathBuf,
    pub(super) dest_path: AppPathBuf,
    pub(super) source_is_dir: bool,
    pub(super) created: Arc<CreatedPaths>,
}

impl UnsettledSource {
    /// Hands what an aborted or panicked DIRECTORY source already landed to the
    /// operation's ledger. A FILE source's is empty; its temp is the staged-write
    /// cleanup's.
    pub(super) fn hand_over(self, ctx: &ConcurrentCopy<'_>) {
        if !self.source_is_dir {
            return;
        }
        let files = std::mem::take(&mut *self.created.files.lock_ignore_poison());
        let dirs = std::mem::take(&mut *self.created.dirs.lock_ignore_poison());
        if let Some((src_vol, dst_vol)) = ctx.journal_volumes.as_ref() {
            journal::record_volume_transfer_source(
                ctx.state.scope(),
                src_vol,
                ctx.source_volume.namer(),
                &self.source_path,
                dst_vol,
                &self.dest_path,
                true,
                &files,
                None,
                None,
                &crate::journal_landed::LandedReadBack::default(),
                self.created.any_overwrote(),
                &self.created.take_landed_from(),
            );
        }
        ctx.cells.copied_paths.lock_ignore_poison().extend(files);
        ctx.cells.created_dirs.lock_ignore_poison().extend(dirs);
    }
}

impl Settlements {
    /// One task came back out of the window, however it ended.
    pub(super) fn record_joined(&mut self, ctx: &ConcurrentCopy<'_>, joined: Joined) {
        match joined {
            Ok((id, Ok(CopyTaskEnd::Landed(success)))) => {
                self.settle(id);
                self.record_success(ctx, *success);
            }
            // A source left out whole (`CopyTaskEnd::Skipped`): counted like a
            // conflict Skip, and nothing of it is in
            // any ledger but the folders its walk made before the refusal.
            Ok((
                id,
                Ok(CopyTaskEnd::Skipped {
                    source_path,
                    created_dirs,
                    reason,
                }),
            )) => {
                self.settle(id);
                ctx.cells.created_dirs.lock_ignore_poison().extend(created_dirs);
                ctx.account_skipped_file(&source_path, Some(reason));
            }
            Ok((id, Err(failure))) => {
                self.settle(id);
                self.record_failure(ctx, *failure);
            }
            Err(ended) if ended.is_panic() => {
                if let Some(unsettled) = self.settle(ended.id()) {
                    self.record_panic(ctx, unsettled, &ended);
                }
            }
            // Only the driver aborts a task, and only in `finish`: its ledger
            // stays in `unsettled` and hands over there.
            Err(_) => {}
        }
    }

    /// One source landed: fold its tallies in, drop its in-flight partial,
    /// journal it, record what it wrote for rollback, and emit the milestone.
    fn record_success(&mut self, ctx: &ConcurrentCopy<'_>, success: CopyTaskSuccess) {
        let CopyTaskSuccess {
            recorded_path,
            source_is_dir,
            bytes,
            source_modified,
            overwrote,
            created_files,
            created_dirs: task_created_dirs,
            landed_from,
            landed,
            source_path: done_source,
            skipped_count: task_skipped_count,
            skipped_bytes: task_skipped_bytes,
            left_anything_out,
            skip_reason,
        } = success;
        // A folder that landed no file and left something out is a skip, the
        // way the local engine reports one. A copy leaves its source in place.
        let verdict = if source_is_dir && left_anything_out && created_files.is_empty() {
            ctx.state.skip_counts.note_source(&done_source);
            SourceVerdict::Skipped(skip_reason)
        } else {
            SourceVerdict::Done
        };
        emit_source_outcome(&*ctx.events, ctx.operation_id, &done_source, verdict, false);

        // Fold this source's deep-merge skips into the op-wide tally, and, when
        // the source landed with nothing left out, record it as fully extracted so
        // the out-of-zip move op may drop it.
        ctx.cells
            .deep_skipped_files
            .fetch_add(task_skipped_count, Ordering::Relaxed);
        ctx.cells
            .deep_skipped_bytes
            .fetch_add(task_skipped_bytes, Ordering::Relaxed);
        if !left_anything_out {
            ctx.events.note_source_landed_clean(&done_source);
        }
        // Record what the op wrote for rollback.
        // Whatever this source set aside is now fully replaced.
        ctx.cells.displaced.landed_under(&recorded_path);
        let file_name_done = label_of(&recorded_path);
        // Journal the per-leaf `rollback_unit` rows under the REAL volume ids (a
        // file source → one leaf at `recorded_path`; a dir source → one leaf per
        // `created_files` entry, source rebased from `done_source`). Created dirs
        // journal post-loop (after all files, so their `seq` follows the
        // contents). No-ops for the both-local shortcut (that path journals via
        // `copy_files_start`) and in tests that don't set a journal target.
        if let Some((src_vol, dst_vol)) = ctx.journal_volumes.as_ref() {
            journal::record_volume_transfer_source(
                ctx.state.scope(),
                src_vol,
                ctx.source_volume.namer(),
                &done_source,
                dst_vol,
                &recorded_path,
                source_is_dir,
                &created_files,
                (!source_is_dir).then_some(bytes as i64),
                source_modified,
                &landed,
                overwrote,
                &landed_from,
            );
        }
        // For a DIRECTORY source, record the individual files and the
        // newly-created subdirs the op wrote — never the directory root — so
        // rollback can't recursively delete a merged directory and destroy
        // dest-only files. For a FILE source, record the landed path;
        // `created_*` are empty.
        if source_is_dir {
            ctx.cells.copied_paths.lock_ignore_poison().extend(created_files);
            ctx.cells.created_dirs.lock_ignore_poison().extend(task_created_dirs);
        } else {
            ctx.cells
                .copied_paths
                .lock_ignore_poison()
                .push(WrittenFile::volume_at(recorded_path, bytes));
        }
        // Per-file milestone emit. The task's `on_file_complete` bumped
        // the ledger's `files_done`; the FE's files-axis needs a Copying event that
        // observes the bumped value, but no chunked emit fires after
        // `on_file_complete` (the file's transfer is over). Mirrors the serial
        // path's milestone in `transfer_driver.rs::drive_transfer_serial_async`.
        // Through the ledger, ❌ never a hand-built event: the other tasks are
        // still streaming, so only the ledger's ordered emit keeps this one from
        // landing behind (or under) theirs.
        *ctx.last_progress_mutex.lock_ignore_poison() = crate::rt::now();
        ctx.leaf_ledger.emit(file_name_done, ctx.leaf_ledger.current());
    }

    /// One source failed: thread its rollback ledger out.
    fn record_failure(&mut self, ctx: &ConcurrentCopy<'_>, failure: CopyTaskFailure) {
        let CopyTaskFailure {
            failed_path: failed_dest,
            failure: reported,
            source_path: done_source,
            source_is_dir,
            overwrote,
            created_files,
            created_dirs: task_created_dirs,
            landed_from,
        } = failure;
        // A cancel decided nothing about the source, so it gets no verdict.
        if !matches!(reported.error, VolumeError::Cancelled(_)) {
            emit_source_outcome(
                &*ctx.events,
                ctx.operation_id,
                &done_source,
                SourceVerdict::Failed,
                false,
            );
        }

        if source_is_dir {
            // DIRECTORY source interrupted mid-stream. Record the per-file
            // partials and newly-created subdirs the op wrote, NOT the dir root
            // `failed_dest`. The post-loop then cleans/rolls back per-file (and
            // prunes created dirs empty-only), so a merged dir holding a
            // pre-existing dest-only file survives — recursively deleting the
            // root would be silent data loss.
            //
            // Journal those same children: a cancel keeps every one this task
            // finished, and the journal is the only record a later reversal from
            // history has. `failed_dest` is the dest dir ROOT for a directory
            // source (safe-replace is file→file only), which is the root the leaf
            // sources rebase off.
            if let Some((src_vol, dst_vol)) = ctx.journal_volumes.as_ref() {
                journal::record_volume_transfer_source(
                    ctx.state.scope(),
                    src_vol,
                    ctx.source_volume.namer(),
                    &done_source,
                    dst_vol,
                    &failed_dest,
                    true,
                    &created_files,
                    None,
                    None,
                    &crate::journal_landed::LandedReadBack::default(),
                    overwrote,
                    &landed_from,
                );
            }
            ctx.cells.copied_paths.lock_ignore_poison().extend(created_files);
            ctx.cells.created_dirs.lock_ignore_poison().extend(task_created_dirs);
        }
        // `PathedVolumeError`'s conversion owns the branch: the side it carries
        // picks the wording, and `new_data_at` says where the user's new file is.
        self.keep_the_first_failure(ctx, WriteFailure::from(reported));
    }

    /// The FIRST failure is the one that stopped the operation, so it stays its
    /// error: a sibling's later one, the stop the drain itself caused included,
    /// is logged and dropped. The first also starts the drain, unless a person's
    /// stop already stopped the work (its own result is then this failure).
    pub(super) fn keep_the_first_failure(&mut self, ctx: &ConcurrentCopy<'_>, failure: WriteFailure) {
        if self.copy_error.is_some() {
            log::debug!(
                target: "copy",
                "copy_volumes_with_progress: op={} keeps its first failure; a draining sibling ended with detail={:?}",
                ctx.operation_id,
                failure.error.log_detail(),
            );
            return;
        }
        self.copy_error = Some(failure);
        if !ctx.state.work_stopped() {
            ctx.state.stop_work_after_failure();
        }
    }

    /// A task panicked: a failure like any other, ❌ never lost. What it had
    /// landed hands over like an aborted task's.
    fn record_panic(&mut self, ctx: &ConcurrentCopy<'_>, unsettled: UnsettledSource, ended: &JoinError) {
        log::error!(
            target: "copy",
            "copy_volumes_with_progress: op={} copy task for {} panicked: {ended}",
            ctx.operation_id,
            LogPrivate::path(&unsettled.source_path),
        );
        emit_source_outcome(
            &*ctx.events,
            ctx.operation_id,
            &unsettled.source_path,
            SourceVerdict::Failed,
            false,
        );
        let path = failed_path_text(&unsettled.source_path);
        unsettled.hand_over(ctx);
        self.keep_the_first_failure(
            ctx,
            WriteFailure::synthetic(WriteOperationError::IoError {
                path,
                message: ended.to_string().into(),
            }),
        );
    }

    /// The task `id` came back: stop holding its ledger. Its own result carries
    /// the ledger, unless it panicked, which is why the handle is returned.
    fn settle(&mut self, id: TaskId) -> Option<UnsettledSource> {
        let at = self.unsettled.iter().position(|(task, _)| *task == id)?;
        Some(self.unsettled.remove(at).1)
    }
}
