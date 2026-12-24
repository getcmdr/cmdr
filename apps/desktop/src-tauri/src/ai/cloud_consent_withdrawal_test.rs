//! Withdrawing cloud AI consent waits for what it stops: the card's verdict is over before the
//! windows hear, and before the person's click is answered.

use tauri::Listener;
use tauri::test::MockRuntime;
use tokio_util::sync::CancellationToken;

use super::cloud_consent::{CloudAiConsentChanged, CloudAiConsentWriteError, withdraw_for_test};
use crate::about::verdict::limits::LIMITS;
use crate::test_support::{capture_logs, isolate_secrets};

const TIMELINE: &str = "withdrawal_test";

#[test]
fn a_withdrawal_waits_for_the_stop_before_anyone_hears() {
    let _data = isolate_secrets();
    let app = tauri::test::mock_app();
    tauri_specta::Builder::<MockRuntime>::new()
        .events(tauri_specta::collect_events![CloudAiConsentChanged])
        .mount_events(app.handle());
    let verdict = CancellationToken::new();
    let _claim = LIMITS.claim("consent-withdrawal-test", verdict.clone(), LIMITS.stops_seen());
    let heard = verdict.clone();
    app.listen("cloud-ai-consent-changed", move |_| {
        log::info!(target: TIMELINE, "windows told, verdict stopped: {}", heard.is_cancelled());
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");

    // One thread throughout, so its log is the order. The count comes from the stop itself, so
    // the line can only be written once the stop has answered.
    let (answer, logs) = capture_logs(|| {
        let answer = runtime.block_on(withdraw_for_test(app.handle()));
        log::info!(target: TIMELINE, "answered, verdict stopped: {}", verdict.is_cancelled());
        answer
    });

    // No agent store in this app: a "no" the store can't take stops everything all the same.
    assert_eq!(answer, Err(CloudAiConsentWriteError::StoreUnavailable));
    let order: Vec<&str> = logs
        .iter()
        .filter(|line| line.target == TIMELINE || line.message.starts_with("cloud AI turned off"))
        .map(|line| line.message.as_str())
        .collect();
    assert_eq!(
        order,
        [
            "cloud AI turned off: stopped 0 Ask Cmdr turn(s), 0 suggestion stream(s), and 1 card verdict(s)",
            "windows told, verdict stopped: true",
            "answered, verdict stopped: true",
        ]
    );
}
