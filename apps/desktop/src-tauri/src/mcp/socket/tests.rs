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

struct Unchanged;

impl super::peer::PeerPin for Unchanged {
    fn still_the_same(&self) -> bool {
        true
    }
}

/// The identity pinned at accept reaches every call of its connection, and the client's declared name only labels:
/// two connections of one agent with different declared names are one id; a different agent is another.
#[tokio::test]
async fn the_identity_from_accept_reaches_every_call_of_a_connection() {
    use std::path::PathBuf;

    use super::peer::{AgentFacts, IdentityLevel, SignatureFact, SocketPeer};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let facts = |exe: &str| AgentFacts {
        level: IdentityLevel::CommandLine,
        exe: Some(PathBuf::from(exe)),
        signature: SignatureFact::Unsigned,
        code: None,
        sealed_name: None,
        parent: None,
    };
    let app = app();
    let mut ids = Vec::new();
    for (exe, declared) in [
        ("/tmp/test_user_1/agent_a", "Name One"),
        ("/tmp/test_user_1/agent_a", "Name Two"),
        ("/tmp/test_user_1/agent_b", "Name One"),
    ] {
        let peer = SocketPeer::from_facts(true, &facts(exe));
        ids.push(peer.agent.as_ref().expect("agent").id);
        let (client, server) = tokio::io::duplex(64 * 1024);
        let stop = tokio_util::sync::CancellationToken::new();
        let serving = tokio::spawn(super::serve_connection(
            app.handle().clone(),
            server,
            peer,
            std::sync::Arc::new(Unchanged),
            stop.clone(),
        ));
        let (read, mut write) = tokio::io::split(client);
        let mut lines = BufReader::new(read).lines();
        let mut send = async |message: Value| {
            write.write_all(format!("{message}\n").as_bytes()).await.expect("write");
        };
        send(json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": declared, "version": "0"}},
        }))
        .await;
        lines.next_line().await.expect("read").expect("the initialize reply");
        send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
        for id in 1..=3 {
            send(json!({
                "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": "inspect_file", "arguments": {"path": "/tmp"}},
            }))
            .await;
            lines.next_line().await.expect("read").expect("a reply per call");
        }
        send(json!({
            "jsonrpc": "2.0", "id": 4, "method": "resources/read", "params": {"uri": "cmdr://state"},
        }))
        .await;
        lines.next_line().await.expect("read").expect("a reply per read");
        stop.cancel();
        let _ = serving.await;
    }
    assert_eq!(ids[0], ids[1], "the declared name isn't part of the id");
    assert_ne!(ids[0], ids[2]);

    let seen = crate::mcp::handler::tests::seen();
    assert_eq!(
        seen.len(),
        12,
        "three calls and a `resources/read` on each of three connections"
    );
    for (index, (caller, agent)) in seen.iter().enumerate() {
        assert_eq!(
            *caller,
            crate::tools::Caller::Socket {
                standing: cmdr_grants::Standing::Ungranted
            }
        );
        let agent = agent.as_ref().expect("every call carries the agent from accept");
        assert_eq!(agent.id, ids[index / 4], "call {index}");
        let declared = ["Name One", "Name Two", "Name One"][index / 4];
        assert_eq!(
            agent.label.client_name.as_ref().map(cmdr_grants::ClientName::as_str),
            Some(declared)
        );
    }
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
    assert_eq!(refused["error"]["data"]["refusal"], json!("directModeOff"), "{refused}");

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

