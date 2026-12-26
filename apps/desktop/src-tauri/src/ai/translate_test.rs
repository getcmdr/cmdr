//! "Allow cloud AI" withdrawn around a translation, driven through the search box's own entry point: the
//! app's settings, the consent in `main.db`, the held "no" in `settings.json`, and a provider that's a
//! local mock server.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_main_db::AgentDb;
use cmdr_search::translate::TranslateResult;
use serde_json::{Value, json};
use tauri::test::MockRuntime;
use tokio::sync::Notify;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::cloud_consent::{
    CLOUD_AI_CONSENT_VERSION, CloudAiConsentChanged, held_no_changed_for_test, withdraw_for_test,
};
use super::effects::{AiEffects, connect};
use super::search_translation::translate_search_query_with;
use super::{AiState, AiTranslateError, AiTranslateErrorKind};
use crate::ignore_poison::IgnorePoison;
use crate::managed_policy::ManagedAiRefusal;
use crate::managed_policy::testing::{DISABLE_CLOUD_AI, forcing, override_for_test};
use crate::test_support::{TestDir, isolate_secrets};

/// Far longer than any of these takes: only a translation that isn't stopped gets here.
pub(super) const STUCK: Duration = Duration::from_secs(5);

/// An app with cloud AI set up, allowed, and pointed at a mock provider.
pub(super) struct World {
    pub(super) app: tauri::App<MockRuntime>,
    pub(super) server: MockServer,
    data: TestDir,
    main_db: PathBuf,
}

impl World {
    pub(super) async fn new() -> Self {
        let data = isolate_secrets();
        let app = tauri::test::mock_app();
        tauri_specta::Builder::<MockRuntime>::new()
            .events(tauri_specta::collect_events![CloudAiConsentChanged])
            .mount_events(app.handle());
        connect(AiEffects {
            stop_turns: Box::new(|| 0),
            stop_verdicts: Box::new(|| 0),
            readiness_moved: Box::new(|| {}),
            provider_configured: Box::new(|_| {}),
        });
        let main_db = cmdr_main_db::main_db_path(data.as_ref());
        let conn = cmdr_main_db::open_write_connection(&main_db).expect("open main.db");
        cmdr_main_db::set_cloud_ai_consent(&conn, CLOUD_AI_CONSENT_VERSION, 1_780_000_000).expect("consent");
        tauri::Manager::manage(app.handle(), AgentDb::new(main_db.clone()));

        let server = MockServer::start().await;
        let mut manager = super::state::new_manager_state(data.join("ai"), AiState::default());
        manager.provider = "cloud".to_string();
        manager.cloud_base_url = format!("{}/v1", server.uri());
        manager.cloud_model = "test-model".to_string();
        *super::state::MANAGER.lock_ignore_poison() = Some(manager);
        Self {
            app,
            server,
            data,
            main_db,
        }
    }

    /// The provider answers each request with what `answer` says for it, counted from zero.
    async fn provider(&self, answer: impl Fn(usize) -> ResponseTemplate + Send + Sync + 'static) {
        let asked = std::sync::atomic::AtomicUsize::new(0);
        Mock::given(any())
            .respond_with(move |_: &Request| answer(asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst)))
            .mount(&self.server)
            .await;
    }

    /// A provider that takes the request and never answers. The `Notify` says it has one.
    pub(super) async fn silent_provider(&self) -> Arc<Notify> {
        let reached = Arc::new(Notify::new());
        let says = Arc::clone(&reached);
        self.provider(move |_| {
            says.notify_one();
            reply(Some("keywords: late")).set_delay(Duration::from_secs(3_600))
        })
        .await;
        reached
    }

    async fn translate(&self) -> Result<TranslateResult, AiTranslateError> {
        let sentence = "test documents".to_string();
        tokio::time::timeout(STUCK, translate_search_query_with(self.app.handle(), sentence, None))
            .await
            .expect("the translation must end")
    }

    pub(super) async fn requests(&self) -> usize {
        self.server
            .received_requests()
            .await
            .expect("requests are recorded")
            .len()
    }
}

/// What the switch leaves in `settings.json` when `main.db` won't take the "no".
fn hold_the_no(data: &Path) {
    std::fs::write(
        data.join("settings.json"),
        r#"{ "ai.cloudConsentRevokePending": true }"#,
    )
    .expect("settings");
}

