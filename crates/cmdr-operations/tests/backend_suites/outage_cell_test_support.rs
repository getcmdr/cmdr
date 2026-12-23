//! What the outage cells (`smb_outage_test.rs`) share beyond the proxy: a sink that
//! lets a cell act on the copy's own progress emit, and the stall report a cell's
//! wait appends when the copy stops moving.

use std::sync::Arc;

use cmdr_fs::volume::Volume;
use cmdr_operations::testing::{CollectorEventSink, WriteOperationState};
use cmdr_operations::{
    ConflictInfo, DryRunResult, OperationEventSink, ScanProgressEvent, WriteCancelledEvent, WriteCompleteEvent,
    WriteConflictResolvedEvent, WriteErrorEvent, WriteProgressEvent, WriteSettledEvent, WriteSourceItemDoneEvent,
};

/// Forwards everything to a collector, and shows `tap` every progress event
/// first: the copy's own emit decides the moment a cell acts (pauses the copy,
/// cuts the network), so the copy can't finish before the cell gets to.
pub(super) struct ProgressTap {
    pub(super) inner: Arc<CollectorEventSink>,
    pub(super) tap: Box<dyn Fn(&WriteProgressEvent) + Send + Sync>,
}

impl OperationEventSink for ProgressTap {
    fn emit_progress(&self, event: WriteProgressEvent) {
        (self.tap)(&event);
        self.inner.emit_progress(event);
    }
    fn emit_complete(&self, event: WriteCompleteEvent) {
        self.inner.emit_complete(event);
    }
    fn emit_cancelled(&self, event: WriteCancelledEvent) {
        self.inner.emit_cancelled(event);
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        self.inner.emit_error(event);
    }
    fn emit_conflict(&self, event: cmdr_operations::ArmedConflict) {
        self.inner.emit_conflict(event);
    }
    fn emit_conflict_resolved(&self, event: WriteConflictResolvedEvent) {
        self.inner.emit_conflict_resolved(event);
    }
    fn emit_source_item_done(&self, event: WriteSourceItemDoneEvent) {
        self.inner.emit_source_item_done(event);
    }
    fn emit_scan_progress(&self, event: ScanProgressEvent) {
        self.inner.emit_scan_progress(event);
    }
    fn emit_scan_conflict(&self, conflict: ConflictInfo) {
        self.inner.emit_scan_conflict(conflict);
    }
    fn emit_dry_run_complete(&self, result: DryRunResult) {
        self.inner.emit_dry_run_complete(result);
    }
    fn emit_settled(&self, event: WriteSettledEvent) {
        self.inner.emit_settled(event);
    }
}

/// Captures the cell's log at `warn` and up unless `RUST_LOG` says otherwise.
/// A failure in these cells is a story across reconnects, and nextest prints a
/// test's captured output only when it fails, so a CI stall arrives with the
/// transfer watchdog's table of what every task was doing (it dumps at `warn`
/// after 20 s without progress, `transfer_probe_watchdog.rs`). `RUST_LOG=copy=debug`
/// tells the rest locally.
pub(super) fn capture_warnings() {
    let _ = env_logger::builder()
        .is_test(true)
        .filter_level(log::LevelFilter::Warn)
        .parse_default_env()
        .try_init();
}

/// Runs a copy wait, and if it panics (the copy stopped moving), panics again with
/// `report()` appended. CI shows a stalled cell as its panic line alone, and two cells
/// stalled there under load with no way to tell a starved share from a reconnect that
/// never came (#638), so the line says where the copy stood.
pub(super) async fn explained(wait: impl Future<Output = ()>, report: impl FnOnce() -> String) {
    use futures_util::FutureExt as _;
    if let Err(panic) = std::panic::AssertUnwindSafe(wait).catch_unwind().await {
        let message = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()))
            .unwrap_or_default();
        panic!("{message}; {}", report());
    }
}

/// Where a stalled copy stood: the outage wait, and the copy's own connection.
pub(super) fn stall_report(state: &WriteOperationState, volume: &dyn Volume) -> String {
    format!(
        "outage wait on {:?}, paused {}, copy's connection {:?} on generation {:?}",
        state.outage.waiting_for(),
        state.pause_gate.is_paused(),
        volume.connection_state(),
        volume.connection_generation(),
    )
}
