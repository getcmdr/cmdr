//! What the assistant needs of the running app (`crates/cmdr-agent/src/from_app.rs`): whoever answers each function.

mod analytics;
mod security;

use tauri::{AppHandle, Runtime};

use crate::agent_llm::genai_impl::GenaiAgentLlm;
use crate::ai::client::AiBackend;
use crate::ai::llm_log::LlmLogContext;
use crate::ai::manager::BackendResolution;
use crate::settings;
use crate::state_recovery::{self, StateFile};
use cmdr_agent::chat::budget::MIN_LOCAL_CONTEXT_TOKENS;
use cmdr_agent::chat::slot_status::{ProviderFacts, ProviderReadiness, provider_readiness};
use cmdr_agent::from_app::{
    self, Ai, Ask, CallLog, Counts, ErrorSite, FromApp, ModelAnswer, ReadyModel, Security, Settings, Writes,
};

/// A local server starts at the floor, so Ask Cmdr runs on it before any setting arrives.
const _: () = assert!(crate::ai::state::DEFAULT_CONTEXT_SIZE == MIN_LOCAL_CONTEXT_TOKENS);

/// Connects the assistant. Call once in `setup()`, before anything can ask it.
pub(crate) fn connect(app: &AppHandle) {
    from_app::connect(answers(app));
}

/// An error of the assistant's, logged the way the app's own `log_error!` does it.
pub(crate) fn report_error(site: ErrorSite, message: &str) {
    crate::logging::report_error(
        site.target,
        crate::logging::LogSite {
            module: site.module,
            line: site.line,
            signature: crate::logging::ErrorSignature::of_template(site.target, site.template),
        },
        message,
        crate::logging::CallStack::capture(),
    );
}

/// The app's own answers for a test binary, which runs no launch: over a mock app of its own.
#[cfg(test)]
pub(crate) fn for_tests() -> FromApp {
    let app = tauri::test::mock_app();
    answers(app.handle())
}

/// Hands [`for_tests`] to the assistant before any test runs, since a test may ask it first thing.
#[cfg(test)]
#[ctor::ctor(unsafe)]
fn answer_the_assistant_in_a_test_binary() {
    cmdr_agent::testing::answer_with(for_tests);
}

/// Each function asks its subsystem per call, ❌ never here: most aren't up yet.
fn answers<R: Runtime>(app: &AppHandle<R>) -> FromApp {
    /// `read` over the app, as a question the assistant can ask on its own.
    fn ask<R: Runtime, T: 'static>(app: &AppHandle<R>, read: fn(&AppHandle<R>) -> T) -> Ask<T> {
        let app = app.clone();
        Box::new(move || read(&app))
    }
    FromApp {
        data_dir: ask(app, crate::config::resolved_app_data_dir),
        settings: Settings {
            ask_cmdr: ask(app, settings::load_ask_cmdr_switch),
            model: ask(app, settings::load_ask_cmdr_interactive_model),
            chat_memory_size: ask(app, settings::load_ask_cmdr_chat_memory_size),
            reasoning_efforts: ask(app, settings::load_ai_reasoning_efforts),
            spend_pause: ask(app, settings::load_ask_cmdr_spend_pause_micros),
            default_spend_pause: settings::DEFAULT_ASK_CMDR_SPEND_PAUSE_MICROS,
            proactive: ask(app, settings::load_ask_cmdr_proactive),
            wake_delay_secs: ask(app, settings::load_ask_cmdr_wake_delay_secs),
        },
        ai: Ai {
            model: {
                let app = app.clone();
                Box::new(move |model| answer_of(crate::ai::manager::resolve_backend_with_model(&app, model)))
            },
            report: {
                let app = app.clone();
                Box::new(move |model| {
                    crate::ai::model_capabilities::for_configured_cloud_model(&app, model)
                        .map(crate::agent_llm::report_of)
                })
            },
            is_local: || crate::ai::state::get_provider() == "local",
            local_model: || crate::ai::manager::get_ai_runtime_status().model_name,
            local_context_tokens: crate::ai::state::get_local_context_size,
            cloud_model: || crate::ai::state::get_cloud_config().2,
            cloud_preset: crate::ai::state::get_cloud_provider_id,
            readiness,
        },
        fake_active: crate::test_mode::ask_cmdr_fake_active,
        memory: ask(app, crate::agent_memory::store_for),
        writes: Writes {
            engine: || crate::operations_host::operations().map_err(crate::operations_host::refuse_not_installed),
            start_paths: |texts| Ok(crate::wire_path::start_paths(texts.iter().copied())?),
        },
        counts: Counts {
            ask_cmdr_turn: analytics::ask_cmdr_turn,
            agent_wake: analytics::agent_wake,
            suggestion_approved: crate::suggested_ops::analytics::group_approved,
            suggestion_rejected: crate::suggested_ops::analytics::group_rejected,
            bucket: crate::analytics::item_count_bucket,
        },
        security: Security {
            read_line: security::read_line,
            on_line: security::on_line,
        },
        volume_root: |volume_id| {
            crate::volume_registry::get_volume_manager()
                .get(volume_id)
                .map(|volume| volume.root().wire().into_owned())
        },
        disk_access_pending: crate::fda_gate::is_fda_pending_runtime,
        set_aside_chats: |unreadable| state_recovery::set_aside(unreadable, StateFile::ChatHistory),
        report_error,
    }
}

