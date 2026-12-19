//! The agent socket end to end: a real listener on a short temp data dir, a client speaking MCP's
//! stdio framing (one JSON-RPC message per line) the way `cmdr mcp` forwards it.

use serde_json::{Value, json};
use tauri::Manager;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use super::{is_socket_listening, start_socket, stop_socket};
use crate::ui_state::dialog_state::SoftDialogTracker;
use crate::ui_state::pane_state::PaneStateStore;

fn app() -> tauri::App<tauri::test::MockRuntime> {
    let app = tauri::test::mock_app();
    app.manage(PaneStateStore::new());
    app.manage(SoftDialogTracker::new());
    app
}

/// macOS's `$TMPDIR` is deep enough to overflow a socket address.
fn short_data_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("cm")
        .tempdir_in("/tmp")
        .expect("tempdir")
}

struct Client {
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    write: tokio::net::unix::OwnedWriteHalf,
}

impl Client {
    async fn connect(data_dir: &std::path::Path) -> Self {
        let stream = UnixStream::connect(cmdr_cli::address::socket_path(data_dir))
            .await
            .expect("the socket answers");
        let (read, write) = stream.into_split();
        Self {
            lines: BufReader::new(read).lines(),
            write,
        }
    }

    async fn send(&mut self, message: Value) {
        let line = format!("{message}\n");
        self.write.write_all(line.as_bytes()).await.expect("write");
    }

    async fn reply(&mut self) -> Value {
        let line = tokio::time::timeout(std::time::Duration::from_secs(10), self.lines.next_line())
            .await
            .expect("a reply in time")
            .expect("read")
            .expect("a line before EOF");
        serde_json::from_str(&line).expect("JSON")
    }

    async fn initialize(&mut self) -> Value {
        self.send(json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "socket-test", "version": "0"}},
        }))
        .await;
        let reply = self.reply().await;
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        reply
    }
}

#[tokio::test]
async fn an_agent_lists_the_tools_and_calls_one_over_the_socket() {
    let app = app();
    let data = short_data_dir();
    start_socket(app.handle().clone(), data.path()).await.expect("listens");
    assert!(is_socket_listening());

    let mut client = Client::connect(data.path()).await;
    let init = client.initialize().await;
    assert_eq!(init["result"]["serverInfo"]["name"], json!("cmdr"), "{init}");

    client
        .send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .await;
    let tools = client.reply().await;
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        names.contains(&"nav_to_path") && names.contains(&"inspect_file"),
        "{names:?}"
    );

    client
        .send(json!({"jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": {"uri": "cmdr://state"}}))
        .await;
    let state = client.reply().await;
    assert!(state.get("result").is_some(), "{state}");

    stop_socket();
}

/// Until grants exist, a socket caller gets the off-direct-mode rule even when this process is in
/// direct mode: content reads refuse.
#[tokio::test]
async fn a_socket_caller_never_gets_direct_mode() {
    crate::tools::policy::set_direct_mode_for_test(true);
    let app = app();
    let data = short_data_dir();
    start_socket(app.handle().clone(), data.path()).await.expect("listens");

    let mut client = Client::connect(data.path()).await;
    client.initialize().await;
    client
        .send(json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "inspect_file", "arguments": {"path": "/tmp"}},
        }))
        .await;
    let refused = client.reply().await;
    assert_eq!(refused["error"]["data"]["reason"], json!("directModeOff"), "{refused}");

    stop_socket();
    crate::tools::policy::set_direct_mode_for_test(false);
}

#[tokio::test]
async fn stopping_removes_the_socket_and_ends_every_connection() {
    let app = app();
    let data = short_data_dir();
    start_socket(app.handle().clone(), data.path()).await.expect("listens");
    let mut client = Client::connect(data.path()).await;
    client.initialize().await;

    stop_socket();
    assert!(!is_socket_listening());
    assert!(!cmdr_cli::address::socket_path(data.path()).exists());
    let ended = tokio::time::timeout(std::time::Duration::from_secs(10), client.lines.next_line())
        .await
        .expect("the connection ends in time");
    assert!(matches!(ended, Ok(None) | Err(_)), "{ended:?}");
}
