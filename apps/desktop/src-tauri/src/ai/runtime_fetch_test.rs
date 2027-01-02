//! Every way the download can go, against a local server.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use wiremock::matchers::method;
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::extract::{is_runtime_installed, remove_runtime};
use super::super::runtime_pin::testing::runtime;
use super::super::state::new_manager_state;
use super::*;
use crate::test_support::TestDir;

const BODY: &[u8] = b"0123456789abcdef";

async fn answering(response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET")).respond_with(response).mount(&server).await;
    server
}

async fn fetch_from(server: &MockServer) -> Result<Vec<u8>, FetchError> {
    fetch(
        &client().expect("a client"),
        &server.uri(),
        BODY.len() as u64,
        || false,
        |_| {},
    )
    .await
}

#[tokio::test]
async fn the_whole_body_arrives_and_is_counted() {
    let server = answering(ResponseTemplate::new(200).set_body_bytes(BODY)).await;
    let counted = AtomicU64::new(0);
    let body = fetch(
        &client().expect("a client"),
        &server.uri(),
        BODY.len() as u64,
        || false,
        |bytes| counted.store(bytes, Ordering::Relaxed),
    )
    .await
    .expect("fetch");
    assert_eq!(body, BODY);
    assert_eq!(counted.load(Ordering::Relaxed), BODY.len() as u64);
}

/// A sign-in page, a cut-off file, and a file that never ends all stop at the size.
#[tokio::test]
async fn a_body_of_another_size_is_refused() {
    for body in [&BODY[..5], &[b'x'; 4096][..], b"<html>Sign in</html>"] {
        let server = answering(ResponseTemplate::new(200).set_body_bytes(body)).await;
        assert!(matches!(fetch_from(&server).await, Err(FetchError::WrongSize)));
    }
}

/// A captive portal's redirect isn't followed, to our host or any other.
#[tokio::test]
async fn a_redirect_or_a_refusal_is_an_answer_of_its_own() {
    let elsewhere = answering(ResponseTemplate::new(200).set_body_bytes(BODY)).await;
    for response in [
        ResponseTemplate::new(302).insert_header("Location", elsewhere.uri().as_str()),
        ResponseTemplate::new(404),
        ResponseTemplate::new(206).set_body_bytes(BODY),
    ] {
        let server = answering(response).await;
        assert!(matches!(fetch_from(&server).await, Err(FetchError::Status(_))));
    }
    assert!(elsewhere.received_requests().await.expect("recorded").is_empty());
}

#[tokio::test]
async fn no_network_is_a_request_problem() {
    let client = client().expect("a client");
    // Port 1 on loopback: nothing listens there.
    let result = fetch(&client, "http://127.0.0.1:1/", 1, || false, |_| {}).await;
    assert!(matches!(result, Err(FetchError::Request(_))), "{result:?}");
}

/// A cancel works while the server says nothing, not only when the next chunk arrives.
#[tokio::test]
async fn a_cancel_ends_a_download_that_hangs() {
    let server = answering(ResponseTemplate::new(200).set_delay(Duration::from_secs(60))).await;
    let asked = AtomicBool::new(false);
    let is_cancelled = || asked.swap(true, Ordering::Relaxed); // The second look finds the cancel.
    let (client, url) = (client().expect("a client"), server.uri());
    let fetching = fetch(&client, &url, 1, is_cancelled, |_| {});
    let result = tokio::time::timeout(Duration::from_secs(10), fetching).await;
    assert!(matches!(result, Ok(Err(FetchError::Cancelled))));
}

/// A setup that waits for the background download to finish can be cancelled too.
#[tokio::test]
async fn a_cancel_ends_the_wait_for_another_download() {
    let busy = tokio::sync::Mutex::new(());
    let _held = busy.lock().await;
    let asked = AtomicBool::new(false);
    let waiting = unless_cancelled(|| asked.swap(true, Ordering::Relaxed), busy.lock());
    let result = tokio::time::timeout(Duration::from_secs(10), waiting).await;
    assert!(matches!(result, Ok(None)));
}

