//! The organization's license from the managed layer to what a person sees, against a stand-in
//! server. The managed layer is the debug build's plist file, re-read the way a refresh trigger
//! re-reads it. Every key here is signed by the public test fixture key.

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use ed25519_dalek::Signer;
use serde_json::{Value, json};
use tauri::App;
use tauri::test::MockRuntime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::error_reporter::{BundleKind, BundleRequest, BundleScope, build_bundle};
use crate::licensing::app_status::{self, AppStatus, ManagedLicenseState, get_app_status, managed_license_state};
use crate::licensing::key_storage::license_store;
use crate::licensing::license_key;
use crate::licensing::validation_client::TEST_SERVER_URL;
use crate::licensing::verification::tests::{keyed_answer, test_only_dev_k2};
use crate::test_support::{CapturedLog, TestDir, capture_logs, isolate_secrets};

const SHORT_CODE: &str = "CMDR-TEST-TEST-0001";
const OTHER_SHORT_CODE: &str = "CMDR-TEST-TEST-0002";
const ORG_EMAIL: &str = "test_buyer_1@example.com";

/// A made-up license, signed by the public test key.
fn license(organization: &str, transaction_id: &str) -> String {
    license_of_type("commercial_perpetual", organization, transaction_id)
}

fn license_of_type(license_type: &str, organization: &str, transaction_id: &str) -> String {
    let payload = json!({
        "email": ORG_EMAIL,
        "transactionId": transaction_id,
        "issuedAt": "2026-10-05T12:00:00.000Z",
        "type": license_type,
        "organizationName": organization,
        "shortCode": SHORT_CODE,
    })
    .to_string();
    let signature = test_only_dev_k2().sign(format!("cmdr-license-v2\nk2\n{payload}").as_bytes());
    format!(
        "v2.k2.{}.{}",
        BASE64.encode(&payload),
        BASE64.encode(signature.to_bytes())
    )
}

fn org_license() -> String {
    license("Test Org", "manual-TESTORG00001")
}

fn own_license() -> String {
    license("Test Person", "manual-TESTOWN00001")
}

/// The managed layer and the data folder of one test.
struct Setup {
    data: TestDir,
    app: App<MockRuntime>,
}

fn launch() -> App<MockRuntime> {
    license_key::clear_license_cache();
    let app = tauri::test::mock_app();
    app.handle()
        .plugin(tauri_plugin_store::Builder::default().build())
        .expect("the store plugin registers on a mock app");
    tauri_specta::Builder::<MockRuntime>::new()
        .events(tauri_specta::collect_events![ManagedLicenseChanged])
        .mount_events(app.handle());
    app
}

/// An install with nothing managed yet.
fn setup() -> Setup {
    let data = isolate_secrets();
    // SAFETY: nextest gives this test its own process, and nothing else runs in it yet.
    unsafe { std::env::set_var("CMDR_MANAGED_PREFS_FILE", data.join("managed.plist")) };
    Setup { data, app: launch() }
}

impl Setup {
    fn app(&self) -> &AppHandle<MockRuntime> {
        self.app.handle()
    }

    fn push(&self, key: Option<&str>) {
        push(&self.data.join("managed.plist"), key);
    }

    fn relaunch(&mut self) {
        self.app = launch();
    }

    fn license_json(&self) -> serde_json::Map<String, Value> {
        let store = license_store(self.app()).expect("the store");
        store.entries().into_iter().collect()
    }
}

/// The organization pushes a profile with this `LicenseKey` (or takes it away), and Cmdr notices.
fn push(file: &std::path::Path, key: Option<&str>) {
    let mut dictionary = plist::Dictionary::new();
    if let Some(key) = key {
        dictionary.insert("LicenseKey".into(), plist::Value::String(key.into()));
    }
    plist::Value::Dictionary(dictionary)
        .to_file_xml(file)
        .expect("write the managed preferences");
    crate::managed_policy::refresh();
}

async fn server() -> MockServer {
    let server = MockServer::start().await;
    TEST_SERVER_URL.set(server.uri()).expect("one server per test process");
    server
}

