//! `propose_sync`: the stamped `mcp-sync` payload, the wait for the dialog, the typed refusals, and
//! that nothing starts. A mock webview answers the event the way the dialog's listener does.

use std::sync::{Arc, Mutex};

use tauri::test::{MockRuntime, mock_app};
use tauri::{App, Emitter, Listener, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio_util::sync::CancellationToken;

use crate::sync::test_support::Disk;
use cmdr_main_db::types::TurnOrigin;

use cmdr_tools::testing::actions::ToolResult;
use cmdr_tools::testing::actions::sync::*;
use cmdr_tools::testing::policy::Caller;
use cmdr_tools::testing::policy::ToolCtx;
use cmdr_ui_state::dialog_state::SoftDialogTracker;
use serde_json::{Value, json};

/// A webview that opens the dialog when `mcp-sync` arrives, or refuses it, and keeps what it heard.
struct Webview {
    app: App<MockRuntime>,
    heard: Arc<Mutex<Vec<Value>>>,
}

impl Webview {
    fn new(opens_dialog: bool) -> Self {
        let app = mock_app();
        app.manage(SoftDialogTracker::new());
        WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
            .build()
            .expect("a mock window");
        app.state::<SoftDialogTracker>().register_known(Vec::new());
        let heard: Arc<Mutex<Vec<Value>>> = Arc::default();
        let (handle, log) = (app.handle().clone(), heard.clone());
        app.listen_any("mcp-sync", move |raw| {
            let payload: Value = serde_json::from_str(raw.payload()).unwrap_or(Value::Null);
            let mut reply = json!({ "ok": true, "requestId": payload["requestId"] });
            if opens_dialog {
                handle.state::<SoftDialogTracker>().open(SYNC_DIALOG.to_string());
            } else {
                reply = json!({ "ok": false, "error": "no dialog today", "requestId": payload["requestId"] });
            }
            log.lock().expect("no poison in a test").push(payload);
            handle.emit("mcp-response", reply).expect("the reply");
        });
        Self { app, heard }
    }

    fn heard(&self) -> Vec<Value> {
        self.heard.lock().expect("no poison in a test").clone()
    }

    async fn call(&self, params: Value, caller: Caller) -> ToolResult {
        let ctx = ToolCtx::for_test(caller, CancellationToken::new());
        execute_propose_sync(self.app.handle(), &ctx, &params).await
    }
}

fn place(disk: &Disk, path: &str) -> Value {
    json!({ "volumeId": disk.id, "path": path })
}

#[tokio::test]
async fn it_opens_the_dialog_with_a_stamped_payload_and_waits_for_a_person() {
    let (l, r) = (Disk::new("ps-l"), Disk::new("ps-r"));
    l.dir("/l").await;
    r.dir("/r").await;
    let webview = Webview::new(true);

    let answer = webview
        .call(
            json!({
                "left": place(&l, "/l"), "right": place(&r, "/r"), "mode": "updateRight",
                "compareBy": "sizeOnly", "subfolders": false,
                "filter": { "exclude": ["*.tmp"] }
            }),
            Caller::Agent {
                origin: TurnOrigin::Text,
            },
        )
        .await
        .expect("an answer");

    assert_eq!(answer["awaitingPerson"], true, "{answer}");
    assert_eq!(answer["dialog"], "synchronize-folders");
    let heard = webview.heard();
    assert_eq!(heard.len(), 1, "one event");
    let payload = &heard[0];
    assert_eq!(payload["left"], json!({ "volumeId": l.id, "path": "/l" }));
    assert_eq!(payload["right"], json!({ "volumeId": r.id, "path": "/r" }));
    assert_eq!(payload["mode"], "updateRight");
    assert_eq!(
        payload["options"],
        json!({ "by": "sizeOnly", "subfolders": false, "filter": { "include": [], "exclude": ["*.tmp"] } }),
        "only what was named, in CompareOptions' wire words"
    );
    assert_eq!(payload["initiator"], "agent");
    assert_eq!(
        payload["guard"], true,
        "an agent's dialog must arm before a keystroke counts"
    );
}

#[tokio::test]
async fn mode_defaults_to_compare_only_and_options_stay_empty_when_none_are_named() {
    let (l, r) = (Disk::new("pd-l"), Disk::new("pd-r"));
    l.dir("/l").await;
    r.dir("/r").await;
    let webview = Webview::new(true);

    webview
        .call(
            json!({ "left": place(&l, "/l"), "right": place(&r, "/r") }),
            Caller::Agent {
                origin: TurnOrigin::Text,
            },
        )
        .await
        .expect("an answer");

    let payload = webview.heard().remove(0);
    assert_eq!(payload["mode"], "compareOnly");
    assert_eq!(payload["options"], json!({}));
}

// Deletes past the limit are the person's to accept, on the dialog's own review step.
#[tokio::test]
async fn a_caller_s_word_for_the_deletes_goes_nowhere() {
    let (l, r) = (Disk::new("pw-l"), Disk::new("pw-r"));
    l.dir("/l").await;
    r.dir("/r").await;
    let webview = Webview::new(true);

    webview
        .call(
            json!({
                "left": place(&l, "/l"), "right": place(&r, "/r"), "mode": "mirrorRight",
                "acceptedRemovalsPlan": 1, "acceptRemovals": true
            }),
            Caller::Agent {
                origin: TurnOrigin::Text,
            },
        )
        .await
        .expect("an answer");

    let payload = webview.heard().remove(0);
    let mut keys: Vec<&str> = payload
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "guard",
            "initiator",
            "left",
            "mode",
            "options",
            "proposal",
            "requestId",
            "right"
        ]
    );
    assert_eq!(payload["options"], json!({}));
}

#[tokio::test]
async fn a_place_that_doesnt_resolve_is_refused_before_anything_is_emitted() {
    let l = Disk::new("pm-l");
    l.dir("/l").await;
    let webview = Webview::new(true);

    let answer = webview
        .call(
            json!({ "left": place(&l, "/l"), "right": { "volumeId": "no-such-volume", "path": "/r" } }),
            Caller::Agent {
                origin: TurnOrigin::Text,
            },
        )
        .await
        .expect("a miss is an answer");

    assert_eq!(answer["miss"], "unknownVolume", "{answer}");
    assert_eq!(answer["side"], "right");
    assert!(webview.heard().is_empty(), "no dialog for ground nothing can read");
}

#[tokio::test]
async fn a_dialog_the_webview_refuses_is_an_error_not_a_waiting_person() {
    let (l, r) = (Disk::new("pr-l"), Disk::new("pr-r"));
    l.dir("/l").await;
    r.dir("/r").await;
    let webview = Webview::new(false);

    let err = webview
        .call(
            json!({ "left": place(&l, "/l"), "right": place(&r, "/r") }),
            Caller::Agent {
                origin: TurnOrigin::Text,
            },
        )
        .await
        .expect_err("the webview said no");

    assert!(err.message.contains("no dialog today"), "{}", err.message);
}

#[tokio::test]
async fn an_unknown_mode_is_invalid_params() {
    let webview = Webview::new(true);
    let err = webview
        .call(
            json!({ "left": {}, "right": {}, "mode": "wipe" }),
            Caller::Agent {
                origin: TurnOrigin::Text,
            },
        )
        .await
        .expect_err("not a mode");
    assert!(err.message.contains("mode must be"), "{}", err.message);
    assert!(webview.heard().is_empty());
}
