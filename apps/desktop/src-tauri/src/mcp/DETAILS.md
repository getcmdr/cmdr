# MCP server details

Pull-tier docs for `src-tauri/src/mcp/`: architecture, flows, and decision rationale. Must-know invariants and gotchas
live in `CLAUDE.md`.

## Purpose

Carries `cmdr_tools` to outside AI clients over the Model Context Protocol. What a client may do is `admit`'s call, not the transport's: `crates/cmdr-tools/DETAILS.md` § The rule.

Two doors, one `CmdrMcpHandler`: the agent socket (§ The agent socket), in every build, and the HTTP server below, only
where `server::HTTP_DOOR` holds (debug and `playwright-e2e` builds). The handler's `Door` decides one thing, the caller
`admit` sees, so the tool table, `show_strings`, the typed errors, and the log rules are the same on both.

## Architecture

### The agent socket

What the bundled `cmdr mcp` (`crates/cmdr-cli/DETAILS.md`) forwards to, and the only door in a release build.

- **Where**: `<data_dir>/agent-socket/cmdr.sock` (Unix) or `\\.\pipe\cmdr-agent-<hash of the data dir>` (Windows),
  both from `cmdr_cli::address`, which the binary uses too. One per data dir, the instance lock's unit.
- **Who may connect** (`unix.rs`, `windows.rs`): the folder is created `0700`, tightened if it's looser, and refused if
  it isn't a folder this user owns; the socket is `0600`. A socket file already there is stale (the instance lock rules
  out another Cmdr) and replaced; anything else at the path is left alone and the socket doesn't start (`Occupied`). A
  data dir deep enough to overflow `sun_path` gets no socket (`AddressTooLong`), said in the log and by `cmdr`. The
  pipe: an owner-only DACL, remote clients refused, `first_pipe_instance` so a squatted name fails the start.
