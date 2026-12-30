//! What a policy change sets off, in its order: that order, and that the stops are over when the
//! change returns, is the security promise (`DETAILS.md` § What a change does). Each effect is
//! seen where it lands: its own log line, the security log's subscriber, the event a window hears.

use std::sync::Arc;

use tauri::Listener;
use tauri::test::MockRuntime;

use super::testing::{
    DISABLE_AGENT_ACCESS, DISABLE_AI, DISABLE_FOLDER_VISITS, HANDED_OFF, REQUIRE_SMB_ENCRYPTION,
    apply_change_with_app_for_test, forcing, launch_for_test, override_for_test,
};
use super::{ManagedPolicy, ManagedPolicyChanged, current};
use crate::mcp::{is_agent_socket_listening, set_agent_socket};
use crate::security_log::{PolicyTrigger, SecurityEvent};
use crate::test_support::capture_logs;

const TIMELINE: &str = "effects_test";

/// An app whose windows can hear the policy event, over a scratch data dir, with a security log
/// subscriber and a window that both write into the log the test reads.
struct Fixture {
    app: tauri::App<MockRuntime>,
    _data: tempfile::TempDir,
}

fn fixture() -> Fixture {
    // Short, since a socket address is: macOS's `$TMPDIR` overflows it.
    let data = tempfile::Builder::new()
        .prefix("cm")
        .tempdir_in("/tmp")
        .expect("tempdir");
    // SAFETY: nextest gives this test its own process; nothing else reads the environment here.
    unsafe { std::env::set_var("CMDR_DATA_DIR", data.path()) };
    let app = tauri::test::mock_app();
    tauri_specta::Builder::<MockRuntime>::new()
        .events(tauri_specta::collect_events![ManagedPolicyChanged])
        .mount_events(app.handle());
    app.listen("managed-policy-changed", |_| {
        let socket = if is_agent_socket_listening() { "up" } else { "down" };
        log::info!(target: TIMELINE, "windows told, socket {socket}");
    });
    crate::security_log::subscribe(Arc::new(|event, _| {
        if let SecurityEvent::ManagedPolicyApplied { trigger, .. } = event {
            let when = match trigger {
                PolicyTrigger::Launch => "launch",
                PolicyTrigger::Change => "change",
            };
            log::info!(target: TIMELINE, "security log: {when}");
        }
    }));
    Fixture { app, _data: data }
}

/// Every effect `run` had on this thread, in order.
fn effects_of(run: impl FnOnce()) -> Vec<String> {
    let ((), logs) = capture_logs(run);
    logs.into_iter()
        .filter_map(|line| {
            let effect = match line.target.as_str() {
                "managed_policy" if line.message.starts_with("Managed policy changed") => "log: change",
                "managed_policy" if line.message.starts_with("Managed policy at launch") => "log: launch",
                "network::smb_encryption" => "smb encryption",
                "mcp::socket" => "socket stopped",
                "visits" => "counting folders stopped",
                "cmdr_lib::ai::managed" => "ai stopped",
                TIMELINE | HANDED_OFF => return Some(line.message),
                _ => return None,
            };
            Some(effect.to_string())
        })
        .collect()
}

fn everything() -> ManagedPolicy {
    forcing(&[
        DISABLE_AGENT_ACCESS,
        REQUIRE_SMB_ENCRYPTION,
        DISABLE_AI,
        DISABLE_FOLDER_VISITS,
    ])
}

#[tokio::test]
async fn a_narrowing_runs_every_effect_in_order_and_stops_before_it_returns() {
    let fixture = fixture();
    let app = fixture.app.handle();
    set_agent_socket(app, true).await.expect("listens");
    let visits = Arc::new(cmdr_visits::VisitStore::new(fixture._data.path()));
    crate::visits_host::install(Arc::clone(&visits));

    let effects = effects_of(|| apply_change_with_app_for_test(app, ManagedPolicy::default(), everything()));

    assert_eq!(
        effects,
        [
            "log: change",
            "security log: change",
            "smb encryption",
            // Counting may wait for a write to a slow disk, so the agent goes first.
            "socket stopped",
            "counting folders stopped",
            "windows told, socket down",
            "ai stopped",
            "themes",
        ]
    );
    assert!(!visits.is_counting());
    assert!(!is_agent_socket_listening());
    assert!(cmdr_smb::SmbEncryption::is_required());
}

#[tokio::test]
async fn lifting_a_policy_brings_the_socket_back_last() {
    let fixture = fixture();
    let app = fixture.app.handle();
    cmdr_smb::SmbEncryption::set_required(true);

    let effects = effects_of(|| apply_change_with_app_for_test(app, everything(), ManagedPolicy::default()));

    assert_eq!(
        effects,
        [
            "log: change",
            "security log: change",
            "smb encryption",
            "windows told, socket down",
            "themes",
            "restore the socket",
        ]
    );
}

/// The launch entry goes to the security log alone, also when something read the policy first.
#[tokio::test]
async fn a_policy_read_before_the_launch_still_gets_its_launch_entry() {
    let fixture = fixture();
    let _policy = override_for_test(everything());
    assert!(current().is_managed(), "the read that comes first");

    let effects = effects_of(|| launch_for_test(fixture.app.handle(), None));

    assert_eq!(effects, ["log: launch", "security log: launch"]);
}

#[tokio::test]
async fn an_unmanaged_launch_leaves_the_security_log_alone() {
    let fixture = fixture();
    let _policy = override_for_test(ManagedPolicy::default());

    let effects = effects_of(|| launch_for_test(fixture.app.handle(), None));

    assert_eq!(effects, ["log: launch"]);
}

/// A change noticed before the launch skips no stop, and its entry stays ahead of the launch's.
#[tokio::test]
async fn a_change_before_the_launch_skips_no_stop() {
    let fixture = fixture();
    let app = fixture.app.handle();
    set_agent_socket(app, true).await.expect("listens");
    let _policy = override_for_test(everything());

    let effects = effects_of(|| launch_for_test(app, Some((ManagedPolicy::default(), everything()))));

    assert_eq!(
        effects,
        [
            "log: change",
            "security log: change",
            "smb encryption",
            "socket stopped",
            "windows told, socket down",
            "ai stopped",
            "themes",
            "log: launch",
            "security log: launch",
        ]
    );
    assert!(!is_agent_socket_listening());
}

/// A policy lifted before the launch brings nothing up early: the launch starts the socket itself,
/// once what an agent's request needs is there.
#[tokio::test]
async fn a_policy_lifted_before_the_launch_starts_nothing() {
    let fixture = fixture();
    let _policy = override_for_test(ManagedPolicy::default());

    let effects = effects_of(|| launch_for_test(fixture.app.handle(), Some((everything(), ManagedPolicy::default()))));

    assert_eq!(
        effects,
        [
            "log: change",
            "security log: change",
            "windows told, socket down",
            "themes",
            "log: launch",
        ]
    );
}
