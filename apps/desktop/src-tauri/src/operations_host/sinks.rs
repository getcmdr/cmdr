//! The app's answers to the engine's two sink seams: each event becomes a Tauri
//! event (wrapped for the wire, `wire.rs`), and a terminal one carries its app
//! side effects first (`terminal_effects.rs`). A question an operation parks on
//! (a clash, sources gone, Locked items) also bumps the terminal ring's change
//! signal, which a waiting `operation_status` sleeps on.
//!
//! Built at the IPC edge, one per operation or preview, and handed to the
//! engine; the engine never builds one itself.
//!
//! The engine's per-item `source_item_done` events leave in batches
//! (`write-source-items-done`, `source_item_batch.rs`): a
//! 200,000-item move used to send 200,000 events to every webview (#1968).

use std::sync::Arc;

use tauri::AppHandle;
use tauri_specta::Event;

use super::source_item_batch::SourceItemBatch;
use super::terminal_effects::{self, AppTerminalEffects};
use super::wire;
use cmdr_operations::{
    ArmedConflict, ConflictInfo, DryRunResult, OperationEventSink, ScanPreviewCancelledEvent, ScanPreviewCompleteEvent,
    ScanPreviewErrorEvent, ScanPreviewEventSink, ScanPreviewProgressEvent, ScanProgressEvent, WriteCancelledEvent,
    WriteCompleteEvent, WriteConflictResolvedEvent, WriteErrorEvent, WriteLockedSourcesEvent, WriteProgressEvent,
    WriteSettledEvent, WriteSourceItemDoneEvent, WriteSourceItemsDoneEvent, WriteSourcesGoneEvent,
    WriteUnopenableArchiveEvent,
};

/// Logs a terminal event that didn't go out: the frontend's view then waits for an ending that
/// never comes and closes as cancelled, so the reason has to be in the log.
fn warn_if_lost(event: &str, operation_id: &str, sent: tauri::Result<()>) {
    if let Err(e) = sent {
        log::warn!(target: "op_manager", "couldn't emit {event} for op={operation_id}: {e}");
    }
}

/// Tauri-backed event sink: calls `app.emit()` for each event, but gathers the
/// per-item `source_item_done` ones into batches.
pub struct TauriEventSink {
    app: AppHandle,
    /// Shared with the delayed flush a batch's first item arms.
    items: Arc<SourceItemBatch>,
}

fn send_items(app: &AppHandle, batch: Option<WriteSourceItemsDoneEvent>) {
    if let Some(batch) = batch {
        let _ = wire::WriteSourceItemsDone(batch).emit(app);
    }
}

impl TauriEventSink {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            items: Arc::new(SourceItemBatch::new()),
        }
    }

    /// Sends the open batch of finished items, BEFORE any other event of the
    /// operation goes out: no item may trail its operation's terminal event.
    fn flush_items(&self) {
        send_items(&self.app, self.items.take());
    }

    /// The app side effects each terminal emit carries (`terminal_effects.rs`).
    fn effects(&self) -> AppTerminalEffects<'static> {
        AppTerminalEffects {
            operations: super::operations().ok(),
        }
    }
}

impl OperationEventSink for TauriEventSink {
    fn emit_progress(&self, event: WriteProgressEvent) {
        self.flush_items();
        crate::shell_progress::note_progress(&self.app, &event);
        crate::background::tray::note_progress(&self.app, &event);
        let _ = wire::WriteProgress(event).emit(&self.app);
    }
    fn emit_complete(&self, event: WriteCompleteEvent) {
        self.flush_items();
        crate::shell_progress::note_completed(&self.app, &event.operation_id);
        terminal_effects::complete(&self.effects(), event, |event| {
            let operation_id = event.operation_id.clone();
            warn_if_lost(
                "write-complete",
                &operation_id,
                wire::WriteComplete(event).emit(&self.app),
            );
        });
    }
    fn emit_cancelled(&self, event: WriteCancelledEvent) {
        self.flush_items();
        terminal_effects::cancelled(&self.effects(), event, |event| {
            let operation_id = event.operation_id.clone();
            warn_if_lost(
                "write-cancelled",
                &operation_id,
                wire::WriteCancelled(event).emit(&self.app),
            );
        });
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        self.flush_items();
        terminal_effects::error(&self.effects(), event, |event| {
            let operation_id = event.operation_id.clone();
            warn_if_lost("write-error", &operation_id, wire::WriteError(event).emit(&self.app));
        });
    }
    fn emit_conflict(&self, event: ArmedConflict) {
        self.flush_items();
        let _ = wire::WriteConflict(event.into_event()).emit(&self.app);
        // Parked on a question: a waiting `operation_status` wakes and reads it.
        crate::ui_state::terminal_ops::note_parked();
    }
    fn emit_conflict_resolved(&self, event: WriteConflictResolvedEvent) {
        self.flush_items();
        let _ = wire::WriteConflictResolved(event).emit(&self.app);
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        let added = self.items.add(event);
        send_items(&self.app, added.send_now);
        if added.arm_flush {
            // An item finished right before the operation parks (a pause, a
            // conflict prompt) still shows within a frame.
            let (app, items) = (self.app.clone(), Arc::clone(&self.items));
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(SourceItemBatch::WINDOW).await;
                send_items(&app, items.take());
            });
        }
    }
    fn emit_sources_gone(&self, event: WriteSourcesGoneEvent) {
        self.flush_items();
        let _ = wire::WriteSourcesGone(event).emit(&self.app);
        crate::ui_state::terminal_ops::note_parked();
    }
    fn emit_locked_sources(&self, event: WriteLockedSourcesEvent) {
        self.flush_items();
        let _ = wire::WriteLockedSources(event).emit(&self.app);
        crate::ui_state::terminal_ops::note_parked();
    }
    fn emit_unopenable_archive(&self, event: WriteUnopenableArchiveEvent) {
        self.flush_items();
        let _ = wire::WriteUnopenableArchive(event).emit(&self.app);
        crate::ui_state::terminal_ops::note_parked();
    }
    fn emit_scan_progress(&self, event: ScanProgressEvent) {
        self.flush_items();
        let _ = wire::ScanProgress(event).emit(&self.app);
    }
    fn emit_scan_conflict(&self, conflict: ConflictInfo) {
        self.flush_items();
        let _ = wire::ScanConflict(conflict).emit(&self.app);
    }
    fn emit_dry_run_complete(&self, result: DryRunResult) {
        self.flush_items();
        let _ = wire::DryRunComplete(result).emit(&self.app);
    }
    fn emit_settled(&self, event: WriteSettledEvent) {
        self.flush_items();
        terminal_effects::settled(&self.effects(), event, |event| {
            let _ = wire::WriteSettled(event).emit(&self.app);
        });
    }
}

/// Tauri-backed scan-preview sink: calls `app.emit()` for each event.
pub struct TauriScanPreviewSink {
    app: AppHandle,
}

impl TauriScanPreviewSink {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl ScanPreviewEventSink for TauriScanPreviewSink {
    fn emit_progress(&self, event: ScanPreviewProgressEvent) {
        let _ = wire::ScanPreviewProgress(event).emit(&self.app);
    }
    fn emit_complete(&self, event: ScanPreviewCompleteEvent) {
        let _ = wire::ScanPreviewComplete(event).emit(&self.app);
    }
    fn emit_error(&self, event: ScanPreviewErrorEvent) {
        let _ = wire::ScanPreviewError(event).emit(&self.app);
    }
    fn emit_cancelled(&self, event: ScanPreviewCancelledEvent) {
        let _ = wire::ScanPreviewCancelled(event).emit(&self.app);
    }
}
