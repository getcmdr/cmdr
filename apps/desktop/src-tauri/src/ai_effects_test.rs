//! Withdrawing cloud AI, and a policy that narrows it, run through the list the app connects. What
//! was running has stopped before the windows hear, and before the person's click is answered.

use tauri::Listener;
use tauri::test::MockRuntime;
use tokio_util::sync::CancellationToken;

use super::for_app;
use crate::about::verdict::limits::LIMITS;
use crate::agent::chat::cancel::{CancelRegistration, register_cancel, stops_seen};
use crate::ai::cloud_consent::{CLOUD_AI_CONSENT_VERSION, CloudAiConsentChanged, CloudAiConsentWriteError};
use crate::ai::cloud_consent::{cloud_consent_from_app, withdraw_for_test};
use crate::ai::stream_registry::register_stream;
use crate::managed_policy::ManagedPolicy;
use crate::managed_policy::testing::{DISABLE_CLOUD_AI, forcing};
use crate::test_support::{capture_logs, isolate_secrets, place_in_lib_rs as place};
use cmdr_main_db::{self, AgentDb};

const TIMELINE: &str = "withdrawal_test";

/// Everything a withdrawal has to end: a rail turn, one queued behind it, a wake's turn, a
/// suggestion stream, and the card's verdict.
struct Running {
    turns: Vec<CancelRegistration>,
    stream: CancellationToken,
    verdict: CancellationToken,
}

impl Running {
    fn start() -> Self {
        Self {
            turns: [-7_001, -7_001, -7_002]
                .map(|id| register_cancel(id, stops_seen()))
                .into(),
            stream: register_stream("withdrawal-test"),
            verdict: CancellationToken::new(),
        }
    }

    fn tokens(&self) -> Vec<CancellationToken> {
        let turns = self.turns.iter().map(CancelRegistration::token);
        turns.chain([self.stream.clone(), self.verdict.clone()]).collect()
    }
}

fn all_stopped(tokens: &[CancellationToken]) -> bool {
    tokens.iter().all(CancellationToken::is_cancelled)
}

/// A data dir where Ask Cmdr is on, so the wake loop's readiness has an answer to move to.
fn data_dir() -> cmdr_fs::testing::TestDir {
    let dir = isolate_secrets();
    std::fs::write(dir.join("settings.json"), r#"{ "askCmdr.enabled": true }"#).expect("settings");
    dir
}

/// A mock app whose windows hear the consent event, with the app's own effects connected.
fn connected_app() -> tauri::App<MockRuntime> {
    let app = tauri::test::mock_app();
    tauri_specta::Builder::<MockRuntime>::new()
        .events(tauri_specta::collect_events![CloudAiConsentChanged])
        .mount_events(app.handle());
    crate::ai::effects::connect(for_app(app.handle()));
    app
}

/// Withdraws with all of it running, and answers what happened in order. One thread throughout, so
/// its log is the order. The counts come from the stops themselves, so their line can only be written
/// once every stop has answered.
fn withdraw_and_watch(app: &tauri::App<MockRuntime>) -> (Result<(), CloudAiConsentWriteError>, Vec<String>) {
    let running = Running::start();
    let _claim = LIMITS.claim("consent-withdrawal-test", running.verdict.clone(), LIMITS.stops_seen());
    let tokens = running.tokens();
    let heard = tokens.clone();
    app.listen("cloud-ai-consent-changed", move |_| {
        log::info!(target: TIMELINE, "windows told, all stopped: {}", all_stopped(&heard));
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let (answer, logs) = capture_logs(|| {
        let answer = runtime.block_on(withdraw_for_test(app.handle()));
        log::info!(target: TIMELINE, "answered, all stopped: {}", all_stopped(&tokens));
        answer
    });
    let order = logs
        .into_iter()
        .filter(|line| {
            line.target == TIMELINE
                || line.message.starts_with("cloud AI turned off")
                || line.message.starts_with("readiness moved")
        })
        .map(|line| line.message)
        .collect();
    (answer, order)
}

/// The order a withdrawal promises, whatever the store said.
const STOPS_FIRST: [&str; 4] = [
    "cloud AI turned off: stopped 3 Ask Cmdr turn(s), 1 suggestion stream(s), and 1 card verdict(s)",
    "readiness moved to Off",
    "windows told, all stopped: true",
    "answered, all stopped: true",
];

#[test]
fn a_withdrawal_stops_every_running_call_before_anyone_hears() {
    let _data = data_dir();
    let app = connected_app();
    let db = tempfile::tempdir().expect("temp dir");
    let path = cmdr_main_db::main_db_path(db.path());
    let conn = cmdr_main_db::open_write_connection(&path).expect("open");
    cmdr_main_db::set_cloud_ai_consent(&conn, CLOUD_AI_CONSENT_VERSION, 1_780_000_000).expect("consent");
    tauri::Manager::manage(app.handle(), AgentDb::new(path));
    assert!(cloud_consent_from_app(app.handle()), "test setup: cloud AI is allowed");

    let (answer, order) = withdraw_and_watch(&app);

    assert_eq!(answer, Ok(()));
    assert_eq!(order, STOPS_FIRST);
    assert!(!cloud_consent_from_app(app.handle()), "and the next call is refused");
}

/// No agent store in this app: a "no" the store can't take stops everything all the same.
#[test]
fn a_withdrawal_the_store_refuses_stops_every_running_call_too() {
    let _data = data_dir();
    let app = connected_app();

    let (answer, order) = withdraw_and_watch(&app);

    assert_eq!(answer, Err(CloudAiConsentWriteError::StoreUnavailable));
    assert_eq!(order, STOPS_FIRST);
}

/// The organization's policy ends the same calls, over when the change returns.
#[test]
fn a_policy_that_narrows_ai_stops_every_running_call() {
    let _data = data_dir();
    let _app = connected_app();
    let running = Running::start();
    let _claim = LIMITS.claim("policy-narrowing-test", running.verdict.clone(), LIMITS.stops_seen());

    crate::ai::managed::apply_policy_change(&ManagedPolicy::default(), &forcing(&[DISABLE_CLOUD_AI]));

    assert!(all_stopped(&running.tokens()));
}

/// Red when `lib.rs` stops handing the effects in (`place` panics), or does it after something that
/// could already be running, or stopping, a call.
#[test]
fn the_app_connects_the_effects_before_anything_can_start_a_call() {
    let connected = place("ai::effects::connect(ai_effects::for_app(app.handle()))");
    for later in ["managed_policy::init(", "ai::manager::init(", "agent::start("] {
        assert!(connected < place(later), "`{later}` comes before the AI effects");
    }
}
