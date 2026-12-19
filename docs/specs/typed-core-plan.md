# One typed core: the plan

**The problem** ([#2103](https://github.com/getcmdr/cmdr/issues/2103)): the window and the agents reach the same engines
through two doors, each with its own edge code, and an agent's write mostly rides the person's door: the pane `copy`
tool opens the window's dialog, and `mkdir` with a name round-trips through the frontend
(`apps/desktop/src-tauri/src/tools/actions/file_ops.rs`, `execute_create`). The card's idea: one typed core both doors
call, holding path checks, the initiator, and admission once.

**What reading the code found**: that core exists. It's the engine crates, and every door that writes already calls the
same `Operations` starts. What differs between the doors differs because the callers do. So this plan makes the agent
door typed, puts every check that holds for any caller into the engine, and cuts the window's migration. Verdict and
criteria: § 6.

**Status**: designed 2026-12-19 against `36f978107a`; review rounds next; nothing built. Builds on
`docs/specs/agent-access-plan.md` (umbrella [#1213](https://github.com/getcmdr/cmdr/issues/1213)) and reshapes
`docs/specs/agent-access-tools-plan.md` ([#1993](https://github.com/getcmdr/cmdr/issues/1993): M0, M1, M2, M3a, and M8a
built) before its Wave 2 goes on.

## Loud rules (every milestone, every agent)

- ❌ **No `serde_json::Value` in a typed operation's request, answer, or refusal.** JSON lives only in the crate's
  adapter: decoding, shaping, refusal mapping, and the schema.
- ❌ **No new layer between a window command and the engine it calls.** A check that holds whoever calls goes into the
  engine start (`crates/cmdr-operations/src/routed_writes.rs` is the model); a check only one caller needs stays at that
  caller's door.
- ❌ **A person is never a `Caller`.** `admit` changes only with [#1994](https://github.com/getcmdr/cmdr/issues/1994),
  which hands it a grant as data.
- **One table, one `admit`, one path door, one ask gate, one result fitter**, as #1993's loud rules have it. The crate
  owns handlers and schemas, never the table's entries.
- **Characterize, then convert.** A converted tool's goldens pass unchanged; a text that has to move moves in its own
  reviewed commit that names it.
- **Provider-safe schemas**: every object closed (`additionalProperties: false`, nested too), a `type` on every
  property, a flat object at the top (no `oneOf` or `anyOf` there), and no `$ref`, `$defs`, `format`, `title`, or null
  types.
- **Waits subscribe** to a host signal. ❌ No poll, ❌ no second sink seam.
- **The window's hot paths** (listing range reads, search streaming, progress events) get no new hop and no copy.
- Foreground commands only. Before each commit: `pnpm check --fast && pnpm check svelte-tests-related`,
  `pnpm check clippy`, and the Rust tests you touched; `pnpm check index-crate-isolation module-cycles` when the crate's
  dependencies change.

## What's there today (read 2026-12-19 at `36f978107a`)

- **Every door that writes calls the same engine starts**, adding only its own edge: the window's commands
  (`apps/desktop/src-tauri/src/commands/file_system/volume_copy.rs`, `write_ops.rs`, `commands/rename.rs`), the approval
  bridge ("an ORDINARY executor call": `apps/desktop/src-tauri/src/agent/suggested_ops/bridge/mod.rs`), and the browser
  demo (174 window commands answered by name over the same engines: `crates/cmdr-demo/src/operations_host/commands/`,
  listed in `apps/desktop/src/lib/demo/engine-command-names.ts`). #1993's path tools will too.
- **The engines take the caller as data.** Every start takes an `Initiator`, most an optional `ExpectedSources`
  (`crates/cmdr-operations/src/source_binding.rs`), and the start configs (`WriteOperationConfig`, `VolumeCopyConfig`)
  an optional `StartAnswers` (`crates/cmdr-operations/src/types/start_answers.rs`: the clash answer,
  `requires_rollbackable`). The window and the approval bridge pass no answers, so a clash parks on the person; an
  agent's start passes them and never parks. One engine path, switched by data.
- **The engine already holds the checks that hold for every caller**: the routed-write refusal ("holds the line for
  every other caller (Ask Cmdr, MCP)", `routed_writes.rs`), the home-folder guard, and repeated-source collapsing. **One
  gap**: `move_files_start`, the same-root local move (`crates/cmdr-operations/src/write_start.rs`), has no routed
  refusal; the window's `move_files` command makes it first (`write_ops.rs`, `local_transfer_request` →
  `reject_if_routed_over_a_parent`). `trash_files` makes the same check twice, in the command and in
  `trash_files_start`.
- **Path reading is one resolver, the caller as data**: `cmdr_fs::typed_path::TypedBy` (`Person` for the transfer box
  and Go to, `PersonViaCommandLine` for a deep link, `Agent` for tools). The window reads pane paths at
  `apps/desktop/src-tauri/src/commands/wire_path.rs`, where a pane's `..` is a sender bug; agents at
  `apps/desktop/src-tauri/src/tools/agent_path.rs`, which adds the off-volume link check and the U+FFFD check. Different
  trust, one primitive.
- **The window's door is typed and testable already.** Engine wire types derive `specta::Type` in their own crates
  (`cmdr-operations`, `cmdr-listing`, and `cmdr-fs` pin `specta` for it), and commands test without Tauri through their
  `_on` / `_with` twins (`copy_between_volumes_on`, `move_files_with`).
- **The agent door**: the table (`tools/table.rs`), then `admit` (`tools/policy.rs`: pure, `Caller::{Agent, External}`),
  the schema gate (`tools/params.rs`: required and closed, one level, types left to handlers), the path door, the ask
  gate, and a handler. A crate handler is `async fn(&Host, &CallCtx, &Value) -> ToolAnswer`, its schema a hand `json!`
  block (`crates/cmdr-agent-tools/src/schemas.rs`), its answer a hand-built map (`jobs/status.rs`). The app's best read
  tools already parse into options and answer a `Serialize` struct (`tools/read/listing.rs`: `ListOptions` in,
  `ListDirResult` out).
- **Streams.** Jobs: the window gets every event through `TauriEventSink`
  (`apps/desktop/src-tauri/src/operations_host/sinks.rs`); agents get the engine's snapshot plus `SettledOps`' watch,
  fed beside it (`operations_host/terminal_effects.rs`). Listing: a pane's listing is a session
  (`commands/file_system/listing.rs` over `cmdr_listing::Listings`); `list_dir` is a page query (the index first, else
  one bounded read through `cmdr_listing::entries_as_stored`, capped at 10,000 entries: `tools/read/listing/live.rs`),
  sorted by byte order (`tools/read/listing.rs`, `sort_and_page`) where panes sort through `cmdr-collation`. Search:
  both through the app's `search/` host.
- **Dependencies**: `schemars` 1.2.1 (pulled in by `rmcp`) and `serde_path_to_error` 0.1.20 are already in `Cargo.lock`.
  Both are alive: schemars' latest stable is 1.2.3 (2026-10-12), and 0.1.20 is serde_path_to_error's latest (2025-09-15)
  (crates.io, read 2026-12-19).

## The decisions

### 1. The unit: a typed operation behind each tool, in `cmdr-agent-tools`

An operation is one caller-facing verb over explicit places: a typed request, a typed answer, a typed refusal, and a run
over the host's seams. Only its `shape` knows the wire.

```rust
// Crate-private, so the public surface stays one handler fn and one schema fn per tool.
trait Tool {
    /// What the caller asked, its page included. Its derived schema is the tool's input schema.
    type Request: DeserializeOwned + JsonSchema;
    /// What it found or did: raw values, no spoken twins, no budget cut. A miss is an answer.
    type Answer;
    /// Why it won't: one variant per `data.reason` token, carrying typed fields.
    type Refusal: WireRefusal;
    /// The operation itself.
    async fn run(host: &Host, call: &CallCtx, request: Self::Request) -> Result<Self::Answer, Self::Refusal>;
    /// The adapter's half: the answer as a model reads it, fitted to the budget, numbers spoken.
    fn shape(answer: Self::Answer, budget: usize) -> Value;
}

// What the app's table names, its shape unchanged:
pub async fn copy_items(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<CopyItems>(host, ctx, params).await
}
```

A trait or a macro is the implementer's call; the parts aren't.

- **Decoding** runs after the app's schema gate. A failure names its field from the deserializer's path
  (`serde_path_to_error`), ❌ never by reading serde's message, and says what the field takes from its schema.
- **The schema is derived** from the request type with the provider-safe settings in the loud rules. Fallback, if TC1
  shows the derive can't meet them: the hand schema stays and a cell pins it to the type (properties, types, enums,
  required).
- **A refusal maps once**: its token to `data.reason`, its fields to `data`, its sentence to `message`, onto
  `ToolFailure`. The CLI ([#1995](https://github.com/getcmdr/cmdr/issues/1995)) maps the same tokens to exit codes.
- **The app's pane tools keep their shape**: they drive the window (acks, round trips), and nothing here needs them
  typed.
- **Why this is the unit**: the input contract gets one definition, so a declared but ignored param becomes a compiler
  warning (the same silent wrong zero the schema gate exists to stop); refusals become a vocabulary three doors read
  alike; tests assert values.
- **Where**: `cmdr-agent-tools` as it is, no rename and no split. Considered:
  - **A new `cmdr-core` crate** that both doors call: a facade over the engines' own typed API, whose person side would
    have nothing to decide.
  - **Typed operations and the JSON adapter as two crates**: the operations' only consumer is the adapter (the window
    doesn't call them, and `cmdr` forwards JSON without linking the crate), so the line would guard nothing the
    signatures don't. Split once a second consumer exists.
  - **Operations inside the engine crates**: engines would learn text places, misses, the content gate, and intents.
  - **One crate per domain**: jobs, reads, and writes share `Host`, `CallCtx`, `place/`, and the fitter.
  - **A rename**: "agent tools" still says what it is, and a rename costs every import, doc, check, and ceiling entry.

### 2. Streams: each engine's own signal, projected per door

- **Jobs**: one source, the engine's per-operation events at the host's sink, projected twice: the window's Tauri events
  (every event, unchanged) and the agents' settled record with its watch (M2). Progress for agents comes from the same
  projection (TC3). One stream type isn't the goal: the window draws per-event detail (a clash to answer, an item done),
  an agent wants state and progress, and both read the same events, so they can't disagree.
- **Listing**: one model, `cmdr-listing`. The pane's session stays as it is (`start`, `file_range` over 200,000 rows,
  diffs), with no layer and no copy. An agent's page stays a bounded query over the same engine read. ❌ An agent never
  opens a pane session: a session brings watchers, a cache entry, diffs, and a navigation's side effects
  (`list_directory_start_streaming` notes foreground activity, tries the SMB pane upgrade, and announces the folder).
  What the two should share and don't is the name order (§ 5).
- **Search**: one model, `cmdr-search` behind the app's `search/` host. The window streams, an agent collects within a
  deadline, and #1993's M4 moves the agent's half. No change.

### 3. The caller axis: data at the engine and in `CallCtx`

- **At the engine** (built): `StartAnswers` (answer clashes at start, and under a grant do nothing beyond undo),
  `ExpectedSources` (hold the operation to what was shown or agreed), and `Initiator` (who's credited). A person's
  dialog passes neither of the first two; an agent's start passes both.
- **At the agent door**: `admit(caller, access)` decides before an operation runs. The operation reads `CallCtx`
  (`initiator`, `cancel`, `started`, `agreed`, and #1994's grant scope): it starts from `agreed` when a person said yes
  and plans from the request otherwise, and under a grant it checks both ends against the grant's places. ❌ No
  operation calls `admit` or asks who's calling.
- **A person's interactive pieces** (the scan preview, the conflict scan, a live "replace?") are the window's flows over
  engine calls. An agent's preview is `dryRun`, and its answer to a clash is `onConflict` at start.
- **Why a person isn't a caller**: every person cell of `admit` would say Allow. The window's guard is the person
  (dialogs, the started-elsewhere guard), and an approved proposal runs as the person (`docs/design-principles.md`, "An
  approved action is the user's own"). A rule that binds a person too, such as an organization's, holds for every
  caller, so it belongs in the engine.
- **`admit` stays in the app** until a host without the app needs it
  ([#1997](https://github.com/getcmdr/cmdr/issues/1997)). It's pure, so it moves with the table then, unchanged.

### 4. The adapters

- **The window's**: today's Tauri commands, carrying the engines' specta types, so `bindings.ts` and
  `src/lib/tauri-commands/` don't change. The contract is `apps/desktop/src-tauri/src/commands/CLAUDE.md`'s: read the
  window's wire, add what only the window needs (the webview sink, the drop and cut claims, foreground notes, IPC reply
  deadlines), and call one engine function. A crate type that ever crosses to the window derives `specta::Type` in the
  crate, as `Location` does; ❌ never a mirror type in the app.
- **The JSON adapter** (MCP, Ask Cmdr, `cmdr <verb>`): the table, `admit`, the schema gate, the path door, and the ask
  gate stay in the app; then the crate's per-tool adapter decodes, runs, shapes, and maps refusals. Paging belongs to
  the request (`offset`, `limit`, and `total` in the answer); the token budget belongs to the edge.
- **Ask Cmdr** is the same table's in-process client (`agent/tool_gate.rs` → `execute_tool`), and its results stay JSON
  (provider replay, the rail). `propose_rename_plan` keeps its own route.
- **The CLI** (#1995) reads the derived schemas and the refusal tokens; `cmdr` stays thin and never links the crate.

### 5. What changes in #1993

- **Built**: M1's place vocabulary and M3a's `DiskAccess` stay as they are; `LocationInput` and the miss types are
  already the typed words the write requests use. M8a stays: it's § 3's engine half. M0's and M2's tools (`queue`,
  `queue_move_locked`, `operations_list`, `operations_get`, `operation_status`) convert in TC1, while `Host`, the seams,
  `CallCtx`, `ToolFailure`, and the `host_params` arm stay.
- **Moves to come** (M3b `list_dir`, M4 `search`, M6 `about_item`): characterize and move as planned, with a typed
  request and refusal; each keeps the answer types it has (`ListDirResult`) and its shaping, so goldens hold byte for
  byte. M3b: `list_dir` sorts names by byte order where panes use `cmdr-collation`; leave that in the move and align it
  after, as its own reviewed answer change.
- **New tools** (M5, M7, M8b2, M8c, M9a, M9b, M10b): typed from the start. M7: a request type marks its path fields by
  type (read, write target, write source), and the crate answers `agent_path::fields` for its own tools from them, so a
  path field the door misses can't exist (#1993's `destination` landmine); `PATH_SHAPED` stays the net for the app's
  tools. M8b1: the gate's refusals (`protected`, `changedWhileAsking`, `destinationChanged`) are variants. M9a runs
  after TC2, or calls `start_volume_move`, whose routing already answers a routed place on either end (an archive
  becomes an edit, a read-only view refuses).
- **The tools plan's text** (its handler-shape loud rule and § 3's code block) names the typed unit; TC1 amends it.

### 6. Verdict: split; the agent half is a clear win, the window half isn't and is cut

The card's promise, both doors reaching the engines through the same operations, already holds one layer down: every
door calls the same `Operations` starts. Judged by:

- **Fewer concepts**: the window half adds two (a core facade over the engines' own calls, and a person caller that
  always gets Allow); the agent half removes one (the hand schema as a second definition).
- **One admission rule**: already true; neither half changes it, since a person has nothing to admit.
- **Testability**: the window half adds nothing (commands already test without Tauri); the agent half gives typed values
  and a refusal vocabulary tests can enumerate.
- **A narrower window contract for [#1998](https://github.com/getcmdr/cmdr/issues/1998)**: its cheaper route is
  [#2099](https://github.com/getcmdr/cmdr/issues/2099)'s forwarding, which runs the same commands in the core's process.
  What that route needs is each command marked native or core: a list, which costs no migration.
- **Performance**: neutral for the agent half; the window half's one risk, the listing hot path, goes with the cut.
- **Line count**: the card guessed a 1,000–3,000 cut. Sampled across copy, move, trash, create, and pause, the edge
  around each engine call is window-only on one side (wire reading, IPC reply deadlines, the webview sink, claims) and
  agent-only on the other, so a shared layer would cut close to nothing and add a request type per operation. The agent
  half comes out about even: its win is correctness, and the size barely moves.
- **Bugs removed**: schema-against-parse drift and a path field the door misses become unrepresentable (TC1, M7), and
  TC2 closes the routed-write gap before M9a reaches it.

**Costs and risks**: three agents (TC1, TC2, and TC3 with #1995) plus review rounds, against the card's 19–25; the
derive's provider safety (the fallback is ready); goldens' key order (TC1's landmines); a one-time key-order diff in the
tools-list fixture; and TC2 may refuse a person on a restic folder the engine can't decide (pinned by a cell).

**What would make it a no**: TC1 can't keep the five tools' goldens byte-identical, or a provider refuses a derived
schema and the fallback cell costs more than it catches. Then stop after TC1's first commit and keep JSON handlers.

**The window half comes back only on a trigger**: #1998 picks the engine-by-engine split (its option c) because #2099's
forwarding fails on a hot path. A later plan then expands this order, smallest surface first: W1 job control and the
operation event stream (every write hands job control an id, so the stream comes first, ahead of the card's order), W2
writes with their previews and probes, W3 search, and W4 listing, behind a gate that a 200,000-row scroll benchmark
doesn't move. A window feature that wants an agent-shaped answer (the transfer dialog showing `plan_reversibility`'s
verdict, say) calls the engine from its command, with no migration. Apart from this card: a host-neutral command layer
would let the browser demo stop mirroring 174 commands, a parity card if that mirror's drift starts to bite. It has
drifted already: the demo's copy hands the transfer box's text to the engine as typed, where the desktop resolves a
typed `..` first (`crates/cmdr-demo/src/operations_host/commands/transfers.rs` against
`commands/file_system/volume_copy.rs`).

**The card's open questions**: 1, a person's admission: nothing to decide (§ 3). 2, where the core lives: it's the
engines, and the typed agent operations live in `cmdr-agent-tools` (§ 1). 3, reshape #1993 now: yes, before Wave 2, so
no tool moves twice (§ 5). 4, measure the cut: sampled above. The explainer's extras: a drop claim stays in the window's
command (§ 4), listing stays put (§ 2), and one stream type isn't needed (§ 2).

## Milestones

TC1 before #1993's Wave 2 goes on; TC2 before M9a; TC3 with #1995.

### TC1: the typed tool, proven on the five built job tools

- **Scope**: `schemars` (the lockfile's 1.x, already older than three days; `cargo deny check`) and
  `serde_path_to_error` in the crate. The unit and its adapter (`src/json.rs`: decode, run, shape, the refusal mapping,
  the provider-safe derive). Convert `queue` and `queue_move_locked` (`jobs/queue.rs`), `operations_list` and
  `operations_get` (`jobs/log.rs`), and `operation_status` (`jobs/status.rs`); their five `schemas.rs` functions become
  derived. Docs: the crate's C+D.md (the unit, the adapter, the derive settings, the fallback),
  `apps/desktop/src-tauri/src/tools/DETAILS.md` § Adding a tool, and the tools plan per § 5.
- **Intentions**: prove the unit where goldens show every byte. The app's table, `host_params`, `hosted/`, and the
  crate's public surface don't change, so neither does the `index-crate-isolation` ceiling.
- **Landmines**:
  - `queue` stays one flat object (an `action` string enum and optional ids, checked in `run`): a serde-tagged enum
    derives a top-level `oneOf`, which some providers refuse.
  - Under the app's `preserve_order`, a typed answer serializes in field order, so declare fields in the goldens' order,
    quirks included (`operations_list` rows lead with `devSummary`: `crates/cmdr-agent-tools/DETAILS.md` § The job
    reads). The crate's own build has no `preserve_order`, so its cells compare values, ❌ never text.
  - A golden that pins a bad-value refusal keeps its words: decode that field as its JSON primitive and check it in
    `run`.
  - An `Option` with `#[serde(default)]` mustn't become `required`, and a request field's doc comment becomes text a
    model reads: the fixture shows it.
- **Test plan**: the first commit derives `operation_status`'s schema and proves it equal to the hand one (properties,
  types, enums, required, descriptions, closed at every level), plus provider-safety cells. Then:
  `tools/tests/queue_golden_tests.rs` and `operation_log_golden_tests.rs` green unchanged; the table's structural tests
  (`every_tool_in_the_table_closes_its_schema_all_the_way_down`,
  `every_declared_property_has_a_type_a_local_server_can_read`); the tools-list fixture regenerated
  (`UPDATE_SNAPSHOT=1`) with a key-order-only diff; a cell per refusal variant; `operation_status`'s no-poll cell
  unchanged.
- **DONE**: in the dev app, `queue` pauses and resumes a real copy over MCP and `operation_status` waits it out, both
  typed; goldens unchanged; the tools plan amended.

### TC2: checks that hold for every caller live in the engine

- **Scope**: `move_files_start` refuses routed writes on both ends through `first_routed`, like its delete and trash
  siblings. The window drops `reject_if_routed_over_a_parent` from `move_files` and `trash_files` once engine cells pin
  each routed kind (inside an archive, the `.git` portal, a restic view) refused by the engine alone. Then a bounded
  audit of the window's write and job commands (`commands/file_system/{write_ops,volume_copy,attributes}.rs`,
  `commands/rename.rs`, `commands/operation_log.rs`): each check that holds for every caller moves into its engine start
  with a cell, and what stays is listed with its reason in `apps/desktop/src-tauri/src/commands/DETAILS.md`.
- **Intentions**: the next door (M9a's `move_items`, and any after it) can't miss a check, by construction.
- **Landmines**: the refusal must reach the frontend as the same `WriteOperationError` variant it words today. The
  window's restic check confirms with I/O (`file_system/restic/wiring.rs`, `local_path_is_in_a_restic_view`) where
  `route_serving` fails closed on a folder it can't decide: keep a person's answer where it was (the app's seam answer
  may confirm with I/O too), or pin the new refusal. The demo's `move_files_start` takes the volume route and stays
  green (`desktop-rust-demo-wasm`).
- **Test plan**: TDD a routed move that `move_files_start` refuses alone, per kind and per side; the window's move and
  trash refusals unchanged in kind; `operations_host/backend_suites/` and `operations_host/portal_rename_tests.rs`
  green.
- **DONE**: no window write command checks anything its engine start doesn't, and the audit's list is in
  `commands/DETAILS.md`.

### TC3: progress for agents, from the same projection (with #1995)

- **Scope**: the signal `operation_status` waits on also ticks when an operation's progress publishes, throttled to the
  engine's progress interval and fed where the settled record is. A wait may end on progress, and a door that streams
  (#1995's `--wait`, MCP progress where the transport carries it) forwards each tick. The param's name is #1995's to
  settle.
- **Intentions**: live progress with no poll and no second sink.
- **Landmines**: the window's events and their order (`operations_host/terminal_effects.rs`) don't change; a tick never
  wakes a wait faster than the progress interval.
- **Test plan**: a wait woken by progress reads once per tick; the no-poll cell (a silent signal, two reads) holds; a
  throttle cell.
- **DONE**: a `cmdr` copy with `--wait` shows live progress in the dev app, with no poll.

## Invariants (the close-out review checks each)

1. No `serde_json::Value` in a typed operation's request, answer, or refusal; JSON only in the adapter.
2. Every crate tool's input schema derives from its request type (or a cell pins it there, under the fallback), is
   provider-safe, and the tools-list fixture pins its bytes.
3. A miss is an answer; a refusal is a typed variant with a `data.reason` token, ❌ never classified by its words.
4. The budget cut, the paging remainder, and spoken twins happen in `shape`; `run` returns raw values, the caller's
   page, and totals.
5. One table, one `admit`, one path door, one ask gate; no `Caller` for a person; no operation calls `admit`.
6. A check that holds for every caller lives in the engine start; every write door calls the same starts, and no door
   repeats their checks.
7. Agents' waits subscribe to a host signal fed beside the window's events: no poll, no second sink seam.
8. Window commands call their engine directly; no hot path gained a hop or a copy.
9. Converted and moved tools' goldens match their earlier commit, or a reviewed commit names each text that moved.
10. A crate tool's path fields come from its request type (from M7), and every path field passes the path door.

## For David

1. **Cut the window's migration from #2103**, keeping § 6's order and trigger. Recommended: cut.
2. **Derive tool schemas from the typed requests** (schemars, already in the lockfile), with one reviewed key-order
   rewrite of the tools-list fixture. Recommended: yes, with the hand-schema fallback.
3. **Keep the crate's name** (`cmdr-agent-tools`, no `cmdr-core`). Recommended: keep.