/// An address nobody listens on. ❌ Not a dropped `MockServer`: wiremock keeps its listener for the next
/// test, and that answers 404, which means "no such code".
fn no_server() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = listener.local_addr().expect("its address");
    TEST_SERVER_URL
        .set(format!("http://{address}"))
        .expect("one server per test process");
}

async fn answers_activate(server: &MockServer, answer: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path("/activate"))
        .respond_with(answer)
        .mount(server)
        .await;
}

fn gives_license(key: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "licenseKey": key }))
}

/// A signed `/validate` answer with this verdict, for whatever was asked.
fn verdict(request: &Request, status: &str) -> ResponseTemplate {
    let asked: Value = serde_json::from_slice(&request.body).expect("the app sends JSON");
    let answer = json!({
        "transactionId": asked["transactionId"],
        "nonce": asked["nonce"],
        "status": status,
        "type": "commercial_perpetual",
        "organizationName": "Test Org",
        "expiresAt": if status == "expired" { json!("2026-12-01T00:00:00.000Z") } else { Value::Null },
        "kid": "k2",
        "signedAt": "2026-12-05T12:00:00.000Z",
    });
    let (payload, signature) = keyed_answer("k2", &test_only_dev_k2(), &answer.to_string());
    ResponseTemplate::new(200).set_body_json(json!({
        "signedAnswer": { "payload": payload, "signature": signature },
    }))
}

async fn answers_validate(server: &MockServer, respond: impl Fn(&Request) -> ResponseTemplate + Send + Sync + 'static) {
    Mock::given(method("POST"))
        .and(path("/validate"))
        .respond_with(respond)
        .mount(server)
        .await;
}

fn organization(status: &AppStatus) -> Option<&str> {
    match status {
        AppStatus::Commercial { organization_name, .. } => organization_name.as_deref(),
        AppStatus::Personal { .. } | AppStatus::Expired { .. } => None,
    }
}

fn works_unlicensed_without_a_word(status: &AppStatus) -> bool {
    matches!(
        status,
        AppStatus::Personal {
            show_commercial_reminder: false
        }
    )
}

/// The first launch with a full key: licensed before any request, and before the loop even ran, so
/// neither the start nor the title waits.
#[test]
fn a_full_key_licenses_at_once_with_no_server() {
    let setup = setup();
    setup.push(Some(&org_license()));

    assert_eq!(organization(&get_app_status(setup.app())), Some("Test Org"));
    assert_eq!(managed_license_state(setup.app()), Some(ManagedLicenseState::Active));
    assert!(
        !app_status::needs_validation(setup.app()),
        "the loop asks, not a window"
    );
}

#[tokio::test]
async fn a_short_code_is_exchanged_and_survives_an_offline_launch() {
    let mut setup = setup();
    let server = server().await;
    answers_activate(&server, gives_license(&org_license())).await;
    answers_validate(&server, |request| verdict(request, "active")).await;
    setup.push(Some(SHORT_CODE));
    assert_eq!(
        managed_license_state(setup.app()),
        Some(ManagedLicenseState::WaitingForServer)
    );
    assert!(works_unlicensed_without_a_word(&get_app_status(setup.app())));

    assert_eq!(round(setup.app()).await, Next::In(LONGEST_WAIT));

    assert_eq!(managed_license_state(setup.app()), Some(ManagedLicenseState::Active));
    assert!(app_status::has_been_validated(setup.app()));

    // The next launch has no server at all, and the license is there.
    drop(server);
    setup.relaunch();
    assert_eq!(round(setup.app()).await, Next::In(LONGEST_WAIT));
    assert_eq!(organization(&get_app_status(setup.app())), Some("Test Org"));
}

