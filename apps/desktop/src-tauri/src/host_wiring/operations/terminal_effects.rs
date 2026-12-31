//! What a terminal event does besides reaching the frontend, and in what order.
//!
//! `TauriEventSink`'s four terminal emits (`write-complete`, `write-cancelled`,
//! `write-error`, `write-settled`) each carry app side effects: the completion
//! analytics, the MCP terminal ring, the failure `warn!`, the retained failure,
//! the drop-folder release, the clipboard cut's settle (`clipboard/cut_paste.rs`),
//! and the free-space hint. The order is part of the contract (the ring and the
//! retained failure must land BEFORE the frontend hears, see each function), so
//! it lives here, once, as plain functions over a [`TerminalEffects`] port. The
//! sink passes [`AppTerminalEffects`] and its real `emit`; a test passes a
//! recorder and reads back the sequence (`terminal_effects_tests.rs`).
//!
//! ❌ Not on `OperationEventSink` or `CollectorEventSink`: test sinks stay
//! side-effect-free.

use super::analytics::emit_completion_analytics;
use crate::clipboard::cut_paste::MoveEnding;
use crate::grants::agent_ops::agent_ops;
use cmdr_agent_tools::{SettledEnding, SettledOp, SkipList};
use cmdr_fs::volume::VolumeId;
use cmdr_operation_log::types::OperationId;
use cmdr_operations::{
    Operations, SkippedItems, WriteCancelledEvent, WriteCompleteEvent, WriteErrorEvent, WriteOperationError,
    WriteOperationType, WriteSettledEvent, WriteSourceItemDoneEvent,
};
use cmdr_ui_state::terminal_ops;

/// The app side effects a terminal event can carry, one method each.
pub(crate) trait TerminalEffects {
    /// PII-free completion analytics for a progressed op.
    fn completion_analytics(&self, event: &WriteCompleteEvent);
    /// MCP's terminal ring, which `await operation_complete` and `operation_status` read. It
    /// signals no waiter yet: the skip list arrives with `write-settled` ([`Self::note_settled`]),
    /// and a waiter woken before it would read "completed" with nothing left out.
    fn record_terminal(&self, operation_id: &OperationId, outcome: SettledOp);
    /// `write-settled`: the skip list joins the ring entry, then waiters wake.
    fn note_settled(&self, operation_id: &OperationId, skipped: Option<SkippedItems>);
    /// The one log line that keeps a failure's technical reason.
    fn warn_failure(&self, event: &WriteErrorEvent);
    /// The manager's out-of-band failure list.
    fn retain_failure(&self, event: &WriteErrorEvent);
    /// What a canceled move or copy brought, which has no row: its dialog's button, and pasting the same cut again,
    /// go on from there. ❌ Not once a rollback took anything back.
    fn retain_canceled(&self, event: &WriteCancelledEvent);
    /// The same list, for an operation that went through and left files behind.
    fn retain_partly_done(&self, event: &WriteCompleteEvent);
    /// An operation that stopped because its volume was gone says so itself, so the panes that
    /// leave the volume needn't (`crates/cmdr-drives/src/departures.rs`).
    fn note_volume_gone(&self, event: &WriteErrorEvent);
    /// The pane's free-space readout re-reads purgeable space on its next poll.
    fn expect_space_change(&self);
    /// A promised drop's folder the operation read from goes (`drop_in/folders.rs`).
    fn release_drop_folder(&self, operation_id: &OperationId);
    /// A paste of a cut settles: the clipboard then holds what the move left of it
    /// (`clipboard/cut_paste.rs`).
    fn settle_clipboard_cut(&self, operation_id: &OperationId, ending: MoveEnding);
}

/// The production effects, retaining failures on `operations` (`None` only
/// before `install`, which no sink can reach).
pub(crate) struct AppTerminalEffects<'a> {
    pub(crate) operations: Option<&'a Operations>,
}