/// A chat completion, or with `None` one whose model spent its budget and said nothing.
fn reply(text: Option<&str>) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "chatcmpl-test",
        "object": "chat.completion",
        "created": 0,
        "model": "test-model",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": text.map_or(Value::Null, Value::from) },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 }
    }))
}

fn kind(result: Result<TranslateResult, AiTranslateError>) -> AiTranslateErrorKind {
    result.expect_err("the translation was stopped").kind
}

#[tokio::test]
async fn turning_cloud_ai_off_ends_a_translation_that_is_out() {
    let world = World::new().await;
    let reached = world.silent_provider().await;

    let (translated, withdrawn) = tokio::join!(world.translate(), async {
        reached.notified().await;
        withdraw_for_test(world.app.handle()).await
    });

    assert_eq!(withdrawn, Ok(()));
    assert_eq!(kind(translated), AiTranslateErrorKind::Stopped);
    assert_eq!(world.requests().await, 1);
}

/// The store refused the "no", so the switch wrote it to `settings.json` and said so.
#[tokio::test]
async fn a_no_held_in_the_settings_file_ends_a_translation_that_is_out() {
    let world = World::new().await;
    let reached = world.silent_provider().await;

    let (translated, ()) = tokio::join!(world.translate(), async {
        reached.notified().await;
        hold_the_no(world.data.as_ref());
        held_no_changed_for_test(world.app.handle());
    });

    assert_eq!(kind(translated), AiTranslateErrorKind::Stopped);
    assert_eq!(world.requests().await, 1);
}

/// The "no" is in the store and its stop hasn't run yet when the empty answer comes back: the second
/// request asks for itself.
#[tokio::test]
async fn a_no_between_the_two_requests_keeps_the_second_one_home() {
    let world = World::new().await;
    let main_db = world.main_db.clone();
    world
        .provider(move |_| {
            let conn = cmdr_main_db::open_write_connection(&main_db).expect("open main.db");
            cmdr_main_db::clear_cloud_ai_consent(&conn).expect("withdraw");
            reply(None)
        })
        .await;

    assert_eq!(kind(world.translate().await), AiTranslateErrorKind::Stopped);
    assert_eq!(world.requests().await, 1, "the empty answer's retry stayed home");
}

#[tokio::test]
async fn a_no_in_the_settings_file_between_the_two_requests_keeps_the_second_one_home() {
    let world = World::new().await;
    let data = world.data.to_path_buf();
    world
        .provider(move |_| {
            hold_the_no(&data);
            reply(None)
        })
        .await;

    assert_eq!(kind(world.translate().await), AiTranslateErrorKind::Stopped);
    assert_eq!(world.requests().await, 1, "the empty answer's retry stayed home");
}

/// Nobody said no, so an empty answer still earns its one retry.
#[tokio::test]
async fn an_empty_answer_is_asked_again_while_cloud_ai_is_allowed() {
    let world = World::new().await;
    world
        .provider(|asked| reply((asked > 0).then_some("keywords: invoice")))
        .await;

    assert!(world.translate().await.is_ok());
    assert_eq!(world.requests().await, 2);
}

/// Off before the question is asked is a refusal the person has to hear about, as ever.
#[tokio::test]
async fn a_translation_started_with_cloud_ai_off_still_says_so() {
    let world = World::new().await;
    withdraw_for_test(world.app.handle()).await.expect("withdraw");

    assert_eq!(kind(world.translate().await), AiTranslateErrorKind::NoCloudConsent);
    assert_eq!(world.requests().await, 0);
}

/// The person didn't switch this one off, so they hear whose rule it was.
#[tokio::test]
async fn a_policy_that_ends_a_translation_is_named() {
    let world = World::new().await;
    let reached = world.silent_provider().await;

    let (translated, _policy) = tokio::join!(world.translate(), async {
        reached.notified().await;
        let policy = override_for_test(forcing(&[DISABLE_CLOUD_AI]));
        super::managed::apply_policy_change(&Default::default(), &forcing(&[DISABLE_CLOUD_AI]));
        policy
    });

    let error = translated.expect_err("the translation was stopped");
    assert_eq!(error.kind, AiTranslateErrorKind::Managed);
    assert_eq!(error.managed, Some(ManagedAiRefusal::CloudAiOff));
}