#[tokio::test]
async fn an_unreachable_server_is_asked_again_later() {
    let setup = setup();
    let server = server().await;
    Mock::given(path("/activate"))
        .respond_with(ResponseTemplate::new(503).set_body_string("<html>"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    answers_activate(&server, gives_license(&org_license())).await;
    answers_validate(&server, |request| verdict(request, "active")).await;
    setup.push(Some(SHORT_CODE));

    assert_eq!(round(setup.app()).await, Next::Retry);
    assert_eq!(
        managed_license_state(setup.app()),
        Some(ManagedLicenseState::WaitingForServer)
    );

    assert_eq!(round(setup.app()).await, Next::In(LONGEST_WAIT));
    assert_eq!(managed_license_state(setup.app()), Some(ManagedLicenseState::Active));
}

#[tokio::test]
async fn an_unreachable_server_never_downgrades_a_managed_license() {
    let setup = setup();
    let server = server().await;
    answers_validate(&server, |_| ResponseTemplate::new(502)).await;
    setup.push(Some(&license_of_type(
        "commercial_subscription",
        "Test Org",
        "manual-TESTORG00002",
    )));

    assert_eq!(round(setup.app()).await, Next::Retry);

    assert_eq!(managed_license_state(setup.app()), Some(ManagedLicenseState::Active));
    assert!(!app_status::has_been_validated(setup.app()));
}

#[tokio::test]
async fn a_code_the_server_does_not_know_stops_there_and_says_nothing() {
    let setup = setup();
    let server = server().await;
    answers_activate(&server, ResponseTemplate::new(404)).await;
    setup.push(Some(SHORT_CODE));

    assert_eq!(round(setup.app()).await, Next::WhenKeyChanges);

    assert_eq!(
        managed_license_state(setup.app()),
        Some(ManagedLicenseState::NotWorking)
    );
    assert!(works_unlicensed_without_a_word(&get_app_status(setup.app())));
}

/// Signed by nobody, blank, or a license the server took back: all work as without a license, with
/// no reminder and no popup, and none falls back to the person's own.
#[tokio::test]
async fn a_key_that_does_not_work_is_as_no_license() {
    let setup = setup();
    let server = server().await;
    answers_validate(&server, |request| verdict(request, "invalid")).await;
    app_status::commit_license(setup.app(), &own_license(), None).expect("stored");

    let mut forged = org_license();
    forged.replace_range(6..10, "AAAA");
    for bad in [forged.as_str(), "not a key", " "] {
        setup.push(Some(bad));
        assert_eq!(round(setup.app()).await, Next::WhenKeyChanges, "{bad:?}");
        assert_eq!(
            managed_license_state(setup.app()),
            Some(ManagedLicenseState::NotWorking)
        );
        assert!(works_unlicensed_without_a_word(&get_app_status(setup.app())));
    }

    setup.push(Some(&org_license()));
    assert_eq!(round(setup.app()).await, Next::In(LONGEST_WAIT));
    assert_eq!(
        managed_license_state(setup.app()),
        Some(ManagedLicenseState::NotWorking)
    );
    assert!(works_unlicensed_without_a_word(&get_app_status(setup.app())));
}

#[tokio::test]
async fn an_expired_managed_license_opens_no_popup() {
    let setup = setup();
    let server = server().await;
    answers_validate(&server, |request| verdict(request, "expired")).await;
    setup.push(Some(&org_license()));

    round(setup.app()).await;

    assert_eq!(managed_license_state(setup.app()), Some(ManagedLicenseState::Expired));
    assert!(matches!(
        get_app_status(setup.app()),
        AppStatus::Expired { show_modal: false, .. }
    ));
}

/// The organization's license wins while it's there, even revoked, and the person's own comes back to
/// the byte: its key, its verdict, and when it was last checked.
#[tokio::test]
async fn the_persons_own_license_waits_untouched_and_comes_back() {
    let setup = setup();
    let app = setup.app();
    let server = server().await;
    answers_validate(&server, |request| verdict(request, "invalid")).await;
    app_status::commit_license(app, &own_license(), None).expect("stored");
    app_status::update_cached_status(
        app,
        "active",
        Some(crate::licensing::LicenseType::CommercialPerpetual),
        Some("Test Person".into()),
        None,
    );
    assert_eq!(organization(&get_app_status(app)), Some("Test Person"));
    let before = setup.license_json();
    let own_entry = crate::secrets::store().get("license.key").expect("the own key");

    setup.push(Some(&org_license()));
    assert_eq!(organization(&get_app_status(app)), Some("Test Org"));
    round(app).await;
    assert!(works_unlicensed_without_a_word(&get_app_status(app)), "revoked");

    // Nothing the person (or a window) can do changes either license meanwhile.
    assert!(app_status::commit_license(app, &license("Test Other", "manual-TESTOTHER001"), None).is_err());
    app_status::reset_license(app);
    let activation = app_status::validate_license_async(app, Some("manual-TESTOTHER001")).await;
    assert!(activation.is_err());
    let recheck = app_status::validate_license_async(app, None).await.expect("no request");
    assert!(works_unlicensed_without_a_word(&recheck));
    let asked = server.received_requests().await.expect("recorded");
    assert_eq!(asked.len(), 1, "the one about the managed license");

    setup.push(None);
    assert_eq!(managed_license_state(app), None);
    assert_eq!(round(app).await, Next::WhenKeyChanges);
    assert_eq!(organization(&get_app_status(app)), Some("Test Person"));
    assert_eq!(setup.license_json(), before);
    assert_eq!(
        crate::secrets::store().get("license.key").expect("still there"),
        own_entry
    );
}

/// The organization's key arrives while the server thinks about one the person is entering. That one is
/// refused, so the answer about it must not become the verdict on the license they already have.
#[tokio::test]
async fn an_answer_about_a_key_being_entered_leaves_the_persons_own_license_alone() {
    let setup = setup();
    let app = setup.app();
    let server = server().await;
    app_status::commit_license(app, &own_license(), None).expect("stored");
    let before = setup.license_json();
    let file = setup.data.join("managed.plist");
    answers_validate(&server, move |request| {
        push(&file, Some(&org_license()));
        verdict(request, "invalid")
    })
    .await;

    let activation = app_status::validate_license_async(app, Some("manual-TESTOTHER001")).await;

    assert!(activation.is_err());
    assert_eq!(setup.license_json(), before);
    setup.push(None);
    assert_eq!(organization(&get_app_status(app)), Some("Test Person"));
}

/// The weekly check of the person's own license is on its way when the organization's key arrives: the
/// answer is kept for theirs, and says nothing about the one in force.
#[tokio::test]
async fn a_check_of_the_persons_own_license_lands_on_theirs_when_a_key_arrives_meanwhile() {
    let setup = setup();
    let app = setup.app();
    let server = server().await;
    app_status::commit_license(app, &own_license(), None).expect("stored");
    let file = setup.data.join("managed.plist");
    answers_validate(&server, move |request| {
        push(&file, Some(&org_license()));
        verdict(request, "invalid")
    })
    .await;

    let answered = app_status::validate_license_async(app, None).await.expect("answered");

    assert_eq!(organization(&answered), Some("Test Org"));
    assert_eq!(managed_license_state(app), Some(ManagedLicenseState::Active));
    setup.push(None);
    assert_eq!(organization(&get_app_status(app)), None, "the server took theirs back");
}

/// The profile goes and comes back while the server thinks: the answer is about the key in force.
#[tokio::test]
async fn an_answer_counts_for_a_key_that_went_and_came_back() {
    let setup = setup();
    let server = server().await;
    let file = setup.data.join("managed.plist");
    answers_validate(&server, move |request| {
        push(&file, None);
        push(&file, Some(&org_license()));
        verdict(request, "invalid")
    })
    .await;
    setup.push(Some(&org_license()));

    assert_eq!(round(setup.app()).await, Next::In(LONGEST_WAIT));

    assert_eq!(
        managed_license_state(setup.app()),
        Some(ManagedLicenseState::NotWorking)
    );
}

/// A launch with no server at all: a full key works, a new short code waits, and the person's own
/// license, checked by nobody meanwhile, is there when the organization's goes.
#[tokio::test]
async fn an_offline_launch_settles_nothing_for_good() {
    let mut setup = setup();
    no_server();
    app_status::commit_license(setup.app(), &own_license(), None).expect("stored");
    for (key, next, state) in [
        (org_license(), Next::Retry, ManagedLicenseState::Active),
        (
            SHORT_CODE.to_string(),
            Next::Retry,
            ManagedLicenseState::WaitingForServer,
        ),
    ] {
        setup.push(Some(&key));
        setup.relaunch();
        assert_eq!(round(setup.app()).await, next);
        assert_eq!(managed_license_state(setup.app()), Some(state));
    }

    setup.push(None);
    setup.relaunch();
    assert_eq!(round(setup.app()).await, Next::WhenKeyChanges);
    assert_eq!(organization(&get_app_status(setup.app())), Some("Test Person"));
}

#[tokio::test]
async fn a_changed_key_inherits_no_verdict() {
    let setup = setup();
    let server = server().await;
    answers_validate(&server, |request| verdict(request, "invalid")).await;
    setup.push(Some(&org_license()));
    round(setup.app()).await;
    assert_eq!(
        managed_license_state(setup.app()),
        Some(ManagedLicenseState::NotWorking)
    );

    setup.push(Some(&license("Test Org", "manual-TESTORG00003")));

    assert_eq!(managed_license_state(setup.app()), Some(ManagedLicenseState::Active));
}

/// The key changes while the server is still thinking: the answer is about a key that's gone.
#[tokio::test]
async fn an_answer_about_a_key_that_is_gone_is_dropped() {
    let setup = setup();
    let server = server().await;
    let file = setup.data.join("managed.plist");
    let second = license("Test Org Two", "manual-TESTORG00004");
    let replacement = second.clone();
    answers_validate(&server, move |request| {
        push(&file, Some(&replacement));
        verdict(request, "invalid")
    })
    .await;
    setup.push(Some(&org_license()));

    assert_eq!(round(setup.app()).await, Next::StartOver);

    assert_eq!(organization(&get_app_status(setup.app())), Some("Test Org Two"));
}

#[tokio::test]
async fn an_exchange_for_a_code_that_is_gone_is_dropped() {
    let setup = setup();
    let server = server().await;
    let file = setup.data.join("managed.plist");
    let answer = org_license();
    Mock::given(path("/activate"))
        .respond_with(move |_: &Request| {
            push(&file, Some(OTHER_SHORT_CODE));
            gives_license(&answer)
        })
        .mount(&server)
        .await;
    setup.push(Some(SHORT_CODE));

    assert_eq!(round(setup.app()).await, Next::StartOver);

    assert_eq!(
        managed_license_state(setup.app()),
        Some(ManagedLicenseState::WaitingForServer)
    );
    assert!(crate::secrets::store().get("license.managed").is_err(), "nothing kept");
}

#[tokio::test]
async fn what_the_organization_takes_back_leaves_nothing_behind() {
    let setup = setup();
    let server = server().await;
    answers_activate(&server, gives_license(&org_license())).await;
    answers_validate(&server, |request| verdict(request, "active")).await;
    setup.push(Some(SHORT_CODE));
    round(setup.app()).await;
    assert!(crate::secrets::store().get("license.managed").is_ok());

    setup.push(None);
    round(setup.app()).await;

    assert!(crate::secrets::store().get("license.managed").is_err());
    assert!(!setup.license_json().contains_key("managed_license"));
}

/// The loop is asleep with nothing managed; a profile arrives, and it asks the server.
#[tokio::test]
async fn a_key_pushed_while_running_is_taken_up() {
    let setup = setup();
    let server = server().await;
    let (asked, mut hears) = tokio::sync::mpsc::unbounded_channel();
    answers_validate(&server, move |request| {
        asked.send(()).expect("the test listens");
        verdict(request, "active")
    })
    .await;
    let running = tokio::spawn(run(setup.app().clone()));

    setup.push(Some(&org_license()));
    on_managed_key_changed(setup.app());

    let heard = tokio::time::timeout(Duration::from_secs(30), hears.recv()).await;
    assert_eq!(heard.expect("the loop woke"), Some(()));
    running.abort();
}

/// Every entry of the error report a person would send now, with `logs` as its log file.
async fn whole_error_report(setup: &Setup, logs: &[CapturedLog]) -> String {
    let log_dir = setup.data.join("logs");
    std::fs::create_dir_all(&log_dir).expect("a log folder");
    let now = crate::logging::dispatch::file_timestamp();
    let lines: String = logs
        .iter()
        .filter_map(|line| Some(format!("{now} {}\n", line.file_line().split_once(' ')?.1)))
        .collect();
    std::fs::write(log_dir.join("cmdr.log"), lines).expect("a log file");
    crate::logging::set_log_dir(log_dir);
    let request = BundleRequest {
        kind: BundleKind::User,
        scope: BundleScope::flow_a_default(),
        id: None,
        user_note: None,
        email: None,
    };
    let bundle = build_bundle(setup.app(), request).await.expect("a report");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bundle.zip_bytes)).expect("a zip");
    (0..zip.len())
        .map(|n| std::io::read_to_string(zip.by_index(n).expect("an entry")).expect("text"))
        .collect()
}

