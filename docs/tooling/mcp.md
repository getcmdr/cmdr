# MCP servers

Two MCP servers are available when the app is running via `pnpm dev`.

## Servers

- **cmdr** (Cmdr MCP server): High-level app control: navigation, file operations, search, dialogs, state inspection.
  This is the primary way to test and interact with the running app. Two doors to one handler: the agent socket (every
  build; what `cmdr mcp` forwards to, see § Connecting with `cmdr mcp`) and HTTP on loopback (debug and `playwright-e2e`
  builds only, what `scripts/mcp-call.sh`, the E2E harness, and `mcp-slim` use). A release build has no HTTP door.
  Architecture docs: `src-tauri/src/mcp/CLAUDE.md` (the transport) and `crates/cmdr-tools/CLAUDE.md` (the tools).
- **tauri** (`tauri-plugin-mcp-bridge` WebSocket bridge): Low-level Tauri access: screenshots, DOM inspection, JS
  execution, IPC calls. Use for visual verification and UI automation.

Both bind `127.0.0.1` only (the bridge had to be forced; the plugin default is `0.0.0.0`, which would expose the
WebSocket to the LAN).

## Direct mode

Off direct mode a client refuses the `DevOnly` tools (`dialog_confirm`, `resolve_conflict`, `queue_move_locked`,
`connect_to_server`, `ai_search`), memory, and file contents, with `data: { refusal: "directModeOff" }`, and a
`Sensitive` tool shows a person a question. To drive a dev app fully, start it with `CMDR_MCP_DIRECT_MODE=1 pnpm dev`.
An E2E or capture run has it on by itself. Only debug and `playwright-e2e` builds honor either; a release build never
has direct mode. `crates/cmdr-tools/DETAILS.md` § Direct mode.

## Connecting with `cmdr mcp`

How users' agents connect, and the one door a release build has. The agent's whole config is the command:

```json
{ "mcpServers": { "cmdr": { "command": "cmdr", "args": ["mcp"] } } }
```

