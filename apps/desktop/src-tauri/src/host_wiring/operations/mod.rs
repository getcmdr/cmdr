//! This app, acting as the write engine's host.
//!
//! The mirror of `cmdr_operations::host`: that module declares
//! what the engine needs from the app around it, and this is where the app
//! answers, once, in `setup()`, by building the app's one engine and handing it
//! to `operations_host`, which everyone else asks.
//!
//! - runtime — the volume host's (`volume_host::host()`), which is the app's own
//!   tokio runtime, so an admitted operation never runs on a caller's
//! - the journal — the app's one `OperationLog`, handed in by `install`
//! - volumes — [`volumes::AppOperationVolumes`], the volume registry asked per
//!   call
//! - engine-wide events — [`events::TauriEngineEvents`]
//! - own writes — [`own_writes::AppOwnWrites`], the downloads watcher's ignore
//!   set
//! - the drive index — [`index::AppOperationIndex`], `index_host::index()` asked
//!   per call
//! - the original an edit's undo puts back — `../remote_edits.rs`
//! - E2E pacing — [`pacing::AppPacing`], `test_mode`'s throttles
//! - name order — `operations_host::name_order::AppNameOrder`, the panes' collator
//! - one operation's events — [`sinks::TauriEventSink`], built by the engine's
//!   sink factory; a terminal event's app side effects ride along
//!   (`terminal_effects.rs`)
//! - the wire — `operations_host/wire.rs` wraps each engine payload as the Tauri event it
//!   travels as

mod analytics;
pub(crate) mod events;
mod index;
mod own_writes;
mod pacing;
mod sinks;
mod source_item_batch;
pub(crate) mod terminal_effects;
// Which app side effects each terminal event fires, and in what order around its emit.
#[cfg(test)]
mod terminal_effects_tests;
mod volumes;

use std::sync::Arc;

use cmdr_operation_log::OperationLog;
use tauri::AppHandle;

use crate::operations_host::name_order;
use cmdr_operations::host::ProtectedEntries;
use cmdr_operations::{OperationEventSink, Operations, OperationsBuilder};
use sinks::TauriEventSink;
pub(crate) use volumes::AppOperationVolumes;

/// Builds the app's write engine, wired to this app, journaling into
/// `operation_log` (the handle `operation_log_host::install` returned, never a
/// second `operation_log()` read).
///
/// Call once, in `setup()`, unconditionally: after `host_wiring::volumes::install` (the
/// engine's runtime is the volume host's) and `operation_log_host::install`, and
/// before the leftover sweep, `register_volumes`, or anything that can start
/// an operation. A second call keeps the first engine.
///
/// `protected` is what an agent's copy or compress leaves out of a folder
/// (`cmdr_tools::hosted::protected_entries`), handed in by `lib.rs`.
pub fn install(app: &AppHandle, operation_log: OperationLog, protected: Arc<dyn ProtectedEntries>) {
    let sink_app = app.clone();
    let engine = app_answers(Some(app.clone()), operation_log, Some(protected))
        .operation_sinks(Box::new(move || {
            Arc::new(TauriEventSink::new(sink_app.clone())) as Arc<dyn OperationEventSink>
        }))
        .build();
    crate::operations_host::install(engine);
}

/// The engine a test binary shares, since nothing there calls [`install`]: the
/// app's answers with no frontend behind them (the real indexing gauge,
/// analytics client, and error reporter), the test binary's shared operation
/// log, and no sink factory. A cell that needs the app's registry on an engine
/// of its own builds one per cell, too.
#[cfg(test)]
pub(crate) fn test_engine() -> Operations {
    app_answers(None, crate::operation_log_host::operation_log().clone(), None).build()
}

/// [`test_engine`] whose copies and compresses leave out what `protected` names, and whose
/// operations report to `sink`: an app-side cell that drives an agent's start end to end.
#[cfg(all(test, unix))]
pub(crate) fn test_engine_protecting(
    protected: Arc<dyn ProtectedEntries>,
    sink: Arc<dyn OperationEventSink>,
) -> Operations {
    app_answers(
        None,
        crate::operation_log_host::operation_log().clone(),
        Some(protected),
    )
    .operation_sinks(Box::new(move || Arc::clone(&sink)))
    .build()
}

/// [`test_engine_protecting`] journaling into `log`: an app-side cell that starts an agent's write and
/// then rolls it back, through the journal it recorded into.
#[cfg(all(test, unix))]
pub(crate) fn test_engine_journaling_protecting(
    log: &cmdr_operations::testing::TestOperationLog,
    protected: Arc<dyn ProtectedEntries>,
    sink: Arc<dyn OperationEventSink>,
) -> Operations {
    app_answers(None, log.log().clone(), Some(protected))
        .operation_sinks(Box::new(move || Arc::clone(&sink)))
        .build()
}

/// [`test_engine`], journaling into `log`: an app-side cell that reads back
/// what its operations recorded runs them on an engine of its own.
#[cfg(test)]
pub(crate) fn test_engine_journaling_into(log: &cmdr_operations::testing::TestOperationLog) -> Operations {
    app_answers(None, log.log().clone(), None).build()
}