/// Deleting local AI while its runtime downloads: what arrives afterwards is thrown away.
#[test]
fn a_runtime_that_lands_after_its_reason_is_gone_isnt_kept() {
    let (pin, archive) = runtime("b2");
    let ai_dir = TestDir::new("ai_fetch");
    let mut m = new_manager_state(ai_dir.to_path_buf(), super::super::AiState::default());
    let model = ai_dir.join(installed_model(&m).filename);
    std::fs::write(&model, "model").expect("write the model");
    m.state.model_download_complete = true;
    // An install whose `ai-state.json` was set aside still gets its runtime.
    assert!(!m.state.installed && is_wanted(&m));
    stage_pinned(&pin, &archive, &ai_dir).expect("stage");

    m.state.model_download_complete = false;
    std::fs::remove_file(&model).expect("delete the model");
    remove_runtime(&ai_dir);
    stage_pinned(&pin, &archive, &ai_dir).expect("the unpack that was under way");
    assert!(matches!(commit(&mut m, |m| !is_wanted(m)), Err(FetchError::Cancelled)));
    assert!(!is_runtime_installed(&ai_dir));
    assert!(cmdr_fs::dir_read::read_dir(&ai_dir).expect("list").next().is_none());
}

/// A start that had no runtime to run isn't stuck on "Couldn't start" once there is one.
#[test]
fn a_runtime_that_arrives_clears_the_failed_start() {
    let (pin, archive) = runtime("b2");
    let ai_dir = TestDir::new("ai_fetch");
    let mut m = new_manager_state(ai_dir.to_path_buf(), super::super::AiState::default());
    m.start_failed = true;
    stage_pinned(&pin, &archive, &ai_dir).expect("stage");
    assert_eq!(commit(&mut m, |_| false).expect("commit"), Repaired::Yes);
    assert!(!m.start_failed);
    assert!(pin.matches(&ai_dir));
}

/// The whole way through the app's own manager: a server's bytes end up as the runtime, or nowhere.
/// One test, since there's one manager per process.
#[tokio::test]
async fn setup_takes_the_pinned_bytes_and_nothing_else() {
    let (mut pin, archive) = runtime("b2");
    let (_, wrong) = runtime("b9"); // As long as the right one, so only the hash tells.
    assert_eq!(archive.len(), wrong.len());
    let ai_dir = TestDir::new("ai_fetch");
    let state = super::super::AiState {
        installed: true,
        ..Default::default()
    };
    *MANAGER.lock_ignore_poison() = Some(new_manager_state(ai_dir.to_path_buf(), state));

    let bad = answering(ResponseTemplate::new(200).set_body_bytes(wrong)).await;
    let good = answering(ResponseTemplate::new(200).set_body_bytes(archive)).await;
    pin.url = bad.uri();
    let from_bad: &'static PinnedRuntime = Box::leak(Box::new(pin.clone()));
    pin.url = good.uri();
    let from_good: &'static PinnedRuntime = Box::leak(Box::new(pin));

    let result = install(from_bad, |_| false, |_| {}).await;
    assert!(
        matches!(result, Err(FetchError::Store(RuntimeError::Unpack(_)))),
        "{result:?}"
    );
    assert!(cmdr_fs::dir_read::read_dir(&ai_dir).expect("list").next().is_none());

    let size = install(from_good, |m| !m.state.installed, |_| {})
        .await
        .expect("install");
    assert_eq!(size, from_good.size_bytes);
    assert!(from_good.matches(&ai_dir));
    let size = install(from_good, |_| false, |_| {}).await.expect("check");
    assert_eq!(size, 0, "it's there already");
    assert_eq!(good.received_requests().await.expect("recorded").len(), 1);
}