/// Every way out of the process this feature writes to: the log, a whole error report, `license.json`,
/// and what a window is answered (a crash report: `crash_reporter/managed_license_tests.rs`). The garbled answer is the nasty one: its parse
/// message quotes what the server sent.
#[test]
fn neither_the_key_nor_the_code_nor_the_buyer_leaves() {
    let setup = setup();
    let key = org_license();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let (answers, logs) = capture_logs(|| {
        runtime.block_on(async {
            let server = server().await;
            Mock::given(path("/activate"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!(key)))
                .up_to_n_times(1)
                .mount(&server)
                .await;
            answers_activate(&server, gives_license(&key)).await;
            answers_validate(&server, |request| verdict(request, "active")).await;

            let mut answers = Vec::new();
            let look = |answers: &mut Vec<String>| {
                let app = setup.app();
                answers.push(serde_json::to_string(&app_status::get_license_info(app)).expect("JSON"));
                answers.push(serde_json::to_string(&get_app_status(app)).expect("JSON"));
                answers.push(serde_json::to_string(&managed_license_state(app)).expect("JSON"));
                answers.push(serde_json::to_string(&crate::managed_policy::view::get_managed_policy()).expect("JSON"));
                answers.push(serde_json::to_string(&setup.license_json()).expect("JSON"));
            };
            setup.push(Some(SHORT_CODE));
            look(&mut answers);
            assert_eq!(round(setup.app()).await, Next::Retry, "garbled");
            look(&mut answers);
            assert_eq!(round(setup.app()).await, Next::In(LONGEST_WAIT));
            look(&mut answers);
            // The same license as a full key, then one with a broken signature.
            setup.push(Some(&key));
            round(setup.app()).await;
            look(&mut answers);
            setup.push(Some(&key[..key.len() - 8]));
            round(setup.app()).await;
            look(&mut answers);
            answers
        })
    });

    assert!(
        answers.iter().any(|answer| answer.contains("Test Org")),
        "it did activate"
    );
    assert!(logs.len() > 1, "it did log");
    let signature = key.rsplit('.').next().expect("a signature").trim_end_matches('=');
    let payload = key.split('.').nth(2).expect("a payload");
    setup.push(Some(&key));
    let report = runtime.block_on(whole_error_report(&setup, &logs));
    assert!(
        report.contains("The license key the organization manages doesn't work"),
        "the report carries the log: {report}"
    );
    let lines = logs.into_iter().map(|line| line.message);
    for text in answers.into_iter().chain(lines).chain([report]) {
        for secret in [SHORT_CODE, &signature[..16], &payload[..16], ORG_EMAIL] {
            assert!(
                !text.to_lowercase().contains(&secret.to_lowercase()),
                "{secret} is in {text}"
            );
        }
    }
}

