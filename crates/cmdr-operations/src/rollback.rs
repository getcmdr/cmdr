//! Managed dispatch of an operation-log rollback.
//!
//! The rollback ENGINE (what an inverse does, and the data-safety rechecks) lives
//! in [`cmdr_operation_log::rollback`]; this thin glue is the only piece that
//! needs the [`OperationManager`](super::manager) (reachable only here, inside
//! `cmdr-operations`), so it lives here. It spawns the inverse operation as a
//! MANAGED op — cancelable, lane-serialized, and shown in the queue like any
//! transfer — and bridges the manager's `OperationIntent` cancellation into the
//! engine's cancel predicate.
//!
//! Two entry points, for two different callers:
//!
//! - [`Operations::dispatch_rollback`](super::Operations::dispatch_rollback) returns after DISPATCH, not after the reversal finishes:
//!   the inverse is an async managed op, so the caller polls the original op's
//!   `rollback_state` until it leaves `rolling_back` to observe the terminal result
//!   (the "dispatch then poll" contract). The history dialog's Roll back uses it.
//! - [`Operations::undo_operations`](super::Operations::undo_operations) reverses SEVERAL operations as one action, **newest first**,
//!   awaiting each before dispatching the next, and resolves with the whole tally. The
//!   frontend's undo (`commands::operation_log::undo_operations`) and the agent's `operations_rollback`
//!   use it: a caller that reports what actually came back can't take a dispatch's "started".
//!
//! This is also the ENGINE'S EXECUTOR ([`ReversalRunner`]). The engine plans (page
//! the journal, verify the snapshot, decide the act) and hands each decided act
//! here to be performed, because the cross-volume primitives and the managed op's
//! state live on this side of the boundary and `operation_log` must not import
//! them. The runner also owns the loop's three live answers: stop ([`StopMeans`]),
//! pause (the op's `PauseGate`), and progress (`write-progress` frames).

use crate::rt::Instant;
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use std::future::Future;
use std::ops::ControlFlow;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::file_identity::{Follow, Sameness};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::content_compare::{CompareSide, ContentVerdict, compare_files};
use cmdr_fs::volume::{BackendKind, Volume, VolumeError};
use cmdr_operation_log::rollback::{
    ActRefusal, HiddenItem, InverseAct, ItemsInUse, RollbackProgress, RollbackRunner, SkipBreakdown,
};
use cmdr_operation_log::types::{OpKind, OperationId};

use super::event_sinks::OperationEventSink;
use super::state::{StopMeans, WriteOperationState};
use super::transfer::volume::{
    MoveFileRefusal, flush_landed_natively, land_file, move_file_across_volumes, prove_durable, remove_landed_source,
};
use super::types::{WriteOperationPhase, WriteOperationType, WriteProgressEvent};
use super::unblocked_removal::NodeKind;
use super::volume_streams::holds_more_streams;

/// Starting a reversal as a managed operation, and the claim it gives back when it never ran.
mod dispatch;
use dispatch::Ends;

mod edited_file;
pub(crate) use edited_file::EditedFile;
#[path = "rollback/undo_edit.rs"]
mod undo_edit;
pub use undo_edit::{EditUndo, EditUndone};

mod empty_folder;

mod hidden_item;
use hidden_item::HiddenItems;

mod in_place_acts;
pub(crate) use in_place_acts::notify_modified;
use in_place_acts::{write_attributes, write_xattr};

mod link_placed;

mod one_file;

mod verified_removal;
use verified_removal::delete_clearing_blockers;

#[path = "rollback/operation_lookup.rs"]
mod operation_lookup;

#[path = "rollback/undo.rs"]
mod undo;
pub use undo::UndoReport;

