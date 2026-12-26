//! The app as `cmdr-agent-tools`' host: the crate's [`Host`] built from the app's values and
//! seams, and the maps between the dispatch's types and the crate's. The table's `host_params`
//! shape calls a crate handler through [`host`], [`call_ctx`], and [`tool_result`].
//!
//! Inside `tools/` because the seams later milestones add here reach `sensitive.rs`,
//! `location/`, and `ui_state`, and a module outside `tools/` would cycle with the dispatch that
//! calls it. Each later seam's answer goes in its own new file in this folder, and its one
//! builder call goes at the end of [`build_host`].

use crate::tools::from_app::from_app;
use std::sync::{Arc, OnceLock};

use cmdr_agent_tools::{About, CallCtx, Consent, Host, ToolAnswer, ToolFailure};
use tauri::{AppHandle, Manager, Runtime};

use super::ask::AskFacts;
use super::{Caller, ToolCtx, ToolError, ToolResult};
use crate::tools::budget::MAX_TOOL_RESULT_TOKENS;

// The crate's biggest-card cell (`about_item`'s `the_biggest_card_fits_one_tool_result`) measures against
// its `TEST_RESULT_TOKENS` (8,000, `test_support.rs`), so lowering the app's budget under it fails the build.
const _: () = assert!(MAX_TOOL_RESULT_TOKENS >= 8_000);

pub(crate) mod content_gate;
mod directory_sort_mode;
pub(crate) mod index_reads;
mod live_listing;
pub(crate) mod log_reads;
pub(crate) mod operation_credit;
pub(super) mod settled_ops;
mod space;
#[cfg(test)]
pub(crate) mod test_host;
mod volume_facts;

/// The app's one [`Host`], managed on the app so a later seam can hold its handle.
#[derive(Default)]
struct HostSlot(OnceLock<Arc<Host>>);

/// The card lookup `about_item` reads, once [`set_about`] handed it over.
static ABOUT: OnceLock<Arc<dyn About>> = OnceLock::new();

/// Hands over the card lookup `about_item` reads. `lib.rs` calls it before anything can ask for a
/// [`host`]: the card is `about`'s, and `about` reads through these tools, so naming it here would
/// tie the two together. A second call keeps the first lookup.
///
/// That call is this function's only one, so dropping it leaves dead code, which our `unused = deny`
/// refuses to compile, test build included. ❌ No `allow(dead_code)` here: it's what guards the wiring.
pub(crate) fn set_about(lookup: Arc<dyn About>) {
    if ABOUT.set(lookup).is_err() {
        log::warn!(target: "cmdr_lib::tools::hosted", "the card lookup was handed over twice; keeping the first");
    }
}

/// The card lookup, or `None` before [`set_about`]. A test binary runs no `setup()`, so there the
/// app's own answers.
fn about() -> Option<Arc<dyn About>> {
    #[cfg(test)]
    let _ = ABOUT.set(Arc::new(crate::about::agent_tool::AppAbout));
    ABOUT.get().cloned()
}

/// The [`Host`] for this app, built on first use. Managed lazily, so every app (the real one,
/// and a test's bare `tauri::test::mock_app()`) gets one the same way, with no setup step.
///
/// A host is cached only once the write engine and the card lookup are there: one built before
/// (the app can't reach that, since `setup()` hands both over first) answers as an engine with
/// nothing running and has no `about_item`, and freezing it would keep that answer forever.
pub(crate) fn host<R: Runtime>(app: &AppHandle<R>) -> Arc<Host> {
    if app.try_state::<HostSlot>().is_none() {
        // A race here manages twice; `manage` keeps the first slot.
        app.manage(HostSlot::default());
    }
    let slot = app.state::<HostSlot>();
    if let Some(host) = slot.0.get() {
        return Arc::clone(host);
    }
    let host = build_host();
    if host.engine().is_none() || host.about().is_none() {
        return Arc::new(host);
    }
    Arc::clone(slot.0.get_or_init(|| Arc::new(host)))
}

/// Stands `host` in for the app's own, before anything asked for it: a cell that drives the whole
/// dispatch over a home, volumes, and a journal of its own.
#[cfg(all(test, unix))]
pub(crate) fn stand_in_for_test<R: Runtime>(app: &AppHandle<R>, host: Host) {
    let slot = HostSlot::default();
    assert!(slot.0.set(Arc::new(host)).is_ok(), "a fresh slot");
    assert!(app.manage(slot), "nothing asked for the app's host yet");
}

