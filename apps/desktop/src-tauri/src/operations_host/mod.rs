//! The app's one write engine.
//!
//! This is what everyone calls: [`operations`] hands out the engine,
//! [`event_sink`] what one operation reports to. What the engine asks of the app
//! (volumes, events, the index, pacing, …), and the launch step that builds it, are
//! `host_wiring/operations/`, which knows the rest of the app so this module
//! doesn't. What both sides speak sits here: the engine's payloads as Tauri events
//! (`wire.rs`), the panes' name order, and the queues the frontend and the listing
//! command reach.

// Every backend's cells through the app's real engine, and the scenarios they
// share: the Docker fixtures, virtual MTP, and the ADB fake need the app.
#[cfg(test)]
pub(crate) mod backend_suites;
#[cfg(test)]
mod copy_snapshot_out_tests;
pub(crate) mod folder_listeners;
#[cfg(test)]
mod log_redaction_tests;
pub(crate) mod name_order;
#[cfg(test)]
mod portal_rename_tests;
#[cfg(test)]
mod registry_routing_tests;
pub(crate) mod renamed_items_back;
#[cfg(test)]
mod restic_archive_tests;
#[cfg(test)]
mod restic_copy_out_tests;
#[cfg(test)]
mod restic_guard_tests;
#[cfg(test)]
mod scan_preview_routing_tests;
mod scan_preview_sink;
#[cfg(test)]
mod source_routes_tests;
#[cfg(test)]
mod trash_routing_tests;
pub(crate) mod wire;

use std::sync::{Arc, OnceLock};

use cmdr_operations::{OperationEventSink, Operations};

pub(crate) use folder_listeners::announce_folder_listed;
pub(crate) use renamed_items_back::{RenamedItemsBackQueued, take_queued as take_renamed_items_back};
pub(crate) use scan_preview_sink::TauriScanPreviewSink;
pub(crate) use wire::VolumesBusyChanged;

// A cell that needs the app's answers on an engine of its own builds one of these.
#[cfg(test)]
pub(crate) use crate::host_wiring::operations::{test_engine, test_engine_journaling_into};
#[cfg(all(test, unix))]
pub(crate) use crate::host_wiring::operations::{test_engine_journaling_protecting, test_engine_protecting};

/// The app's write engine, once [`install`] built it.
static OPERATIONS: OnceLock<Operations> = OnceLock::new();

/// Why [`operations`] has no engine to hand out: [`install`] hasn't run.
///
/// Unreachable in the app, which installs at the top of `setup()`; a caller
/// that meets it refuses rather than starting anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NotInstalled;

/// Keeps the engine `host_wiring::operations::install` built, the only caller. A
/// second call keeps the first engine.
pub(crate) fn install(engine: Operations) {
    if OPERATIONS.set(engine).is_err() {
        crate::log_error!(target: "op_manager", "the write engine was installed twice; keeping the first");
    }
}

/// The app's write engine. Every app caller reaches the engine through this.
///
/// `Err(NotInstalled)` before [`install`], with an error report: the caller
/// refuses with a variant the frontend already handles (a start through
/// [`refuse_not_installed`], an instant op through [`refuse_instant_not_installed`])
/// or answers what an engine with nothing running would (no operations, nothing
/// busy, an unknown id). It never falls back to a detached engine, which would
/// write with nobody hearing. In a test binary nothing installs, so the first
/// read builds `test_engine`, which every app-side cell then shares.
pub(crate) fn operations() -> Result<&'static Operations, NotInstalled> {
    operations_in(&OPERATIONS)
}

/// What one operation the IPC edge starts reports to: a sink of its own from the
/// factory the engine was installed with (`TauriEventSink`, with the app side effects
/// its terminal events carry). `Err(NotInstalled)` as [`operations`] answers it.
pub(crate) fn event_sink() -> Result<Arc<dyn OperationEventSink>, NotInstalled> {
    // An installed engine always has the factory; only a test binary's has none.
    operations()?.host().operation_sink().ok_or(NotInstalled)
}

/// The app's one engine in a test binary, which an app-side cell drives the
/// way the app's own callers reach it through [`operations`]. Every such cell
/// shares it, so each keeps its operation ids, lanes, and volume names unique.
#[cfg(test)]
pub(crate) fn app_engine() -> &'static Operations {
    operations().expect("a test binary always has its engine")
}

