//! The app's answer to the engine's scan-preview sink seam: each event becomes a
//! Tauri event, wrapped for the wire (`wire.rs`). Built at the IPC edge, one per
//! preview, and handed to the engine.

use tauri::AppHandle;
use tauri_specta::Event;

use super::wire;
use cmdr_operations::{
    ScanPreviewCancelledEvent, ScanPreviewCompleteEvent, ScanPreviewErrorEvent, ScanPreviewEventSink,
    ScanPreviewProgressEvent,
};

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