#[test]
fn retries_grow_from_a_minute_to_half_an_hour() {
    let minutes: Vec<u64> = (1..=7).map(|n| retry_delay(n, 0.0).as_secs() / 60).collect();
    assert_eq!(minutes, [1, 2, 4, 8, 16, 30, 30]);
    assert_eq!(retry_delay(u32::MAX, 0.0), LONGEST_RETRY);
    assert!(retry_delay(1, 0.25) > retry_delay(1, 0.0));
}

#[test]
fn a_license_is_asked_about_weekly_and_looked_at_daily() {
    let now = 10 * RECHECK_SECS;
    let seed = CachedLicenseStatus {
        status: "active".to_string(),
        license_type: None,
        organization_name: None,
        expires_at: None,
        cached_at: now,
    };
    let mut record = ManagedRecord::new(&KeyBinding::for_test("x"), seed, now, false);
    assert_eq!(until_due(&record, now), None, "never asked");

    record.validated_at = Some(now);
    assert_eq!(until_due(&record, now), Some(LONGEST_WAIT));
    record.validated_at = Some(now - RECHECK_SECS + 60);
    assert_eq!(until_due(&record, now), Some(Duration::from_secs(60)));
    record.validated_at = Some(now - RECHECK_SECS);
    assert_eq!(until_due(&record, now), None);
}