impl TerminalEffects for AppTerminalEffects<'_> {
    fn completion_analytics(&self, event: &WriteCompleteEvent) {
        emit_completion_analytics(event);
    }

    fn record_terminal(&self, operation_id: &OperationId, outcome: SettledOp) {
        // Asked while the queue still holds it, so the entry is there.
        let agent = agent_ops().agent_of(operation_id);
        terminal_ops::record_quietly(operation_id, outcome, agent);
    }

    fn note_settled(&self, operation_id: &OperationId, skipped: Option<SkippedItems>) {
        terminal_ops::settle(operation_id, skipped);
    }

    fn warn_failure(&self, event: &WriteErrorEvent) {
        // The one place a failing write operation writes its technical reason
        // down. Everything else about the failure travels as the typed variant:
        // the frontend logs its typed fields WITHOUT `message`
        // (`write-error-for-log.ts`), since only this side can mark the names in
        // the OS's words (ERR-RB2XQ), and the detail string reaches only the
        // error dialog's collapsed "Technical details". Without this
        // line an error-report bundle records `Trash error: io_error` and the
        // OS's actual words are gone (ERR-BPAPM, 2026-09-08).
        //
        // WARN, not `log_error!`, deliberately: the frontend already raises this
        // same failure at error level, and a second error-level line would push
        // one user-visible failure over the auto-dispatcher's "2 errors within
        // 60s" threshold on its own. The file target is always Debug, so a warn
        // still lands in every bundle.
        //
        // The typed variant's JSON over a hand-written sentence: it carries the
        // path and the message in named fields and can't drift from them, and
        // `log_detail` marks each value, so a report hashes a name exactly
        // instead of guessing where it ends (a derived `{:?}` shipped most of a
        // filename holding ", ", cmdr-reports#103).
        log::warn!(
            target: "write_operations",
            "op {} ({:?}) failed: detail={:?}",
            event.operation_id,
            event.operation_type,
            event.error.log_detail()
        );
    }

    fn retain_failure(&self, event: &WriteErrorEvent) {
        // The engine's `retain_failure` itself decides what counts as a failure
        // and emits nothing while the op's record is live.
        if let Some(operations) = self.operations {
            operations.retain_unfinished(
                &OperationId::from_wire(event.operation_id.as_str()),
                event.operation_type,
                Some(&event.error),
                event.not_transferred.as_ref(),
            );
        }
    }

    fn retain_canceled(&self, event: &WriteCancelledEvent) {
        if let Some(operations) = self.operations {
            let operation_id = OperationId::from_wire(event.operation_id.as_str());
            operations.retain_unfinished(&operation_id, event.operation_type, None, None);
        }
    }

    fn retain_partly_done(&self, event: &WriteCompleteEvent) {
        if let Some(operations) = self.operations {
            operations.retain_unfinished(
                &OperationId::from_wire(event.operation_id.as_str()),
                event.operation_type,
                None,
                event.not_transferred.as_ref(),
            );
        }
    }

    fn note_volume_gone(&self, event: &WriteErrorEvent) {
        if let Some(volume_id) = volume_it_lost(&event.error) {
            cmdr_drives::departures::told_by_operation(&volume_id);
        }
    }

    fn expect_space_change(&self) {
        // A delete under a local snapshot frees space `statfs` never sees
        // (`volumes/live_space.rs`).
        #[cfg(target_os = "macos")]
        cmdr_local::live_space::expect_space_change();
    }

    fn release_drop_folder(&self, operation_id: &OperationId) {
        crate::drop_in::folders::release_for_operation(operation_id);
    }

    fn settle_clipboard_cut(&self, operation_id: &OperationId, ending: MoveEnding) {
        crate::clipboard::cut_paste::settle_for_operation(operation_id, ending);
    }
}

/// The volume whose going away stopped the operation, `None` when something else did. The transfer's
/// own record of its sides first; else the registry's, which still holds the volume here: a volume
/// that left before its operation stopped was in use then, and its event says so.
fn volume_it_lost(error: &WriteOperationError) -> Option<VolumeId> {
    match error {
        WriteOperationError::DeviceDisconnected { side: Some(side), .. } => Some(side.volume_id.clone()),
        WriteOperationError::DeviceDisconnected { path, side: None }
        | WriteOperationError::ServerConnectionLost { path, .. } => {
            crate::volume_registry::get_volume_manager().mount_id_for_path(path)
        }
        _ => None,
    }
}