`cmdr` is `Cmdr.app/Contents/Helpers/cmdr`, put on PATH by the Homebrew cask or the app menu's "Install “cmdr” command";
a GUI agent whose PATH lacks it takes the full path. It forwards stdio to `<data_dir>/agent-socket/cmdr.sock` (a named
pipe on Windows), starts Cmdr with no window when nothing listens, and answers with a typed `data.refusal` when it can't
(`crates/cmdr-cli/DETAILS.md`). A socket caller always gets the off-direct-mode rule, in every build. To try it against
a dev build: `cargo build -p cmdr-cli`, then point it at the instance with
`CMDR_DATA_DIR=<data_dir> target/debug/cmdr-cli mcp` (outside a bundle it can't start Cmdr, so start the app first). A
verb runs the same way: `CMDR_DATA_DIR=<data_dir> target/debug/cmdr-cli list ~/docs --json`. What each verb takes:
`docs/cli-reference.md`.

## Port discovery

Both servers use ephemeral ports by default so concurrent dev / E2E instances can coexist without collisions. The actual
port is written to the per-instance data dir as a plain text file (ASCII port + `\n`, written via tempfile+rename so a
zero-byte read can't happen):

| Server           | Port file (under `<data_dir>`) | Writer                                     |
| ---------------- | ------------------------------ | ------------------------------------------ |
| Cmdr MCP HTTP    | `mcp.port`                     | Rust (after `bind`)                        |
| Tauri MCP bridge | `tauri-mcp.port`               | `tauri-wrapper.ts` (before Tauri launches) |

Resolve `<data_dir>` for the instance you care about:

- Prod: `~/Library/Application Support/com.veszelovszki.cmdr/`
- `pnpm dev`: `~/Library/Application Support/com.veszelovszki.cmdr-dev/`
- `pnpm dev --worktree foo`: `~/Library/Application Support/com.veszelovszki.cmdr-dev-foo/`
- Anything else: whatever the wrapper exported as `CMDR_DATA_DIR` (E2E shards land under
  `/tmp/cmdr-e2e-data-<instance>/`).

**Read precedence for external clients** (CLI, agent helpers, E2E fixtures):

1. `CMDR_MCP_PORT` env var (manual pin).
2. `<data_dir>/mcp.port` (Cmdr MCP server) or `<data_dir>/tauri-mcp.port` (bridge).
3. Fail loud with a typed error. Don't fall back to a legacy hardcoded port; that hides bugs.

The FE keeps using the `get_mcp_port` IPC inside the running webview (it reads the same in-process atomic). The port
file is for **out-of-process** readers only.

The HTTP door (and so the port, token, and this file) exists in debug and `playwright-e2e` builds only, behind
`developer.mcpEnabled`. The agent socket (`cmdr mcp`) has its own switch in every build, `agents.enabled`; it defaults
on in a debug build. `pnpm dev` exports `CMDR_MCP_ENABLED=1`, which overrides both; run `CMDR_MCP_ENABLED= pnpm dev`
(set, empty) to let the stored switches decide.

Pinning a fixed port stays supported: set `CMDR_MCP_PORT` (or set the `developer.mcpPort` setting in the UI). The server
still writes the file in that case so external readers don't have to special-case pinned vs ephemeral.

## How to use

**Prefer the Cmdr MCP over the Tauri MCP.** The Cmdr MCP has purpose-built tools for app interaction (navigation,
search, file ops, state inspection). The Tauri MCP is generic low-level access. For example, read `cmdr://state` to
understand what the app is showing instead of taking a Tauri screenshot. Only fall back to the Tauri MCP for things the
Cmdr MCP can't do (window management, DOM inspection, arbitrary JS execution).

**Prefer the wired-up MCP tools** (e.g. `mcp__cmdr__search`, `mcp__cmdr__nav_to_path`). These are available when Claude
Code's MCP integration is connected. Always call `tools/list` first if you're unsure about parameter names.

**Spawned agents often start without the MCP connected.** A freshly spawned Claude Code session (a subagent, or a
session a lead spins up) frequently doesn't auto-connect the wired-up `mcp__cmdr__*` / `mcp__tauri__*` tools even though
they're configured, and there may be no way to trigger a refresh from inside that session. So when orchestrating agents,
assume they'll drive the app through the CLI fallback `./scripts/mcp-call.sh` rather than the wired-up tools. It
connects independently and works regardless of the session's MCP state.

**Fallback: `./scripts/mcp-call.sh`**: a curl wrapper for Cmdr's MCP server:

```bash
# Search for files
./scripts/mcp-call.sh search '{"pattern":"*.pdf","limit":5}'
./scripts/mcp-call.sh ai_search '{"query":"recent invoices"}'

# Navigate and inspect
./scripts/mcp-call.sh nav_to_path '{"pane":"left","path":"/Users"}'
./scripts/mcp-call.sh --read-resource 'cmdr://state'

# Discover available tools and their parameter schemas
./scripts/mcp-call.sh --list-tools

# A worktree session: name the instance, or it discovers the plain "dev" one
CMDR_INSTANCE_ID=dev-<slug> ./scripts/mcp-call.sh --list-tools
```

**When it says it couldn't reach the server, read the rest of the message.** It names the data dir it resolved, the
port, and curl's own verdict; a `curl exit 7` (nothing listening) on a worktree almost always means the port file is
stale, because the server takes a fresh ephemeral port every launch and `pnpm dev` relaunches the app on every Rust
edit. `pgrep -fl Cmdr` plus `cat "<data_dir>/mcp.port"` settles it in one step. An HTTP status instead means the request
landed and was refused, and the message carries the body.

A tool a person confirms first (`quit`, `eject`, `set_setting`, …) holds its reply until they answer in Cmdr's window,
up to five minutes, and `search` and `ai_search` hold one for their whole `maxWaitSeconds` (up to 120), so the script
waits 310 s by default and a call ends with Cmdr's typed answer; `CMDR_MCP_TIMEOUT` moves it. A shorter client timeout
cancels the call and takes the question down. To skip the question on a dev app, launch it in direct mode
(`crates/cmdr-tools/DETAILS.md` § Direct mode).

## Authentication

A bearer token is required on every `/mcp` request, including initialization, tool and resource discovery, reads,
writes, notifications, and GET/SSE. Only the minimal `/mcp/health` response and data-free CORS preflight stay open.
Calling an ordinary JSON-RPC method without the token returns an actionable in-band response pointing at the token file;
notifications and GET/SSE return HTTP 403. To get it right on the first try:

- **`./scripts/mcp-call.sh` handles the token for you.** It reads `<data_dir>/mcp.token` (or `CMDR_MCP_TOKEN`) and sends
  `Authorization: Bearer <token>` on every request.
- **The wired-up `cmdr-prod` / `cmdr-dev` tools come from a stdio proxy, not from `.mcp.json`.** On David's machines
  they're user-scope servers run through `mcp-slim` (infra repo, `laptop/mcp-slim/`), which reads `mcp.port` and
  `mcp.token` from the data dir for every request. So a Cmdr relaunch (a fresh token, maybe a new port) needs no `/mcp`,
  and a session started before Cmdr gets the tools once it runs. A worktree build is `cmdr-dev-<slug>`. The repo's
  `.mcp.json` and `.amp/settings.json` list no Cmdr server on purpose: a project entry would shadow the user one, and a
  static header goes stale at the next launch. Amp's user settings point at the same proxy.
- **Any other client needs the header at connection time.** Start Cmdr with `CMDR_MCP_TOKEN` exported and configure
  `Authorization: Bearer ${CMDR_MCP_TOKEN}` as a static header in that client, which loses the per-launch token. Without
  it, use `mcp-call.sh`.

Full token model (why a per-launch CSPRNG token, the `CMDR_MCP_TOKEN` override, why rejection is HTTP 200 not 401):
`apps/desktop/src-tauri/src/mcp/DETAILS.md` § Authentication.

## Action-tool ack contract

Action tools (`initiate_copy`, `initiate_move`, `initiate_delete`, `create_folder_in_pane`, `create_file_in_pane`,
`select`, `toggle_hidden`, `set_view_mode`, `sort`, `tab`, `nav_to_parent`, `nav_back`, `nav_forward`, `dialog`
open/close/focus, and `dialog_confirm`) wait for the frontend to acknowledge the dispatched action before returning
`OK`. Default budget is 1500 ms; the navigation family (`nav_to_parent`, `nav_back`, `nav_forward`) gets 5 s because
remote backends (SMB, MTP) routinely need a few seconds for their directory listing even on success. `open_under_cursor`
uses a true round-trip (`mcp-response` from the FE after the action resolves, 5 s timeout) because Enter on a
non-directory file delegates to the OS default app, which produces neither a state push nor a viewer window — the FE is
the only source of truth for "this finished." If the FE is stalled, the tool returns a typed error naming the missing
signal — no more false-positive `OK`s.

`refresh` and `select` are full round-trips: the FE replies to the specific request (`mcp-response` carrying the
request's ID) only after the work settles, so the ack is independent of pane-state pushes and their byte-identical
dedupe. `refresh`'s `OK` means the backend actually re-read the directory (5 s budget; local volumes re-read from disk,
watcher-backed MTP/SMB listings short-circuit) — it acks reliably even when the re-listing matches the cached state and
no state push fires.

`nav_to_path` goes one step further: its reply carries a typed outcome, so the result says what the pane DID, not what
was asked of it. Three shapes, and only the first is an `OK`:

- **Navigated**: the pane came to rest on the target. `OK: Navigated left pane to /Users/test_user_3`.
- **Fell back**: the pane came to rest somewhere else, which is what an edge-flow fallback (MTP-fatal, retry, open-home)
  does after a destination fails to list. The error names both places: read `cmdr://state` for what the pane is showing.
- **Didn't settle**: no listing completed inside the FE's 20 s window. The pane reports its destination optimistically
  from the moment the switch commits, so this is NOT an arrival; `await` on `path` if you think it's still coming.

This closes the last false-positive `OK`: a cross-volume navigation used to ack the moment the switch committed, before
the new volume had listed anything. `go_to_latest_download` rides the same reply, so it stops moving a cursor in a
directory the pane never reached.

What this means for automation:

- 15 tools have new names (#1995). An old one answers `toolRenamed` with `renamedTo`, or, where another tool has the
  name now (`copy`, `move`, `compress`, `rename`, `tag`), `invalidParams` with `renamedTo` when the call has a `pane`:
  `docs/specs/cli-output-contract.md` § Renaming the MCP tools.
- `OK` is a meaningful contract: the FE accepted the action. The downstream operation may still be running.
  `initiate_copy`, `initiate_move`, `initiate_compress`, `initiate_delete`, and `initiate_rename` answer
  `{ awaitingPerson: true, dialog, next }` once the dialog or editor is open, and nothing has happened yet;
  `dialog_confirm` answers with the `operationId` when the operation starts, not when bytes finish.
- For long-running operations, poll completion via the `await` tool just like before.
- A timeout is an UNKNOWN outcome, not a failure: the action was dispatched and may still run (under heavy load, an
  `initiate_copy` started 2 s after its 10 s budget ran out). It surfaces as a JSON-RPC error with
  `data.outcome: "unknown"` and a message saying so ("Frontend did not respond within…", "Action not acknowledged by
  backend within 1500 ms (waiting for: …)"). Don't retry blindly: read `cmdr://state?include=operations` first, since a
  retried copy that did start runs twice.
- `dialog close file-viewer` on a path that isn't open returns an `invalid_params` error fast ("No file viewer windows
  are open"); closing one of multiple viewers acks as soon as the count drops by one, not when all viewers vanish.
- Very slow remote shares can still exceed even the 5 s nav budget. If a nav tool times out but the navigation actually
  succeeds in the background, follow up with `await` (`path` / `path_contains`) to confirm the destination landed.
- A `nav_to_path` that fell back or didn't settle is a real answer about the pane, not a transport failure. Don't retry
  it blindly: read `cmdr://state` first, since the pane usually holds the reason (a mount failure, an error pane).

Architecture details: `crates/cmdr-tools/src/actions/DETAILS.md` § "Ack contract".

## Selecting or moving to a row by number

Prefer names: a name can't become another file. A row number can, the moment a file comes or goes or the pane re-sorts,
so `select` with `start` and `count`, `move_cursor` with `index`, and `scroll_to` need the `rowRevision` that
`cmdr://state` shows in that pane's block, from the same read as the number:

```bash
./scripts/mcp-call.sh --read-resource 'cmdr://state'
#   rowRevision: 1798023180123
#   files:
#     - "i:12 f list.txt"
./scripts/mcp-call.sh select '{"pane":"left","start":12,"count":1,"rowRevision":1798023180123}'
```

It changes when the rows do (another folder, a file added or removed, a sort, a filter, hidden files), never for the
cursor, the selection, a file growing in place, or a search that finds more at the end. Without it the call answers
`data.refusal: "invalidParams"`, with an old one `"rowsChanged"`: nothing happened either way, so read the state again
and find the row again. ❌ Don't pair an old row number with a new revision. `none` means the folder keeps changing, so
name the files. `names`, `filename`, `all`, and `count: 0` need no revision.

## Why isn't this operation moving?

A `running` row with counters that never move has four very different causes, and `waitingOn` on the row tells them
apart without subscribing to anything:

- `moving`: bytes are flowing. It's a slow copy, not a stuck one.
- `paused`: somebody paused it. `queue resume` starts it again.
- `destination` / `source`: every in-flight file is parked waiting on that side. `stillForSeconds` says for how long,
  `inFlight` how many files are open. A busy share recovers; a dead mount doesn't.
- `conflict`: the operation is parked on an unanswered question, nearly always a name clash. The `pendingConflict` block
  on the same row carries the `conflictId` to answer with (next section); without one, look for the
  `pendingLockedSources` or `pendingUnopenableArchive` block below.
- `unknown`: nothing is moving and nothing explains it. This is the wedge shape, and the one worth escalating on.

A row carrying a `pendingSourcesGone` block is a queued operation that found some of its sources gone (moved or deleted)
when its turn came, and waits for an answer: `queue` with `continue_without_gone` carries on with the rest, `cancel`
ends it. A row carrying a `pendingLockedSources` block is a move that found the user's Locked items among what it moves,
waiting before any byte moves: `queue_move_locked` (direct mode) unlocks them for the move (they end up Locked where
they land), `skip_locked` leaves them where they are and moves the rest, `cancel` ends it. A row carrying a
`pendingUnopenableArchive` block is a person's compress whose archive would be too big for Cmdr to open: only the person
can say yes, in Cmdr's window, and `cancel` ends it. (A compress that a tool started never asks: it stops with
`archive_too_big_to_open`.)

`queue` answers `{ action, operationIds, changed }`: the operations the call was about, and the ones among them it
changed. An empty `changed` means they were that way already, are over, or aren't in the queue.

`queue` with `start_now` starts a `queued` row without waiting for its turn, beside whatever holds its drives. It's
refused (`orderMatters`) when the operation works with the same files as an unfinished one ahead of it, or when Cmdr
can't tell (an undo): only a person can start that one early, in the operation queue. One that rewrites the same file
(an archive, or a file edited in the person's own app) as an operation already running or paused is refused as
`rewritesSameFile`, for a person too.

A row with no `waitingOn` at all means the backend can't classify itself (a local copy keeps no in-flight table). Read
that as "can't tell", never as "it's fine".

## Answering a name clash one file at a time

A transfer confirmed with `onConflict: "stop"` decides nothing upfront: it parks on each clashing file and waits for an
answer, which is what a person gets by leaving the dialog on "Ask for each". Drive it entirely over MCP:

```bash
./scripts/mcp-call.sh select '{"pane":"left","names":["photos"]}'
./scripts/mcp-call.sh initiate_copy '{"pane":"left"}'
./scripts/mcp-call.sh dialog_confirm '{"type":"transfer-confirmation","onConflict":"stop"}'

# The parked clash shows up under the operation, with the id an answer must carry.
./scripts/mcp-call.sh --read-resource 'cmdr://state?include=operations'
#   - operationId: op-7
#     status: running
#     waitingOn: conflict
#     pendingConflict:
#       conflictId: 1
#       destination: "/Users/…/photos/dsc-1.raw"
#       answerWith: resolve_conflict (…)

./scripts/mcp-call.sh resolve_conflict '{"operationId":"op-7","conflictId":1,"resolution":"skip"}'
```

The reply carries a typed `outcome`: `resolved` (yours is the answer the operation used) or `already_resolved` (somebody
answered the same clash first). A refusal carries `data.refusal` instead: `stale_answer` (the operation has moved on,
re-read `cmdr://state`), `no_pending_conflict`, or `unknown_operation`. Branch on those, never on the sentence.
`applyToAll: true` answers the rest of the operation's clashes the same way. Both `dialog_confirm` and
`resolve_conflict` need direct mode.

## Unlocking an encrypted archive or a restic backup

An encrypted archive or a restic repo's snapshots raise a password prompt, and `cmdr://state` says which container is
asking (`container: archive | resticRepo`) and in which of the two flows:

```bash
./scripts/mcp-call.sh --read-resource 'cmdr://state?include=dialogs'
#   - type: archive-password
#     container: archive
#     name: "photos.zip"
#     path: "/Users/…/photos.zip/holiday.raw"
#     mode: transfer
#     wrongAttempt: false
#     settledOperationId: op-7
#     answerWith: unlock

./scripts/mcp-call.sh unlock '{"path":"/Users/…/photos.zip/holiday.raw","password":"hunter2"}'
```

Copy `path` back verbatim: the tool refuses (`data.refusal: "different_container"`) rather than answering whatever
happens to be asking, since another surface may have answered the prompt you read. `no_password_prompt` means nothing is
asking. Route the tool through the authenticated `./scripts/mcp-call.sh`.

What happens next depends on `mode`:

- **`browse`** → `outcome: "retrying_listing"`. Listing is a read, so the unlock finishes the job: the pane shows the
  archive's contents.
- **`transfer`** → `outcome: "password_stored"`. The password is stored and **nothing is running**. The copy that hit
  the prompt was already over, and supplying a password never starts a write, so run `copy` / `move` again to extract —
  through the ordinary confirmation, like any other write. That second attempt succeeds with the stored password.

Storing an archive password proves nothing about it. Re-read `cmdr://state` either way: the prompt is back with
`wrongAttempt: true` when it was wrong. A restic repo checks first: a wrong one answers `outcome: "wrong_password"`,
keeps nothing, and leaves the prompt up; a right one answers with `verified: true`. An agent's unlock never saves to the
Keychain. The full contract: `crates/cmdr-tools/src/actions/DETAILS.md` § "Answering the password prompt".
`dialog close archive-password` cancels instead, and forgets the password.

## A name with `unaddressable: true`: act on it in the app

Some names hold bytes that aren't text (a Linux disk's Latin-1 name, a Windows name with a broken surrogate). Tool
results show each such byte as U+FFFD (`caf�.txt`) and mark the entry `unaddressable: true` (`cursorItemUnaddressable`
for `app_state`'s cursor row; `[unaddressable]` on a `cmdr://state` file line or tab). That shown text names no file, so
don't send it back to a tool: ask the person to act on the item in Cmdr's window. A path holding U+FFFD that a sibling
shows as, while its real name differs, refuses with `data.refusal: "ambiguousName"`, even when a file with that literal
name exists too. The rules: `crates/cmdr-tools/DETAILS.md` § "An agent's path".

## Quitting the app

`quit` is `Sensitive`, so off direct mode a person confirms it first. Then it goes through the same gate ⌘Q does, so it
can't kill a running transfer by surprise. With nothing that moves data running it answers `{"outcome": "quitting"}` and
the app goes. While a copy, move, delete, trash, or archive edit is still going it does **not** quit: it raises the quit
confirmation, starts the 15-second countdown, and answers

```json
{
  "outcome": "held",
  "countdownMs": 15000,
  "operations": [{ "operationId": "op-7", "operationType": "copy", "status": "running", "source": "…" }],
  "total": 1,
  "message": "…"
}
```

Answer it, either way:

```bash
# Quit now, stopping what's running.
./scripts/mcp-call.sh dialog_confirm '{"type":"quit-confirmation"}'

# Or leave the operations alone. The countdown is deleted, not deferred.
./scripts/mcp-call.sh dialog '{"action":"close","type":"quit-confirmation"}'
```

`dialog_confirm` answers `{"outcome": "quitting"}`, `close` answers `{"outcome": "kept_working"}` plus `promptClosed`
(whether the dialog left the screen; a `false` there doesn't undo the answer), and either is a refusal carrying
`data.refusal: "no_quit_pending"` when the gate had nothing pending: the countdown ran out, or somebody answered first.
Branch on those, never on the sentence. `dialog open quit-confirmation` is refused, since only the gate raises it.

**Silence is an answer, and it's the destructive one.** A held quit nobody answers within the countdown quits the app
anyway and stops those operations (they keep every file already copied; only the file in flight loses its partial). So
treat an `"outcome": "held"` reply as a question you must answer in the same turn, and use
`./scripts/mcp-call.sh --read-resource 'cmdr://state?include=operations'` if you need more than the reply's list to
decide.

## How much memory is this instance using?

`memory_diagnostics` asks the running app about itself: the physical footprint, both allocators' own accounting, the
Rust heap (live data against slack only where the system allocator runs), SQLite's page-cache slab, and the kernel's VM
map folded by tag. Read-only, macOS only (Linux and Windows don't list it), and it works against a shipped release,
which is the only condition the interesting numbers appear under.

```bash
./scripts/mcp-call.sh memory_diagnostics '{}'
./scripts/mcp-call.sh memory_diagnostics '{"sizesPerTag":24}'   # full per-tag region-size histogram
```

A release older than the tool can't answer it: nothing can add a tool to a process that's already running. Reading the
payload, the `IOAccelerator`-is-the-Rust-heap trap, and the `vmmap` fallback for such an instance:
`memory-debugging.md`.

## Pattern-renaming a batch of files

`multi_rename` runs the Multi-Rename Tool's (⌃M) settings over the pane's files (`names`, else the selection; with
neither it refuses, `noSelection`). Every sheet knob is optional. A dry run (the default) previews each row's new name
and status, paged; `dryRun: false` stages the ready rows as ONE rename proposal the user reviews and approves in Cmdr.
It never renames.

```bash
./scripts/mcp-call.sh multi_rename '{"nameMask":"Lisbon [C:3]","limit":10}'            # preview the first 10 rows
./scripts/mcp-call.sh multi_rename '{"nameMask":"Lisbon [C:3]","filter":"problems"}'   # only the rows that can't go
./scripts/mcp-call.sh multi_rename '{"nameMask":"Lisbon [C:3]","dryRun":false,"rationale":"Number the trip photos"}'
./scripts/mcp-call.sh multi_rename '{"nameMask":"[=exif.taken|modified:YMD] [N]"}'     # by date taken (reads EXIF, max 2,000 files)
```

## Where is this instance's CPU going?

`cpu_diagnostics` diffs two readings of every thread: each live thread's CPU delta with its name (and the same folded by
name, so `tokio-rt-worker` ×24 is one row), what threads that exited inside the window spent, wakeups from
`TASK_POWER_INFO`, context switches, and how the thread count moved. Percentages are of one core. Read-only, on macOS
and Linux (Windows doesn't list it yet). On Linux, names are `comm`'s 15 bytes (`tokio-runtime-w`), an unnamed thread
carries the process's name, and `wakeups` and the syscall counts are `null`; how the user/system split is estimated
there: `crates/cmdr-fs/DETAILS.md` § `process_cpu/`.

```bash
./scripts/mcp-call.sh cpu_diagnostics '{}'                       # a 10 s window, blocking
./scripts/mcp-call.sh cpu_diagnostics '{"windowSeconds":60,"maxThreads":50}'
./scripts/mcp-call.sh cpu_diagnostics '{"action":"mark"}'        # an idle census: mark now...
./scripts/mcp-call.sh cpu_diagnostics '{"action":"sinceMark"}'   # ...read 20 minutes later, without blocking
```

Idle CPU has no hotspot, so read `threadsByName` and `exitedThreads` first. Why per-thread cumulative deltas and not
`sample` or `top`: `docs/notes/performance/idle-census-2026-09-27.md` § "A better CPU instrument".

## Connection resilience

The MCP server goes down during hot reloads (up to 15s for Rust changes, up to 3s for frontend changes). Multiple agents
working simultaneously can trigger frequent reloads. Follow this escalation:

1. **Try the wired-up MCP tools** (`mcp__cmdr__*`). If they work, use them.
2. **If disconnected, try `./scripts/mcp-call.sh`**: it connects independently and may work when the MCP integration is
   temporarily down.
3. **If both fail, wait ~15 seconds and retry**: the app is probably mid-reload from a Rust change.
4. **If still failing, ask the user** to stop other agents that may be triggering hot reloads, and report back when it's
   clear.

Do NOT retry in a tight loop. One retry after 15 seconds is enough before escalating.

## Tauri MCP pitfalls

### Connect first: start a `driver_session` on the per-instance port

Every `mcp__tauri__*` tool (`manage_window`, `webview_execute_js`, `webview_screenshot`, the `ipc_*` tools) needs an
active driver session, or it fails with "No active session. Call driver_session with action 'start' first". The bridge's
default port (9223) is **not** the running app's port, so a bare `driver_session action: "start"` connects to nothing.

Read the actual port from `<CMDR_DATA_DIR>/tauri-mcp.port` and pass it explicitly:

```
# dev instance: cat "~/Library/Application Support/com.veszelovszki.cmdr-dev/tauri-mcp.port"
driver_session action: "start", port: <that number>
```

(Per-worktree dev sessions live at `…/com.veszelovszki.cmdr-dev-<slug>/tauri-mcp.port`; prod at the non-`-dev` data
dir.) Use `driver_session action: "status"` to check, `"stop"` to disconnect.

### A built debug app (real Windows): set `CMDR_MCP_BRIDGE_PORT`

An app started from its binary (`pnpm tauri build --debug --no-bundle`, how the Windows laptop runs it) has no wrapper
to pick a port or write `tauri-mcp.port`. Start it with `CMDR_MCP_BRIDGE_PORT=<free port>` and its own `CMDR_DATA_DIR`,
forward the port (`ssh -N -L <port>:127.0.0.1:<port> mami`), and `driver_session action: "start", port: <port>`.

The variable also makes scripts work there: the MCP server injects an inline helper the app's CSP blocks, and only the
main window may send results back. With it set, a debug build allows inline scripts and lets every window answer
(`tauri_builder.rs`); without it, `webview_*` calls fail with "Resolve-ref helper was not available" (#1306).

### After an app restart, `stop` the session before starting a new one

Across an app restart every `webview_*` call fails with an EMPTY error, and re-pointing the session at the new port on
its own doesn't fix it: the session has to be torn down and rebuilt (`driver_session action: "stop"`, then `"start"`
with the port re-read from `tauri-mcp.port`). The bridge is a third-party plugin (`tauri-plugin-mcp-bridge`) talking to
an external MCP server, so neither end of that handshake is Cmdr's code to fix; the empty error is the whole symptom.

Note the port really does move: the wrapper allocates a fresh ephemeral bridge port per `pnpm dev` launch
(`tauri-wrapper.ts`, `pickEphemeralPort`), so a session started before a restart is pointing at a dead socket. A watcher
rebuild (a Rust edit) keeps the port, since the child process inherits `CMDR_MCP_BRIDGE_PORT`; a full `pnpm dev` restart
does not.

### `webview_screenshot` doesn't paint `backdrop-filter`

Menus, popovers, toasts, and tooltips come out see-through in the capture, with no blur. That's the capture, not the
app: `apps/desktop/src/DETAILS.md` § Glass material.

### Window management: use `manage_window`, not JS APIs

The Tauri webview's `window.__TAURI__` JS APIs (e.g. `getCurrentWindow().setSize()`) are gated by per-window capability
permissions in `src-tauri/capabilities/`. Calling them via `webview_execute_js` will fail with "not allowed" errors
unless the specific permission is granted.

Instead, use the Tauri MCP's dedicated `manage_window` tool:

```
manage_window action: "resize", width: 1142, height: 705, logical: true
manage_window action: "info"
manage_window action: "list"
```

These operate through the MCP bridge and bypass capability restrictions.

**General rule**: before reaching for `webview_execute_js` with `window.__TAURI__` APIs, check if there's a dedicated
Tauri MCP tool for the job. `webview_execute_js` is best for DOM manipulation and reading app state, not for Tauri
platform APIs.