/// Every seam the app answers the same with or without a frontend; `app` is
/// where the engine-wide events go out, if anywhere, and `operation_log` the
/// journal it records into.
fn app_answers(
    app: Option<AppHandle>,
    operation_log: OperationLog,
    protected: Option<Arc<dyn ProtectedEntries>>,
) -> OperationsBuilder {
    let kept_originals = super::remote_edits::AppKeptOriginals::new(app.clone());
    let builder = Operations::builder(
        Arc::new(AppOperationVolumes),
        Arc::new(events::TauriEngineEvents::new(app)),
    )
    .volume_host(crate::volume_host::host())
    .operation_log(operation_log)
    .own_writes(Arc::new(own_writes::AppOwnWrites))
    .index(Arc::new(index::AppOperationIndex))
    .kept_originals(Arc::new(kept_originals))
    .pacing(Arc::new(pacing::AppPacing))
    .name_order(Arc::new(name_order::AppNameOrder))
    // The dialog, the queue, and the operation log all show what stayed behind (#261).
    .carrying_on_past_failures();
    let builder = match protected {
        Some(protected) => builder.protected_entries(protected),
        None => builder,
    };
    // The person's own home folder, which no delete or trash may remove
    // (`cmdr-operations`' `home_folder.rs`). No home answer guards nothing,
    // the same as before the guard existed.
    match dirs::home_dir() {
        Some(home) => builder.home_folder(home),
        None => builder,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use cmdr_fs::ignore_poison::IgnorePoison;
    use cmdr_operation_log::OperationLog;
    use cmdr_operation_log::capture::CapturingJournal;
    use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId};
    use cmdr_operation_log::writer::OpenOperation;

    use cmdr_operations::Operations;

    fn header(op_id: &str) -> OpenOperation {
        OpenOperation {
            op_id: OperationId::from_wire(op_id),
            kind: OpKind::Copy,
            archive_subkind: None,
            initiator: Initiator::User,
            source_volume_id: None,
            dest_volume_id: None,
            item_count: 1,
            started_at: 0,
            rolls_back_op_id: None,
            execution_status: ExecutionStatus::Running,
        }
    }

    /// Whether `engine` journals into `log`: an operation opened on the engine is
    /// heard by a journal installed on `log`, so the two are one handle.
    fn journals_into(engine: &Operations, log: &OperationLog) -> bool {
        let journal = Arc::new(CapturingJournal::new());
        log.set_journal(Some(journal.clone()));
        drop(engine.operation_log().journal_open(header("same-log-probe")));
        let heard = journal.opens.lock_ignore_poison().len() == 1;
        log.set_journal(None);
        heard
    }

    /// The engine `install` builds journals into the very handle
    /// `operation_log_host::install` returned, never a second one.
    #[test]
    fn the_installed_engine_journals_into_the_log_it_was_handed() {
        let log = OperationLog::detached();
        let engine = super::app_answers(None, log.clone(), None).build();
        assert!(journals_into(&engine, &log));
    }

    /// The app's engine paces each rollback item by `test_mode`'s throttle: the
    /// window an E2E spec presses Cancel in. The engine's half (the item loop
    /// asks its host's `Pacing`) is
    /// `rollback::planner_tests::tests::the_e2e_throttle_hook_paces_the_item_loop`.
    #[tokio::test]
    async fn the_app_engine_paces_rollbacks_from_test_mode() {
        let _pacing = crate::test_mode::pace_rollback_for_test(25).await;
        assert_eq!(
            super::test_engine().host().pacing().rollback_pace(),
            Some(std::time::Duration::from_millis(25))
        );
    }

    /// ❗ The app shows people what a copy left behind (`#lib/file-operations/partly-done/`), so its engine
    /// goes on past a file it can't read. An engine built without that stops at the first one.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_apps_copy_goes_on_past_a_file_it_cant_read() {
        use crate::volume_registry::test_support::TestVolumeRegistration;
        use cmdr_fs::app_path;
        use cmdr_fs::testing::{TestDir, test_volume_id, unique_test_id, wait_until_async};
        use cmdr_fs::volume::{InMemoryVolume, Volume};
        use cmdr_operations::testing::CollectorEventSink;
        use std::os::unix::fs::PermissionsExt;

        let dir = TestDir::new("app-carries-on");
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join(name), name).expect("a file");
        }
        std::fs::set_permissions(dir.join("b.txt"), std::fs::Permissions::from_mode(0o0)).expect("no rights");
        let from = test_volume_id(&unique_test_id("carries-on-from"));
        let to = test_volume_id(&unique_test_id("carries-on-to"));
        let root = dir.to_str().expect("a plain path");
        let source = cmdr_local::LocalVolume::local_folder("From", root, crate::volume_host::host());
        let dest = Arc::new(InMemoryVolume::new("To"));
        let _from = TestVolumeRegistration::install(&from, Arc::new(source));
        let _to = TestVolumeRegistration::install(&to, Arc::clone(&dest) as Arc<dyn Volume>);
        let events = Arc::new(CollectorEventSink::new());

        let sources = ["a.txt", "b.txt", "c.txt"].map(|name| cmdr_operations::testing::app_path_of(&dir.join(name)));
        super::test_engine()
            .start_volume_copy(
                events.clone(),
                from,
                sources.to_vec(),
                to,
                "/".to_owned(),
                Default::default(),
                Initiator::User,
                None,
            )
            .await
            .expect("it starts");
        wait_until_async(std::time::Duration::from_secs(5), "the copy settles", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;

        let complete = events.complete.lock_ignore_poison().first().cloned();
        let complete = complete.unwrap_or_else(|| panic!("it goes on: {:?}", events.errors.lock_ignore_poison()));
        assert_eq!(complete.not_transferred.expect("and says what stayed").files, 1);
        assert!(dest.entry_kind(app_path!("/c.txt")).await.is_ok(), "the rest came");
    }

    /// The test binary's shared engine journals into `operation_log()`, the app's
    /// one log, as the installed engine journals into the one `install` handed it.
    #[test]
    fn the_shared_test_engine_journals_into_operation_log() {
        let engine = crate::operations_host::operations().expect("a test binary always has its engine");
        assert!(journals_into(engine, crate::operation_log_host::operation_log()));
    }
}