/// `ai`'s resolution as the assistant hears it. Pure, so the mapping is testable without an app.
fn answer_of(resolution: BackendResolution) -> ModelAnswer {
    match resolution {
        BackendResolution::Ready(backend) => ModelAnswer::Ready(ready(backend)),
        BackendResolution::Off => ModelAnswer::Off,
        BackendResolution::NoCloudConsent => ModelAnswer::NoCloudConsent,
        BackendResolution::Managed(refusal) => ModelAnswer::Managed(refusal),
        BackendResolution::NotConfigured(_) | BackendResolution::UnknownProvider(_) => ModelAnswer::NotConfigured,
    }
}

/// `backend` as a model, logging under the chat it's built for (subject to the `logLlmCalls` setting), or nowhere.
fn ready(backend: AiBackend) -> ReadyModel {
    Box::new(|log| {
        let backend = match log {
            CallLog::Chat(conversation_id) => backend.with_log_context(LlmLogContext::agent_chat(conversation_id)),
            CallLog::Never => backend,
        };
        Box::new(GenaiAgentLlm::new(backend))
    })
}

/// Whether the AI service is set up, judged on what `ai` holds right now.
fn readiness() -> ProviderReadiness {
    let provider = crate::ai::state::get_provider();
    let (credentials, base_url, _model) = crate::ai::state::get_cloud_config();
    // Only a local provider needs the install check, which reads the disk.
    let local = (provider == "local").then(crate::ai::manager::get_ai_runtime_status);
    provider_readiness(ProviderFacts {
        provider: &provider,
        cloud_requires_key: crate::ai::state::get_cloud_requires_api_key(),
        // A gateway's custom headers stand in for a key.
        cloud_key_set: credentials.carries_secret(),
        cloud_endpoint_set: !base_url.is_empty(),
        local_model_installed: local.as_ref().is_some_and(|s| s.model_installed),
        local_server_up: local.as_ref().is_some_and(|s| s.server_state.serves_requests()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::place_in_lib_rs as place;
    use cmdr_search::translate::ManagedAiRefusal;

    /// The assistant answers nothing before the app connects, so the connection comes before whatever asks it.
    #[test]
    fn the_app_connects_the_assistant_before_anything_asks_it() {
        // `place` fails when `lib.rs` has no such call, which nothing else notices: both are `pub` in a crate.
        for connected in [
            "host_wiring::agent::connect(app.handle()",
            "cmdr_agent::from_app::report_a_missing_connect_with(",
        ] {
            for later in ["cmdr_agent::start(", "settings::store_watch::watch("] {
                assert!(place(connected) < place(later), "`{later}` comes before `{connected}`");
            }
        }
        // Nor does anything notice a stream nobody started: turns run, and no window hears of them.
        for stream in [
            "cmdr_agent::chat::stream::init_turn_event_emitter(",
            "cmdr_agent::wake::init_wake_status_emitter(",
            "cmdr_agent::wake::init_wake_staged_emitter(",
        ] {
            assert!(
                place(stream) < place("cmdr_agent::start("),
                "`{stream}` comes after the assistant starts"
            );
        }
        let connected = place("host_wiring::agent::connect(app.handle()");
        for later in ["ai::effects::connect(", "managed_policy::init("] {
            assert!(
                connected < place(later),
                "`{later}` comes before the assistant is connected"
            );
        }
    }

    /// Each answer to a suggestion is counted as itself: the acceptance rate is one over the other.
    #[test]
    fn an_answer_to_a_suggestion_is_counted_under_its_own_event() {
        use cmdr_main_db::types::ProposalVerb;
        let counts = for_tests().counts;
        crate::suggested_ops::analytics::take_captured();
        (counts.suggestion_approved)(ProposalVerb::Trash, 1);
        (counts.suggestion_rejected)(ProposalVerb::Trash, 1);
        assert_eq!(
            crate::suggested_ops::analytics::take_captured(),
            ["suggestion_group_approved", "suggestion_group_rejected"]
        );
    }

    /// Every refusal keeps its own kind, and only what isn't usable yet collapses to one.
    #[test]
    fn a_backend_resolution_keeps_its_refusal() {
        assert!(matches!(answer_of(BackendResolution::Off), ModelAnswer::Off));
        assert!(matches!(
            answer_of(BackendResolution::NoCloudConsent),
            ModelAnswer::NoCloudConsent
        ));
        assert!(matches!(
            answer_of(BackendResolution::Managed(ManagedAiRefusal::HostNotAllowed)),
            ModelAnswer::Managed(ManagedAiRefusal::HostNotAllowed)
        ));
        for unusable in [
            BackendResolution::NotConfigured("x"),
            BackendResolution::UnknownProvider("x".into()),
        ] {
            assert!(matches!(answer_of(unusable), ModelAnswer::NotConfigured));
        }
        assert!(matches!(
            answer_of(BackendResolution::Ready(AiBackend::local_for_tests(1))),
            ModelAnswer::Ready(_)
        ));
    }
}