/// Map the inverse op's journal kind to the manager's `WriteOperationType` (for
/// the queue row + busy registration). The inverse kind is only ever delete /
/// move / rename / tag / attributes / edit (see [`inverse_kind`](cmdr_operation_log::rollback::inverse_kind)).
///
/// ❗ Every inverse kind but delete needs its own arm: the fallthrough names a
/// DELETE, so an attributes undo without one would show in the queue,
/// `cmdr://state`, and the quit prompt as a delete.
fn write_op_type(kind: OpKind) -> WriteOperationType {
    match kind {
        OpKind::Move => WriteOperationType::Move,
        OpKind::Rename => WriteOperationType::Rename,
        OpKind::Tag => WriteOperationType::Tag,
        OpKind::Attributes => WriteOperationType::Attributes,
        OpKind::Edit => WriteOperationType::Edit,
        // Copy/create/compress undo is a delete; the fallthrough can't be reached
        // for a real inverse kind.
        _ => WriteOperationType::Delete,
    }
}

// ── The engine's executor: what a decided act actually does ──────────────────

/// Where the reversal stands, plus when a frame of it last went out. The
/// mid-file byte callback builds its frames off this stand, so a single large
/// file's bar moves without the planner having to hear about every chunk.
// DEFAULT-OK: a reversal nobody has heard from yet stands at nothing of nothing.
#[derive(Default)]
struct FrameStand {
    /// The position in the reversal itself.
    reversing: Position,
    /// The position in the check of a compress's originals, while that runs: frames say this
    /// one, as a phase of its own.
    checking: Option<Position>,
    last_emit: Option<Instant>,
}

/// One set of counters, as the planner reported it.
// DEFAULT-OK: nothing of nothing, what a step stands at before its first report.
#[derive(Default)]
struct Position {
    files_done: u64,
    files_total: u64,
    bytes_done: u64,
    bytes_total: u64,
    current_name: Option<String>,
}

impl From<RollbackProgress<'_>> for Position {
    fn from(progress: RollbackProgress<'_>) -> Self {
        Position {
            files_done: progress.files_done,
            files_total: progress.files_total,
            bytes_done: progress.bytes_done,
            bytes_total: progress.bytes_total,
            current_name: progress.current_name.map(str::to_string),
        }
    }
}

impl Position {
    fn is_complete(&self) -> bool {
        self.files_total > 0 && self.files_done >= self.files_total
    }
}

/// The rollback engine's executor: performs each decided act with the volume
/// primitives, answers "should I stop?" off the managed op's intent, parks on its
/// pause gate, and turns the engine's per-item position into `write-progress`.
///
/// The reversal is its OWN managed operation, opened `Running`, so any move off
/// `Running` is somebody stopping it ([`StopMeans::IntentLeavesRunning`]). That
/// reading is also a forward transfer's, which is what lets it hand its state to
/// the staged per-file move. A cancelled transfer's own wind-down reads
/// differently, and goes through `WindDown`.
pub struct ReversalRunner {
    operation_id: OperationId,
    operation_type: WriteOperationType,
    state: Arc<WriteOperationState>,
    events: Arc<dyn OperationEventSink>,
    stand: std::sync::Mutex<FrameStand>,
    /// A flush of what came home between this computer's drives was refused, and nothing came home
    /// since ([`RollbackRunner::flush_home`]).
    landing_refused: AtomicBool,
    /// What a rename's undo hides for a moment.
    hidden: HiddenItems,
    /// What an edit's undo needs beyond its row.
    edit: EditedFile,
}

impl ReversalRunner {
    pub(crate) fn new(
        operation_id: OperationId,
        operation_type: WriteOperationType,
        state: Arc<WriteOperationState>,
        events: Arc<dyn OperationEventSink>,
    ) -> Self {
        let hidden = HiddenItems::of(state.scope());
        ReversalRunner {
            operation_id,
            operation_type,
            state,
            events,
            stand: std::sync::Mutex::new(FrameStand::default()),
            landing_refused: AtomicBool::new(false),
            hidden,
            edit: EditedFile::default(),
        }
    }

    /// The same, for the undo `edit` describes.
    pub(crate) fn undoing_edit(mut self, edit: EditedFile) -> Self {
        self.edit = edit;
        self
    }