/// `agents.enabled` is the socket's one switch, with the HTTP door never started: on listens and
/// answers, off removes the socket, and neither touches the door.
#[tokio::test]
async fn the_socket_follows_the_agent_switch_with_the_http_door_off() {
    let app = app();
    let data = short_data_dir();
    // SAFETY: nextest gives this test its own process, and nothing else reads the environment
    // concurrently before the first await.
    unsafe { std::env::set_var("CMDR_DATA_DIR", data.path()) };
    assert!(!crate::mcp::http_running());

    crate::mcp::set_agent_socket(app.handle(), true)
        .await
        .expect("switching on listens");
    assert!(is_socket_listening());
    assert!(
        !crate::mcp::http_running(),
        "the switch is the socket's, not the door's"
    );
    let mut client = Client::connect(data.path()).await;
    client.initialize().await;

    crate::mcp::set_agent_socket(app.handle(), false)
        .await
        .expect("switching off is quiet");
    assert!(!is_socket_listening());
    assert!(!cmdr_cli::address::socket_path(data.path()).exists());

    // Idempotent both ways.
    crate::mcp::set_agent_socket(app.handle(), false)
        .await
        .expect("off while off");
    crate::mcp::set_agent_socket(app.handle(), true).await.expect("on");
    crate::mcp::set_agent_socket(app.handle(), true)
        .await
        .expect("on while on");
    assert!(is_socket_listening());
    stop_socket();
}

/// The HTTP door's rebinds (a port change, a re-apply) never touch the agent socket: they used to
/// retire the old server through the both-doors stop, which dropped `cmdr mcp` until a relaunch.
#[tokio::test]
async fn rebinding_the_http_door_leaves_the_agent_socket_listening() {
    let app = app();
    let data = short_data_dir();
    // SAFETY: nextest gives this test its own process; nothing else reads the environment here.
    unsafe { std::env::set_var("CMDR_DATA_DIR", data.path()) };
    crate::mcp::set_agent_socket(app.handle(), true).await.expect("on");

    let config = || crate::mcp::McpConfig { enabled: true, port: 0 };
    crate::mcp::rebind_interactive(app.handle().clone(), config())
        .await
        .expect("first bind");
    assert!(is_socket_listening());
    // An ephemeral rebind always replaces the running door: the retire step runs.
    crate::mcp::rebind_interactive(app.handle().clone(), config())
        .await
        .expect("rebind");
    assert!(is_socket_listening(), "a door rebind must not stop the socket");
    let mut client = Client::connect(data.path()).await;
    client.initialize().await;

    crate::mcp::stop_http_and_wait().await;
    assert!(is_socket_listening(), "disabling the door leaves the socket too");
    stop_socket();
}

/// `DisableAgentAccess` against the wiring, not just the pure rule: with it in force the one start
/// door refuses and nothing listens. Deleting the refusal from `set_agent_socket` fails this.
#[tokio::test]
async fn the_start_door_refuses_under_the_policy() {
    use crate::managed_policy::testing::{DISABLE_AGENT_ACCESS, forcing, override_for_test};
    let app = app();
    let data = short_data_dir();
    // SAFETY: nextest gives this test its own process; nothing else reads the environment here.
    unsafe { std::env::set_var("CMDR_DATA_DIR", data.path()) };
    let _policy = override_for_test(forcing(&[DISABLE_AGENT_ACCESS]));

    let refused = crate::mcp::set_agent_socket(app.handle(), true).await;
    assert!(refused.is_err());
    assert!(!is_socket_listening());
    assert!(!cmdr_cli::address::socket_path(data.path()).exists());
}

/// A policy that arrives while the socket listens stops it through `policy_effects`, and a change
/// that leaves access alone doesn't. Deleting the stop call from `policy_effects` fails this.
#[tokio::test]
async fn a_policy_change_stops_a_listening_socket_and_a_quiet_one_leaves_it() {
    use crate::managed_policy::ManagedPolicy;
    use crate::managed_policy::testing::{DISABLE_AGENT_ACCESS, DISABLE_AGENT_GRANTS, apply_change_for_test, forcing};
    let app = app();
    let data = short_data_dir();
    start_socket(app.handle().clone(), data.path()).await.expect("listens");

    apply_change_for_test(ManagedPolicy::default(), forcing(&[DISABLE_AGENT_GRANTS]));
    assert!(is_socket_listening(), "a grants key leaves the socket alone");

    apply_change_for_test(ManagedPolicy::default(), forcing(&[DISABLE_AGENT_ACCESS]));
    assert!(!is_socket_listening());
    assert!(!cmdr_cli::address::socket_path(data.path()).exists());
}
