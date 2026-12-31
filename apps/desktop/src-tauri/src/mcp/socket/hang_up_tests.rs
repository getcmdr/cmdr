//! A `cmdr <verb>` that's killed while Cmdr works on its call or asks a person about it: the call stops with
//! the connection, where any other client's goes on for `rmcp`'s five seconds.

use std::sync::Arc;
use std::time::Duration;

use cmdr_cli::answer_code::LEAVES_WITH_ITS_INPUT;
use cmdr_operations::testing::QueuedOperationFixture;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

use super::credit_tests::{Unchanged, app};
use super::peer::SocketPeer;
use crate::mcp::handler::tests::tool_calls_running;
use crate::operations_host::app_engine;

/// How long `rmcp` lets a call go on after its connection ended.
const DRAIN: Duration = Duration::from_secs(5);

/// How long the session of a client with these `capabilities` outlives its end while a call is out, on a clock
/// that only moves when nothing else does.
async fn outlives_its_client(capabilities: Value, held: &QueuedOperationFixture) -> Duration {
    let app = tauri::test::mock_app();
    let (client, server) = tokio::io::duplex(64 * 1024);
    let serving = tokio::spawn(super::serve_connection(
        app.handle().clone(),
        server,
        SocketPeer::unknown(),
        Arc::new(Unchanged),
        CancellationToken::new(),
    ));
    let (read, mut write) = tokio::io::split(client);
    let mut lines = BufReader::new(read).lines();
    let hello = json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18", "capabilities": capabilities,
            "clientInfo": { "name": "cmdr", "version": "0" },
        },
    });
    write.write_all(format!("{hello}\n").as_bytes()).await.expect("write");
    lines.next_line().await.expect("read").expect("a hello");
    let call = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "operation_status", "arguments": {
            "operationId": held.holder_id().to_string(), "waitSeconds": 50,
        }},
    });
    let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    write
        .write_all(format!("{ready}\n{call}\n").as_bytes())
        .await
        .expect("write");
    // Turns, ❌ never a wait: with nothing to do the clock would jump.
    while tool_calls_running() == 0 {
        tokio::task::yield_now().await;
    }

    let gone = tokio::time::Instant::now();
    drop((lines, write));
    serving.await.expect("the session ends");
    assert_eq!(tool_calls_running(), 0);
    gone.elapsed()
}

#[tokio::test(start_paused = true)]
async fn a_verb_that_was_killed_takes_its_call_down_with_it() {
    let (_app, _data) = app("mcp-hang-up");
    let held = QueuedOperationFixture::park_on(app_engine(), "mcp-hang-up");
    let verb = json!({ "experimental": { LEAVES_WITH_ITS_INPUT: {} } });
    assert!(outlives_its_client(verb, &held).await < DRAIN);
    // `cmdr mcp` closes its half when its client does, and still wants what's in flight.
    assert!(outlives_its_client(json!({}), &held).await >= DRAIN);
}