    /// Renames in one call, telling [`Self::hidden`] what became of both names.
    async fn rename(
        &self,
        volume: &Arc<dyn Volume>,
        from: &AppPath,
        to: &AppPath,
        force: bool,
    ) -> Result<(), VolumeError> {
        let renamed = volume.rename(from, to, force).await;
        self.hidden.renamed_onto(to, &renamed);
        if renamed.is_ok() {
            self.hidden.moved_off(from);
        }
        renamed
    }

    /// Send a frame if the throttle allows it, or if it's one that must go out:
    /// the first (so a bar appears immediately) and the one that lands on the
    /// total (so a throttled run still ends full). `in_flight_bytes` are the bytes
    /// of the item currently streaming, which no counter has banked yet.
    fn frame(&self, in_flight_bytes: u64, must_send: bool) {
        let event = {
            let mut stand = self.stand.lock_ignore_poison();
            let due = must_send
                || stand
                    .last_emit
                    .is_none_or(|at| crate::rt::since(at) >= self.state.progress_interval);
            if !due {
                return;
            }
            stand.last_emit = Some(crate::rt::now());
            let (phase, at) = match &stand.checking {
                Some(checking) => (WriteOperationPhase::CheckingOriginals, checking),
                None => (WriteOperationPhase::RollingBack, &stand.reversing),
            };
            WriteProgressEvent::new(
                &self.operation_id,
                self.operation_type,
                phase,
                at.current_name.clone(),
                at.files_done as usize,
                at.files_total as usize,
                at.bytes_done + in_flight_bytes,
                at.bytes_total,
            )
        };
        self.state.scope().status().update(
            &self.operation_id,
            event.phase,
            event.current_file.clone(),
            event.files_done,
            event.files_total,
            event.bytes_done,
            event.bytes_total,
        );
        self.state.emit_progress_via_sink(self.events.as_ref(), event);
    }

    /// The check of a compress's originals passed and its archive is about to go: say so now,
    /// or a slow delete would run under "checking".
    fn leave_the_check(&self) {
        let was_checking = self.stand.lock_ignore_poison().checking.take().is_some();
        if was_checking {
            self.frame(0, true);
        }
    }
}

/// The place `act` leaves empty once it's done: what an undo takes back from there, or deletes.
/// `None` for an act that changes an item where it is.
fn place_it_empties(act: &InverseAct<'_>) -> Option<AppPathBuf> {
    match act {
        InverseAct::RemoveFile { path, .. }
        | InverseAct::RemoveDir { path, .. }
        | InverseAct::RemoveMovedCopy { path, .. } => Some((*path).to_owned()),
        InverseAct::Restore { from_path, .. } | InverseAct::RemoveWaitingCopy { from_path, .. } => {
            Some((*from_path).to_owned())
        }
        InverseAct::WriteXattr { .. } | InverseAct::WriteAttributes { .. } | InverseAct::RestoreOriginal { .. } => None,
    }
}

