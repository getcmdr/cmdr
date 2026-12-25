//! Key rotation as a rehearsal, the app's half: a server that has switched to the second dev key
//! hands out a license, answers `/validate`, and the license is still there after a restart. The
//! server's half is `apps/api-server/src/licensing/key-rotation-runtime.test.ts`.

use serde_json::{Value, json};
use tauri::App;
use tauri::test::MockRuntime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::validation_client::TEST_SERVER_URL;
use super::verification::tests::{keyed_answer, server_v2_license, sign_answer, test_only_dev_k2};
use super::*;

const SHORT_CODE: &str = "CMDR-TEST-TEST-TEST";

fn body_of(request: &Request) -> Value {
    serde_json::from_slice(&request.body).expect("the app sends JSON")
}

/// `/activate` hands out the license, and `/validate` answers `active` for whatever nonce comes in,
/// both signed with dev `k2`.
async fn rotated_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/activate"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "licenseKey": server_v2_license(),
            "organizationName": "Test Corp",
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/validate"))
        .respond_with(|request: &Request| {
            let asked = body_of(request);
            let answer = json!({
                "transactionId": asked["transactionId"],
                "nonce": asked["nonce"],
                "status": "active",
                "type": "commercial_perpetual",
                "organizationName": "Test Corp",
                "expiresAt": null,
                "kid": "k2",
                "signedAt": "2026-10-05T12:00:00.000Z",
            });
            let (payload, signature) = keyed_answer("k2", &test_only_dev_k2(), &answer.to_string());
            ResponseTemplate::new(200).set_body_json(json!({
                "status": "active",
                "signedAnswer": { "payload": payload, "signature": signature },
            }))
        })
        .mount(&server)
        .await;
    server
}

/// The app as it starts: nothing in memory, everything else from the data folder.
fn launch() -> App<MockRuntime> {
    license_key::clear_license_cache();
    let app = tauri::test::mock_app();
    app.handle()
        .plugin(tauri_plugin_store::Builder::default().build())
        .expect("the store plugin registers on a mock app");
    app
}

fn is_commercial(status: &AppStatus) -> bool {
    matches!(
        status,
        AppStatus::Commercial {
            license_type: LicenseType::CommercialPerpetual,
            ..
        }
    )
}

#[tokio::test]
async fn a_license_signed_with_the_second_key_activates_validates_and_survives_a_restart() {
    let _data = crate::test_support::isolate_secrets();
    let server = rotated_server().await;
    TEST_SERVER_URL.set(server.uri()).expect("one server per test process");
    let app = launch();
    assert!(get_license_info(app.handle()).is_none(), "nothing activated yet");

    // What the license dialog does: verify, ask the server, then store.
    let verified = verify_license_async(SHORT_CODE).await.expect("the code gets a v2 key");
    let status = validate_license_async(app.handle(), Some(&verified.info.transaction_id))
        .await
        .expect("an answer signed with k2 counts");
    assert!(is_commercial(&status), "{status:?}");
    commit_license(app.handle(), &verified.full_key, verified.short_code.as_deref()).expect("stored");

    // The next launch reads the stored key back through the signature check.
    drop(app);
    let app = launch();
    let info = get_license_info(app.handle()).expect("the license is still there");
    assert_eq!(info.transaction_id, "manual-TESTTESTTEST");
    assert!(is_commercial(&get_app_status(app.handle())));

    let requests = server.received_requests().await.expect("recorded");
    assert_eq!(requests.len(), 2, "one activation and one validation");
    for request in &requests {
        assert_eq!(body_of(request)["trustedKids"], json!(["k1", "k2"]), "{}", request.url);
    }
}

/// An answer that names no key counts only from the first key, so the backup can't revoke a license
/// that way: the stored status stays as it was.
#[tokio::test]
async fn an_unnamed_answer_signed_with_the_second_key_changes_nothing() {
    let _data = crate::test_support::isolate_secrets();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/validate"))
        .respond_with(|request: &Request| {
            let asked = body_of(request);
            let answer = json!({
                "transactionId": asked["transactionId"],
                "nonce": asked["nonce"],
                "status": "invalid",
                "signedAt": "2026-10-05T12:00:00.000Z",
            });
            let (payload, signature) = sign_answer(&test_only_dev_k2(), &answer.to_string());
            ResponseTemplate::new(200).set_body_json(json!({
                "status": "invalid",
                "signedAnswer": { "payload": payload, "signature": signature },
            }))
        })
        .mount(&server)
        .await;
    TEST_SERVER_URL.set(server.uri()).expect("one server per test process");
    let app = launch();
    commit_license(app.handle(), &server_v2_license(), Some(SHORT_CODE)).expect("stored");

    let result = validate_license_async(app.handle(), None).await;

    assert!(result.is_err(), "not an answer: {result:?}");
    assert!(is_commercial(&get_app_status(app.handle())));
}
