# One typed core: the plan

**The problem** ([#2103](https://github.com/getcmdr/cmdr/issues/2103)): the window and the agents reach the same engines
through two doors, each with its own edge code, and an agent's write mostly rides the person's door: the pane `copy`
tool opens the window's dialog, and `mkdir` with a name round-trips through the frontend
(`apps/desktop/src-tauri/src/tools/actions/file_ops.rs`, `execute_create`). The card's idea: one typed core both doors
call, holding path checks, the initiator, and admission once.

**What reading the code found**: that core mostly exists. It's the engine crates: every door that writes calls the same
`Operations` start per verb, except move, which has two and lets the frontend pick. What differs between the doors
differs because the callers do, apart from a few decisions the window's door makes that belong to the engine or the
backend: which move engine runs, which volume a preview reads, and who started a write. So this plan makes the agent
door typed with one refusal vocabulary, gives every verb one door with its checks and routing in the engine, gets every
write's credit right in the backend, and cuts the rest of the window's migration. Verdict and criteria: § 6. Live bugs
found on the way: § 7.

**Status**: designed 2026-12-19 against `36f978107a`; review rounds 1–3 folded in (round 3: elegance and executability);
nothing built. Builds on `docs/specs/agent-access-plan.md` (umbrella
[#1213](https://github.com/getcmdr/cmdr/issues/1213)) and reshapes `docs/specs/agent-access-tools-plan.md`
([#1993](https://github.com/getcmdr/cmdr/issues/1993): M0, M1, M2, M3a, and M8a built) before its Wave 2 goes on.

## Loud rules (every milestone, every agent)

- ❌ **No `serde_json::Value` in a typed operation's request, answer, or failure.** JSON lives only in the crate's
  adapter: decoding, shaping, failure mapping, and the schema.
- **Request types and their fields are `pub(crate)` and derive only `Deserialize`, `JsonSchema`, and `Debug`**, so a
  field the operation never reads is a compiler warning. Dead-code analysis ignores a derived `Debug` (and `Clone`); a
  derived `Serialize` or `PartialEq` reads every field and silences the warning. A cell checks a request through its
  fields, ❌ never `==`.
- **A refusal's token rides `data.refusal`**, and nowhere else: one key for every door (decision and migration: § 1,
  TC1, TC1b). ❌ No token under `data.reason` or `data.outcome` in a failure.
- **One door per verb.** A verb has one public engine start that every door calls, and a check or routing choice that
  holds whoever calls lives inside it (`crates/cmdr-operations/src/routed_writes.rs` is the model). A door adds only
  what its caller needs. ❌ No new layer between a window command and the engine it calls.
- ❌ **A person is never a `Caller`.** `admit` changes only with [#1994](https://github.com/getcmdr/cmdr/issues/1994),
  which hands it a grant as data.
- **Provenance is decided in the backend** (from TC4a): who proposed, who opened a dialog, and whether a person edited a
  proposal are facts the backend holds; ❌ the frontend relays at most what the backend stamped.
- **One table, one `admit`, one path door, one ask gate, one result fitter**, as #1993's loud rules have it. The crate
  owns handlers and schemas, never the table's entries.
- **Characterize, then convert.** A converted tool's goldens pass unchanged; a text that has to move moves in its own
  reviewed commit that names it.
- **Provider-safe schemas**: a derived schema uses only the keywords today's hand schemas use (`type`, `properties`,
  `required`, `additionalProperties`, `items`, `enum`, `minimum`, `maximum`, `minItems`, `maxItems`, `description`),
  every object closed (nested too), a `type` on every property, and a flat object at the top.
- **Waits subscribe** to a host signal. ❌ No poll, ❌ no second sink seam.
- **The window's hot paths** (listing range reads, search streaming, progress events) get no new hop and no copy.
- **Every milestone updates the docs its change makes wrong**, listed in its Docs line, in the same commit as the code.
- Foreground commands only. Before each commit: `pnpm check --fast && pnpm check svelte-tests-related`,
  `pnpm check clippy`, and the Rust tests you touched; `pnpm check index-crate-isolation module-cycles` when the crate's
  dependencies change.

## What's there today (read 2026-12-19 at `36f978107a`)

- **Every door that writes calls the engine's starts**, adding only its own edge: the window's commands
  (`apps/desktop/src-tauri/src/commands/file_system/volume_copy.rs`, `write_ops.rs`, `commands/rename.rs`), the approval
  bridge ("an ORDINARY executor call": `apps/desktop/src-tauri/src/agent/suggestion_answers/bridge/mod.rs`), and the
  browser demo (174 window commands answered by name over the same engines:
  `crates/cmdr-demo/src/operations_host/commands/`, listed in `apps/desktop/src/lib/demo/engine-command-names.ts`).
  #1993's path tools will too.
- **One start per verb, except move.** Copy has one entry (`copyBetweenVolumes`). Move has two: the window's
  `move_files` command calls `move_files_start` (the same-root local engine,
  `crates/cmdr-operations/src/write_start.rs`), `move_between_volumes` calls `start_volume_move`, and the frontend picks
  with `isVolumeMove` (`apps/desktop/src/lib/file-operations/transfer/transfer-dispatch.ts`), restating the engine's
  archive predicates in TS. The two aren't equivalent: `start_volume_move`'s dispatcher
  (`crates/cmdr-operations/src/transfer/volume/move.rs`) asks "same volume?" before "both local?", so a root→root move
  takes the per-entry `Volume::rename` path (`transfer/volume/move_same.rs`, `LocalPosixVolume::rename`), which has no
  cross-device fallback, where the local engine splits same-filesystem renames from staged copies
  (`transfer/move_op/dispatch.rs`). The approval bridge moves through `start_volume_move` (§ 7, bug 1).
- **The engines take the caller as data.** Every start takes an `Initiator`, most an optional `ExpectedSources`
  (`crates/cmdr-operations/src/source_binding.rs`), and the start configs (`WriteOperationConfig`, `VolumeCopyConfig`)
  an optional `StartAnswers` (`crates/cmdr-operations/src/types/start_answers.rs`: the clash answer,
  `requires_rollbackable`). The window and the approval bridge pass no answers, so a clash parks on the person; an
  agent's start passes them and never parks. One engine path, switched by data, and
  `crates/cmdr-operations/src/approved_op_parity_tests.rs` pins it: "Nothing in the engine knows who called it".
- **Checks and routing mostly live in the engine**: the routed-write refusal ("holds the line for every other caller
  (Ask Cmdr, MCP)", `routed_writes.rs`), the home-folder guard, and repeated-source collapsing. **The gaps are in the
  window's door**: `move_files_start` has no routed refusal, so the `move_files` command makes it (`write_ops.rs`,
  `local_transfer_request` → `reject_if_routed_over_a_parent`); `trash_files` makes that check twice, in the command and
  in `trash_files_start`; and the scan preview's routing (an archive or `.git` source read through its routed volume,
  the fix for a 0-file preview) is the command's `scan_preview_source_volume`, which the demo lacks (it passes `None`).
- **Provenance is part relayed, part guessed.** The window's write commands take an `initiator` the webview supplies
  (`write_ops.rs`, `volume_copy.rs`, `commands/rename.rs`, `commands/file_system/attributes.rs`,
  `commands/operation_log.rs`, `commands/sync.rs`); an agent-started dialog or round trip relays what `ToolCtx::stamp`
  put on its payload (`tools/actions/file_ops.rs`), and the guarded dialog's line words itself from it
  (`apps/desktop/src/lib/ui/started-elsewhere-guard.ts`). The approval bridge credits `Initiator::Agent` whoever
  proposed (`bridge/mod.rs`; `bulk_rename_initiator` in `commands/agent/bulk_rename.rs` knows only `Agent` and
  `AgentEdited`), though outside clients may propose (`Propose` is allowed for them in `tools/policy.rs`).
  `route_archive_move_out` takes no initiator at all (`crates/cmdr-operations/src/archive_edit/move_out.rs`). A sync's
  `agentEdited` is a touched flag in TS (`apps/desktop/src/lib/sync/sync-state.svelte.ts`), set by a preset load even
  when nothing ends up changed, and a preset that moves a folder opens a new session.
- **Path reading is one resolver, the caller as data**: `cmdr_fs::typed_path::TypedBy` (`Person` for the transfer box
  and Go to, `PersonViaCommandLine` for a deep link, `Agent` for tools). The window reads pane paths at
  `apps/desktop/src-tauri/src/wire_path.rs`, where a pane's `..` is a sender bug; agents at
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
  `ListDirResult` out). `operations_list`'s `initiator` filter lists three of the journal's four initiators: no
  `agentEdited` (`crates/cmdr-operation-log/src/types.rs`; [#2106](https://github.com/getcmdr/cmdr/issues/2106)).
- **Refusal tokens ride four keys.** `data.refusal` carries most (about 40 sites): the ask gate's answers and re-check
  (`tools/ask.rs`, `ask_plans.rs`), two of `policy::Refusal`'s three tokens, the pane round trips' relayed tokens
  (`tools/actions/mod.rs`), rollback's (`actions/operation_log.rs`), and the sensitive read's `protected`
  (`resources/read_tool.rs`). `data.reason` carries about 20: `directModeOff` (the third policy token, so one enum
  splits across two keys in `policy::Refusal::into_error`, while `tools/meta.rs` and `agent/tool_gate.rs` put all three
  under `refusal`), the path door's (`agent_path.rs`), `folderStalled`, `volumeNotFound`, `cloudAiNotAllowed`,
  `managedByOrganization`, multi-rename's, and `cmdr mcp`'s shipped `Unreachable` set
  (`crates/cmdr-cli/src/unreachable.rs`, documented in `docs/tooling/mcp.md`). `data.outcome` carries
  `resolve_conflict`'s, `unlock`'s, and `quit`'s refusals in snake_case and `eject`'s in its `EjectError` serde tags
  (`actions/eject.rs`), beside `outcome: "unknown"` (`ToolError::outcome_unknown`, `actions/mod.rs`), which isn't a
  refusal (the write may have run). The crate's `ToolFailure` answers `data.unavailable`
  (`crates/cmdr-agent-tools/src/ctx.rs`), and the five job tools refuse with `invalid_params(message)` and `data: null`
  (pinned by `tools/tests/queue_golden_tests.rs` and `operation_log_golden_tests.rs`). Some refusals have typed data and
  no token at all (`blockingDialog`, the schema gate's property lists, multi-rename's `specError`). Readers:
  `mcp/handler.rs::error_token` tries `refusal`, `reason`, then `outcome`; `tool_gate::error_content` and `call_verdict`
  read `refusal`; `nav.rs::folder_stalled` reads `reason`; and `tool_gate::is_about_the_params` (whether Ask Cmdr hands
  the model the schema) reads "`INVALID_PARAMS` with no `data`", so a typed token on a params refusal would silently
  stop the schema hand-off. Not refusals: the sentence `reason` in answer rows that already carry the token in `refusal`
  (`meta.rs`'s `unavailable`, tool_gate's refused-tool row), memory's `Ok { saved: false, refused }` (an answer the rail
  stores and reads back by token, `crates/cmdr-agent-memory/src/refusal.rs`), and `dialog_confirm`'s frontend reply
  `reason` (internal IPC that becomes the message).
- **Streams.** Jobs: the window gets every event through `TauriEventSink`
  (`apps/desktop/src-tauri/src/operations_host/sinks.rs`); agents get the engine's snapshot plus `SettledOps`' watch,
  fed beside it (`operations_host/terminal_effects.rs`). Listing: a pane's listing is a session
  (`commands/file_system/listing.rs` over `cmdr_listing::Listings`); `list_dir` is a page query (the index first, else
  one bounded read through `cmdr_listing::entries_as_stored`, capped at 10,000 entries: `tools/read/listing/live.rs`),
  sorted by byte order (`tools/read/listing.rs`, `sort_and_page`) where panes sort through `cmdr-collation`
  ([#2107](https://github.com/getcmdr/cmdr/issues/2107)). Search: both through the app's `search/` host.
- **Dependencies**: `schemars` 1.2.1 (pulled in by `rmcp`) and `serde_path_to_error` 0.1.20 are already in `Cargo.lock`.
  Both are alive: schemars' latest stable is 1.2.3 (2026-10-12), and 0.1.20 is serde_path_to_error's latest (2025-09-15)
  (crates.io, read 2026-12-19). Strict tool schemas stay off for every provider
  (`apps/desktop/src-tauri/src/agent/llm/types.rs`), and the per-provider live smokes live in
  `apps/desktop/src-tauri/src/ai/smoke_providers.rs`.

## The decisions

### 1. The unit: a typed operation behind each tool, in `cmdr-agent-tools`

An operation is one caller-facing verb over explicit places: a typed request, a typed answer, typed failures, and a run
over the host's seams. Only its `shape` knows the wire.

**A trait, not a macro**: the associated types give the adapter one generic `json::run::<T>` that reads every part
typed, the signature stays visible to readers and codegraph, and a compile error points at the tool's own code. A macro
would save one three-line `pub fn` per tool and hide the rest. Static dispatch only, so no `async_trait` and no `dyn`.

```rust
// All crate-private: the public surface stays one handler fn and one schema fn per tool.
pub(crate) trait Tool {
    /// What the caller asked, its page included. Its derived schema is the tool's input schema.
    type Request: DeserializeOwned + JsonSchema;
    /// What it found or did: raw values, no spoken twins, no budget cut. A miss is an answer.
    type Answer;
    /// What only this tool refuses; `NoRefusal` for a tool with none.
    type Refusal: WireRefusal;
    /// The operation. `+ Send`, so the table's boxed handler future stays `Send`.
    fn run(host: &Host, call: &CallCtx, request: Self::Request)
        -> impl Future<Output = Result<Self::Answer, Failure<Self::Refusal>>> + Send;
    /// The adapter's half: the answer as a model reads it, fitted to the budget, numbers spoken.
    fn shape(answer: Self::Answer, budget: usize) -> Value;
}

/// A tool's own refusal, serialized internally tagged (`#[serde(tag = "refusal")]`): the variant's
/// camelCase name is `data.refusal`, its fields are `data`'s other keys. Always JSON-RPC -32602
/// (invalid params): a tool refuses what the caller asked.
pub(crate) trait WireRefusal: Serialize + Sized {
    /// The sentence a model reads (`message`). A converted tool keeps today's words verbatim.
    fn message(&self) -> String;
    /// One value of every variant: the per-variant cells and `refusal_tokens()` read it.
    fn every_variant() -> Vec<Self>;
}

/// The refusal of a tool that has none of its own.
pub(crate) enum NoRefusal {}

/// What any operation can fail with besides its own refusals.
pub(crate) enum Failure<R> {
    /// -32602, `data` from `R`.
    Tool(R),
    /// -32602, `refusal: "invalidParams"` with `field`, `got`, `takes`: a check past decoding (a range, a pairing).
    /// `takes: None` reads the field's schema; the adapter fills `got` from the params.
    InvalidParam { field: &'static str, takes: Option<&'static str> },
    /// -32603, `refusal: "unavailable"` with `seam`: this host didn't supply what the tool reads.
    Unavailable(&'static str),
    /// -32603, `data: null`: something on the host's side broke. Not a refusal, so no token.
    Internal(String),
}
```

The sample, `queue` (`jobs/queue.rs`; its sentences stay byte for byte):

```rust
#[derive(Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct QueueRequest {
    /// (The hand schema's `action` description, verbatim; each variant's doc joins it.)
    pub(crate) action: QueueAction,
    /// Operation to act on (required for pause / resume / cancel / … unless operationIds is given).
    pub(crate) operation_id: Option<String>,
    /// For cancel only: several operations to cancel at once.
    #[schemars(length(min = 1))]
    pub(crate) operation_ids: Option<Vec<String>>,
}

#[derive(Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "snake_case")] // today's tokens: `pause_all`, `continue_without_gone`
pub(crate) enum QueueAction { Pause, Resume, Cancel, ContinueWithoutGone, SkipLocked, PauseAll, ResumeAll }

#[derive(Serialize, Debug)]
#[serde(tag = "refusal", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum QueueRefusal {
    NotRunning { operation_id: String },        // pause, `PauseOutcome::NotApplicable`
    NotPaused { operation_id: String },         // resume, `PauseOutcome::NotApplicable`
    NotAsking { operation_id: String, question: Question }, // `sourcesGone` | `lockedSources`
    NotControllable { operation_id: String },   // not queued, running, or paused (it may be journaled)
    SettledMeanwhile { operation_id: String },  // it settled before the answer arrived
}

struct Queue;
impl Tool for Queue {
    type Request = QueueRequest;
    type Answer = QueueOutcome; // the manager's typed outcome per action; `shape` words "OK: …"
    type Refusal = QueueRefusal;
    // run: match on `action`; a by-id action without `operationId`, or with "" (which decodes fine as a
    // `String`, and `minLength` isn't an allowed keyword), is
    // `Failure::InvalidParam { field: "operationId", takes: Some("an operation id for that action") }`;
    // an empty `operationIds` is `Failure::InvalidParam { field: "operationIds", takes: None }`.
}

pub async fn queue(host: &Host, ctx: &CallCtx, params: &Value) -> ToolAnswer {
    json::run::<Queue>(host, ctx, params).await
}
```

`queue_move_locked` shares `QueueRefusal`; `operations_get` refuses `unknownOperation`, meaning "no journal row with
this id" as rollback's token does today (its journal miss stays a refusal, as today, so its golden holds), which is why
`queue`'s "not live" is a token of its own, `notControllable` (`resolve_conflict`'s snake_case `unknown_operation` keeps
its engine spelling and its "not live" meaning; the token list's docs say both); an empty `operationId` on
`operations_get` and `operation_status` is `Failure::InvalidParam` in `run`, as on `queue`; `operations_list` and
`operation_status` refuse nothing of their own (`NoRefusal`: an unknown id is `operation_status`'s `state: unknown`
answer). One constant bounds `operation_status`'s wait in both the schema and the check,
`const MAX_WAIT_SECONDS: u64 = 55` (`jobs/status.rs`): `#[schemars(range(max = MAX_WAIT_SECONDS))]` on
`wait_seconds: Option<u64>` (schemars 1.x takes an expression there; else a `schema_with` fn reading the constant), and
`run` answers `Failure::InvalidParam { field: "waitSeconds", takes: None }` past it, so the schema's `maximum: 55` and
the refusal's "a whole number from 0 to 55" come from one number.

- **Decoding** is the adapter's, after the app's schema gate. A failure names its field from the deserializer's path
  (`serde_path_to_error`), the value it got from the params at that path, and what the field takes from its schema, as
  `refusal: "invalidParams"` with `field`, `got`, and `takes`, worded "'{field}' takes {takes}; got {got}."; a field
  that was absent omits `got` and reads "got nothing". ❌ Never a reading of serde's message. A clamp stays a clamp: a
  field the hand parser clamped (`jobs/log.rs`, `parse_limit`) decodes wide and clamps in `run`, where a narrow type
  would start refusing.
- **The schema is derived** through a transform that keeps only the allowed keywords: subschemas inlined, every object
  closed down to the leaves (schemars closes only a `deny_unknown_fields` struct), an `Option` as its inner type (and
  not required), a documented enum's `oneOf` of `const`s folded into one `enum` with the variants' docs moved into the
  field's description, and `default`, `format`, `title`, and `$schema` dropped. A request's enums are the tool's own
  types, ❌ never an engine type, so a contract changes only on purpose (`operations_list`'s `initiator` filter gains
  `agentEdited` in TC1 as a named decision, [#2106](https://github.com/getcmdr/cmdr/issues/2106); a derive from
  `Initiator` would have made it silently); their wire tokens keep today's spelling, `queue`'s snake_case ones included.
  Fallback, if TC1 shows the derive can't do this: the hand schema stays and a cell pins it to the type (properties,
  types, enums, required).
- **Failures map once**, in the adapter, onto `ToolFailure`: the token to `data.refusal`, the variant's fields beside
  it, the sentence to `message`. `Internal` keeps `data: null`.
- **The refusal key: `data.refusal`, for every door.** Why this key: it already carries most tokens (about 40 sites to
  about 20), every in-app branch but one reads it (`tool_gate`, `call_verdict`), the ask gate's contract in
  `tools/DETAILS.md` names it, and it holds only tokens, while `reason` is also a sentence (tool_gate's unknown-tool
  row, `meta.rs`'s rows, `dialog_confirm`'s reply) and an answer field (`connect_to_server`'s `reason`,
  `nothing_to_suggest`'s argument), so a reader can't tell a token from prose by its key. What happens to the rest:
  - `data.unavailable` becomes `refusal: "unavailable"` with `seam`, in TC1 (it's the shared `Failure`, and only the
    crate's own cells pin it: `jobs/log/tests.rs`, `jobs/status/tests.rs`).
  - Every token on `data.reason`, the refusal tokens on `data.outcome` (spelling unchanged: `resolve_conflict`'s mirror
    the engine's serde names), `cmdr mcp`'s `Unreachable`, and the tokenless refusals (`blockingDialog` gains
    `refusal: "dialogOpen"`, the schema gate `invalidParams`, `specError` `invalidSpec`, each keeping its facts) move in
    TC1b, before Wave 2's next tool moves, so no moved tool's goldens change twice.
  - `read_tool`'s `protected` keeps `refusal` and renames its sub-kind `reason: "privateKey"` to `kind` (TC1b).
  - Never: `outcome: "unknown"` (`ToolError::outcome_unknown`'s marker, not a refusal; `ToolError::outcome_is_unknown`
    reads it), the answer rows' sentence `reason` (answers, with the token already under `refusal`), memory's `refused`
    (an answer whose stored rail rows `MemoryRefusalKind::from_token` reads back, so a rename breaks history), and
    `dialog_confirm`'s frontend `reason` (internal IPC, not agent wire).
  - An untyped app handler's `invalid_params(message)` with no `data` keeps meaning "your params" to
    `is_about_the_params` until its tool goes typed; ❌ a typed tool never answers one.
- **One vocabulary, one list**: `apps/desktop/src-tauri/src/tools/refusal_tokens.rs` holds every token as a documented
  `RefusalToken` constant (its doc is the token's one meaning) plus `ALL`. A cell in the app checks that every token a
  typed set produces is listed (the crate's, through `cmdr_agent_tools::refusal_tokens()`, plus `policy::Refusal`'s, the
  path door's, and the ask gate's) and that `ALL` is sorted and unique, so a token means one thing everywhere; from TC1b
  the app builds a refusal only through `ToolError::refused(RefusalToken)`. The CLI
  ([#1995](https://github.com/getcmdr/cmdr/issues/1995)) maps that set to exit codes.
- **The app's pane tools keep their shape**: they drive the window (acks, round trips), and nothing here needs them
  typed. Their refusals move key in TC1b, nothing else.
- **Why this is the unit**: the input contract gets one definition, so a declared but ignored param becomes a compiler
  warning (the same silent wrong zero the schema gate exists to stop); failures become a vocabulary three doors read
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
  (every event, unchanged) and the agents' settled record with its watch (M2). Live progress for agents comes from the
  same projection, and it's [#1995](https://github.com/getcmdr/cmdr/issues/1995)'s feature (the wait its commands have),
  scoped on that card. One stream type isn't the goal: the window draws per-event detail (a clash to answer, an item
  done), an agent wants state and progress, and both read the same events, so they can't disagree.
- **Listing**: one model, `cmdr-listing`. The pane's session stays as it is (`start`, `file_range` over 200,000 rows,
  diffs), with no layer and no copy. An agent's page stays a bounded query over the same engine read. ❌ An agent never
  opens a pane session: a session brings watchers, a cache entry, diffs, and a navigation's side effects
  (`list_directory_start_streaming` notes foreground activity, tries the SMB pane upgrade, and announces the folder).
  What the two should share and don't is the name order (§ 5, #2107).
- **Search**: one model, `cmdr-search` behind the app's `search/` host. The window streams, an agent collects within a
  deadline, and #1993's M4 moves the agent's half. No change.

### 3. The caller axis: data at the engine and in `CallCtx`

- **At the engine** (built): `StartAnswers` (answer clashes at start, and under a grant do nothing beyond undo),
  `ExpectedSources` (hold the operation to what was shown or agreed), and `Initiator` (who's credited). A person's
  dialog passes neither of the first two; an agent's start passes both. The parity cells keep the engine blind to
  everything else.
- **At the agent door**: `admit(caller, access)` decides before an operation runs. The operation reads `CallCtx`
  (`initiator`, `cancel`, `started`, `agreed`, and #1994's grant scope): it starts from `agreed` when a person said yes
  and plans from the request otherwise, and under a grant it checks both ends against the grant's places. ❌ No
  operation calls `admit` or asks who's calling.
- **A person's interactive pieces** (the scan preview, the conflict scan, a live "replace?") are the window's flows over
  engine calls. An agent's preview is `dryRun`, and its answer to a clash is `onConflict` at start.
- **Provenance is decided where the facts are.** For an agent's own call the backend credits `Caller::initiator()`, as
  today. A proposal records who proposed it, and its approval credits that (TC4a). Whether a person changed an agent's
  proposal is the backend session's call, from the plan against the proposal (TC4a). For a dialog or round trip an agent
  opened, the frontend relays the backend's stamp until #1994 seals it (TC4b); a window command given no stamp credits
  the person.
- **Why a person isn't a caller**: every person cell of `admit` would say Allow. The window's guard is the person
  (dialogs, the started-elsewhere guard), and an approved proposal runs with the person's authority
  (`docs/design-principles.md`, "An approved action is the user's own") while the journal still credits who proposed it.
  A rule that binds a person too, such as an organization's, holds for every caller, so it belongs in the engine.
- **`admit` stays in the app** until a host without the app needs it
  ([#1997](https://github.com/getcmdr/cmdr/issues/1997)). It's pure, so it moves with the table then, unchanged.

### 4. The adapters

- **The window's**: today's Tauri commands, carrying the engines' specta types, so `bindings.ts` and
  `src/lib/tauri-commands/` keep their shape. The contract is `apps/desktop/src-tauri/src/commands/CLAUDE.md`'s: read
  the window's wire, add what only the window needs (the webview sink, the drop and cut claims, foreground notes, IPC
  reply deadlines), and call the verb's one engine start. Choosing an engine or a volume leaves the window's door (TC2a,
  TC2b), and so do provenance decisions (TC4a). A crate type that ever crosses to the window derives `specta::Type` in
  the crate, as `Location` does; ❌ never a mirror type in the app.
- **The JSON adapter** (MCP, Ask Cmdr, `cmdr <verb>`): the table, `admit`, the schema gate, the path door, and the ask
  gate stay in the app; then the crate's per-tool adapter decodes, runs, shapes, and maps failures. Paging belongs to
  the request (`offset`, `limit`, and `total` in the answer); the token budget belongs to the edge.
- **Ask Cmdr** is the same table's in-process client (`agent/tool_gate.rs` → `execute_tool`), and its results stay JSON
  (provider replay, the rail). `propose_rename_plan` keeps its own route. Whether a refusal is about the params, so the
  model gets the schema back, reads `refusal: "invalidParams"` (from TC1), with today's no-`data` rule kept for untyped
  handlers.
- **The CLI** (#1995) reads the derived schemas and the `data.refusal` tokens; `cmdr` stays thin and never links the
  crate.

### 5. What changes in #1993

- **Built**: M1's place vocabulary and M3a's `DiskAccess` stay as they are; `LocationInput` and the miss types are
  already the typed words the write requests use. M8a stays: it's § 3's engine half. M0's and M2's tools (`queue`,
  `queue_move_locked`, `operations_list`, `operations_get`, `operation_status`) convert in TC1, while `Host`, the seams,
  `CallCtx`, `ToolFailure`, and the `host_params` arm stay.
- **Moves to come** (M3b `list_dir`, M4 `search`, M6 `about_item`), after TC1b: characterize and move as planned, with a
  typed request and failures; each keeps the answer types it has (`ListDirResult`) and its shaping, so goldens hold byte
  for byte. M3b: `list_dir` sorts names by byte order where panes use `cmdr-collation`; leave that in the move and align
  it after, as its own reviewed answer change ([#2107](https://github.com/getcmdr/cmdr/issues/2107)).
- **New tools** (M5, M7, M8b2, M8c, M9a, M9b, M10b): typed from the start. M7: a request type marks its path fields by
  type (read, write target, write source), and the crate answers `agent_path::fields` for its own tools from them, so a
  path field the door misses can't exist (#1993's `destination` landmine); `PATH_SHAPED` stays the net for the app's
  tools. M7's creates map the engine's typed refusal (`create_directory_managed_as`'s `MutationError`), ❌ never a hand
  name check like the pane `mkdir`'s (`tools/actions/file_ops.rs`), which words the same rule differently; M7 owns that
  pane check's fate. M8b1: the sensitive gate's refusals (`protected`, `changedWhileAsking`, `destinationChanged`) are
  `WireRefusal` variants, so they keep riding `data.refusal`, as `tools/DETAILS.md` § The human gate has them today.
- **Order**: TC1b before M3b; M9a and M10a run after TC2a (M9a needs the one move start; M10a edits the same move
  engines TC2a reorders); M10b runs after TC4a (rollback's credit); #1994 after TC4a, designing TC4b with its grant
  record.
- **The tools plan's text** (its handler-shape loud rule and § 3's code block) names the typed unit; TC1 amends it.

### 6. Verdict: split, with the window's share in

The card's promise, both doors reaching the engines through the same operations, already holds one layer down for every
verb but move. So the engines stay the core, the agent door goes typed, and the window takes the share that's a clear
win on its own.

**In, from the window's side, and why**:

- **One door per verb (TC2a, TC2b).** Move's second entry, the frontend's `isVolumeMove`, and the command's duplicate
  routed checks go, after the engine's dispatcher sends every both-local move to the local engine; the preview's routing
  moves into the engine. The frontend stops making a decision the engine already makes, the bridge's cross-device bug
  and the routed-write gap leave with the paths that had them, the demo gets the preview fix, and the code shrinks.
- **Credit decided in the backend (TC4a).** Proposals remember who proposed them, a move out of an archive carries its
  caller, and a sync's `agentEdited` comes from its session. "The initiator, once" is the card's own goal, and three of
  the four fixes are live bugs (§ 7).

**Designed with #1994 (TC4b)**: a sealed stamp the webview can carry and not change, so who opened a dialog, and later
which agent, never rides it as plain data. It earns its keep when the relayed fact becomes an identity.

**Still cut, behind the #1998 trigger**: a core layer between commands and engines, `admit` for a person, and moving job
control, the remaining writes, search, and listing behind a typed core API.

Judged by:

- **Fewer concepts**: the full migration adds two (a core facade over the engines' own calls, and a person caller that
  always gets Allow). TC2 and TC4a take two kinds of decision out of the window's door (engine routing, provenance).
  TC1b turns four refusal keys and a no-`data` convention into one key. TC1 adds five, counted honestly: the `Tool`
  trait, `Failure<R>`, `WireRefusal` (with `NoRefusal`), the schema transform, and the token list with its cell (one new
  public fn, `refusal_tokens()`, so the crate's ceiling rises by one). Per tool it removes the hand schema (the second
  definition) and the hand parser (`parse_limit`, `parse_offset`, `parse_enum_param`, `parse_name_filter`,
  `required_operation_id`, `wait_param`, `queue`'s action match). On five tools that's about even in lines and a net add
  in concepts; it pays across Wave 2's ten-plus new and moved tools, each typed for free. If Wave 2 stopped, TC1
  wouldn't pay for itself.
- **One admission rule**: already true; nothing here changes it, since a person has nothing to admit.
- **Testability**: the full migration adds nothing (commands already test without Tauri). The agent half gives typed
  values and a failure vocabulary tests can enumerate (`every_variant`); TC2a replaces two move starts with one.
- **A narrower window contract for [#1998](https://github.com/getcmdr/cmdr/issues/1998)**: its cheaper route is
  [#2099](https://github.com/getcmdr/cmdr/issues/2099)'s forwarding, which runs the same commands in the core's process;
  what that route needs is each command marked native or core, a list that costs no migration. TC2 and TC4a narrow the
  contract anyway: the window sends what a person picked, and the backend decides the rest.
- **Performance**: neutral. After TC2a a plain local move runs the local engine through either entry; the full
  migration's one risk, the listing hot path, goes with the cut.
- **Line count**: the card guessed a 1,000–3,000 cut for the full migration. Sampled across copy, move, trash, create,
  and pause, the edge around each engine call is window-only on one side (wire reading, IPC reply deadlines, the webview
  sink, claims) and agent-only on the other, so a shared layer would cut close to nothing and add a request type per
  operation. TC2 is net negative; the agent half comes out about even, its win being correctness.
- **Bugs removed**: schema-against-parse drift and a path field the door misses become unrepresentable (TC1, M7); a
  token under the wrong key can't be built (TC1b); TC2a fixes the bridge's cross-device move and deletes the entry with
  the routed-write gap before M9a reaches either; TC4a fixes three credit bugs.

**Costs and risks**: five agents (TC1, TC1b, TC2a, TC2b, TC4a) plus review rounds, against the card's 19–25; the
derive's output (a reviewed content diff, the fallback ready); goldens' key order; TC1b's contract change on `cmdr mcp`,
which ships (`Unreachable` moves from `data.reason` to `data.refusal`; release notes say so); TC2a's reordered
dispatcher, which every local move through `start_volume_move` takes (characterized first, per kind and side); TC4a's
per-flow credit, pinned per command.

**What would make it a no** (each checked by the milestone's own cells or bench):

- **TC1's derive**: a provider's live smoke (`ai/smoke_providers.rs`) refuses a derived schema, and one transform commit
  doesn't make it pass. Then the fallback: the hand schemas stay, each pinned to its request type by a cell, and the
  typed request and failures go on.
- **TC1's unit**: after declaring fields in the goldens' order, any golden byte under `ok` differs, or a refusal's
  `message` differs outside the refusal commit's named set. Then stop: revert to TC1's first commit and keep JSON
  handlers.
- **TC2a**: on the dev Mac in a release build, 20 runs each through `move_files` and through `move_between_volumes` of a
  10,000-file same-filesystem move and a 1,000-file cross-filesystem move: the new entry's median `StartClock` "since
  the start" at the start's last lap exceeds the old one's by more than 10%, or the journal rows (operation and item
  rows, ids and times aside) or the event sequence (event names and item counts, in order) differ beyond what step 1's
  cells name (real lanes and sides, the Retry recipe). Then keep `move_files` and fix only the bridge's dispatch.
- **TC4a**: a flow turns up whose credit only the frontend can know (none found: every edit to a sync's review reaches
  its backend session through `sync_set_action` and its siblings, and a preset re-open can hand the session's record
  on).

**The rest of the window comes back only on a trigger**: #1998 picks the engine-by-engine split (its option c) because
#2099's forwarding fails on a hot path. A later plan then expands this order, smallest surface first: W1 job control and
the operation event stream (every write hands job control an id, so the stream comes first, ahead of the card's order),
W2 the remaining writes with their previews and probes, W3 search, and W4 listing, behind a gate that a 200,000-row
scroll benchmark doesn't move. A window feature that wants an agent-shaped answer (the transfer dialog showing
`plan_reversibility`'s verdict, say) calls the engine from its command, with no migration. Apart from this card: a
host-neutral command layer would let the browser demo stop mirroring 174 commands, a parity card if that mirror's drift
starts to bite (it has drifted already: § 7, bug 5).

**The card's open questions**: 1, a person's admission: nothing to decide (§ 3). 2, where the core lives: it's the
engines, and the typed agent operations live in `cmdr-agent-tools` (§ 1). 3, reshape #1993 now: yes, before Wave 2, so
no tool moves twice (§ 5). 4, measure the cut: sampled above. The explainer's extras: a drop claim stays in the window's
command (§ 4), listing stays put (§ 2), and one stream type isn't needed (§ 2).

### 7. Live bugs found while planning (the shipped macOS app, read 2026-12-19)

Each was verified by reading the code; the fixing milestone's first cell proves it before the fix.

1. **An approved agent move between two filesystems under the boot volume fails instead of copying.** The bridge's
   `start_volume_move` takes the same-volume rename path, which has no cross-device fallback (§ What's there today).
   Rare on macOS (a mount inside the boot volume that Cmdr doesn't list as its own volume, such as a FUSE mount in the
   home folder); common on Linux, which isn't shipped. Fixed by TC2a.
2. **An outside client's approved proposal is credited to Ask Cmdr** (`agent` where it should be `aiClient`): the bridge
   hard-codes `Initiator::Agent`. Reachable only with the MCP server on (a developer setting, off by default in release
   builds). Fixed by TC4a.
3. **A move out of an archive can't credit an agent**: no initiator reaches `route_archive_move_out`, so an agent-opened
   move out of a zip can't journal as the agent's. Fixed by TC4a, whose first cell pins what it journals today.
4. **A sync loaded from a preset journals `agentEdited` even when the plan ends up as proposed**: the flag records a
   touch, not a change. Fixed by TC4a.
5. **The browser demo doesn't resolve a typed `..` in the transfer box**: its copy hands the box's text to the engine as
   typed, where the desktop resolves it first (`crates/cmdr-demo/src/operations_host/commands/transfers.rs` against
   `commands/file_system/volume_copy.rs`). Not fixed here: [#2105](https://github.com/getcmdr/cmdr/issues/2105).
6. **`operations_list` can't filter for `agentEdited` operations**: its schema offers three of the journal's four
   initiators. Fixed in TC1 ([#2106](https://github.com/getcmdr/cmdr/issues/2106)).

Not bugs, but they change in TC2a: a read-only refusal names the route's root and device on the routed path and the item
with no device on `move_files`, so a person's words depend on the entry the frontend picked. `policy::Refusal` splits
its own three tokens across two keys (§ What's there today); TC1b ends that.

## Milestones

TC1 before #1993's Wave 2 goes on; TC1b before M3b; TC2a before M9a and M10a; TC2b before M9a; TC4a before M10b and
#1994; TC4b inside #1994's design. Agent progress (once TC3 here) is #1995's, scoped in
[its comment](https://github.com/getcmdr/cmdr/issues/1995#issuecomment-7867134805).

### TC1: the typed tool, proven on the five built job tools

- **Scope**: `schemars` (the lockfile's 1.x, already older than three days; `cargo deny check`) and
  `serde_path_to_error` in the crate. The unit (`Tool`, `WireRefusal`, `NoRefusal`, `Failure`) and the adapter
  (`src/json.rs`: decode, run, shape, failure mapping, the derive and its transform). Convert `queue` and
  `queue_move_locked` (`jobs/queue.rs`), `operations_list` and `operations_get` (`jobs/log.rs`), and `operation_status`
  (`jobs/status.rs`) with § 1's variants; their five `schemas.rs` functions become derived. `ToolFailure::unavailable`
  answers `refusal: "unavailable"`. The token list (`tools/refusal_tokens.rs`) and its cell in the app, with
  `cmdr_agent_tools::refusal_tokens()`. `tool_gate::is_about_the_params` also reads `invalidParams`.
- **Commits, in order**:
  1. Deps, the adapter, and the transform; `operation_status`'s schema derived and proved equal to the hand one (its
     `waitSeconds` is an unsigned `Option`, the two shapes schemars spells differently), plus a cell that every derived
     schema uses only the allowed keywords. This is the commit a TC1 "no" reverts to.
  2. The token list at its baseline: today's tokens on every key, each constant's doc naming the key it rides until
     TC1b, and the cell over the typed sets that exist (`policy::Refusal`, the path door, the ask gate).
  3. The five tools converted, goldens unchanged. To hold them, this commit carries a temporary map in the adapter from
     each decode or `InvalidParam` field to its old sentence, answered with `data: null`, and maps every refusal to
     `data: null`; commit 4 deletes the map.
  4. **The refusal commit** (named, reviewed line by line): every refusal of the five tools gains its `data.refusal`
     token and fields (`notRunning`, `notPaused`, `notAsking`, `notControllable`, `settledMeanwhile`,
     `unknownOperation`, `invalidParams`, `unavailable`), and the bad-value refusals become the decode failure:
     `queue`'s `action must be 'pause', … (got '{other}')`, `Invalid value for 'kind'`,
     `'operationIds' must be an array of strings` and its empty twin, `This action requires an 'operationId' parameter`,
     `Missing 'operationId' parameter` for an empty id (`jobs/log.rs`, pinned by `operation_log_golden_tests.rs` and
     `jobs/status/tests.rs`), `nameMatch must be 'exact' or 'prefix'`,
     `'waitSeconds' must be a whole number from 0 to 55`, and the non-integer `limit` and `offset` refusals. Every other
     `message` stays byte for byte. **Ask Cmdr's schema hand-off changes here, named**: all five tools are deferred
     (`Load::Deferred` in `tools/table.rs`) and refuse with no `data` today, so every refusal of theirs (`notRunning`,
     an unknown id, …) re-hands the model the schema; after this commit only `invalidParams` does. `is_about_the_params`
     reads `invalidParams`, with two cells: a decode failure hands the schema back, and a `Failure::Tool` refusal
     doesn't.
  5. `agentEdited` in `operations_list`'s `initiator` filter, with a cell (#2106).
- **Intentions**: prove the unit where goldens show every byte. The app's table, `host_params`, and `hosted/` don't
  change; the crate's surface gains `refusal_tokens()` alone.
- **Landmines**:
  - `queue` stays one flat object (an `action` enum with per-variant snake_case renames, and optional ids checked in
    `run`): a serde-tagged enum derives a top-level `oneOf`, which Anthropic refuses.
  - Under the app's `preserve_order`, a typed answer serializes in field order, so declare fields in the goldens' order,
    quirks included (`operations_list` rows lead with `devSummary`: `crates/cmdr-agent-tools/DETAILS.md` § The job
    reads). A refusal's tag comes first, then its fields in declaration order. The crate's own build has no
    `preserve_order`, so its cells compare values, ❌ never text.
  - ❌ Never keep an old bad-value sentence by decoding the field as a string, which drops its `enum` from the schema.
    `limit` keeps clamping past 1,000.
  - The derived schemas differ from the hand ones in content (an added `minimum: 0` on an unsigned field, `minItems: 1`
    on `operationIds`), so the fixture diff is reviewed line by line, each change named in the commit; ❌ none may
    loosen a contract, and `agentEdited` is the one widening, in its own commit. A request field's doc comment is text a
    model reads.
- **Test plan**: commit 1's two cells; `tools/tests/queue_golden_tests.rs` and `operation_log_golden_tests.rs` green,
  changed only by the refusal commit; the crate's `jobs/log/tests.rs` and `jobs/status/tests.rs` `unavailable` cells
  moved to `refusal`; the table's structural tests (`every_tool_in_the_table_closes_its_schema_all_the_way_down`,
  `every_declared_property_has_a_type_a_local_server_can_read`); the tools-list fixture regenerated
  (`UPDATE_SNAPSHOT=1`) with its diff reviewed; a cell per `every_variant` value (token, fields, sentence); the token
  cell; the schema hand-off cell; `operation_status`'s no-poll cell unchanged.
- **Docs**: `crates/cmdr-agent-tools/CLAUDE.md` (the handler must-know becomes the typed unit; module map gains
  `json.rs`; "❌ A moved tool's texts don't move a byte" gains "outside a named, reviewed commit") and `DETAILS.md` (the
  unit, the adapter, the transform, the fallback, the refusal key, and § The public surface's raised ceiling with its
  reason); `ctx.rs`'s `ToolFailure::unavailable` doc; `schemas.rs`'s module doc (derived, not authored);
  `apps/desktop/src-tauri/src/tools/DETAILS.md` § Adding a tool and a short § Refusal tokens pointing at
  `refusal_tokens.rs`, plus § Lazy loading's no-`data` rule for the schema hand-off (now also `invalidParams`);
  `agent/tool_gate.rs`'s `is_about_the_params` doc; the tools plan per § 5, its loud rule that a moved tool's texts
  don't move included (commit 4 moves some, named).
- **DONE**: in the dev app, `queue` pauses and resumes a real copy over MCP and `operation_status` waits it out, both
  typed; one live smoke per provider sends a derived schema and gets a tool call back; the tools plan amended.

### TC1b: one refusal key, every door

- **Scope**: `ToolError::refused(RefusalToken)` (with a `fact(key, value)` builder) becomes the one way the app builds a
  refusal, writing `data.refusal`; once nothing else writes either key, `with_data` debug-asserts it carries no
  `refusal` or `reason` key. Moved onto it:
  - the writers already on `data.refusal` (wire unchanged): `ask.rs` (three), `ask_plans.rs` (six), `actions/mod.rs`
    (two), `actions/dialog_confirm.rs`, `actions/dialogs.rs`, `actions/operation_log.rs`, `resources/read_tool.rs`, and
    `policy.rs`'s two; frontend-relayed tokens (round trips, `dialog_confirm`) through `RefusalToken::from_wire`, an
    unknown one to the existing `somethingElse`;
  - the `data.reason` sites: `policy.rs`'s `directModeOff`, `agent_path.rs`, `resources/read_tool.rs`,
    `actions/async_tools.rs`, `actions/nav.rs`, `actions/search.rs`, `actions/app.rs`, `actions/multi_rename.rs`; and
    `read_tool`'s `protected` sub-kind becomes `kind`;
  - the refusal tokens on `data.outcome`, spelling unchanged: `actions/conflicts.rs`, `actions/unlock.rs`,
    `actions/quit.rs`, and `actions/eject.rs` (its `EjectError` tags, with `holders`, `provider`, and `step` as facts);
  - the tokenless ones: `blockingDialog` → `dialogOpen`, the schema gate → `invalidParams`, `specError` → `invalidSpec`;
  - `cmdr mcp`'s `Unreachable` (`crates/cmdr-cli/src/unreachable.rs`).
  - Readers: `mcp/handler.rs::error_token` reads `refusal` (and `outcome` for `outcome: "unknown"` alone),
    `nav.rs::folder_stalled` reads `refusal`.
- **Intentions**: a token has one key, so a model, an MCP client, the CLI, and the app's own branches look in one place.
- **Landmines**: `outcome: "unknown"`, memory's `refused`, the answer rows' sentence `reason`, and `dialog_confirm`'s
  reply stay (§ 1 says why). `is_about_the_params` keeps its no-`data` rule for untyped handlers. `cmdr-cli` ships in
  the release bundle, so its change is a user-facing contract change.
- **Commits**, one per key, each green with its own cells changed only by key, the token list's baseline notes dropped
  as each key empties:
  1. `refused()` and the writers already on `data.refusal`, wire unchanged (`ask_tests.rs`, `tool_gate.rs`'s decline
     cells, and `mcp/handler.rs`'s `refusal` cells stay as they are).
  2. `data.reason` → `data.refusal` with its readers (`folder_stalled`, `error_token`) and its cells: `policy.rs`'s
     `directModeOff` cell, `search.rs`'s two, `async_tools.rs`'s, `about_item_tests.rs`, `multi_rename_test.rs`,
     `dialog_confirm_test.rs`, `reveal/delivery_test.rs`'s `folderStalled`, `mcp/handler.rs`'s `error_token` and
     `reason_only` cells, `read_tool_tests.rs`'s `kind`, and `mcp/tests/transport_characterization.rs`.
  3. `data.outcome`'s refusal tokens → `data.refusal`, with `quit.rs`', `unlock.rs`', `conflicts.rs`', and
     `eject_test.rs`'s cells.
  4. The tokenless refusals gain tokens, with the schema gate's, `blockingDialog`'s, and multi-rename's cells.
  5. `cmdr mcp`'s `Unreachable` with its `unreachable.rs` cells, its title flagging the contract change.
  6. The `with_data` assertion, with a cell that trips it.
- **Test plan**: each commit's cells; the token cell lists no token on another key; a cell per moved reader
  (`error_token`, `folder_stalled`); the MCP transport characterization green after commit 2.
- **Docs**: `docs/tooling/mcp.md` (its `data.reason` for `directModeOff`, `cmdr mcp`, and `ambiguousName`, and
  `data.outcome` for `resolve_conflict`), `apps/desktop/src-tauri/src/tools/DETAILS.md` (§ An agent's path's
  `data.reason`, § Direct mode, § Refusal tokens), `tools/actions/DETAILS.md` (every `data.outcome` refusal and
  `data.reason` it documents: `quit`, `resolve_conflict` twice, `unlock`, `eject`'s "Both answers are typed", the pane
  tools' `data.refusal` lines; re-grep `data.outcome`, `data.reason`, and `data.refusal` at start),
  `crates/cmdr-cli/CLAUDE.md` and `DETAILS.md` plus `unreachable.rs`'s and `reach.rs`'s module docs, `conflicts.rs`'s
  and `eject.rs`'s refusal doc comments, `agent/tool_gate.rs`'s `error_content` doc, and `mcp/handler.rs`'s
  `error_token` doc.
- **DONE**: no failure anywhere carries a token outside `data.refusal`, and the cell holds it.

### TC2a: one move door, the local engine first

- **Scope**: characterize, then fix the dispatcher, then delete. (1) Cells through today's two entries: a plain local
  move, a root→root move across a filesystem boundary, archive moves both ways, each routed refusal by kind and side;
  the cross-device cell fails through `start_volume_move` today. Plus the bench in § 6's "no" for TC2a, run on the old
  entries. (2) `start_volume_move`'s dispatcher sends a both-local move with no new names to the local engine
  (`local_move_start`, which splits same-filesystem renames from staged copies) before it asks "same volume?"; a rename
  that runs as a move keeps the same-volume path. (3) The window moves through `move_between_volumes` alone:
  `move_files`, its `moveFiles` wrapper, `isVolumeMove`, and `reject_if_routed_over_a_parent` go; `move_files_start`
  becomes crate-private (its engine cells stay) or goes; the demo drops its `move_files` mirror.
- **Intentions**: one move start every door calls, running the local engine for every local move, so the frontend picks
  nothing and the bridge's agent moves behave as the person's.
- **Landmines**:
  - Keep what `move_files` gave a plain local move, each with a cell: the home-folder guard, leaf validation
    (`validate_leaves_for_route`), lanes and sides (real ones now, where `move_files` passed none), a `~` in the box
    (the engine's `resolve_dest_path` expands it), the Explorer-cut claim (`clipboard::cut_paste`), and `StartClock`'s
    laps ([#1952](https://github.com/getcmdr/cmdr/issues/1952) reads them). `move_files` also expanded a `~` in sources:
    confirm no caller sends one (pane rows are absolute).
  - A move through `start_volume_move` gains the queue's Retry (`routing.rs` attaches a recipe): keep it, with a cell
    that a retried local move moves only what's left.
  - The conflict defaults agree today (`'stop'` on one entry, unset on the other, which the engine reads as `Stop`): a
    cell keeps them agreeing.
  - A destination inside a read-only view (the `.git` portal, a restic view) refuses through the routed path, now naming
    the route's root and device: check `transfer-error-messages.ts` words it, and pin the new words. The window's restic
    check confirmed with I/O (`crates/cmdr-drives/src/restic/wiring.rs`) where `route_serving` fails closed on a folder
    it can't decide: keep a person's answer where it was (the app's seam answer may confirm with I/O too), or pin the
    new refusal.
  - `desktop-ipc-unused` and the demo's coverage (`coverage.test.ts`, `engine_command_names_test.rs`) fail until every
    trace of `move_files` goes, the `apps/desktop/src/lib/ipc/` examples included.
- **Test plan**: step 1's cells, green through `move_between_volumes` alone after step 3, the cross-device one included;
  the approval bridge's move cells; `operations_host/backend_suites/` and `operations_host/portal_rename_tests.rs`
  green; the bench rerun on the new entry inside § 6's bound.
- **Docs**: the doc comments that state the dispatcher's order or name the second entry
  (`crates/cmdr-operations/src/transfer/volume/move.rs`'s module doc, lines 1–8, and `move_between_volumes`' doc, lines
  44–48; `local_start.rs`'s `local_move_start` doc, which names `move_files_start`; `transfer-dispatch.ts`'s header),
  and every colocated doc naming `move_files`, `moveFiles`, `move_files_start`, or `isVolumeMove`:
  `crates/cmdr-operations/DETAILS.md`, `crates/cmdr-operations/src/host/DETAILS.md`, `src/delete/DETAILS.md`,
  `src/transfer/DETAILS.md`, `crates/cmdr-demo/DETAILS.md`, `apps/desktop/src-tauri/src/commands/DETAILS.md`,
  `tools/DETAILS.md`, `clipboard/CLAUDE.md` and `DETAILS.md`, `apps/desktop/src/lib/file-operations/DETAILS.md`,
  `file-operations/transfer/DETAILS.md`, `lib/ipc/DETAILS.md`, and `lib/file-explorer/pane/DETAILS.md` (re-grep at
  start: the list is 2026-12-19's).
- **DONE**: one public move start; the frontend picks no engine; an approved agent move across a filesystem boundary
  copies; the bench inside its bound.

### TC2b: the preview's routing in the engine, and the audit

- **Scope**: `Operations::start_scan_preview` takes the volume id alone and picks a routed volume itself through its
  `OperationVolumes` seam, as `scan_preview_source_volume` does today; the command passes the id. `trash_files`'
  duplicate routed check goes (`trash_files_start` refuses routed sources already). Then the audit of the window's write
  and job commands (`commands/file_system/{write_ops,volume_copy,attributes}.rs`, `commands/rename.rs`,
  `commands/operation_log.rs`), plus two named items: `rename_file`'s volume guess (`local_volume_id_for_path`) and
  `prepare_search_index`'s warm-up (`commands/search.rs`). The pane `mkdir`'s hand name checks are #1993 M7's (§ 5).
- **Intentions**: no door picks a volume or repeats a check the engine owns.
- **Landmines**: the preview's routed pick runs before the scan watchdog exists, so it keeps its own bound (15 s today)
  and falls back to the parent volume. Trash's refusal keeps its variant and side.
- **Test plan**: an archive and a `.git` source scan through their routed volumes from the engine, the demo's host
  included; trash's routed refusals unchanged in kind; a cell per audited item that moved.
- **Docs**: `apps/desktop/src-tauri/src/commands/DETAILS.md` (the audit's list, and the preview no longer routing in the
  command), `crates/cmdr-operations/DETAILS.md` and `src/transfer/volume/DETAILS.md` (the scan preview picks its routed
  volume), `src/delete/DETAILS.md` (trash checks once), `crates/cmdr-demo/DETAILS.md` (the demo's preview routes), and
  every other doc naming `scan_preview_source_volume`, `reject_if_routed_over_a_parent`, or `local_volume_id_for_path`
  (`file_system/volume/DETAILS.md`, `crates/cmdr-drives/src/restic/DETAILS.md`,
  `crates/cmdr-volumes/src/discovery/DETAILS.md`, `lib/file-operations/transfer/DETAILS.md` on 2026-12-19).
- **DONE**: each named item moved into its engine start with a cell, or `commands/DETAILS.md` lists it with why it's the
  caller's.

### TC4a: every write credits who started it (before M10b and #1994)

- **Scope**:
  - **Proposals** record their proposer's `Initiator` (the propose call's `Caller::initiator()`; #1994 adds which agent)
    on the proposal row, through a store migration, and the approval bridge and `bulk_rename_initiator` read it: an
    outside client's approved proposal credits `aiClient`. A reviewed edit makes Ask Cmdr's proposal `agentEdited`
    (`Initiator::after_review`); an outside client's edited proposal stays `aiClient`, since the log has no mixed
    variant for a client and crediting Ask Cmdr would misname the proposer. #1994's per-agent identity revisits that.
  - **The archive move-out** takes its caller's initiator (`route_archive_move_out`) and, built, journals one
    `archive_edit` row under it (it opened none before), finalized with the extract's file and byte totals.
  - **Sync**: `propose_sync` records the proposal in the backend (proposer, folders, mode, named options) and puts its
    id on the dialog request; `sync_open` takes that id in place of an initiator, so there is no chain of sessions to
    break, and `sync_start` takes no initiator. The session decides `agentEdited` from the plan against the proposal, as
    `commands/agent/bulk_rename.rs` decides a bulk rename's. An id the backend doesn't hold credits `aiClient`.
- **Intentions**: every provenance decision is the backend's; the frontend relays only the stamp on an agent-opened
  dialog or round trip (sealed in TC4b).
- **Landmines**: the proposal row's new column is an appended `Migration` in the agent store's ladder
  (`apps/desktop/src-tauri/src/agent/store/CLAUDE.md`), and a row stored before it reads as `agent`, today's credit for
  every stored proposal. "Edited" is a diff against the proposal, ❌ never a touch: a preset that lands back on the
  proposed plan isn't an edit. The guard's line keeps its initiator (`started-elsewhere-guard.ts`).
- **Test plan** (as built): an approved group journals its proposer, `agent` and `aiClient` (the bridge cell, red first
  with `aiClient` credited as `agent`); a group keeps its proposer and an amend hands it over, and a row stored before
  v18 reads `agent`; a move out of a zip journals one row under each of `user`, `aiClient`, and `agent` (red first: no
  row at all today, so it didn't journal anything to pin) with the extract's totals; `bulk_rename_initiator` over
  proposer and edit; sync: a person's own dialog is `user`, an untouched proposal its proposer's, a changed row, folder,
  mode, or named option `agentEdited` for Ask Cmdr and never for a client, a put-back pick and a preset on the same plan
  no edit, and the broken chains (a failed first open, a re-open after the old session closed, two opens at once, an id
  the backend doesn't hold) each red first against the chain design; one command-level cell (`copy_between_volumes_on`).
  The per-command cells (`write_ops.rs`, the rest of `volume_copy.rs`, `rename.rs`, `attributes.rs`, `operation_log.rs`)
  moved to TC4b, which gives each command an `_on(engine, sink, …)` seam.
- **Docs**: `apps/desktop/src-tauri/src/agent/store/CLAUDE.md` and `DETAILS.md` (the ladder's new step, the proposal
  row's proposer), `agent/suggestion_answers/DETAILS.md` (the bridge credits the proposer), `tools/propose/DETAILS.md`,
  `agent/DETAILS.md` and `agent/activity/DETAILS.md` where they state who an approval credits,
  `apps/desktop/src-tauri/src/sync/DETAILS.md` (the session holds provenance), `apps/desktop/src/lib/sync/CLAUDE.md`
  (its "Start names `agentEdited`" line) and `DETAILS.md`, `lib/ask-cmdr/DETAILS.md` and
  `lib/file-explorer/pane/DETAILS.md` where they name `agentEdited`,
  `crates/cmdr-operations/src/archive_edit/DETAILS.md` (the move-out's initiator), and the doc comments on
  `bulk_rename_initiator` and `route_archive_move_out`.
- **DONE**: § 7's bugs 2, 3, and 4 are fixed and pinned, and no command decides provenance from a frontend flag.

### TC4b: a sealed stamp (inside #1994's design)

- **Scope**: `ToolCtx::stamp` adds a sealed value beside the display `initiator`: the backend's own MAC over the
  initiator and, with #1994, which agent, keyed per process, so nothing is stored and nothing expires. Write commands
  unseal it and never read the display field; a missing stamp credits the person, and one that fails to unseal credits
  `aiClient`, ❌ never `user` (today's rule in `mcp-listeners.ts`).
- **Intentions**: when the relayed fact becomes an identity, the webview can carry it and can't change it.
- **Landmines**: the guard keeps reading the display field; a stamp from before a restart fails to unseal, so it credits
  `aiClient`.
- **Test plan**: a forged, altered, and pre-restart stamp each credit `aiClient`; an intact one credits its agent. TC4b
  also owns the per-command cells TC4a left: every command that takes an initiator (`write_ops.rs`: create, delete,
  trash; `volume_copy.rs`: copy, move, rename by move, compress; `rename.rs`: rename, move to trash; `attributes.rs`;
  `operation_log.rs`: rollback) gets an `_on(engine, sink, …)` seam like `copy_between_volumes_on`, and a cell that an
  agent-opened flow credits the agent and a person's own credits `user`.
- **Docs**: `apps/desktop/src-tauri/src/tools/DETAILS.md` (the stamp's seal), the doc comments on `ToolCtx::stamp` and
  in `mcp-listeners.ts` and `started-elsewhere-guard.ts`, and #1994's grant docs.
- **DONE**: decided and built with #1994's grant record; no write command reads provenance from plain wire data.

## Invariants (the close-out review checks each)

1. No `serde_json::Value` in a typed operation's request, answer, or failure; JSON only in the adapter.
2. Request types and their fields are `pub(crate)` and derive only `Deserialize`, `JsonSchema`, and `Debug`.
3. Every crate tool's input schema derives from its request type (or a cell pins it there, under the fallback), uses
   only the allowed keywords, and is pinned by the tools-list fixture; a request's enums are the tool's own.
4. A miss is an answer; a failure is a typed variant, a tool's own or the shared `Failure`, whose token rides
   `data.refusal` alone, is listed once in `tools/refusal_tokens.rs`, and means one thing across every door; ❌ never
   classified by its words.
5. The budget cut, the paging remainder, and spoken twins happen in `shape`; `run` returns raw values, the caller's
   page, and totals.
6. One table, one `admit`, one path door, one ask gate; no `Caller` for a person; no operation calls `admit`.
7. One door per verb: each verb has one public engine start that every door calls, holding the checks and routing that
   apply to every caller; no door repeats them, and the frontend picks no engine. Every local move runs the local
   engine.
8. Provenance is decided in the backend: who proposed, who opened, and whether a person edited; the frontend relays only
   a backend stamp (sealed from TC4b).
9. Agents' waits subscribe to a host signal fed beside the window's events: no poll, no second sink seam.
10. Window commands call their engine directly; no hot path gained a hop or a copy.
11. Converted and moved tools' goldens match their earlier commit, or a reviewed commit names each text that moved.
12. A crate tool's path fields come from its request type (from M7), and every path field passes the path door.

## For David

1. **The window's share**: TC2a and TC2b (one door per verb, the local engine first) land; the core layer and the rest
   of the migration stay cut behind the #1998 trigger. Recommended: yes.
2. **One refusal key, `data.refusal`** (TC1 for the five job tools, TC1b for every other door). It changes a shipped
   contract: `cmdr mcp`'s `Unreachable` and the documented `directModeOff` move off `data.reason`. Recommended: yes,
   while the agent door is in beta and before Wave 2 adds tools on either key.
3. **TC4a**: credit decided in the backend (proposals remember their proposer, sync decides `agentEdited` from a real
   diff, the archive move-out carries its caller). Recommended: yes, before M10b and #1994.
4. **TC4b**: a sealed stamp so the webview never carries an agent's identity as plain data. Recommended: decide inside
   #1994's design, leaning yes.
5. **Derive tool schemas from the typed requests** (schemars, already in the lockfile), with one reviewed content diff
   of the tools-list fixture. Recommended: yes, with the hand-schema fallback. It pays only if Wave 2 goes on.
6. **Keep the crate's name** (`cmdr-agent-tools`, no `cmdr-core`). Recommended: keep.
