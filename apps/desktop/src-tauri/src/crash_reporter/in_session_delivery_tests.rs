//! When the crash file learns that its panic went out in-session: after the server took the
//! report, and never for one that didn't get there. Drives Flow B's own flush over a server.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use tauri::test::MockRuntime;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::tests::make_test_report;
use super::{CRASH_FILE_NAME, CRASH_PATH, SESSION_CRASH_FILE_WRITTEN, read_crash_report, write_crash_report};
use crate::error_reporter::auto_dispatcher::{
    ErrorReportAutoSent, TEST_LOCK, flush_for_test, record_error_for_test, reset_for_test, set_enabled,
};
use crate::ignore_poison::IgnorePoison;
use crate::test_support::isolate_secrets;

fn is_stamped(crash_file: &Path) -> bool {
    read_crash_report(crash_file)
        .expect("the crash file stays on disk")
        .reported_in_session
}

/// Answers like the api server, noting whether the crash file was stamped while the upload was
/// still in the air.
struct Server {
    answer: ResponseTemplate,
    crash_file: PathBuf,
    stamped_at_request: Arc<Mutex<Vec<bool>>>,
}

impl Respond for Server {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        self.stamped_at_request
            .lock_ignore_poison()
            .push(is_stamped(&self.crash_file));
        self.answer.clone()
    }
}

/// Runs one Flow B window against a server giving `answer`, and says whether the crash file was
/// stamped as each request arrived.
async fn send_a_window(app: &tauri::App<MockRuntime>, crash_file: &Path, answer: ResponseTemplate) -> Vec<bool> {
    let stamped_at_request = Arc::new(Mutex::new(Vec::new()));
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(Server {
            answer,
            crash_file: crash_file.to_path_buf(),
            stamped_at_request: Arc::clone(&stamped_at_request),
        })
        .mount(&server)
        .await;
    record_error_for_test("cmdr_lib::crash_reporter::panic", "a survived panic").expect("a window opens");
    flush_for_test(app.handle(), &format!("{}/error-report", server.uri())).await;
    stamped_at_request.lock_ignore_poison().clone()
}

/// ❗ A stamp swallows the crash report at the next launch, so an early one loses it.
#[test]
fn a_crash_file_is_stamped_only_once_the_report_landed() {
    let _dispatcher = TEST_LOCK.lock_ignore_poison();
    reset_for_test();
    set_enabled(true);
    let data = isolate_secrets();
    // This session panicked and wrote its crash file. Process-wide, so this is the one test doing it.
    let crash_file = data.join(CRASH_FILE_NAME);
    write_crash_report(&crash_file, &make_test_report()).expect("a crash file");
    CRASH_PATH.set(crash_file.clone()).expect("no other test sets the path");
    SESSION_CRASH_FILE_WRITTEN.store(true, Ordering::SeqCst);

    let app = tauri::test::mock_app();
    tauri_specta::Builder::<MockRuntime>::new()
        .events(tauri_specta::collect_events![ErrorReportAutoSent])
        .mount_events(app.handle());

    tauri::async_runtime::block_on(async {
        let refused = send_a_window(&app, &crash_file, ResponseTemplate::new(500)).await;
        assert_eq!(refused, [false]);
        assert!(!is_stamped(&crash_file), "a refused upload delivered nothing");

        // Lands on the server, but the answer names no report.
        let unreadable = send_a_window(&app, &crash_file, ResponseTemplate::new(200)).await;
        assert_eq!(unreadable, [false]);
        assert!(!is_stamped(&crash_file), "an unreadable answer confirms nothing");

        let answer = ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": "ERR-AB23X" }));
        let landed = send_a_window(&app, &crash_file, answer).await;
        assert_eq!(landed, [false], "the stamp came before the server answered");
        assert!(is_stamped(&crash_file), "the next launch would offer it a second time");
    });

    reset_for_test();
}
