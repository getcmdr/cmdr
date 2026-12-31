//! What an agent does over the socket is in the history under the identity the kernel gave its
//! connection: a create over a real MCP session, read back through `operations_get`.

use std::path::PathBuf;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_util::sync::CancellationToken;

use super::peer::{AgentFacts, IdentityLevel, PeerPin, SignatureFact, SocketPeer};
use crate::operation_log_host::operation_log;
use crate::test_support::TestDir;
use cmdr_operation_log::store::operation_log_db_path;
use cmdr_tools::{ToolCtx, execute_tool};

pub(super) struct Unchanged;

impl PeerPin for Unchanged {
    fn still_the_same(&self) -> bool {
        true
    }
}

/// The app with its journal open in a scratch data dir and the disk registered.
pub(super) fn app(label: &str) -> (tauri::App<tauri::test::MockRuntime>, TestDir) {
    let dir = TestDir::new(label);
    // SAFETY: `set_var` is unsound only under concurrent env access. nextest runs each test in its
    // own process, and this runs first in the cell, before anything reads the environment.
    unsafe {
        std::env::set_var("CMDR_DATA_DIR", dir.as_ref());
    }
    operation_log()
        .open(&operation_log_db_path(&dir), &|_| None)
        .expect("this process's first open");
    let scratch = cmdr_fs::testing::scratch_root();
    crate::volume_registry::get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id("root"),
        std::sync::Arc::new(cmdr_local::LocalVolume::local_folder(
            "Test root",
            scratch.ancestors().last().expect("an absolute path has a root"),
            crate::volume_host::host(),
        )),
    );
    (tauri::test::mock_app(), dir)
}

/// One `create_folder` call over a connection of the program at `exe`, calling itself `declared`.
/// Answers the tool's result.
async fn create_as(app: &tauri::App<tauri::test::MockRuntime>, exe: &str, declared: &str, params: Value) -> Value {
    let [_, reply] = call_as(app, exe, declared, "create_folder", params).await;
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("the create didn't go through: {reply}"));
    serde_json::from_str(text).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

/// The replies to `initialize` and to one call of `tool`, over a connection of the program at `exe`.
pub(super) async fn call_as(
    app: &tauri::App<tauri::test::MockRuntime>,
    exe: &str,
    declared: &str,
    tool: &str,
    params: Value,
) -> [Value; 2] {
    let mut heard = Vec::new();
    let call = json!({ "name": tool, "arguments": params });
    let replies = session_as(app, exe, declared, call, |notification| heard.push(notification)).await;
    assert_eq!(heard, Vec::<Value>::new(), "nobody asked for progress");
    replies
}

/// [`call_as`], with the whole `tools/call` params, and what comes before a reply handed to `heard`.
pub(super) async fn session_as(
    app: &tauri::App<tauri::test::MockRuntime>,
    exe: &str,
    declared: &str,
    call: Value,
    mut heard: impl FnMut(Value),
) -> [Value; 2] {
    let peer = SocketPeer::from_facts(
        true,
        &AgentFacts {
            level: IdentityLevel::CommandLine,
            exe: Some(PathBuf::from(exe)),
            signature: SignatureFact::Unsigned,
            code: None,
            sealed_name: None,
            parent: None,
        },
    );
    let (client, server) = tokio::io::duplex(64 * 1024);
    let stop = CancellationToken::new();
    let serving = tokio::spawn(super::serve_connection(
        app.handle().clone(),
        server,
        peer,
        std::sync::Arc::new(Unchanged),
        stop.clone(),
    ));
    let (read, mut write) = tokio::io::split(client);
    let mut lines = BufReader::new(read).lines();
    let messages = [
        json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": declared, "version": "0"}},
        }),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": call,
        }),
    ];
    let mut replies = Vec::new();
    for message in messages {
        write.write_all(format!("{message}\n").as_bytes()).await.expect("write");
        if message.get("id").is_some() {
            replies.push(loop {
                let line = lines.next_line().await.expect("read").expect("a reply");
                let said: Value = serde_json::from_str(&line).expect("JSON");
                if said.get("id").is_some() {
                    break said;
                }
                heard(said);
            });
        }
    }
    stop.cancel();
    let _ = serving.await;
    replies.try_into().expect("a reply each")
}

/// The operation as a client on the debug HTTP door reads it.
async fn read_back(app: &tauri::App<tauri::test::MockRuntime>, id: &Value) -> Value {
    operation_log().writer().expect("open").flush_blocking().expect("flush");
    let door = ToolCtx::external(CancellationToken::new());
    let answer = execute_tool(app.handle(), &door, "operations_get", &json!({ "operationId": id })).await;
    answer.expect("the operation is in the history")["operation"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_socket_agents_create_is_in_the_history_as_that_agents() {
    let (app, _data) = app("credit-over-socket");
    // Beside the data dir, never in it: Cmdr keeps agents out of its own data.
    let work = TestDir::new("credit-over-socket-work");
    let parent = work.canonicalize().expect("a real path");
    let made = |name: &str| json!({ "parent": parent.to_string_lossy(), "name": name });

    // The first calls itself what the second one IS, and the other way round.
    let a = create_as(&app, "/tmp/test_user_1/agent_a", "agent_b", made("one")).await;
    let b = create_as(&app, "/tmp/test_user_1/agent_b", "agent_a", made("two")).await;
    assert!(parent.join("one").is_dir() && parent.join("two").is_dir());

    let (a, b) = (
        read_back(&app, &a["operationId"]).await,
        read_back(&app, &b["operationId"]).await,
    );
    assert_eq!(a["initiator"], "aiClient");
    assert_eq!(a["agent"]["name"], "agent_a", "{a}");
    assert_eq!(a["agent"]["verified"], false);
    assert_eq!(a["agent"]["clientName"], "agent_b");
    assert_eq!(b["agent"]["name"], "agent_b", "{b}");
    assert_eq!(b["agent"]["clientName"], "agent_a");
    assert_ne!(a["agent"]["id"], b["agent"]["id"]);
}
