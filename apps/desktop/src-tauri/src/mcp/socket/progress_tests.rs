//! A client that sent a progress token hears how far an operation is while its wait stands, over a real MCP
//! session and the app's own signal.

use std::sync::Arc;
use std::time::Duration;

use cmdr_operations::testing::QueuedOperationFixture;
use cmdr_ui_state::terminal_ops;
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::credit_tests::{app, session_as};
use crate::operations_host::app_engine;

#[tokio::test(flavor = "multi_thread")]
async fn a_client_with_a_progress_token_hears_each_step_of_its_wait() {
    let (app, _data) = app("mcp-progress");
    let parked = Arc::new(QueuedOperationFixture::park_on(app_engine(), "mcp-progress"));
    let id = parked.holder_id().to_string();
    let enough = Arc::new(Notify::new());

    // A copy that gets on until the client has heard two steps, and then settles.
    let copying = tokio::spawn({
        let (parked, enough) = (Arc::clone(&parked), Arc::clone(&enough));
        async move {
            for step in 1_u64.. {
                parked.gets_to(app_engine(), step * 1_024);
                terminal_ops::note(Some(parked.holder_id()));
                // allowed-test-sleep: the copy's own pace, and nothing waits for it to pass
                let paced = tokio::time::sleep(Duration::from_millis(20));
                tokio::select! {
                    () = enough.notified() => break,
                    () = paced => {}
                }
            }
            terminal_ops::record(parked.holder_id(), copied());
        }
    });

    let mut heard: Vec<Value> = Vec::new();
    let call = json!({
        "name": "operation_status",
        "arguments": { "operationId": id, "waitSeconds": 50 },
        "_meta": { "progressToken": "copy-1" },
    });
    let [_, reply] = session_as(&app, "/tmp/test_user_1/agent_a", "agent_a", call, |said| {
        heard.push(said);
        if heard.len() == 2 {
            enough.notify_one();
        }
    })
    .await;
    copying.await.expect("the copy settles");

    let answer: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().expect("text")).expect("JSON");
    assert_eq!(answer["state"], "settled", "one answer, at the end: {answer}");
    assert!(answer.get("waited").is_none(), "{answer}");
    assert!(heard.len() >= 2);
    let mut last = 0.0;
    for said in &heard {
        assert_eq!(said["method"], "notifications/progress");
        assert_eq!(said["params"]["progressToken"], "copy-1");
        assert_eq!(said["params"]["total"], 1_048_576.0);
        let progress = said["params"]["progress"].as_f64().expect("a number");
        assert!(progress > last, "MCP promises that it grows: {heard:?}");
        last = progress;
        assert!(said["params"]["message"].is_string());
    }
}

fn copied() -> cmdr_agent_tools::SettledOp {
    cmdr_agent_tools::SettledOp {
        operation_type: cmdr_operations::WriteOperationType::Copy,
        ending: cmdr_agent_tools::SettledEnding::Completed,
        files_done: Some(1),
        files_skipped: Some(0),
        bytes_done: Some(1_048_576),
        originals_kept: 0,
        error: None,
        skipped: cmdr_agent_tools::SkipList::Known(cmdr_operations::SkippedItems::default()),
        not_transferred: None,
    }
}
