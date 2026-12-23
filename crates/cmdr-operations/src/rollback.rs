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
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cmdr_fs::rt::Runtime as Handle;
use tokio::sync::oneshot;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::content_compare::{CompareSide, ContentVerdict, compare_files};
use cmdr_fs::volume::{DEFAULT_VOLUME_ID, Volume, VolumeError};
use cmdr_operation_log::query::RollbackSelection;
use cmdr_operation_log::rollback::{
    ActRefusal, HiddenItem, InverseAct, InversePlan, ItemsInUse, RollbackDispatch, RollbackProgress, RollbackRefusal,
    RollbackReport, RollbackRunner, SkipBreakdown, check_rollbackable, execute_rollback_with_selection, inverse_kind,
    rollback_operation_with_selection,
};
use cmdr_operation_log::store::{OperationRow, open_read_connection, read_operation};
use cmdr_operation_log::types::{Initiator, OpKind, OperationId};
use cmdr_operation_log::writer::OperationLogWriter;

use super::event_sinks::OperationEventSink;
use super::in_flight_temps::{Parked, ParkedItems};
use super::manager::{ManagedTaskGuard, OperationDescriptor, OperationSummaryText};
use super::state::{StopMeans, WriteOperationState};
use super::transfer::volume::{MoveFileRefusal, move_file_across_volumes};
use super::types::{DEFAULT_PROGRESS_INTERVAL_MS, WriteOperationPhase, WriteOperationType, WriteProgressEvent};
use super::unblocked_removal::{NodeKind, RemovalRefused};

#[path = "rollback/in_place_acts.rs"]
mod in_place_acts;
pub(crate) use in_place_acts::notify_modified;
use in_place_acts::{write_attributes, write_xattr};

#[path = "rollback/operation_lookup.rs"]
mod operation_lookup;
use operation_lookup::OperationLookup;

#[path = "rollback/undo.rs"]
mod undo;
pub use undo::UndoReport;

/// Map the inverse op's journal kind to the manager's `WriteOperationType` (for
/// the queue row + busy registration). The inverse kind is only ever delete /
/// move / rename / tag / attributes (see [`inverse_kind`]).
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
    operation_id: String,
    operation_type: WriteOperationType,
    state: Arc<WriteOperationState>,
    events: Arc<dyn OperationEventSink>,
    stand: std::sync::Mutex<FrameStand>,
    /// The ledger's records of what a rename's undo hides for a moment.
    parked: ParkedItems,
    /// The one it has under a private name right now, with that name.
    hidden: std::sync::Mutex<Option<(AppPathBuf, Parked)>>,
}

impl ReversalRunner {
    pub(crate) fn new(
        operation_id: String,
        operation_type: WriteOperationType,
        state: Arc<WriteOperationState>,
        events: Arc<dyn OperationEventSink>,
    ) -> Self {
        let parked = ParkedItems::of(state.scope());
        ReversalRunner {
            operation_id,
            operation_type,
            state,
            events,
            stand: std::sync::Mutex::new(FrameStand::default()),
            parked,
            hidden: std::sync::Mutex::new(None),
        }
    }

    /// An item moved off `from`: if that was its private name, there's nothing to remember.
    fn note_moved(&self, from: &AppPath) {
        let mut hidden = self.hidden.lock_ignore_poison();
        if hidden.as_ref().is_some_and(|(private, _)| **private == *from)
            && let Some((_, parked)) = hidden.take()
        {
            self.parked.landed(parked);
        }
    }

    /// Hands an item that may still be hidden to the leftover sweep, which finds nothing to do
    /// for one that never moved.
    fn leave_hidden(&self) {
        if let Some((_, parked)) = self.hidden.lock_ignore_poison().take() {
            self.parked.leave(parked);
        }
    }