/// [`operations`] over a given slot, so a test can hand an empty one in.
pub(crate) fn operations_in(slot: &'static OnceLock<Operations>) -> Result<&'static Operations, NotInstalled> {
    if let Some(engine) = slot.get() {
        return Ok(engine);
    }
    #[cfg(test)]
    if std::ptr::eq(slot, &OPERATIONS) {
        return Ok(OPERATIONS.get_or_init(test_engine));
    }
    crate::log_error!(target: "op_manager", "the write engine was reached before it was installed; refused");
    Err(NotInstalled)
}

/// The app's write engine claims its in-flight ledger in `data_dir`: the one
/// claim that reads, truncates, and sweeps the ledger file, taken on the engine
/// [`install`] set and no other (a duplicate that lost the install was dropped
/// untouched).
///
/// Call once in `setup()`, unconditionally, after the instance lock claims the
/// data dir and before anything can start a copy. With no data dir the ledger
/// runs unpersisted and the engine raises an error report. The sweep's handle
/// is dropped on purpose: a recorded leftover can sit on a dead mount where
/// `unlink` blocks for minutes, and a launch must never wait on that.
pub fn claim_ledger(data_dir: Option<&std::path::Path>) {
    claim_ledger_in(&OPERATIONS, data_dir);
}

/// [`claim_ledger`] on a given slot, so a test can hand in its own.
pub(crate) fn claim_ledger_in(slot: &'static OnceLock<Operations>, data_dir: Option<&std::path::Path>) {
    // Before `install` there's no engine to claim for; `operations_in` reported it.
    let Ok(engine) = operations_in(slot) else {
        return;
    };
    match engine.claim_ledger(data_dir) {
        Ok(sweep) => drop(sweep),
        Err(cmdr_operations::AlreadyClaimed) => {
            crate::log_error!(target: "op_manager", "the leftover ledger was claimed twice; keeping the first claim");
        }
    }
}

/// What a start refused before `install` answers: the frontend's generic I/O
/// failure, which its error dialog renders without naming a file. The app
/// can't reach this after `setup()`.
pub(crate) fn refuse_not_installed(_: NotInstalled) -> cmdr_operations::WriteOperationError {
    cmdr_operations::WriteOperationError::IoError {
        path: String::new(),
        message: "the write engine isn't ready yet".into(),
    }
}

/// What an instant op (rename, a new folder or file, a single trash, a paste
/// as a file) refused before `install` answers: "Cmdr is still starting up",
/// the one existing refusal that says so. Its copy names archive edits, the
/// only way an instant op met it before; a new variant would change the wire
/// and owe new copy for a state the app can't reach.
pub(crate) fn refuse_instant_not_installed(_: NotInstalled) -> cmdr_operations::MutationError {
    cmdr_operations::MutationError::ArchiveEditNotReady
}

/// What a scan preview asked for before `install` answers: no walk, and the
/// dialog hears an error at once (the answer an engine gives a walk that
/// couldn't start), so it never spins.
pub(crate) fn refuse_scan_preview_not_installed(
    events: &dyn cmdr_operations::ScanPreviewEventSink,
    preview_id: String,
) -> cmdr_operations::ScanPreviewStartResult {
    events.emit_error(cmdr_operations::ScanPreviewErrorEvent {
        preview_id: preview_id.clone(),
        message: "the write engine isn't ready yet".to_string(),
        timed_out: false,
    });
    cmdr_operations::ScanPreviewStartResult { preview_id }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use cmdr_operations::Operations;
    use cmdr_operations::host::testing::{FakeVolumes, RecordingEngineEvents};

    /// The app claims the installed engine's leftover ledger, and only once: a
    /// second claim is refused and leaves the ledger file as the first left it.
    #[test]
    fn the_app_claims_the_installed_engines_ledger_once() {
        static SLOT: std::sync::OnceLock<Operations> = std::sync::OnceLock::new();
        let engine = Operations::builder(
            Arc::new(FakeVolumes::default()),
            Arc::new(RecordingEngineEvents::default()),
        )
        .build();
        assert!(SLOT.set(engine.clone()).is_ok());
        let dir = crate::test_support::TestDir::new("app-ledger-claim");
        // The persisted file's name, which every build since the ledger existed reads.
        let ledger_file = dir.join("in-flight-temps.log");

        super::claim_ledger_in(&SLOT, Some(&*dir));
        assert!(ledger_file.exists(), "the claim opened the ledger in the data dir");
        std::fs::write(&ledger_file, b"+\"/a/live.cmdr-tmp-1\"\n").expect("a live record");
        super::claim_ledger_in(&SLOT, Some(&*dir));

        assert_eq!(
            std::fs::read(&ledger_file).expect("the ledger file"),
            b"+\"/a/live.cmdr-tmp-1\"\n",
            "a second claim neither truncates nor replays the ledger"
        );
        assert_eq!(
            engine.claim_ledger(Some(&*dir)).err(),
            Some(cmdr_operations::AlreadyClaimed),
            "the claim was the installed engine's"
        );
    }
}