/// Whether a completed operation took every item it was given: nothing skipped on a conflict, no
/// Locked item kept in place, nothing it couldn't transfer, and nothing that appeared mid-move left in the source.
fn took_everything(event: &WriteCompleteEvent) -> bool {
    event.files_skipped == 0
        && event.locked_kept.is_none()
        && event.appeared_during_move.is_none()
        && event.not_transferred.is_none()
}

/// How many items the trash refused, which the completion's counts leave out: they're neither gone
/// nor skipped, and an agent told only the counts would take the batch for done.
fn refused_by_the_trash(event: &WriteCompleteEvent) -> u64 {
    event
        .refused
        .as_ref()
        .map_or(0, |refused| u64::from(refused.item_count))
}

/// What a move left in the old place that no count has. The originals kept for want of a date have one of
/// their own.
fn stayed_in_source(event: &WriteCompleteEvent) -> u64 {
    event.appeared_during_move.as_ref().map_or(0, |left| {
        let stayed = [
            left.item_count,
            left.changed_count,
            left.unproven_count.saturating_sub(left.undated_count),
            left.not_held_count,
            left.streams_kept_count,
        ];
        stayed.into_iter().map(u64::from).sum()
    })
}

/// `write-complete`: analytics, then the ring, the drop-folder release, the clipboard cut's
/// settle, the retained row of one that left files behind, then the emit.
pub(crate) fn complete(fx: &impl TerminalEffects, event: WriteCompleteEvent, emit: impl FnOnce(WriteCompleteEvent)) {
    let operation_id = OperationId::from_wire(event.operation_id.as_str());
    // Categorical only (op, a count bucket, a bool); never names or paths. Fires
    // before the emit so it can read the event the emit moves.
    fx.completion_analytics(&event);
    // Recorded for MCP before the frontend event fires (the emit-site pattern
    // `listing_errors` uses), since the manager removes the op before
    // `operations-changed` could carry a terminal status.
    let only_copied = event
        .appeared_during_move
        .as_ref()
        .map_or(0, |left| u64::from(left.undated_count));
    fx.record_terminal(
        &operation_id,
        SettledOp {
            operation_type: event.operation_type,
            ending: match event.not_transferred {
                Some(_) => SettledEnding::PartlyDone,
                None => SettledEnding::Completed,
            },
            files_done: Some(
                (event.files_processed.saturating_sub(event.files_skipped) as u64).saturating_sub(only_copied),
            ),
            files_skipped: Some(event.files_skipped as u64 + refused_by_the_trash(&event)),
            bytes_done: Some(event.bytes_processed),
            originals_kept: only_copied,
            error: None,
            skipped: SkipList::Pending,
            not_transferred: event.not_transferred.as_ref().map(|list| list.for_the_log()),
            not_confirmed: event.durability_unconfirmed.is_some(),
            stayed_in_source: stayed_in_source(&event),
            archive_files_left_out: event.unlisted_in_archive as u64,
        },
    );
    // The copy out of a promised drop's folder is done with it.
    fx.release_drop_folder(&operation_id);
    let ending = if took_everything(&event) {
        MoveEnding::TookEverything
    } else {
        MoveEnding::LeftSome
    };
    fx.settle_clipboard_cut(&operation_id, ending);
    // Kept as a failure is, for its list: the event reaches only a window that listens now.
    if event.not_transferred.is_some() {
        fx.retain_partly_done(&event);
    }
    emit(event);
}

fn stopped_with(some_arrived: bool) -> MoveEnding {
    match some_arrived {
        true => MoveEnding::SomeArrived,
        false => MoveEnding::LeftSome,
    }
}