- **Who did connect** (`socket/peer.rs`, one `platform/` arm per OS): worked out once at accept into a `SocketPeer`
  (is the peer our own `cmdr`; the `IdentityLevel`; the agent's `AgentCall`: key, id, label). Each arm gathers
  `AgentFacts` from the kernel (peer credentials, the audit token, the signature of the agent's binary, the agent's
  parent for "started by"), and ONE pure rule, `agent_from_facts`, makes the `AgentKey` and `AgentLabel`
  (`docs/specs/agent-grants-plan.md` § 2). The level comes from `platform/signing.rs`'s `level_from`, which only the
  macOS and Windows arms reach. A trusted signature (macOS: anchored to Apple, with an identifier) is a
  `CodeIdentity` key; anything else (ad hoc, unsigned, Windows, Linux) is an `Executable` key by its path. A name is
  as strong as its source: a signature-sealed bundle name (or identifier) is the agent's name; an `Info.plist` beside
  an ad hoc or unsigned binary never is, so that agent is its file name, with its folder and "signed only on this
  Mac". The self-declared client name (`initialize`'s `clientInfo.name`) goes in the label per call and never in the
  key or the id. A peer the kernel can't name has no agent (no key, no request, no grant) and reads as `Unknown`; one
  that exits before the lookup does too (the audit token resolves to nothing), as does a recycled parent pid (unique
  ids on macOS, start times on Linux and Windows). Logged at INFO with the agent id, level, and view case in the clear
  and the path through `LogPrivate`.
- **Same user only** (`unix.rs`): the accept loop closes a peer whose effective uid isn't ours (`same_user`), before
  anything else is read about it. The Windows pipe keeps its DACL.
- **The dev sibling rule** (`peer::is_dev_sibling`, fed `E2E_HONORED`): in a debug or `playwright-e2e` build the peer
  counts as our `cmdr` when it's `cmdr-cli` in the running app's own folder, so a dev agent is `cmdr-cli`'s parent, as
  in release. The release arm is always `false` (a debug test covers it). Linux and Windows still match `cmdr` by file
  name in every build, since neither can prove it.
- **Which sentence a surface says** (`apps/desktop/src-tauri/src/grants/view.rs`'s `agent_view`): one `AgentView` case per row of the plan's § 2
  table; the grant dialog and Settings render it. Unsigned or ad hoc agents may hold a grant with the weak defaults
  (the plan's Open question 4, recommended answer, not yet confirmed by David); if he decides no, only the defaults and
  the request flow change.
- **The pin** (`pinned.rs`): after every read that brought bytes, `PeerPin::still_the_same`; when it says no, those
  bytes are taken back, the read fails, and the session ends. macOS compares the audit token pinned at accept (an
  `exec` bumps its pid version); Linux checks the pidfd and `/proc/<pid>/exe`; Windows that the process held open
  since accept still runs.
- **Serving** (`mod.rs`): `rmcp` over the split stream (`ServiceExt::serve` with an `AsyncRead`/`AsyncWrite` pair),
  one session per connection, under a `CancellationToken` that `stop_socket` cancels, so stopping ends every session,
  not only the accept loop. `stop_socket` removes the socket file; a crash leaves it, and the next start replaces it.
- **For `cmdr <verb>`** (`handler.rs`): `initialize` names the experimental capability `cmdr_cli::answer_code::CAPABILITY`,
  and the result of a tool that has a verb carries its exit code in `_meta` (`ToolId::exit_code_after`), with the jobs it
  left going, which `cmdr` waits for. Both doors send
  both, and other clients ignore them. ❌ Never drop either: `cmdr` then refuses every verb. The capability also says how
  the person's window writes sizes (`answer_code::SIZE_UNITS`, from `appearance.fileSizeFormat`).
- **A verb's call ends with its connection.** `rmcp` lets a call go on for five seconds after the client's side ended,
  for one that only closed its half (`cmdr mcp` does, and still wants what's in flight). A verb never does that, and
  says so in its own `initialize` (`answer_code::LEAVES_WITH_ITS_INPUT`): once `PinnedReader` sees the end, its calls
  are cancelled at once, so a question whose command was killed comes down before anyone can say yes to it. The kernel
  closes the socket however the process ended, so this covers what no signal handler can (`kill -9`, a crash).
- **Progress** (`progress.rs`): a client that sends a progress token with an `operation_status` that waits gets
  `notifications/progress` for each step, and the one answer at the end. It asks the tool with `untilProgress` over and
  over, so the steps are the tool's own. MCP wants a number that only grows, so a step that didn't isn't sent.
- **Lifecycle**: `agents.enabled` is the socket's one switch, in every build. `set_agent_socket` starts and stops it (a start is refused under the organization's `DisableAgentAccess`, `managed_policy/DETAILS.md` § Key catalog)
  (idempotent), launch goes through `start_mcp_server_background(app, agents, config)`, and the settings window's
  switch through `set_agents_enabled`. `start_mcp_server` and `rebind_interactive` are the HTTP door's alone
  (`developer.mcpEnabled`), so the two switches never touch each other. `stop_mcp_server` (shutdown, data wipe) stops both;
  `stop_http_and_wait` is the door's disable and `rebind_interactive`'s retire step stops the door alone
  (`rebinding_the_http_door_leaves_the_agent_socket_listening`). A socket that won't start is the caller's error.
- **The environment's say** (`CMDR_MCP_ENABLED`): `settings::agent_access::resolve_enabled`, a pure rule over `E2E_HONORED`
  (`test_mode/build_kind.rs`, the one constant `HTTP_DOOR` shares). Honored only in debug and `playwright-e2e` builds, where it
  decides both doors. A release build reads past it, since an env var can be set for every process at once
  (`launchctl setenv`); `a_release_build_ignores_cmdr_mcp_enabled` pins the release arm from a debug test.

**Decision: a socket caller is never in direct mode** (`Caller::Socket`, built only by `ToolCtx::for_socket`), in every
build. It's the door users' agents use, so it gets the rule users get; `admit` answers its cells exactly as
`External { direct: false }`'s until the grant milestones give `Standing` a say. `for_socket` takes the one `Lookup` the
call made (standing and agent together), so a call can't pair a standing with another agent.

**Decision: release builds have no HTTP door** (David, 2026-12-15). No port, no token on disk, no DNS-rebinding
surface. It's a compile-time constant checked at the only TCP bind (`bind_listener`) and at both start paths, so the
code stays compiled (and tested) while a release binary can't listen on TCP. `rebind_interactive` answers `Stopped`
there, and the settings hide the door's switch and port by the `mcpHttpDoor` capability.

Verified end to end on macOS 27.2 (debug build, `CMDR_DATA_DIR` in `/tmp`, 2026-12-19): `cmdr-cli mcp` initialized, listed
74 tools, called `list_volumes`, and got `directModeOff` for `inspect_file`; the log named the peer `level=unknown`
(an ad hoc dev `cmdr`).

### Server (`server.rs`)

`server.rs` owns the bind/rebind lifecycle and the route table. The protocol is `rmcp`'s, `StreamableHttpService` mounted
at `/mcp` with `auth::guard` in front of it (`route_layer`, so `/mcp/health` stays outside) and CORS around both. The split
is one-directional: `server` depends on `auth`, never the reverse.

- Runs in a background tokio task spawned at app startup
- Binds `127.0.0.1` only (localhost). Port defaults to ephemeral: when `developer.mcpPort` (the user setting) is 0 (the default), the server binds `127.0.0.1:0` and asks the kernel for an unused port. A non-zero setting pins that port. `resolve_bind_strategy` turns the resolved port into `BindStrategy::Ephemeral` or `BindStrategy::Pinned(port)`; `bind_listener` then binds it under one of two `BindMode`s: **`ProbeOnCollision`** (startup auto-start — probe upward up to 100 ports so *a* server comes up when nobody's watching) or **`Exact`** (interactive settings changes — fail with `BindError::PortInUse` so the user is told their chosen port is busy instead of silently landing elsewhere). Both helpers are unit-tested in `server.rs`. The legacy fixed defaults (`19224` prod / `19225` dev) still live in `config.rs::DEFAULT_PORT` as the fallback for `CMDR_MCP_PORT` parse failures and are mirrored in the FE registry for users who want to pin a port.
- Writes the actual bound port to `<data_dir>/mcp.port` atomically (tempfile + fsync + rename, owner-only through `cmdr_fs::private_file`: 0o600 on unix, a user-only DACL on Windows) after `bind`, plus a fresh per-instance bearer token to `<data_dir>/mcp.token` (same atomic, owner-only write). External readers (the `scripts/mcp-call.sh` CLI, E2E fixtures, agent helpers) discover the port and token from those files and send `Authorization: Bearer <token>` on every request; the FE still uses the `get_mcp_port` / `get_mcp_token` IPC to read the same in-process state. On clean shutdown both files are removed and the in-process token is cleared; on crash they stay and readers discover staleness via `ECONNREFUSED`. See `port_file.rs` for the `write_port_file` / `write_secret_file` / read / remove API and typed `PortDiscoveryError`.
- **Auth**: every `/mcp` request, whatever its HTTP method, runs `validate_origin` (browser-CSRF / DNS-rebinding layer) and requires the bearer token before `rmcp` sees it. `validate_token` reads `Authorization: Bearer <token>`, compares against the in-process token in constant time, and returns a typed `TokenRejection` (`Missing` for an absent or empty bearer, `Wrong`, or `NotConfigured` when no token is set, failing closed). The response a client sees is the same for each, so it's no oracle; the reason goes to the security event log, coalesced per episode (`security_log::note_mcp_rejection`), as does a refused `Origin`. Only a refused `Origin` also
tells the person, in a toast (`../security_notices/CLAUDE.md`): a wrong or missing token is a client being set up or
holding the previous run's token, so it stays record-only. An ordinary JSON-RPC request gets an actionable in-band error via `authentication_required_response` (HTTP 200, **not** 401 — see Authentication for why); anything with no id to echo (a notification, an unreadable body, any method but POST) gets an empty HTTP 403. Only `GET /mcp/health` and a data-free loopback CORS preflight stay open.
- Streamable HTTP, stateless: no `Mcp-Session-Id`, so a client restart never breaks anything, and `initialize` answers in the client's own revision (every one `rmcp` knows, through 2026-07-28). Replies are plain JSON (`with_json_response`), so there's no stream to keep alive.
- Endpoints: `POST /mcp` (JSON-RPC), `GET /mcp/health`. An authenticated GET, PUT, or DELETE on `/mcp` gets `rmcp`'s 405.

### Handler (`handler.rs`)

`CmdrMcpHandler<R>` is what `rmcp` calls, one per request: `list_tools`, `get_tool` (which `rmcp` reads for `Mcp-Param-*` validation), `call_tool` through `execute_tool`, `list_resources`, `read_resource` through `read_resource_as` (which asks `admit` with the same `ToolCtx` a call gets), and `get_info` with the instructions text and an explicit `serverInfo.name`, since `rmcp`'s default names itself. The instructions say that a person-confirmed tool holds its reply for up to five minutes: with plain-JSON replies, `initialize` is the only moment a client can learn a long wait is a question, not a hang (`crates/cmdr-tools/DETAILS.md` § Direct mode).

- A `ToolError` stays a JSON-RPC error with its typed `data`, ❌ never an `isError` result: a caller branches on `data`.
- A failed call logs its code and `data`'s typed token at WARN (a person's `declined` at DEBUG, since it's no failure), ❌ never the message (`log_failed_call`): refusals echo arguments, `cmdr.log` ships in error reports, and its redactor only knows paths. A tool name outside the table isn't logged either, since it's any string a client sends. The frontend's listeners do log `path` and `selector`: paths are normal in logs and redacted in reports.
- `show_strings` runs over every result and error, and over a result BEFORE it renders to text: rendering writes a twin's NUL pick as the six characters `\u0000`, which nothing could strip afterward.
- `call_tool` races `execute_tool` against `context.ct`. `rmcp` runs handlers in `tokio::spawn`, so an abandoned `await` or `search` would otherwise run on after the client left. For the same reason the serve task's `abort()` doesn't reach a running handler; that only matters at exit.

### Auth (`auth.rs`)

Owns the per-instance bearer-token lifecycle and `guard`, the middleware every `/mcp` request passes before `rmcp`. The token statics
(`MCP_TOKEN` + `mcp_token_slot`) and accessors `current_mcp_token` (re-exported from `mod.rs` for the `get_mcp_token`
IPC) / `set_mcp_token` (server-lifecycle only) live here, alongside `generate_token` and the constant-time compare.
`guard` runs `validate_origin` (+ `is_localhost_origin`), then `validate_token`, answering a bad token through
`token_rejection` and `authentication_required_response`. A request that passes keeps its body unread; `guard` fills in a
missing or partial `Accept` for it, since `rmcp` answers 406 without both types and `mcp-client.ts` sends none. The full model — what is open and why ordinary request
rejection is HTTP 200 rather than 401 — is in the Authentication section below.

### Configuration (`config.rs`)

Constants and configuration for the MCP server (port, bind address, transport settings). The default port for users who pin (setting `developer.mcpPort` to non-zero) is build-mode-dependent: 19224 in prod, 19225 in dev. Different defaults so a dev session and an installed prod build don't collide when both pin. With the default of `developer.mcpPort = 0`, the server binds ephemeral and these constants only matter as the pinned-mode fallback. Mirrored in the FE registry; both are in 10000–29999 per AGENTS.md. See `docs/tooling/instance-isolation.md` for the cross-resource view.

### Redacting request headers (`safe_headers.rs`)

`SafeHeaders`: a newtype over `HeaderMap` whose `Debug` replaces the `authorization` value with `<redacted>`, plus the
axum extractor `guard` uses so a raw `HeaderMap` never enters it. Validators still reach the real
values through `Deref`. Why this is a type and not a rule: § Authentication.

### Tests (`tests/`)

Directory module split by test category. Tool, resource, and store tests live with their code (`crates/cmdr-tools/src/tests/`,
`crates/cmdr-ui-state/src/pane_state_tests.rs`).

- `protocol_tests.rs`: tool name validation, schema checks, tool count
- `security_tests.rs`: shell injection, forbidden tool patterns, input injection
- `spec_compliance_tests.rs`: Origin validation and the JSON-RPC codes
- `transport_characterization.rs`: everything an outside client can see that's ours to keep, black-box over a real listener
  and registered from `server.rs` with `#[path]` because `build_router` is private: binding, the discovery files, Origin,
  the token, logs, typed errors, and dispatch. It must survive any upgrade unedited. A cell can't see the refused-Origin toast (it needs a real `AppHandle`), so it pins
  the security event that raises it
- `transport_sdk_answers.rs`, its child: what `rmcp` answers on its own (statelessness, the plain-text statuses, the
  2026-07-28 revision, a client leaving mid-call). An upgrade may move these, so read the diff

## Clients and the SDK's visible answers

What `rmcp` answers on its own, each with a cell in `transport_sdk_answers.rs`:

- Malformed JSON, a wrong `jsonrpc`, `id: null` or a float, and an envelope with no `method` get a 400 carrying a JSON-RPC error (-32700 for a body that isn't JSON, -32600 otherwise), with a valid token (verified on rmcp 3.12.0, `tests/transport_sdk_answers.rs`, 2026-12-01). A bad token is answered first: in-band when an `id` can be read, else 403.
- `tools/call` with no `name` or non-object `arguments` gets `-32602` "invalid parameters for tools/call", with the parse failure in `data.detail`: the SDK validates its params before our handler sees it, and on the 2026 path it stays in-band at HTTP 200 (verified on rmcp 3.13.0, `transport_sdk_answers.rs`, 2026-12-16).
- `resources/read` with no `uri` and `initialize` with no `capabilities` or `clientInfo` get `-32601` with the method as the message, since the SDK can't parse them as what they name. On the 2026 path `-32601` is HTTP 404.
- A `Host` outside the loopback names gets 403, and an unknown `MCP-Protocol-Version` gets 400.
- A successful tool reply also carries `isError: false`.

Verified with Claude Code 2.1.316 (`claude -p --mcp-config` with an `Authorization` header, 2026-11-01): it connects, lists all tools, calls one, and reads a resource, on the 2026-07-28 path. It's fine with JSON replies to a POST that accepted both types. Spec-wise, a client without a session never sends DELETE, and a 405 on GET is the spec's own way to say there's no stream.

## Key decisions

### Why localhost only?

Binding to `0.0.0.0` would expose the server to the network, so we bind `127.0.0.1` only. But localhost binding alone is **not** a security boundary against the real threat: a local non-Cmdr process. macOS doesn't isolate loopback between local processes, and a non-browser process can set any HTTP header (or none), so `validate_origin` (a browser-CSRF / DNS-rebinding defense) is no barrier to it. That's why the bearer token exists — see Authentication.

## Authentication

### What's authenticated

The bearer token is required for **every request that reaches `/mcp`**: initialize, discovery, resources, tool calls,
notifications, and GET/SSE. Authentication runs after Origin validation but before `rmcp` sees the request. A future method or tool is therefore protected by construction; it cannot be accidentally left
open by missing per-method metadata.

Two data-free exceptions remain:

- `GET /mcp/health` returns only `{ "status": "ok" }`, for liveness checks.
- CORS may answer an OPTIONS preflight from an exact HTTP(S) loopback Origin. The actual GET or POST still requires the
  token.

Origin validation allows a missing Origin for native clients and exact `http://` / `https://` loopback origins
(`localhost`, `127.0.0.1`, or `::1`, with an optional port). It rejects `null`, `tauri://`, external hosts, and
deceptive names such as `localhost.evil.example`. A valid token never bypasses that check.

### Why the entire surface

The MCP surface exposes confidential data before any destructive action: paths and live app state, settings and logs,
and image-derived text including OCR through `image_facts` and `search_photos`. It also exposes disruptive controls
such as navigation and quit. Loopback limits network reachability but does not identify the caller, so discovery,
reads, and prompting actions need the same client proof as silent mutations.

The token is defense in depth against untrusted local callers that cannot read Cmdr's owner-only data directory. It is
not a sandbox against unrestricted code already running as the same macOS user: such code can read the token file and
often access the underlying files directly.

### How a client obtains and sends the token

The token is a fresh CSPRNG value (`Uuid::new_v4`, 122 random bits), generated on every server start and written to `<data_dir>/mcp.token` owner-only (0o600 on unix, a protected DACL granting only the user on Windows: `docs/security.md` § "Files only the user can open"). The port file (`mcp.port`) is owner-only too. A client gets the token by either:

- reading `<data_dir>/mcp.token` (the same filesystem access an attacker would need to do damage directly), or
- reading the `CMDR_MCP_TOKEN` env var (see override below).

It then sends `Authorization: Bearer <token>` on every `/mcp` request. `scripts/mcp-call.sh` already does this (reads `<data_dir>/mcp.token`, or `CMDR_MCP_TOKEN`); the E2E harness fetches it via the `get_mcp_token` Tauri IPC. The app's own frontend does NOT talk to this HTTP server (it uses the separate Tauri MCP bridge), so it needs no token.

An ordinary JSON-RPC request rejection is an **in-band error at HTTP 200, not a 401**. The MCP Streamable-HTTP spec reserves HTTP 401 for an OAuth challenge, so a 401 makes clients (Claude Code, etc.) launch an OAuth discovery flow and surface a confusing "Invalid OAuth error response" instead of our message. A 200 + JSON-RPC `error` preserves the request id and renders client-side as `MCP error <code>: <message>` (the same path `nav_to_path`'s "path does not exist" takes). Our local bearer token isn't OAuth, so it must not look like one. Notifications have no id to correlate, an unreadable body has none to read, and any other HTTP method has no JSON-RPC envelope, so those reject with HTTP 403 and an empty body. A malformed body with a bad token gets that 403 too, not `rmcp`'s 400: nothing reaches the SDK past a bad token.

**The token must not reach a LOG either, and that is enforced by a type rather than a rule.** `guard` takes `SafeHeaders` (`safe_headers.rs`), a newtype over `HeaderMap` whose `Debug` renders the `authorization` value as `<redacted>` and everything else verbatim; the raw map stays out of its signature, so a `{:?}` on the headers is safe by construction. It replaced a rule-shaped fix that patched one route and left another leaking, which is the shape to avoid here, because a header dump is the natural thing to reach for while debugging a transport. Pinned by `the_guard_takes_redacting_headers`, which fails to COMPILE if `guard` goes back to a bare `HeaderMap`.

**`rmcp` must not reach a log at all.** `tracing`'s `log` feature is on in our tree and there's no subscriber, so its events fall through to `log`, and it does `tracing::debug!(%id, ?request, "received request")`. The file chain keeps Debug always, so `unlock` passwords would land in `cmdr.log` and in error reports (seen in the deliberate break: `rmcp::service` printing the password, 2026-11-01, `rmcp` 3.8.0). `logging::dispatch::NEVER_LOGGED` drops the crate above both chains, and `capture_logs` honors it, so the transport cell that looks for the password reads what ships. A refused `Host` is therefore silent in the log; only the client sees its 403.

The message tells the caller exactly where the token lives (the `CMDR_MCP_TOKEN` env var and the resolved `<data_dir>/mcp.token` path). That's safe: the secret is the owner-only file's contents and the env value, not the path, which is already discoverable. The message never echoes the token and is identical for a missing or wrong token, so the response is not a token-validity oracle.

### `CMDR_MCP_TOKEN` override

If `CMDR_MCP_TOKEN` is set and non-empty (after trim) when the server starts, that value is used as the token instead of a random one. The token file is still written owner-only with the chosen value. Tradeoff: a fixed env token is **stable across restarts** (so a static `Authorization: Bearer ${CMDR_MCP_TOKEN}` client header keeps working) but **loses the per-launch replay protection** the random token gives. It's opt-in for the dev workflow, not the default.

### Connecting an external MCP client

Users' agents connect with `cmdr mcp` (`docs/tooling/mcp.md` § Connecting with `cmdr mcp`): no port, no token. The
rest of this section is the debug-build HTTP door.

The way that keeps the per-launch token is a client that reads `mcp.port` and `mcp.token` for every request: David's Claude Code sessions reach Cmdr through the `mcp-slim` stdio proxy that does exactly that (`docs/tooling/mcp.md` § Authentication), so a relaunch needs no reconnect. A client that can only send a static header needs the fixed token instead: export `CMDR_MCP_TOKEN` for the running Cmdr and add a matching header to the client's server entry:

```json
{
  "mcpServers": {
    "cmdr": {
      "url": "http://127.0.0.1:<port>/mcp",
      "headers": { "Authorization": "Bearer ${CMDR_MCP_TOKEN}" }
    }
  }
}
```

Without that header every `/mcp` request is refused (§ What's authenticated). The token gets a client in; what it may then do is `admit`'s call, and `dialog_confirm` also needs direct mode (`crates/cmdr-tools/DETAILS.md` § Direct mode).

## Gotchas

### Server lifecycle is managed at runtime

There are two start paths. **Startup** (`start_mcp_server` → `start_mcp_server_background`, fire-and-forget) binds with `BindMode::ProbeOnCollision` and serves. **Interactive** settings changes go through `rebind_interactive` instead, which is the race-free core and is **bind-new-before-stop**: it binds the new listener (`BindMode::Exact`) *before* retiring the old server, so (a) a busy port leaves the existing server untouched and returns `McpServerOutcome::PortInUse`, (b) a successful change never drops an in-flight request, and (c) we never collide with our own still-open socket. The pure `decide_rebind_action(strategy, actual_port)` short-circuits a re-apply of the live pinned port to `NoOp` (the guard against Exact-binding a port we already hold). Both paths funnel into `serve_on`, which stores `MCP_ACTUAL_PORT`, mints + writes the bearer token, writes `<data_dir>/mcp.port` (owner-only, atomic tempfile + fsync + rename — see `port_file.rs`), caches the data dir in `MCP_PORT_FILE_DIR`, and spawns the serve task into `MCP_HANDLE`. The token is a fresh CSPRNG value by default, or the `CMDR_MCP_TOKEN` env value when set non-empty (see Authentication § override).

**Stopping has two flavors, and the difference is load-bearing.** `stop_mcp_server()` (sync) only `abort()`s the task — `abort()` *requests* cancellation, so the listener socket may linger briefly after it returns. That's fine for app shutdown (process exiting) and for the retire-the-old-server step inside `rebind_interactive` (the new listener is already up on a *different* port, no contention). `stop_http_and_wait()` (async) aborts **and awaits the handle**, guaranteeing the socket is released before returning; the interactive disable path (`set_mcp_enabled(false)`) uses it so an immediate re-enable on the **same** port binds cleanly instead of racing a not-yet-closed socket. Both clear `MCP_TOKEN` to None (so `validate_token` fails closed) and remove the port + token files; the crash path resets `MCP_ACTUAL_PORT` to 0 the same way. `http_running()` reads `MCP_ACTUAL_PORT != 0`; `is_mcp_running()` is either door.

The live-control commands (`set_mcp_enabled`, `set_mcp_port`, no restart needed) return a typed `McpServerOutcome` (`Running { port }` / `Stopped` / `PortInUse { requested }`) so the frontend branches on `kind`, never a message string; the wire shape is pinned by `mcp_server_outcome_json_shape`. The frontend shows "(ephemeral)" when the setting was 0, "(port N was in use)" when a *startup* probe landed off the pinned port, and on `PortInUse` keeps the server on its current port while offering the suggested free port (`findAvailablePort`). If the server crashes mid-serve, `MCP_ACTUAL_PORT` resets to 0 but the on-disk file may linger; external readers retry on `ECONNREFUSED`. Check logs for "MCP server crashed" errors.

### Live MCP control only works from the settings window

`McpServerSection.svelte` subscribes to `agents.enabled` (`set_agents_enabled`), `developer.mcpEnabled`, and `developer.mcpPort` changes and calls the Tauri commands directly. The main window's `settings-applier.ts` intentionally does NOT handle these settings to avoid double-firing (both windows receive setting change events). This means if an MCP tool changes `developer.mcpEnabled` via the settings bridge while the settings window is closed, the setting is saved but the server state doesn't change until the next app restart. This is acceptable, since an MCP tool toggling its own server is circular.

### Error codes are JSON-RPC standard

`INVALID_PARAMS = -32602`, `INTERNAL_ERROR = -32603`, etc. These are defined by the JSON-RPC spec, not MCP, and live in `crates/cmdr-tools/src/error_codes.rs`, so tools don't depend on the transport. Don't change them.
