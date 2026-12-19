//! The app as `cmdr-agent-tools`' host: the crate's [`Host`] built from the app's values and
//! seams, and the maps between the dispatch's types and the crate's. The table's `host_params`
//! shape calls a crate handler through [`host`], [`call_ctx`], and [`tool_result`].
//!
//! Inside `tools/` because the seams later milestones add here reach `sensitive.rs`,
//! `location/`, and `ui_state`, and a module outside `tools/` would cycle with the dispatch that
//! calls it. Each later seam's answer goes in its own new file in this folder, and its one
//! builder call goes at the end of [`build_host`].

use std::sync::{Arc, OnceLock};

use cmdr_agent_tools::{CallCtx, Host, ToolAnswer, ToolFailure};
use tauri::{AppHandle, Manager, Runtime};

use super::{Caller, ToolCtx, ToolError, ToolResult};
use crate::agent::chat::budget::MAX_TOOL_RESULT_TOKENS;

mod disk_access;
pub(crate) mod log_reads;
mod settled_ops;
mod volume_facts;

/// The app's one [`Host`], managed on the app so a later seam can hold its handle.
#[derive(Default)]
struct HostSlot(OnceLock<Arc<Host>>);

/// The [`Host`] for this app, built on first use. Managed lazily, so every app (the real one,
/// and a test's bare `tauri::test::mock_app()`) gets one the same way, with no setup step.
///
/// A host is cached only once the write engine is installed: one built before `install` (the
/// app can't reach that, since `setup()` installs first) answers as an engine with nothing
/// running, and freezing it would keep that answer forever.
pub(crate) fn host<R: Runtime>(app: &AppHandle<R>) -> Arc<Host> {
    if app.try_state::<HostSlot>().is_none() {
        // A race here manages twice; `manage` keeps the first slot.
        app.manage(HostSlot::default());
    }
    let slot = app.state::<HostSlot>();
    if let Some(host) = slot.0.get() {
        return Arc::clone(host);
    }
    let host = build_host(app);
    if host.engine().is_none() {
        return Arc::new(host);
    }
    Arc::clone(slot.0.get_or_init(|| Arc::new(host)))
}

/// The app's answers, one builder call per value or seam (append new seams at the end).
fn build_host<R: Runtime>(app: &AppHandle<R>) -> Host {
    let mut builder = Host::builder(crate::volume_host::host().runtime(), MAX_TOOL_RESULT_TOKENS);
    if let Ok(engine) = crate::operations_host::operations() {
        builder = builder.engine(engine.clone());
    }
    builder = builder.volume_facts(Arc::new(volume_facts::AppVolumeFacts));
    builder = builder.disk_access(Arc::new(disk_access::AppDiskAccess::now()));
    builder = builder.log_reads(Arc::new(log_reads::AppLogReads { app: app.clone() }));
    builder = builder.settled_ops(Arc::new(settled_ops::AppSettledOps));
    builder.build()
}

/// What a crate handler knows about the call: who to credit, how to stop, and whether a person
/// started the turn (an outside client counts as person-started, as `admit` reads it).
pub(crate) fn call_ctx(ctx: &ToolCtx) -> CallCtx {
    CallCtx {
        initiator: ctx.caller.initiator(),
        cancel: ctx.cancel.clone(),
        started: match ctx.caller {
            Caller::Agent { origin } => origin.user_started(),
            Caller::External { .. } => true,
        },
        // What a person agreed to arrives in `ctx.asked` once the write tools' ask plan
        // carries a `WriteIntent` (`docs/specs/agent-access-tools-plan.md` § M8b).
        agreed: None,
    }
}

/// A crate answer as the dispatch's [`ToolResult`]. A plain function, never a `From`: a `?` would
/// convert silently (`scripts/check/checks/DETAILS.md` § "The six traps").
pub(crate) fn tool_result(answer: ToolAnswer) -> ToolResult {
    answer.map_err(tool_error)
}

/// A crate refusal as the dispatch's [`ToolError`], field for field.
pub(crate) fn tool_error(failure: ToolFailure) -> ToolError {
    ToolError {
        code: failure.code,
        message: failure.message,
        data: failure.data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::TurnOrigin;
    use cmdr_operation_log::types::Initiator;
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    fn ctx(caller: Caller) -> ToolCtx {
        ToolCtx {
            caller,
            cancel: CancellationToken::new(),
            conversation_id: None,
            asked: None,
        }
    }

    #[test]
    fn the_call_carries_the_callers_initiator_and_who_started_the_turn() {
        let typed = call_ctx(&ctx(Caller::Agent {
            origin: TurnOrigin::Text,
        }));
        assert_eq!(typed.initiator, Initiator::Agent);
        assert!(typed.started);

        let woke = call_ctx(&ctx(Caller::Agent {
            origin: TurnOrigin::Wake,
        }));
        assert!(!woke.started);

        let outside = call_ctx(&ctx(Caller::External { direct: false }));
        assert_eq!(outside.initiator, Initiator::AiClient);
        assert!(outside.started);
        assert!(outside.agreed.is_none());
    }

    #[test]
    fn the_call_hears_the_same_stop() {
        let original = ctx(Caller::External { direct: true });
        let typed = call_ctx(&original);
        original.cancel.cancel();
        assert!(typed.cancel.is_cancelled());
    }

    #[test]
    fn a_refusal_crosses_field_for_field() {
        let failure = ToolFailure {
            data: Some(json!({ "reason": "test_reason" })),
            ..ToolFailure::invalid_params("a test refusal")
        };
        let error = tool_error(failure.clone());
        assert_eq!(error.code, failure.code);
        assert_eq!(error.code, crate::tools::error_codes::INVALID_PARAMS);
        assert_eq!(error.message, failure.message);
        assert_eq!(error.data, failure.data);
    }

    #[test]
    fn a_test_app_gets_one_host_with_the_engine() {
        let app = tauri::test::mock_app();
        let first = host(app.handle());
        assert!(first.engine().is_some(), "a test binary always has its engine");
        assert!(
            Arc::ptr_eq(&first, &host(app.handle())),
            "cached once the engine is there"
        );
        assert_eq!(first.max_result_tokens(), MAX_TOOL_RESULT_TOKENS);
    }

    #[tokio::test]
    async fn the_host_answers_the_apps_volume_facts() {
        let app = tauri::test::mock_app();
        let facts = host(app.handle()).volume_facts().await;
        assert!(facts.is_some(), "the app supplies the seam");
    }

    #[test]
    fn the_apps_host_answers_full_disk_access() {
        let app = tauri::test::mock_app();
        assert!(host(app.handle()).disk_access().is_some());
    }
}