impl RollbackRunner for ReversalRunner {
    fn one_file<'a>(
        &'a self,
        a: (&'a dyn Volume, &'a AppPath),
        b: (&'a dyn Volume, &'a AppPath),
        follow: Follow,
    ) -> Pin<Box<dyn Future<Output = Sameness> + Send + 'a>> {
        let runtime = self.state.scope().host().runtime();
        Box::pin(one_file::one_file(runtime, a, b, follow))
    }

    fn link_placed_at<'a>(
        &'a self,
        volume: &'a dyn Volume,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Option<i64>> + Send + 'a>> {
        Box::pin(link_placed::link_placed_at(&self.state, volume, path))
    }

    fn perform<'a>(&'a self, act: InverseAct<'a>) -> Pin<Box<dyn Future<Output = Result<(), ActRefusal>> + Send + 'a>> {
        Box::pin(async move {
            self.leave_the_check();
            let left = place_it_empties(&act);
            // Boxed: the acts' futures are big, and this one only adds what follows them.
            let done = Box::pin(async move {
                match act {
                    // One node each, and the engine has already established that it may
                    // go: a file verified unchanged, a directory verified empty. Neither
                    // recurses.
                    InverseAct::RemoveFile { volume, path } => {
                        delete_clearing_blockers(&self.state.scope().host().runtime(), volume, path, NodeKind::File)
                            .await
                    }
                    InverseAct::RemoveDir { volume, path } => {
                        let runtime = self.state.scope().host().runtime();
                        delete_clearing_blockers(&runtime, volume, path, NodeKind::Directory).await
                    }
                    InverseAct::Restore {
                        from,
                        from_path,
                        to,
                        to_path,
                        same_volume,
                        force,
                        is_directory,
                        moved_copy_may_wait,
                    } => {
                        // Put the folder back before the file. A move of a FOLDER
                        // empties its source tree and removes it, so the original
                        // location no longer exists — and a rename into a missing
                        // parent fails with ENOENT, which reads as "already gone" and
                        // counts the item as REVERSED. A reversal reporting success
                        // having restored nothing is the one outcome this engine may
                        // never produce. Creating a directory only ever adds, so it
                        // can't take anything away from the user.
                        if let Some(parent) = to_path.parent() {
                            to.create_directory_all(parent).await?;
                        }
                        // ❗ On an object store a rename of a big file isn't one call
                        // (`Volume::rename_work`), and `rename` refuses it: that one
                        // goes back the way a cross-volume one does, copied (on the
                        // server, where it can) and then deleted.
                        //
                        // ❗ Nor does an object store's one call do for a small file: a copy and a
                        // delete inside, whose refusal doesn't say that the file is home already.
                        let renames_in_one_call = same_volume
                            && (force || !from.renames_can_copy())
                            && matches!(
                                from.rename_work(from_path).await,
                                Ok(cmdr_fs::volume::RenameWork::OneCall)
                            );
                        let renamed = match renames_in_one_call {
                            // A same-FS move / rename-back / trash-restore: one rename,
                            // atomic, nothing to stream.
                            true => match self.rename(from, from_path, to_path, force).await {
                                Ok(()) => true,
                                // `root`'s row onto a drive under it (`/Volumes/USB`): the
                                // kernel refuses the rename back (`EXDEV`), so it goes back
                                // the cross-volume way. ❌ Never forced (DETAILS § "Renames
                                // that run as moves").
                                Err(err) if !force && err.os_class() == Some(OsErrorClass::CrossDevice) => false,
                                Err(err) => return Err(err.into()),
                            },
                            false => false,
                        };
                        if renamed {
                            // A restore out of Windows' Recycle Bin drops the item's `$I`
                            // record (a no-op elsewhere). Only on a local disk; the browser
                            // build has no OS trash (`delete::trash` is gated off there).
                            #[cfg(not(target_family = "wasm"))]
                            if let Some(in_trash) = from
                                .local_path()
                                .and_then(|root| crate::wire_paths::os_key_under(&root, from_path))
                            {
                                crate::delete::trash::forget_restored(&in_trash);
                            }
                            Ok(())
                        } else if is_directory {
                            let runtime = self.state.scope().host().runtime();
                            empty_folder::remake_at_home(&runtime, (from, from_path), (to, to_path)).await
                        } else {
                            // Cross-volume, or a rename that copies: the staged per-file move, which is what buys
                            // mid-file cancel, byte progress, a `.cmdr-tmp-*` landing,
                            // retry, and stall detection. The callback carries BOTH: the
                            // stop travels to the backend as a `Break`, and the bytes so
                            // far move the bar inside one large file.
                            let on_progress = |progress: super::transfer::transfer_driver::FileProgress| {
                                if self.should_stop() {
                                    return ControlFlow::Break(());
                                }
                                self.frame(progress.written, false);
                                ControlFlow::Continue(())
                            };
                            // What an earlier flush refused was for the files before this one.
                            self.landing_refused.store(false, Ordering::Relaxed);
                            // A copy that stops may have landed all the same.
                            self.hidden.renamed_onto(to_path, &Ok(()));
                            // Only a disk's flush costs anything. A server's or a phone's write is
                            // kept once it's answered, so there each file is finished at once, which
                            // leaves the least behind when the app stops.
                            if moved_copy_may_wait && to.backend_kind() == BackendKind::Local {
                                let landing = land_file(from, from_path, to, to_path, &self.state, &on_progress);
                                let mut half = Box::pin(landing).await?;
                                half.arrived = Some(half.look_at_home(to.as_ref(), to_path).await);
                                return Err(ActRefusal::MovedCopyWaits(Box::new(half)));
                            }
                            let moving =
                                move_file_across_volumes(from, from_path, to, to_path, &self.state, &on_progress);
                            Box::pin(moving).await.map_err(|refused| match refused {
                                MoveFileRefusal::NotMoved(e) => ActRefusal::Volume(e),
                                MoveFileRefusal::SourceStays(half) => ActRefusal::MovedCopyStays(half),
                            })
                        }
                    }
                    InverseAct::RemoveWaitingCopy {
                        from,
                        from_path,
                        home,
                        home_path,
                        half,
                    } => remove_landed_source(&self.state, from, from_path, home, home_path, half)
                        .await
                        .map_err(ActRefusal::MovedCopyStays),
                    // ❗ A plain delete, which clears no lock: the person may have set it since.
                    InverseAct::RemoveMovedCopy { volume, path } => Ok(volume.delete(path).await?),
                    // The two acts that change an item in place (`rollback/in_place_acts.rs`).
                    InverseAct::WriteXattr {
                        volume_id,
                        volume,
                        path,
                        name,
                        value,
                    } => {
                        let listings = self.state.scope().host().listings();
                        write_xattr(listings, volume.as_ref(), volume_id, path, name, value).await
                    }
                    InverseAct::WriteAttributes {
                        volume_id,
                        volume,
                        path,
                        target,
                    } => write_attributes(volume.as_ref(), volume_id, path, target).await,
                    InverseAct::RestoreOriginal {
                        volume_id,
                        volume,
                        path,
                        over,
                    } => Box::pin(self.edit.put_back(&self.state, volume_id, volume, path, over)).await,
                }
            })
            .await;
            if done.is_ok()
                && let Some(place) = left
            {
                self.state.scope().host().events().item_left(&place);
            }
            done
        })
    }

    fn flush_home<'a>(
        &'a self,
        home: &'a Arc<dyn Volume>,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            // ❗ One answer for every home: the operation's own barriers say a refusal once, and the
            // first home asked may not be the one it's about.
            if self.landing_refused.load(Ordering::Relaxed) {
                return Err(VolumeError::IoError {
                    message: "the drive refused what came home".into(),
                    raw_os_error: None,
                });
            }
            if let Err(refused) = flush_landed_natively(&self.state).await {
                self.landing_refused.store(true, Ordering::Relaxed);
                return Err(refused);
            }
            prove_durable(home).await
        })
    }

    fn holds_the_same<'a>(
        &'a self,
        copy: (&'a Arc<dyn Volume>, &'a AppPath),
        kept: (&'a Arc<dyn Volume>, &'a AppPath),
        size: u64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let compared = AtomicU64::new(0);
            let on_bytes = |run: u64| {
                let so_far = compared.fetch_add(run, Ordering::Relaxed) + run;
                self.frame(so_far, false);
            };
            let runtime = self.state.scope().host().runtime();
            match compare_files(copy, kept, size, &runtime, &self.state.stop_work, &on_bytes).await {
                None => Err(VolumeError::Cancelled("the undo was stopped".into())),
                // What they wear beyond their bytes goes with the copy, too.
                Some(ContentVerdict::Same) => Ok(!one_file::wear_other_metadata(&runtime, copy, kept).await),
                Some(ContentVerdict::Differs | ContentVerdict::Unreadable(CompareSide::Right)) => Ok(false),
                // Its own answer tells one that's held from one that can't be read.
                Some(ContentVerdict::Unreadable(CompareSide::Left)) => match copy.0.open_read_stream(copy.1).await {
                    Ok(mut stream) => {
                        stream.cancel_and_release().await;
                        Ok(false)
                    }
                    Err(refused) => Err(refused),
                },
            }
        })
    }

    fn holds_more<'a>(
        &'a self,
        copy: (&'a Arc<dyn Volume>, &'a AppPath),
        kept: (&'a Arc<dyn Volume>, &'a AppPath),
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(holds_more_streams(
            &self.state,
            (&**copy.0, copy.1),
            (&**kept.0, kept.1),
        ))
    }

    fn one_rename_carries<'a>(
        &'a self,
        volume: &'a Arc<dyn Volume>,
        a: &'a AppPath,
        b: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        let runtime = self.state.scope().host().runtime();
        Box::pin(empty_folder::one_rename_carries(runtime, volume, a, b))
    }

    fn may_replace_changed(&self, live: &FileEntry) -> bool {
        self.edit.may_replace(live)
    }

    fn about_to_hide<'a>(&'a self, item: HiddenItem<'a>) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(self.hidden.about_to_hide(item))
    }

    fn should_stop(&self) -> bool {
        StopMeans::IntentLeavesRunning.requested(self.state.intent())
    }

    fn pace_between_items(&self) -> Option<Duration> {
        self.state.scope().host().pacing().rollback_pace()
    }

    fn wait_while_paused(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            self.state
                .pause_gate
                .wait_while_paused_until(&|| self.should_stop())
                .await;
        })
    }

    fn is_paused(&self) -> bool {
        self.state.pause_gate.is_paused()
    }

    fn report_progress(&self, progress: RollbackProgress<'_>) {
        // A frame that must go out whatever the throttle says: the first, one that starts a
        // step (the first stat on a slow server can outlast many intervals), one whose count
        // went back (a check starting over after a pause), and one that reaches the total. So
        // a bar appears at once, says what it's counting, and ends full.
        let must_send = {
            let mut stand = self.stand.lock_ignore_poison();
            let first = stand.last_emit.is_none();
            let checking = progress.checking_originals;
            let position = Position::from(progress);
            let complete = position.is_complete();
            let turned = if checking {
                let now = position.files_done;
                let before = stand.checking.replace(position);
                before.is_none_or(|before| now < before.files_done)
            } else if stand.checking.is_some() && self.should_stop() {
                // Stopped inside the check: the archive stays, so the closing frame would name
                // a delete that never started.
                return;
            } else {
                stand.reversing = position;
                stand.checking.take().is_some()
            };
            first || turned || complete
        };
        self.frame(0, must_send);
    }

    fn report_waiting(&self, in_use: Option<ItemsInUse>) {
        self.state.set_items_in_use(in_use);
        self.frame(0, true);
    }
}

impl super::types::OperationSnapshot {
    /// Whether this operation's strategy can reverse. Whether to offer it right now is the
    /// view's call on top of it, keyed on the phase.
    pub fn can_reverse(&self) -> bool {
        self.rollback_support == super::types::RollbackSupport::Supported
    }
}

/// A reversal a test can watch, stop, and park.
#[cfg(any(test, feature = "testing"))]
#[path = "rollback/live_reversal.rs"]
mod live_reversal;
#[cfg(any(test, feature = "testing"))]
pub use live_reversal::Reversal;

#[cfg(test)]
#[path = "rollback/runner_tests.rs"]
mod tests;

// The operation log's rollback planner, driven end to end by this executor. The
// planner lives in `cmdr-operation-log`; its pure helpers are tested there.
#[cfg(test)]
mod planner_tests;