/// Whether a canceled move has some of its files at the destination: gone from their old place, or in both.
fn some_arrived_by_cancel(event: &WriteCancelledEvent) -> bool {
    event.operation_type == WriteOperationType::Move
        && (event.files_processed > 0 || event.rollback.originals_still_in_place.is_some())
}

/// `write-cancelled`: the ring, the drop-folder release, what a move brought, the clipboard cut's settle, then
/// the emit.
pub(crate) fn cancelled(fx: &impl TerminalEffects, event: WriteCancelledEvent, emit: impl FnOnce(WriteCancelledEvent)) {
    let operation_id = OperationId::from_wire(event.operation_id.as_str());
    fx.record_terminal(
        &operation_id,
        SettledOp {
            operation_type: event.operation_type,
            ending: SettledEnding::Cancelled,
            files_done: Some(event.files_processed as u64),
            files_skipped: None,
            bytes_done: None,
            originals_kept: 0,
            error: None,
            skipped: SkipList::Pending,
            not_transferred: event.not_transferred.as_ref().map(|list| list.for_the_log()),
            not_confirmed: false,
            stayed_in_source: 0,
            archive_files_left_out: 0,
        },
    );
    fx.release_drop_folder(&operation_id);
    let ending = if event.rollback.put_everything_back() {
        MoveEnding::PutBack
    } else {
        stopped_with(event.rollback.took_nothing_back() && some_arrived_by_cancel(&event))
    };
    if event.rollback.took_nothing_back() {
        fx.retain_canceled(&event);
    }
    fx.settle_clipboard_cut(&operation_id, ending);
    emit(event);
}

/// `write-error`: the ring, the `warn!`, the retained failure, the clipboard cut's settle, then
/// the emit. A failed copy KEEPS its drop folder, so the error dialog's Retry still finds the files.
pub(crate) fn error(fx: &impl TerminalEffects, event: WriteErrorEvent, emit: impl FnOnce(WriteErrorEvent)) {
    let operation_id = OperationId::from_wire(event.operation_id.as_str());
    // How far it got, when it measured anything before it stopped.
    let stop = event.progress_at_stop.as_ref();
    fx.record_terminal(
        &operation_id,
        SettledOp {
            operation_type: event.operation_type,
            ending: SettledEnding::Failed,
            files_done: stop.map(|at| at.items_done),
            files_skipped: None,
            bytes_done: stop.map(|at| at.bytes_done),
            originals_kept: 0,
            error: Some(event.error.clone()),
            skipped: SkipList::Pending,
            not_transferred: event.not_transferred.as_ref().map(|list| list.for_the_log()),
            not_confirmed: false,
            stayed_in_source: 0,
            archive_files_left_out: 0,
        },
    );
    let tally = stop.and_then(|at| at.tally);
    let some_arrived = tally.is_some_and(|tally| tally.done + tally.in_both_places + tally.brought_before > 0);
    fx.settle_clipboard_cut(&operation_id, stopped_with(some_arrived));
    fx.warn_failure(&event);
    fx.note_volume_gone(&event);
    // Retained so the failure outlives the record the manager is about to
    // remove: a backgrounded operation that fails while the queue window is
    // closed must still be able to say why.
    fx.retain_failure(&event);
    emit(event);
}

/// One finished source: the clipboard cut learns it left its place. ❗ Not a terminal event, but heard
/// from the same operation right before one, and read by its settle.
pub(crate) fn source_done(event: &WriteSourceItemDoneEvent) {
    if event.source_removed {
        let operation_id = OperationId::from_wire(event.operation_id.as_str());
        crate::clipboard::cut_paste::note_gone(&operation_id, &event.source_path);
    }
}

/// `write-settled`: the skip list into the ring and the waiters woken, the free-space hint, then the emit.
pub(crate) fn settled(fx: &impl TerminalEffects, event: WriteSettledEvent, emit: impl FnOnce(WriteSettledEvent)) {
    let operation_id = OperationId::from_wire(event.operation_id.as_str());
    fx.note_settled(&operation_id, event.skipped.clone());
    fx.expect_space_change();
    emit(event);
}