    /// The reversal is over and its journal closed: whatever it had to leave hidden gets a
    /// name from the leftover sweep.
    fn release_hidden(&self) {
        self.leave_hidden();
        self.parked.release();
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
                self.operation_id.clone(),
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

impl RollbackRunner for ReversalRunner {
    fn perform<'a>(&'a self, act: InverseAct<'a>) -> Pin<Box<dyn Future<Output = Result<(), ActRefusal>> + Send + 'a>> {
        Box::pin(async move {
            self.leave_the_check();
            match act {
                // One node each, and the engine has already established that it may
                // go: a file verified unchanged, a directory verified empty. Neither
                // recurses.
                InverseAct::RemoveFile { volume, path } => {
                    delete_clearing_blockers(&self.state.scope().host().runtime(), volume, path, NodeKind::File).await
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
                        true => match from.rename(from_path, to_path, force).await {
                            Ok(()) => {
                                self.note_moved(from_path);
                                true
                            }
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
                        move_file_across_volumes(from, from_path, to, to_path, &self.state, &on_progress)
                            .await
                            .map_err(|refused| match refused {
                                MoveFileRefusal::NotMoved(e) => ActRefusal::Volume(e),
                                MoveFileRefusal::SourceStays(half) => ActRefusal::MovedCopyStays(half),
                            })
                    }
                }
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
            }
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
                Some(ContentVerdict::Same) => Ok(true),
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

    fn about_to_hide<'a>(&'a self, item: HiddenItem<'a>) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            // Rotations run one after the other, so an earlier one is over.
            self.leave_hidden();
            let parked = self
                .parked
                .park_on(
                    item.volume_id,
                    item.volume.as_ref(),
                    item.private,
                    item.before,
                    item.home,
                )
                .await;
            let Ok(parked) = parked else { return false };
            *self.hidden.lock_ignore_poison() = Some((item.private.to_owned(), parked));
            true
        })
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

/// The planner verified the item as this operation's own right before this
/// act, so what the removal clears is what the copy carried over
/// (`unblocked_removal.rs`).
async fn delete_clearing_blockers(
    runtime: &Handle,
    volume: &Arc<dyn Volume>,
    path: &AppPath,
    kind: NodeKind,
) -> Result<(), ActRefusal> {
    super::unblocked_removal::delete_clearing_blockers(runtime, volume, path, kind)
        .await
        .map_err(|refused| match refused {
            RemovalRefused::Volume(e) => ActRefusal::Volume(e),
            RemovalRefused::Locked => ActRefusal::Locked,
        })
}

/// Held by a reversal's start until it runs. Dropped unrun (cancelled while it waited in
/// the queue), it gives the claimed operation back: nothing else would, and it read
/// `rolling_back`, refusing every new undo, until the next launch's reconcile.
struct UnrunReversal {
    writer: OperationLogWriter,
    /// The operation as the gate read it; `None` once the reversal runs and owns its ending.
    original: Option<OperationRow>,
}

impl UnrunReversal {
    fn starts(mut self) {
        self.original = None;
    }
}

impl Drop for UnrunReversal {
    fn drop(&mut self) {
        let Some(original) = &self.original else { return };
        // The gate admits only `rollbackable` and `partially_rolled_back`, so the state it
        // read is the one to go back to.
        let op_id = OperationId::from_wire(original.op_id.as_str());
        if let Err(e) = self.writer.set_rollback_state(&op_id, original.rollback_state, None) {
            log::warn!(target: "operation_log", "rollback: giving back an unrun claim failed: {e}");
        }
    }
}

impl super::types::OperationSnapshot {
    /// Whether this operation's strategy can reverse. Whether to offer it right now is the
    /// view's call on top of it, keyed on the phase.
    pub fn can_reverse(&self) -> bool {
        self.rollback_support == super::types::RollbackSupport::Supported
    }
}

impl crate::Operations {
    /// Roll back operation `op_id`: gate it, set it `rolling_back`, and spawn its
    /// inverse as a managed op. Returns the inverse op's id (the reversal runs
    /// asynchronously; poll the original op's `rollback_state` for the terminal
    /// result). A refusal (unknown / already rolling back / not rollbackable / a
    /// volume disconnected / a selection it can't run) surfaces typed; the entry
    /// resets `rolling_back` on a synchronous spawn failure so a retry isn't wedged.
    ///
    /// `selection` narrows the reversal to the rows it takes (the Operation log's
    /// item tree); `None` takes every row, the default "undo the whole thing" and
    /// "Roll back the rest". MCP and undo always pass `None`.
    ///
    /// `events` is built at the IPC/MCP edge like every other managed op's sink: the
    /// pipeline in here never constructs one (see `mod.rs`).
    pub fn dispatch_rollback(
        &self,
        op_id: &OperationId,
        initiator: Initiator,
        selection: Option<&RollbackSelection>,
        events: Arc<dyn OperationEventSink>,
    ) -> Result<RollbackDispatch, RollbackRefusal> {
        self.dispatch_inverse(op_id, initiator, selection, events, None)
    }

    /// Operation `op_id`'s journal row, if a rollback could start on it right now: the gate a
    /// dispatch runs first (unknown, already rolling back, not rollbackable, a volume it needs
    /// disconnected), run on its own so a caller can refuse or ask BEFORE anything is set
    /// `rolling_back`. Changes nothing; the dispatch gates again, so a race between the two
    /// still ends in a typed refusal.
    pub fn rollback_gate(&self, op_id: &OperationId) -> Result<OperationRow, RollbackRefusal> {
        let writer = self.operation_log().writer().ok_or(RollbackRefusal::UnknownOperation)?;
        let conn = open_read_connection(writer.db_path()).map_err(|_| RollbackRefusal::UnknownOperation)?;
        let row = read_operation(&conn, op_id.as_str())
            .map_err(|_| RollbackRefusal::UnknownOperation)?
            .ok_or(RollbackRefusal::UnknownOperation)?;
        check_rollbackable(self.host().volumes(), &row)?;
        Ok(row)
    }

    /// [`Self::dispatch_rollback`] answering the inverse's id plus a channel that resolves with its
    /// [`RollbackReport`] once the reversal finishes.
    ///
    /// This is what lets a caller reverse several operations IN ORDER (see
    /// [`Self::undo_operations`]) and report a complete tally, rather than dispatching them
    /// all and hoping the queue reverses them in the right sequence. The reversal is
    /// still a normal managed op — queued, lane-serialized, and cancelable — so
    /// awaiting it also waits out anything already holding the lane.
    fn dispatch_inverse_reported(
        &self,
        op_id: &OperationId,
        initiator: Initiator,
        events: Arc<dyn OperationEventSink>,
    ) -> Result<(OperationId, oneshot::Receiver<RollbackReport>), RollbackRefusal> {
        let (report_tx, report_rx) = oneshot::channel();
        // An undo reverses the whole operation.
        let dispatched = self.dispatch_inverse(op_id, initiator, None, events, Some(report_tx))?;
        Ok((OperationId::from_wire(dispatched.inverse_op_id), report_rx))
    }

    fn dispatch_inverse(
        &self,
        op_id: &OperationId,
        initiator: Initiator,
        selection: Option<&RollbackSelection>,
        events: Arc<dyn OperationEventSink>,
        report: Option<oneshot::Sender<RollbackReport>>,
    ) -> Result<RollbackDispatch, RollbackRefusal> {
        // No writer means the journal never opened, so there's nothing to roll back.
        let writer = self.operation_log().writer().ok_or(RollbackRefusal::UnknownOperation)?;
        let vm = self.host().volumes();

        let plan = rollback_operation_with_selection(vm, &writer, op_id, selection, |plan| {
            self.spawn_managed_inverse(&writer, plan, initiator, Arc::clone(&events), report)
        })?;
        Ok(RollbackDispatch {
            inverse_op_id: plan.inverse_op_id.to_string(),
        })
    }

    /// Register the inverse operation with the manager. Runs synchronously inside
    /// [`rollback_operation_with_selection`]'s spawn hook: a volume that dropped between the gate and
    /// here is a synchronous spawn failure — returned typed so the entry
    /// resets `rolling_back`.
    fn spawn_managed_inverse(
        &self,
        writer: &OperationLogWriter,
        plan: &InversePlan,
        initiator: Initiator,
        events: Arc<dyn OperationEventSink>,
        report: Option<oneshot::Sender<RollbackReport>>,
    ) -> Result<(), RollbackRefusal> {
        let vm = self.host().volumes();
        let original = plan.original.clone();
        // The gate's normalized selection; the engine normalizes it again before it runs.
        let selection = plan.selection.clone();
        let inverse_op_id = plan.inverse_op_id.clone();

        // Resolve the lanes + ejectable volume ids from the volumes the op touches.
        // A missing volume here is the sync spawn failure.
        let mut lanes = Vec::new();
        let mut volume_ids = Vec::new();
        for id in [original.source_volume_id.as_deref(), original.dest_volume_id.as_deref()]
            .into_iter()
            .flatten()
        {
            match vm.get(id) {
                Some(volume) => {
                    let lane = volume.lane_key();
                    if !lanes.contains(&lane) {
                        lanes.push(lane);
                    }
                    if id != DEFAULT_VOLUME_ID && !volume_ids.contains(&id.to_string()) {
                        volume_ids.push(id.to_string());
                    }
                }
                None => {
                    return Err(RollbackRefusal::VolumeUnavailable {
                        volume_id: id.to_string(),
                    });
                }
            }
        }
        if lanes.is_empty() {
            lanes.push(cmdr_fs::volume::LaneKey::new(DEFAULT_VOLUME_ID));
        }

        let shares = volume_ids.clone();
        let op_type = write_op_type(inverse_kind(original.kind));
        let descriptor = OperationDescriptor {
            operation_id: inverse_op_id.clone(),
            operation_type: op_type,
            lanes,
            volume_ids,
            // Where the reversal will act, read off the newest journal row at dispatch
            // (`cmdr_operation_log::rollback::summarize_inverse`), so the queue row isn't
            // nameless while it works.
            summary: OperationSummaryText {
                source: plan.summary.from.clone(),
                destination: plan.summary.to.clone(),
                items: None,
            },
            // This IS the reversal. Offering to roll back a rollback would ask the
            // engine to re-apply what the person just chose to undo.
            rollback_support: crate::types::RollbackSupport::IsReversal,
            // No scan preview: nothing walked a tree to plan this op.
            preview_id: None,
            // The ORIGINAL kind, so every surface naming this op words it by what the
            // reversal will DO ("Putting files back" for a move, not "Moving"). The
            // inverse kind alone can't say that: `Move` covers undoing a move AND
            // undoing a trash, and `Delete` covers undoing a copy, a new folder, and
            // a compress.
            reverses: Some(original.kind),
        };
        // The cadence every other transfer's bar runs at. A zero interval would mean
        // no throttle at all, and a million-item reversal emitting an event per item.
        let state = Arc::new(self.new_operation_state(Duration::from_millis(DEFAULT_PROGRESS_INTERVAL_MS)));

        let unrun = UnrunReversal {
            writer: writer.clone(),
            original: Some(original.clone()),
        };
        let writer = writer.clone();
        let state_for_op = Arc::clone(&state);
        let state_for_lookup = Arc::clone(&state);
        let deferred = move |ops: crate::Operations| -> Pin<Box<dyn Future<Output = ()> + Send>> {
            unrun.starts();
            Box::pin(async move {
                let guard = ManagedTaskGuard::new(ops.manager(), inverse_op_id.clone());
                // The engine's hands and its three live answers. The reversal is its OWN
                // managed operation, opened `Running`, so any move off `Running` is
                // somebody stopping the reversal itself.
                let runner = ReversalRunner::new(inverse_op_id.to_string(), op_type, state_for_op, events);
                // What goes back may be a link, whose target a mounted share would move or delete
                // instead (`share_links.rs`). Before the reversal takes either volume.
                for id in &shares {
                    ops.host().volumes().connect_share_soon(id).await;
                }
                let volumes = OperationLookup(&state_for_lookup);
                let outcome = execute_rollback_with_selection(
                    &volumes,
                    &writer,
                    &original,
                    &inverse_op_id,
                    initiator,
                    selection.as_ref(),
                    &runner,
                )
                .await;
                // Every reversal that ran, from either entry point, ends here, so this
                // is the one place its analytics can't be missed or doubled.
                ops.host()
                    .events()
                    .rollback_settled(initiator, selection.is_some(), &outcome);
                runner.release_hidden();
                guard.disarm();
                ops.manager().on_settled(&inverse_op_id);
                // Hand the tally to a caller awaiting it (a multi-operation undo), ❗ only
                // once the reversal has left the queue: a caller that asks the queue next
                // would find it still running. A dropped receiver (the caller went away)
                // is not a problem: the reversal already happened and is journaled.
                if let Some(report) = report {
                    let _ = report.send(outcome);
                }
            })
        };

        self.manager().spawn_managed(descriptor, state, Box::new(deferred));
        Ok(())
    }
}

// ── The test fixture for a live reversal ─────────────────────────────────────

/// A reversal a test can watch, stop, and park.
///
/// It carries what the manager would have registered — an operation state under a
/// unique id — plus a sink that keeps every frame and the PRODUCTION executor over
/// both. Registering the state is what lets a test stop or pause a running
/// reversal through the very calls the queue window makes
/// (`cancel_write_operation` / `pause_operation`) instead of reaching into the
/// intent atom, which `docs/testing.md` names as the anti-pattern for this hot
/// spot. `pub(crate)` because the planner's end-to-end suite (`planner_tests`)
/// drives the planner and this executor as the pair they are.
#[cfg(any(test, feature = "testing"))]
pub struct Reversal {
    /// The engine its state is registered in, which the controls ask.
    engine: super::Operations,
    operation_id: OperationId,
    events: Arc<super::CollectorEventSink>,
    runner: ReversalRunner,
}

#[cfg(any(test, feature = "testing"))]
impl Reversal {
    /// A reversal that behaves like a dispatched one: its own `Running` operation,
    /// reporting every frame it's given.
    ///
    /// The unthrottled interval is deliberate: a test that has to CATCH a reversal
    /// mid-file needs to see the bytes move, and an in-memory volume finishes a
    /// megabyte inside any real interval. The throttle itself is pinned separately.
    ///
    /// Registered under `tag` on `engine`, the engine the operation it reverses
    /// ran on; the registration lives as long as that engine does.
    pub fn on(engine: &super::Operations, tag: &str) -> Self {
        Self::emitting_every(engine, tag, Duration::ZERO)
    }

    /// [`Self::on`] with an explicit progress interval.
    pub(crate) fn emitting_every(engine: &super::Operations, tag: &str, progress_interval: Duration) -> Self {
        let state = Arc::new(engine.new_operation_state(progress_interval));
        engine
            .registry()
            .insert(OperationId::from_wire(tag), Arc::clone(&state));
        Self::running(super::Operations::clone(engine), tag.to_string(), state)
    }

    fn running(engine: super::Operations, operation_id: String, state: Arc<WriteOperationState>) -> Self {
        let events = Arc::new(super::CollectorEventSink::new());
        let runner = ReversalRunner::new(
            operation_id.clone(),
            WriteOperationType::Move,
            state,
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
        );
        Reversal {
            engine,
            operation_id: OperationId::from_wire(operation_id),
            events,
            runner,
        }
    }

    /// The executor, for `execute_rollback`.
    pub fn runner(&self) -> &ReversalRunner {
        &self.runner
    }

    /// The id the reversal is registered under: what a test hands to
    /// `cancel_write_operation`, `pause_operation`, or `resume_operation`.
    pub fn op_id(&self) -> &OperationId {
        &self.operation_id
    }

    /// Every progress frame emitted so far, oldest first.
    pub fn frames(&self) -> Vec<WriteProgressEvent> {
        use cmdr_fs::ignore_poison::IgnorePoison;
        self.events.progress.lock_ignore_poison().clone()
    }

    /// Stop the reversal, through the call the queue window's Cancel makes.
    pub fn stop(&self) {
        self.engine.cancel_write_operation(self.op_id(), false);
    }

    /// Park the reversal, through the call `pause_operation` makes on the live
    /// state (the manager half of that pair only flips the row's status).
    pub fn pause(&self) {
        assert!(
            self.engine.pause_write_operation(self.op_id()),
            "the reversal's state must be registered for a pause to reach it"
        );
    }

    /// Let it go again, through `resume_operation`'s half of the same pair.
    pub fn resume(&self) {
        assert!(
            self.engine.resume_write_operation(self.op_id()),
            "the reversal's state must be registered for a resume to reach it"
        );
    }
}

#[cfg(test)]
#[path = "rollback/runner_tests.rs"]
mod tests;

// The operation log's rollback planner, driven end to end by this executor. The
// planner lives in `cmdr-operation-log`; its pure helpers are tested there.
#[cfg(test)]
mod planner_tests;