/// The app's answers, one builder call per value or seam (append new seams at the end).
fn build_host() -> Host {
    let mut builder = Host::builder((from_app().engines.volume_host)().runtime(), MAX_TOOL_RESULT_TOKENS);
    if let Some(engine) = (from_app().engines.operations)() {
        builder = builder.engine(engine.clone());
    }
    builder = builder.volume_facts(Arc::new(volume_facts::AppVolumeFacts));
    if let Some(disk_access) = (from_app().disk_access)() {
        builder = builder.disk_access(disk_access);
    }
    builder = builder.log_reads(Arc::new(log_reads::AppLogReads));
    builder = builder.settled_ops(Arc::new(settled_ops::AppSettledOps));
    builder = builder.days(Arc::new(cmdr_agent_tools::zone::SystemZone));
    if let Some(name_order) = (from_app().engines.name_order)() {
        builder = builder.name_order(name_order);
    }
    builder = builder.directory_sort_mode(Arc::new(directory_sort_mode::read));
    builder = builder.index_reads(Arc::new(index_reads::AppIndexReads));
    builder = builder.live_listing(Arc::new(live_listing::AppLiveListing));
    builder = builder.space(Arc::new(space::AppSpace));
    if let Some(about) = about() {
        builder = builder.about(about);
    }
    builder = builder.content_gate(Arc::new(content_gate::AppContentGate));
    if let Some(tag_writer) = (from_app().tags.seam)() {
        builder = builder.tags(tag_writer);
    }
    if let Some(live_search) = (from_app().search.live)() {
        builder = builder.live_search(live_search);
    }
    if let Some(engine) = (from_app().engines.operations)() {
        builder = builder.operation_credit(Arc::new(operation_credit::AppOperationCredit::over(
            engine.clone(),
            (from_app().engines.agent_ops)(),
        )));
    }
    builder.build()
}

/// The app's own tag writer, for a rig that builds its host by hand.
#[cfg(all(test, unix))] // the rig places real folders and links
pub(super) fn tag_writer_for_test() -> Option<Arc<dyn cmdr_agent_tools::Tags>> {
    (from_app().tags.seam)()
}

/// The app's own live search, for a rig that builds its host by hand.
#[cfg(all(test, unix))] // the rig places real folders and links
pub(super) fn live_search_for_test() -> Arc<dyn cmdr_agent_tools::LiveSearch> {
    (from_app().search.live)().expect("a test binary is connected")
}

/// What a crate handler knows about the call: who to credit, how to stop, and whether a person
/// started the turn (an outside client counts as person-started, as `admit` reads it).
pub(crate) fn call_ctx(ctx: &ToolCtx) -> CallCtx {
    CallCtx {
        initiator: ctx.caller().initiator(),
        cancel: ctx.cancel.clone(),
        started: match ctx.caller() {
            Caller::Agent { origin } => origin.user_started(),
            Caller::External { .. } | Caller::Socket { .. } => true,
        },
        // What a person agreed to: the intent their question showed, which the write runs from.
        // Only true direct mode has nobody to ask; any other call without a yes was never asked.
        consent: match (&ctx.asked, ctx.caller()) {
            (
                Some(AskFacts::PathWrite {
                    intent: Some(agreed), ..
                }),
                _,
            ) => Consent::Agreed(agreed.clone()),
            (
                Some(AskFacts::Rollback {
                    operation_id, agreed, ..
                }),
                _,
            ) => Consent::AgreedRollback {
                operation_id: operation_id.clone(),
                cautions: agreed.clone(),
            },
            (_, Caller::External { direct: true }) => Consent::NobodyToAsk,
            _ => Consent::NotAsked,
        },
        // Which agent, from the one lookup the call made: a tool that records what it does credits it.
        agent: ctx.agent().map(|agent| agent.agent_ref()),
        scope: ctx
            .scope()
            .map(|scope| Arc::new(scope.clone()) as Arc<dyn cmdr_agent_tools::GrantedGround>),
        walked: ctx.walked().clone(),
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
    use cmdr_main_db::types::TurnOrigin;
    use cmdr_operation_log::types::Initiator;
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    fn ctx(caller: Caller) -> ToolCtx {
        ToolCtx::for_test(caller, CancellationToken::new())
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
        assert!(matches!(outside.consent, Consent::NotAsked));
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
            data: Some(json!({ "refusal": "test_refusal" })),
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

    #[test]
    fn the_apps_host_answers_a_live_search_on_this_machines_calendar() {
        let app = tauri::test::mock_app();
        let host = host(app.handle());
        let search = host.live_search().expect("the app supplies a live search");
        assert_eq!(search.home_dir(), crate::search::host_home_dir());
        let at = 1_735_689_600;
        assert_eq!(
            host.days().format_date(at),
            cmdr_agent_tools::zone::format_local_date(at),
            "one calendar for every date a model reads"
        );
    }

    #[tokio::test]
    async fn the_host_answers_the_apps_volume_facts() {
        let app = tauri::test::mock_app();
        let facts = host(app.handle()).volume_facts().await;
        assert!(facts.is_some(), "the app supplies the seam");
    }

    /// `list_dir` orders names with the very collator the panes sort with (#2107).
    #[test]
    fn the_apps_host_orders_names_with_the_panes_collator() {
        let app = tauri::test::mock_app();
        // Warm the listing engine's per-language cache first, so a sibling's concurrent first
        // ask can't swap the entry between the two reads.
        let _ = crate::listing_host::listings().collator();
        let panes = crate::listing_host::listings().collator();
        assert!(Arc::ptr_eq(&host(app.handle()).name_collator(), &panes));
    }

    #[test]
    fn the_apps_host_answers_full_disk_access() {
        let app = tauri::test::mock_app();
        assert!(host(app.handle()).disk_access().is_some());
    }
}
