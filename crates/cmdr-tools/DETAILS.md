# `cmdr-tools`: details

Every AI-callable tool: the one authored table, the agent's read families, the `Propose` tier over them, and the two
`Memory` tools. Handlers shared with outside clients: `actions/DETAILS.md`. Must-knows: `CLAUDE.md`.

## The rule

**The agent can start anything. A person finishes anything sensitive.** There is ONE authored tool table (`table.rs`,
expanded by `mcp_tools!` from `registry.rs`), and each entry declares only what the tool does (`access`).
`admit(caller, facts)` in `policy.rs` is pure, is the only thing deciding, and answers Allow, Ask, or Refuse (plus
`PlanFirst` and `Queue(why)`, which only a granted socket caller's write gets). `facts` is
`CallFacts { access, reach, pane_inside, write }`; Ask Cmdr, the HTTP door, and every call site with only an access pass
`CallFacts::access_only(access)`, and the `Agent` and `External` arms read nothing else:

- Agent, on a turn the user started: `Sensitive` asks, `DevOnly` refuses, everything else allows.
- Agent, on a turn Cmdr started (a wake, a follow-up): `Read`, `ReadContents`, `Propose`, and `Memory` allow; `DevOnly`
  refuses; the rest refuse `refusedInBackground`.
- `AskCmdrOnly`: the agent on a turn the user started, and nobody else. To every outside client, direct mode and grants
  included, it's an unknown tool (below).
- Outside client, direct: everything else allows.
- Outside client, not direct (every release build): `Sensitive` asks; `ReadContents`, `Memory`, and `DevOnly` refuse
  `directModeOff`; the rest allow.

**A socket caller's table** is `admit_socket(standing, facts)`, in order: (0) `GrantRequest` allows for every standing,
and refuses `socketOnly` for Ask Cmdr and the HTTP door; (1) `NotAllowed` refuses `agentNotAllowed`; (2) `Ungranted`
refuses `needsGrant`; (3) `DevOnly` and `Memory` refuse `directModeOff`; (4) `Unscoped` reach refuses `unscopedTool`;
(5) `Pane` reach refuses `paneOutsideGrant` or `paneUnknown` unless `pane_inside == Some(true)`; (6) `ReadContents`
allows only with `contents`, else `contentsNotGranted`; (7) a `LightWrite` on a `Pane` allows; (8) `LightWrite` or
`Sensitive` over `Inputs` is `PlanFirst` until a `WriteJudgement` exists, then: a `Never` place refuses `protected`, an
`Outside` one queues (`outsideGrant`) or, for a create or tag, asks; else the first failed condition (`leavesLentPlace`,
`holdsProtected`, `notRollbackable`, `unknown`, `historyOff`, `queueOnly`) queues or asks, and none allows; (9) any
other `Sensitive`, and a `LightWrite` that names no place, ask; (10) `Read`, `AppState`, `Initiate`, `Propose`,
`Session` allow. Every arm names its access: there's no default that admits, and a cell enumerates every standing ×
access × reach × judgement to pin that an un-granted caller is admitted to `GrantRequest` and nothing else. **`admit`
sends a `Granted` standing here; `Ungranted` and `NotAllowed` still answer as `External { direct: false }` for
everything but `GrantRequest`** until G6a's book can make a grant (`policy_socket_tests.rs` pins both): refusing
`needsGrant` earlier would leave every agent unable to do anything. What feeds the table its facts: § Scopes.

Dialogs are for "right now, on a turn you started"; proposals are for batches and background work. Both stay, and the
system prompt says which to use.

**There are no per-caller lists.** Every tool is reachable by both callers, or its entry carries a reason (`DevOnly`,
`AskCmdrOnly`, `Load::Meta`), pinned by `every_tool_is_reachable_by_both_callers_or_carries_a_reason`. `execute_tool`
asks `admit` before the schema check, a question, or a handler; `crates/cmdr-agent/src/tool_gate.rs` asks it too, to
shape a refusal as a tool result and because `propose_rename_plan` goes around `execute_tool`. It's pure, so the two
can't disagree.

What the agent is told about (the declarations plus the prompt's one-liners, § Lazy loading) is every tool `admit`
doesn't refuse on a user-started turn, whatever turn the call serves: a user turn and a follow-up can share a thread,
and those bytes are the provider's cache key. So a wake sees `initiate_copy` and hears `refusedInBackground` if it calls
it.

`tools/list` shows an outside client the whole table but `Meta` and `AskCmdrOnly` entries, each with annotations
generated from `access` (`Access::hints`): `Read` and `ReadContents` `readOnlyHint: true`; `Propose`, `Memory`,
`Session`, `AppState`, and `LightWrite` `destructiveHint: false`; `Initiate`, `Sensitive`, and `DevOnly`
`destructiveHint: true`.

**What only Ask Cmdr may know (`AskCmdrOnly`).** One tool, `list_ssh_hosts`: an outside agent can't read `~/.ssh/config`
through Cmdr, so it isn't told Cmdr would answer from it either. `ask_cmdr_alone` keeps the tool off `tools/list` and
answers a call with the same "Unknown tool" a made-up name gets, and `admit` refuses it again (`askCmdrOnly`) if a path
ever skips that. A PARAMETER can be Ask Cmdr's alone too (`ASK_CMDR_ONLY_PROPERTIES` in `registry.rs`:
`propose_server`'s `sshHost`): `outside_schema` drops it from what an outside client lists and from what its call is
checked against, and the handler refuses it again. So the mention of `list_ssh_hosts` lives in that property's
description, ❌ never in the tool's `desc`, which everyone reads. Pinned by
`an_outside_client_cant_find_or_call_what_is_ask_cmdrs_alone`.

**Why one table.** Two surfaces once existed because of one `consumers` field nobody chose: every tool was tagged
outside-client-only when the agent was fenced off from writes, and each new tool defaulted to agent-only. So nothing
here may bring back a per-caller list: a split needs a reason in the entry.

**Decision: a module for pane-driven handlers, a crate for path-addressed ones.** Crates here carry no `tauri`, and a
pane-driven handler needs `AppHandle`, events, and pane stores, so a crate would need a host abstraction over nearly
every one of them for little gain: those stay here. A path-addressed handler (explicit places in, typed results out, no
pane) needs none of that, so it lives in `crates/cmdr-agent-tools/`, which a core-only binary can host too
(`docs/specs/agent-access-plan.md` Decision 8). The entry stays in `table.rs` with its `access`, so `admit`, the path
door, and the human gate don't change; it names the crate's schema and handler with the `host_params` run shape. That
shape builds the crate's `Host` and `CallCtx` in `hosted/` (`hosted::host`, `call_ctx`) and maps its `ToolFailure` back
onto `ToolError` with a plain function. `hosted/` sits in this crate because some seams it answers reach `sensitive.rs`,
and a module outside would cycle with the dispatch; what a seam needs of the running app comes through `from_app.rs`.
The `Host` is managed on the app on first use, and cached only once the write engine and the card lookup are there. The
lookup `about_item` reads is `about`'s, and `about` reads through these tools, so `lib.rs` hands it over
(`hosted::set_about`). Each other seam the app answers is its own file in `hosted/` (`volume_facts.rs`: the place facts;
`log_reads.rs`: the journal; `settled_ops.rs`: the terminal ring and its signal; `content_gate.rs`: the write rules,
over `sensitive.rs`, § The sensitive-content gate). The Finder tag write (macOS only) is `host_wiring/tools/tags/`, one
write the `Tags` seam and the pane `tag_in_pane` tool share. The crate's rules: `crates/cmdr-agent-tools/DETAILS.md`.

**What the tools need of the running app is handed in once** (`crates/cmdr-tools/src/from_app/mod.rs`): one plain set of
functions, `FromApp`, which the app's `host_wiring/tools/` answers and its `lib.rs` connects before anything can call a
tool. A type the tools share with the app comes from a crate below both; an answer the app words its own way gets a
plain type here. Functions need no trait per question. Each asks its subsystem per call, since most aren't up at the
connect. A read before the connect logs an error and answers as an app that holds nothing, with the whole disk as Cmdr's
data folder, so the content gate refuses rather than guesses; automation isn't honored, and a quit is held.

**What the tools may name.** `cmdr-agent` and the app's `mcp` sit on top: both use this crate, and it names neither.
Cargo keeps the app out; the `tools-module-boundary` check also refuses a module of either name here, and any
`cmdr_agent` in `mcp`, tests included. What a tool and the assistant both need is below both: `crates/cmdr-main-db/`
(the database and the proposal spine), `crates/cmdr-suggested-ops/` (proposing), and `crates/cmdr-agent-memory/`. How
large an answer may be is `budget.rs`'s; `ToolDeclaration` and `AgentToolResult` are `model_types.rs`'s, while the call
itself (`AgentToolCall`) carries a provider's reasoning state, so it's `cmdr_agent::llm::types`'. **Why**: outside
clients use the same tools without an assistant, so a tool never depends on one.

`module-cycles` holds the finer grain. A stored message and the rail's line both hold a `ToolId` without wanting the
handlers, so the macro generates `ToolId` into `table::tool_id`, a module that reaches nothing but `subject.rs`. Don't
give `ToolId` a method that returns a type from `registry` or the handlers. Likewise, a `From` onto `ToolError` or a
`security_log` type prints as those modules reaching back into `tools` (`scripts/check/checks/DETAILS.md` § "The six
traps"), so `ResourceError` and `Protected` have plain methods.

## The table

Every AI-callable tool is authored once in the `mcp_tools!` table in `table.rs` — name, `id`, `brief`, description, JSON
schema, `subject`, `access`, `load`, an optional `needs`, and handler per entry. That one table generates
`get_all_tools()` (the whole table but `Meta` entries and the tools this OS doesn't offer: `tools/list`),
`execute_tool()` (the dispatch), `tool_access()`, and `ToolId` (the enum, `KNOWN`, the wire-name conversions, and
serde), so the facets can't drift (§ Adding a tool). `registry.rs` also defines `Tool`, the `tools/list` element. Read
the entries for the exact schemas (don't transcribe them here); the sections below summarize behavior. Wire output is
pinned by `tests/tool_snapshot_tests.rs`.

**A tool the OS can't run isn't a tool there.** An entry whose handler needs something only some OSes have names it
(`needs: Needs::ColorTags`), and `Needs` maps each to one `PlatformCapabilities` flag, so every OS answers on purpose.
Where the need isn't met, the tool is off `tools/list`, off the agent's declarations and its More tools list, never a
near-miss suggestion, unknown to `tool_details`, and "Unknown tool" to a call (`tool_offered`, asked by `get_all_tools`,
`agent_reaches`, and `execute_tool`). Why: a listed tool that can only refuse costs tokens on every call, and a model
plans around it ("I'll tag these red"). `ToolId` still parses the name, so a thread synced from a Mac keeps its tool
line. Today: `tag_in_pane` (`colorTags`) and `memory_diagnostics` (`memoryDiagnostics`), macOS only, and
`cpu_diagnostics` (`cpuDiagnostics`), macOS and Linux. Structural tests walk `every_listed_tool()`, the list of an OS
that offers everything, so they cover a tool the test host lacks; `tests/tool_platform_tests.rs` pins the gate, and the
hand list of tools with a need.

**The per-entry columns that aren't dispatch.**

- `id`: the entry's `ToolId` variant. `KNOWN` is every entry, so a name parsing as known says nothing about who may run
  it: that's `admit`'s call.
- `reach`: what the tool can reveal about places, REQUIRED (the macro refuses an entry without it, so a new tool can't
  forget). `Nothing` names no place; `Inputs` touches only its declared path fields; `Pane` acts on or reveals a pane;
  `Filters` names places it wasn't given and filters every row by the caller's scope itself; `Unscoped(reason)` can't
  keep to a scope yet. A reach is chosen by reading the handler: when it surprises you, `Unscoped` with a reason, ❌
  never a looser value. `tests/tool_registry_tests/reach.rs` pins every tool's value in hand-written lists (a new name
  fails until listed), `Filters` in ONE list, `EXPECTED_SCOPE_FILTERING_TOOLS` (each filter `Pending` until the commit
  that implements it names the cell that proves it), and `Unscoped` with a reason per name. `admit` reads it for a
  caller with a grant, and for nobody else (§ Scopes).
- `cli`: the tool's `cmdr <verb>`, or why it has none, REQUIRED like `reach` (`src/cli.rs`). A verb names what it takes
  by position, and the schema gives it the rest, so a new field is a new flag with no edit. Only test builds read the
  column: `src/cli/verbs.rs` has the verbs, `src/cli/verbs_file.rs` writes `crates/cmdr-cli/src/verbs.json` from it, and
  `src/cli/rules.rs` lists what a table can get wrong. `or_here` lets a verb that only reads fall back to the shell's
  folder. The verbs and why they're called that: `docs/specs/cli-output-contract.md` § The verbs.
- `load`: how the agent gets the schema. `Core` is declared in full on every call: the tools the everyday flows and the
  system prompt name, capped by a test. `Deferred` is one line in the prompt and the schema on request. `Meta` is a tool
  about tools, for the in-process agent only. § Lazy loading.
- `brief`: one line, at most 100 characters (test-capped), for a tool a model hasn't loaded in full. It describes what
  the tool does for anyone holding it, so it never names a parameter.
- `subject`: what the tool line names (`crates/cmdr-agent/src/line/DETAILS.md` § The table's subject column). `Custom`
  is the only value that needs code outside the table.

**Directory split (`tools/`).** The table's `json!` schema blocks dominate the line count and serialize identically
wherever they live, so they're hoisted into `schemas/*.rs` (one `fn <tool>_schema() -> Value` per tool, grouped by
category) and the entries call them (`schema: schemas::copy_schema()`). `registry.rs` holds the mechanism (the macro,
`Access`, and `Load`), `subject.rs` holds `SubjectSpec`, `mod.rs` re-exports what the macro generates, and `table.rs`
holds nothing but the authored entries, so the file that grows per tool is pure data.

## Adding a tool: #871's sync as the worked example

[#871](https://github.com/getcmdr/cmdr/issues/871) (Synchronize folders) added two tools, `compare_folders` and
`propose_sync`, and it's the acceptance test for one table: the reference for what a new tool touches.

**What one entry gives you, with no other edit**: `ToolId` with `KNOWN`, the wire names, and serde; `tools/list` with
its annotations; the dispatch; `admit`'s answer for every caller and origin, so both callers have it the moment it
exists; the agent's one line in the prompt, and `tool_details` and `use_tool` reaching it; and the generic rail line.

```rust
"compare_folders" => {
    id: CompareFolders,
    brief: "Compare two folder trees by name, size, and date, and count what differs.",
    desc: "...",
    schema: schemas::compare_folders_schema(),
    subject: SubjectSpec::None,
    access: Access::Read,
    reach: Reach::Inputs,
    cli: Cli::Reserved("compare"),
    load: Load::Deferred,
    run: ctx_params compare::execute_compare_folders
},
```

**What every new tool also needs, each failing a test when it's missing:**

1. **The handler and the schema**: `actions/compare.rs` and `actions/sync.rs`, schemas in `schemas/sync.rs`. (A
   path-addressed tool in `cmdr-agent-tools` is a typed `Tool` instead: a request type whose derived schema is the input
   schema, an answer, and refusals as types. `crates/cmdr-agent-tools/DETAILS.md` § The typed tool.) Each place is
   `path` + optional `volumeId` (§ The location contract, and its two fields in `agent_path.rs`'s `fields`), rows go
   through `fit_to_result_budget`, and the schema closes itself with a `type` on every property.
2. **A rail label**: `doing` and `done` in `ask-cmdr-tool-label-keys.ts` and `messages/en/askCmdr.json`, plus `tried` on
   a write (`every_known_tool_has_an_ask_cmdr_rail_label`). English only: the translator does the rest.
3. **The class's allowlist**, for anything but `Read` and `AppState`: its `EXPECTED_*_TOOL_NAMES`, having read the
   handler. **The reach's list**, for every tool: the matching list in `tests/tool_registry_tests/reach.rs`. Every tool
   also joins `EXPECTED_TOOL_NAMES` (`tests/tool_registry_tests/mod.rs`).
4. **The wire fixture**: `UPDATE_SNAPSHOT=1` over `tests/tool_snapshot_tests.rs`, then read the diff.
5. **The command line**: a verb or a reason in `cli`. A verb needs `verbs.json` written again (`UPDATE_SNAPSHOT=1` over
   `src/cli/tests.rs`), and so does a change to its tool's schema, `brief`, or a field's description. It also needs its
   answers in `src/exit_code.rs`.

**Only when the tool does more:**

- A new `mcp-*` event (`propose_sync`'s `mcp-sync`): a parser in `mcp-listeners.ts`, its name in `capability_tests.rs`'s
  `FRONTEND_EVENTS`, and the dialog it opens in that file's `play`. A new soft dialog needs no `dialog` tool arm:
  `close` is generic over the registered ids (`actions/DETAILS.md`).
- A richer rail line: `subject: SubjectSpec::Custom` and hand arms in `crates/cmdr-agent/src/line`, held to the table
  both ways.
- `Sensitive`: an `ask:` plan, and an `AskFacts` variant if no existing one says it (§ The human gate).
- `Load::Core`, because a flow or the prompt names it: the whole schema joins the prefix, so raise the core's test cap
  and re-pin `FIXED_PROMPT_OVERHEAD_TOKENS`. A deferred line costs about 15 tokens, inside that test's slack until many
  add up.

**What the two do.**

- **`compare_folders`** (`actions/compare.rs`) is `Read`, `Load::Deferred`, and `ctx_params` only for the turn's Stop.
  It runs `sync::oneshot::compare_once`: the dialog's own walk (`sync::walk::walk_trees`) and `classify`, with no
  session kept, under a 25 s budget and the caller's cancel. ❌ A walk past the budget answers `comparison: "timedOut"`
  with no counts, never a partial tally (half a tree's counts would read as a wrong zero); a Stop is `cancelled`.
  `compareBy` is `dateAndSize` or `sizeOnly`, never bytes. The answer is `left` / `right` (`{ location }`),
  `toleranceSecs`, `counts` per verdict (a folder both sides hold and agree on isn't an item: its children are),
  `unreadable { count, paths }` (a folder a side couldn't list; its rows read `unknown`, ❌ never empty), and a page of
  rows `{ path, verdict, left, right }` (`kind`, `size`, `modified`, each with its spoken twin) with `total` /
  `returned` / `truncated` / `nextOffset`. `verdicts` picks the rows (default: all but `equal`), `limit` (50, max 500)
  and `offset` page them, and `fit_to_result_budget` cuts the page. A place that doesn't resolve, isn't connected, or
  whose folder can't be listed is the location contract's miss (`unknownVolume`, `notFound`, `notAFolder`, …) plus
  `side`, an `Ok`.
- **`propose_sync`** (`actions/sync.rs`) places both folders the same way (a miss refuses before anything is emitted),
  then `open_dialog`: `mcp-sync` with `{ left, right, mode, options }` through `ctx.stamp`, and the wait for the
  `synchronize-folders` soft dialog. `options` is a partial `CompareOptions` in its wire words (`by`, `subfolders`,
  `includeHidden`, `filter`) holding only what the caller named. It never starts anything: the dialog's Start does.

**The class follows what the handler does, so `propose_sync` isn't `Propose`.** #871 says "propose, Ask Cmdr only",
written before this table. "Ask Cmdr only" can't be said anymore: it's reachable by both callers unless `DevOnly`. And a
tool that opens the sync dialog filled in, with nothing running until a person confirms, is `Initiate`:

- It's `ctx_params`, its event payload goes through `ctx.stamp`, and it answers `{ awaitingPerson, dialog }`
  (`open_dialog`).
- The dialog takes `startedBy`, so it arms before a keystroke counts, and its write commands carry the required
  `initiator`.
- A wake gets `refusedInBackground`, and the name joins `EXPECTED_INITIATE_TOOL_NAMES`.

It'd be `Propose` only if it staged a card on the spine, which a wake could do: then `EXPECTED_PROPOSE_TOOL_NAMES`, a
capped payload, and `readyForReview`. `compare_folders` compares names, sizes, and dates, so it stays `Read`. Bytes are
`find_copies`' job (§ The tool catalog), which is `ReadContents`; a tool that returned file text would be too, through
`sensitive.rs`.

## Lazy loading (`meta.rs`)

Every provider call pays for every schema it declares, and no cross-provider standard defers one (MCP's `tools/list`
returns them whole, and `defer_loading` is Anthropic's and OpenAI's alone, absent from `genai` and local models). So the
agent declares the `Core` entries plus `tool_details` and `use_tool`, and the system prompt's `{{more_tools}}` gets one
generated line per other tool it can reach (`deferred_tool_lines`). An outside client keeps the full `tools/list`, and
`execute_tool` refuses the pair for it as an unknown name.

- **`tool_details(names)`** answers `{ tools: [{ name, description, inputSchema }], returned, total, truncated }`, under
  `MAX_TOOL_RESULT_TOKENS`, in the order asked, plus `unknown` for a name outside the table and `unavailable` for a tool
  `admit` never lets the agent run. It's an ordinary result, so a thread pays only for what it uses.
- **`use_tool(name, params)`** never runs. `AgentToolCall::effective` turns a well-formed one into the tool it names
  under the same `call_id`, and `run_turn` uses that before anything reads the call, so `admit`, the schema gate, Stop's
  class, the repeat breaker, `moves_the_turn_on`, the wake's `WakeToolWatch`, the evidence ledgers, and the rail see
  only the tool. `thread.rs` and `context.rs` read stored calls through it too.
- **The stored call stays what the provider sent.** The row and every replay keep `use_tool`, or a provider that signed
  it rejects the thread. `effective()` is derived and never persisted.
- **A malformed `use_tool` stays itself**, reaches `execute_use_tool`, and hears a typed problem: no `name`, a `name`
  that's one of the pair (nesting would hide the call from everything above), `params` that isn't an object. A key
  beside the two stays too, so the closed schema refuses it by name rather than the call acting on less than was asked.
  A name outside the table unwraps and refuses like any unknown tool.
- **A deferred tool called directly works**: it parses like any provider name, so "call image_facts again" in a stub
  holds.
- **Decision: `params` is `type: ["object", "null"]`.** Why: a property with no `type` makes llama-server refuse the
  whole request, so Cmdr's own local model answered nothing (`meta.rs` has the evidence). `set_setting`'s `value` still
  has none, and that's safe only while it's deferred: `every_declared_property_has_a_type_a_local_server_can_read`.
- **Decision: `use_tool`'s description names a few deferred tools.** Why: weak models read declarations and skim the
  system prompt. Without the names, `gpt-4.1-mini` reached `sort` on one try of two and Ministral 3B on none of three,
  making do with `list_dir`'s `sortBy` or wandering through `search` and `dialog`, then saying they'd sorted. With them,
  `gpt-4.1-mini` reached one eight times of eight, and Ministral 3B three times of four (verified on those models, live
  smokes, 2026-11-02). An `enum` of every name on `name` and the list at the end of the prompt didn't help.
- **Weak models skip `tool_details` and guess, so a refusal teaches.** `claude-haiku-5-5` calls `tool_details`;
  `gpt-4.1-mini` (the OpenAI preset's default) never did across eight rail threads, and Ministral 3B seldom does. So
  what a refusal says is what they read about the tool, and for a deferred tool (`meta::schema_for_a_refusal`, never a
  core one, whose schema went out with the call) it adds `tool: { name, description, inputSchema }`, the entry
  `tool_details` answers, capped at `MAX_REFUSAL_SCHEMA_TOKENS`:
  - the schema gate's refusal (`refusal: "invalidParams"` with `unknownProperties`, `misplacedProperties`,
    `missingProperties`, and `accepted`), by whichever road the call came (`use_tool`, flattened beside `name`, `params`
    that isn't an object, the wrapper skipped);
  - a handler's `INVALID_PARAMS` with no typed `data`, like `Unknown tab action: open`, since the gate reads keys and
    never a value, and a typed tool's `refusal: "invalidParams"` (its request wouldn't decode:
    `crates/cmdr-agent/src/tool_gate.rs`'s `is_about_the_params`). Any other typed `data` means something else stopped
    it (a person's no, a dialog in the way, an operation that isn't running), so nothing's added.
- **A guessed name is pointed at the tool it wanted.** `meta::closest_tools` compares a guess's words to each tool's
  name and brief: `new_tab` lands on `tab`, `read_logs` on `read_resource`. `unknown_tool` answers `closest` plus the
  best one's schema, and `dialog`'s `type: tab` refusal names `tab`, since "open" reads as a dialog to Ministral 3B.
- **Decision: `tab` and `read_resource` stay deferred.** Why: three sentences do the job for 201 tokens a call, where
  the two in the core cost about 500. Two say where the plain request goes (the system prompt's logs and new-tab lines),
  and `use_tool`'s description names both with a gloss. Measured with `smoke_*_plain_requests` (real prefix, canned tool
  results), runs that reached the tool with arguments that do the job, before and after (verified 2026-11-02):
  - `gpt-4.1-mini`: new tab 3 of 3 before and 4 of 4 after, now on the first call. "Check Cmdr's logs: any warning?" 1
    of 3 to 4 of 4, and "check the logs" 0 of 3 to 4 of 4. Before, it searched files for "warning" or read
    `operations_list` and said the logs were clean.
  - Ministral 3B: new tab 1 of 3 to 5 of 5, after one wrong `dialog` call. The logs 1 of 3 to 5 of 5, and 0 of 3 to 5
    of 5. Before, it searched the pane's folder and said it found no warnings.
  - In the running app, real handlers and the loop guard on: `gpt-4.1-mini` opened a tab three of three (one on the
    first call, two after the refusal handed it `pane`), read the logs five of five, and sorted once after `sortBy`
    corrected itself. Ministral 3B opened a tab after opening the About dialog on the way and one `dialog type: tab`,
    and read the logs two of two.
- **`cmdr://logs`'s `filter` is case-sensitive and levels read `WARN`,** so `filter=warning` finds nothing and a model
  reads that as clean. A model sent exactly that until the prompt line named `filter=WARN`.
- **What a sentence can't fix:** a model that answers in words without a tool call. The prompt's "never say you read
  something unless a tool result shows it" lowers it and doesn't end it; Ministral 3B also invents details around a real
  result.

## Exit codes (`exit_code.rs`)

What a `cmdr <verb>` ends with; the codes: `docs/specs/cli-output-contract.md` § Exit codes. A refusal's stands beside
its token (`refusal(…).exits(…)`, 3 when it says nothing) and reaches `cmdr` in `verbs.json`. An answer's is read off
the shaped answer by `ToolId::exit_code_after`, which the app's `mcp/handler.rs` puts in the result's `_meta`, with the
jobs the answer left going, for `cmdr` to wait for: the one it `started`, or the ones `queue cancel` is stopping.

- **One module, not a method per tool**: five of the tools aren't typed `Tool`s, and a script leans on every 0
  (`cmdr copy a b && rm a`), so they're reviewed side by side.
- ❗ **A tool that changes things earns its 0 with a shape that says "done"** (`created`, `renamed`, `tagged`, a dry
  run). `started` is 10. Anything unlisted is 11, so a new answer can't pass for a finished change.
- ❗ **A settled job is 0 only when a count or a list says that nothing stayed.** `leftOut: null` is 11 whatever a count
  beside it says: the journal has no record of what that job left out, and the count lacks a pipe or what a move left
  behind.
- ❗ **Not everything left out is a count of the job's.** What the ending says beside its counts makes it 9 or 11
  (`SettledOp::not_confirmed` and the two fields after it), and what a tool left out before its job began (an archive's
  links, a rename's swaps) rides the start's answer as the code in place of the job's 0, with a sentence
  (`left_out_at_the_start`), and the job's outcome (`archiveLinksLeftOut`, `swapsLeftOut`), for whoever asks later.

## Refusal tokens (`refusal_tokens.rs`)

One list of every refusal token the agent door speaks: a documented `RefusalToken` constant per token (its doc is the
token's one meaning and names the key it rides) plus a sorted `ALL`. A token means one thing across every door and tool.

- **The key is `data.refusal`** (`docs/specs/typed-core-plan.md` § 1), for every door. The app builds a refusal only
  through `ToolError::refused(RefusalToken)`, adding facts with `.fact(key, value)` (never under `refusal` or `reason`;
  `with_internal_code()` re-codes the few that report a fault on Cmdr's side). A token the window relays (a round trip's
  answer, a dialog's refusal) comes in through `RefusalToken::from_wire`, an unknown one as `somethingElse`. `from_wire`
  logs a warning for an unknown spelling (a window refusal without a constant here), and a cell
  (`refusal_tokens/tests.rs`) runs every refusal the window relays and every `RollbackRefusal` kind through it. A plain
  round trip's `refusal` (`parse_mcp_ack`) rides through too, so `set_setting`'s direct-mode refusals keep their token.
- **`with_data` refuses a token key** (debug assertion: `refusal` or `reason` in its data panics), so `refused` is the
  only door; a cell trips it. `outcome` stays only for answers and `ToolError::outcome_unknown`'s `unknown`.
- **The cell** (`refusal_tokens/tests.rs`) checks `ALL` is sorted and unique, and that every token `policy::Refusal`,
  the path door, the ask gate, and `cmdr_agent_tools::refusal_tokens()` can produce is listed. Adding a token means
  adding its constant here; the cell fails until you do.
- **What isn't a refusal token**: `outcome: "unknown"` (`ToolError::outcome_unknown`'s marker, read by
  `outcome_is_unknown`), the answer rows' sentence `reason`, memory's `refused` (stored rail rows read it back), and
  `dialog_confirm`'s frontend `reason` (internal IPC). `cmdr mcp`'s `Unreachable` tokens (`crates/cmdr-cli`) ride
  `data.refusal` too but live in that crate, which the app doesn't depend on.

## The schema gate (`params.rs`)

`validate_params(name, params)` checks a call against the tool's OWN declared schema before a handler reads a field off
it, at both dispatch entries: `execute_tool` for everything routed through the registry, and
`crates/cmdr-agent/src/tool_gate.rs` ahead of its branch, because `propose_rename_plan` needs the thread's evidence
scope and never reaches `execute_tool`. Both run for an agent call; one small object checked twice costs nothing against
a provider round trip, and neither path has to know what the other does.

It reads ONE level of ONE object schema and answers two questions: is every `required` property present, and (only when
the schema closed itself with `additionalProperties: false`) does every property present appear in `properties`. The
refusal names each offender AND lists what the tool accepts, so one turn is enough to self-correct, and carries the same
facts typed on the error's `data` member.

**Why it exists.** Handlers pluck fields off the raw `Value` (`params.get("path")`), and providers don't enforce
schemas. A model called `list_dir` with `name: "penguin"` and `nameMatch: "prefix"`; both keys vanished, an ordinary
listing came back, and the agent told the user four times over that it had searched and found nothing. Fabricating a
zero is what `CLAUDE.md`'s honesty contract exists to prevent.

**Why it stops there.** Types and enums stay unchecked: a wrong type already gets an honest, specific refusal from the
handler that reads the field, so nothing was silent there. Nesting stays unchecked: `propose_rename_plan` and
`propose_suggestions` deserialize their rows into serde structs carrying `deny_unknown_fields`, which refuses an unknown
field and names it. What those structs can't do is name the ROW, which is why `check_object` is public and the rename
boundary points it at one row at a time (`propose/DETAILS.md`).

Every schema in the table closes itself, all the way down, pinned by
`every_tool_in_the_table_closes_its_schema_all_the_way_down`: nobody reads a call before it runs, its answer reaches a
person as a fact, and an old client's `rollback: true` must refuse rather than act on less than was asked. The gate runs
before the ask, so a stray argument on a `Sensitive` tool refuses before it reaches a person. A nested object the gate
can't reach checks itself: `inspect_file`'s `parse_find` runs `gate` on `find`, since a guessed `regexp: true` would
otherwise search literally and report a zero.

## Old names (`renamed.rs`)

15 tools were renamed at once (#1995). `RENAMED` has each old name and the new one, and no alias runs a tool:

- **A name that means nothing any more** is refused as `toolRenamed` with `renamedTo`: by `unknown_tool` for an outside
  client, and by `tool_gate.rs` for Ask Cmdr, which adds the tool's schema where the model was never declared it.
  `tool_details` lists it under `renamed`. An OS without the tool says `unknownTool`, as for the new name.
- **`copy`, `move`, `compress`, `rename`, and `tag` are other tools now.** An old call has `pane`, which every pane tool
  requires and no path tool takes, so `gate` refuses it and adds `renamedTo`. ❌ Never give a path tool a `pane`: an old
  call would run (`renamed_tests.rs`).
- **A sentence quotes a one-word name** (`in_a_sentence`: "`copy` needs destination"), since it reads as a plain word,
  and `cmdr` swaps such a name for its verb only in backticks.

Renaming another tool: add it to `RENAMED`, and to a new step of `main.db`'s ladder for the stored chats
(`crates/cmdr-main-db/DETAILS.md` § v19). The path tools' handlers and files keep their `…_items` names in Rust, where
`move` is a keyword.

## An agent's path (`agent_path.rs`)

Right after the schema gate, at both dispatch entries (`execute_tool`, and `crates/cmdr-agent/src/tool_gate.rs` for
`propose_rename_plan`), `typed_params` rewrites every declared path field of the call before a person is asked about it
or a handler reads it. Handlers keep reading strings; the strings are the resolved app paths.

- **Each path through `AppHost::registry().resolve_typed(text, None, TypedBy::Agent)`** (`go_to_path/mod.rs`,
  `crates/cmdr-fs/DETAILS.md` § "Typed `..`: the volume answers it"): `~` expands, names are literal, `.` names and a
  trailing `/` drop (so `x/link/` names the link), and each `..` after a name asks the volume holding it, so
  `x/link/../y` is the link target's sibling on POSIX and `x/y` on Windows, where `ls` and Explorer put it. A path with
  no `..` asks no volume. Refusals are typed tool errors with `data: { refusal, field, path }`: `pathRelative` (no pane
  to read it from), `pathOffRoot` (a `..` above a root), `pathUnanswered` (the volume didn't answer within the 2 s
  deadline, a hung mount), `pathNotAPath`, and `pathLeadsOffVolume` (below). ❌ Never a silent re-anchor, ❌ never a
  lexical guess.
- **Two textual exceptions while `ESCAPES_LIVE` is false**: text holding an escape-range code point stays as sent (the
  typed spelling would escape it, and handlers read text), refusing only beside a `..`; on Windows a POSIX `/x` is a
  volume-relative path (a share, a phone), read with POSIX rules, a `..` there refused.
- **Outputs show a name holding an escape, and say it can't be sent back.** A model can't be trusted to echo a plane-16
  code point intact, and a mangled echo of `caf<escape>.txt` as `caf\u{FFFD}.txt` would hit the sibling. So the DTOs
  (`ChildEntry`, `PaneListingEntry`, `PaneSnapshot.path` and `cursor_item`, `SelectedEntrySnapshot`, `SearchHit`)
  serialize their name and path fields through `read::shown` (every escape as U+FFFD, the text byte for byte when it
  holds none) and carry `unaddressable: true` (`cursorItemUnaddressable` for the cursor row), skipped when false, so
  every existing output and fixture stays as it was. The field keeps the real text: `list_dir`'s size join and sort read
  it. `list_dir`'s and `list_pane_files`' `location` goes through `read::shown_location` (`Location`'s own shape plus
  the flag), and `cmdr://state` (`resources/panes.rs`) shows its `path:`, the cursor's `name:`, each file line, and each
  tab the same way, marked `unaddressable: true` or `[unaddressable]`. The MCP docs tell a client to act on such an item
  in the app (`docs/tooling/mcp.md`).
- **An input holding U+FFFD is checked against its folder** (`refuse_an_ambiguous_name`): for each name of the resolved
  path holding U+FFFD, one listing of its folder (only then, so a plain path costs nothing), and when a sibling's
  `shown()` equals the input name while its real name differs, the call refuses `ambiguousName`, shaped like its
  siblings (`invalid_params`, the kind in `data.refusal`), even when a file with the literal name exists: the agent saw
  both rows as one spelling. A folder that isn't there holds no sibling; a volume that doesn't answer refuses
  `pathUnanswered`, ❌ never a guess that the literal was meant. It covers Windows' POSIX-shaped paths too. Cells:
  `agent_path_tests.rs`, over an `InMemoryVolume` whose escaped row is built by hand.
- **The allowed-roots rule judges the resolved place.** `OffRoot` is a TEXT check and says nothing about where an answer
  lands, so the rules that keep a call inside a volume run on what the door hands on: the location resolver's
  named-volume check (`pathOutsideVolume`) sees the RESOLVED path, so naming volume `a` and stepping out through
  `a/link/..` is outside `a` when the link leads to `b`. For a WRITE's place (`Use::WriteTarget`: a proposal's
  destination, rename parent, selector root; `Use::WriteSource`: its sources, last name not followed, since a trash or a
  move acts on a link itself), the door also reads the physical place (`canonicalize` of the longest existing prefix,
  compared only, ❌ never echoed) and refuses `pathLeadsOffVolume` with `resolved` when that sits on another registered
  volume than the text: the review would otherwise show one disk while the write lands on another. Reads follow links as
  the OS does; the content gate realpaths on its own (§ The sensitive-content gate). Local paths only: a scheme path's
  links are its server's, and SFTP's `..` refuses a target off its root already. The comparison is by volume: the same
  registry root holds both places, or the physical place sits under the text volume's OWN physical root with no other
  registered root nested between (a root registered behind a link, `/tmp/x` on macOS, a `subst` drive or a mapped share
  on Windows, still holds its own folders). A non-Unicode physical name compares by its nearest Unicode ancestor, and a
  walk that can't finish refuses `pathUnanswered`. A dangling link in the walk (`canonicalize` fails on it) is followed
  by its `read_link` text, relative to its folder, so a create through it (a folder made below it, an `O_CREAT` on the
  link itself) is judged where it lands; more than 32 in a row (a loop) fails closed as `pathUnanswered` (#1354).
- **A review re-checks a stored destination** (#1354): a link can appear under it while the group waits, so the review
  read (`commands/agent/suggested_ops_checks.rs::destination_lands_on`, every render) re-runs the `WriteTarget` walk
  through `write_lands_off_volume` and the card names `destinationLandsOn`, where the files really go. Disclosed, ❌
  never refused at approval: an approved group runs as if the person started it
  (`crates/cmdr-agent/src/suggestion_answers/CLAUDE.md`). A walk past the host's 2 s deadline (a hung mount) is
  `Landing::Unchecked`, which the card shows as `destinationState: unknown` ("couldn't check"), ❌ never as landing
  where its text says. The walk takes a slot of the list's destination-check gate (`held`), freed when the walk's thread
  ends (`apps/desktop/src-tauri/src/suggested_ops/DETAILS.md`).
- **Which fields** is `fields(tool)`: for the crate's own tools (`create_folder`, `create_file`, `tag`) the crate's
  request types declare them (`cmdr_agent_tools::path_fields`, a `parent` a write target and the tag `paths` write
  sources), so a path field the door misses can't exist for those; for the app's tools, JSON pointers with `*` over
  arrays, plus a scope string (split and re-spelled by the search parser's own rules,
  `cmdr_search::query::split_scope_segments` and `escape_scope_value`, read with this platform's flavor
  (`crates/cmdr-search/DETAILS.md` § "The scope text"), so a quoted or escaped part can't hide a `..`; `!` excludes;
  only absolute parts resolved, a `~name` staying a pattern) and `await`'s `value` under `condition: "path"`.
  `every_path_shaped_schema_property_is_a_declared_field` walks every schema for `path`, `paths`, `sourcePath`, `under`,
  `scope`, `parent`, and `destination`, so a new one is declared or listed as no app path with why (the memory tools'
  jailed relative path, `eject`'s enum, `propose_server`'s remote root). Cells: `agent_path_tests.rs`, real links over
  `AppTestDir` on every OS.
- **A resource query passes it too**: `cmdr://importance`'s `path` and `under` go through `read_path` (the `Use::Read`
  door) in `resources/importance.rs::typed_query`, so a refusal is the same typed tool error, `field` naming the query
  key.
- **Inside a handler, path arithmetic is the app path's** (`wire_path::read_on_volume`, then `parent`, `file_name`,
  `join`): a rename proposal's sources (`multi_rename`, `propose/rename`'s plan, preflight, and the spine's
  `shared_parent`) join and split by `/` on every OS. A `Path` join gave `C:/x\a.jpg` on Windows, a source the approval
  couldn't find and a swap preflight couldn't see. A name the folder can't hold as one name (a `\` under a drive folder)
  refuses typed (`nameNotJoinable`, a preflight `NameNotAllowed`), ❌ never dropped. The engines take the typed path:
  the name rules through `Operations::naming_in_folder`, the git portal through `wiring::portal_serves`, the sheet's
  sessions by the folder's app path itself, and `list_dir`'s physical walk crosses name by name (`gate.rs::native_walk`,
  a `..` kept as a step up for the OS to resolve).

## Scopes

What a caller working under a grant sees and touches. Only a `Granted` socket caller has a scope (`ToolCtx::scope`), so
Ask Cmdr, the HTTP door, and an agent with no grant never reach any of this: their calls go through `typed_params` as §
An agent's path says. **No grant can exist in a running app until G6a**: the one lookup that hands out a scope is
`Lookup::granted_for_test`, `#[cfg(test)]`.

**The pieces**: `cmdr-grants` holds the rules (`ResolvedScope::contains`),
`crates/cmdr-agent-tools/src/granted/scope.rs` this computer's facts (`AgentScope`), `agent_path/scoped.rs` the door
(`ScopedDoor`), and `granted.rs` the order things happen in (`granted::clear`, `granted::pane_inside`). `execute_tool`
reads the pane facts, asks `admit`, checks the schema, then hands a granted call to `clear`.

- **One walk.** The door, `list_dir`'s gate, and the local reader's links all cross a path with
  `cmdr_agent_tools::place::physical_place`: the caller's check first, then the Full Disk Access question, then the
  look. The door's check is the scope, so **a name past the edge is never looked at**. `Touched`, the counting disk
  access of the test rig, pins that.
- **A missing and an existing place outside answer the same**: `outsideGrant`, with `field` and `path` as the caller
  wrote them, and nothing about what stopped the walk. So do a look that failed on the way (a missing folder, a
  permission) at a place that isn't inside, and a `volumeId` nobody has. The folders above a picked one are passed
  through, never inside.
- **A never-grantable place refuses `protected` with its `kind`**, there or not: the kind comes from the path's text.
- **A place is on its own volume.** A native path is on the innermost mount; one no registered volume covers is a
  stranger's, inside nothing. A `volumeId` beside a path has to name the live volume the place is on, or it's outside:
  the location resolver would read the path under that volume's root instead. Where a volume is Cmdr's own connection (a
  share over SMB), links are the server's, so nothing there is walked.
- **A spelling that could mean another name is re-read before it counts as inside**: on a folding volume, a non-ASCII
  name, or a Windows `~1` short name, is judged by the name the folder lists (`respelled`).
- **The walked places ride along** (`WalkedPlaces` in `CallCtx`), so `list_dir` and `folder_sizes` list the place the
  door resolved and don't walk again.
- **A link says nothing about what it leads to.** An agent can put one to anywhere in a folder of its own, so no answer
  to a scoped caller tells a link to a folder from a dead one (`ToolCtx::reads_through_links`, the crate's `LinkRows`):
  `list_dir`, `list_pane_files`, `propose_rename_plan`, and `multi_rename`, which reads no media fields off one either.
  ❗ A new tool that lists entries or stats one has to ask the same.
- **What a place shows can come from elsewhere, so it's outside** (`shows_what_isnt_there`,
  `reads_a_part_behind_a_link`): a repository's branches and history under `.git` (git takes the nearest repository
  above, or the one a `.git` file names), a backup's snapshots, and a RAR archive with a link beside it that could be a
  later part.
- **`..` past the edge refuses**, for a write too, and nobody is asked: only looking could say where it leads, so
  there's no honest question to put.

**A create or a tag** (`create_folder`, `create_file`, `tag`) is judged whole, then `admit` decides:

- Everything inside, and undo can reverse it: it runs unasked, journaled as an outside client's. With history off, or an
  undo that can't, a person is asked.
- Anything outside: a person is asked with `AskFacts::LightWrite`, worded from the call as given. No plan runs and
  nothing outside is looked at. Where links inside the grant lead out, the question says where (`leadsTo`), and a yes
  acts at that place. The call is judged again after the yes, so a link swapped meanwhile is `changedWhileAsking`.
- A dry run plans inside and refuses outside, before any plan.
- **A create's new name is judged beside its folder**: it isn't a path field, and `create_folder` with `parent: ~` and
  `name: Documents` makes a lent folder.
- Every other write over path fields (`copy` and its siblings) refuses `needsPerson` before anything is looked at, until
  G9a gives it a queue.

**A pane tool** (`reach: Pane`) needs everything it acts on, lands in, or writes to inside (`granted::pane_places`),
judged before the window hears of the call. One place outside refuses `paneOutsideGrant`; a missing fact refuses
`paneUnknown`. The facts come from the window, never from the disk (`granted/window.rs`):

- **The window is asked first** (`mcp-panes-now`): it pushes both panes and their tabs, and says where each pane is and
  which one has focus. A pane its mirror contradicts, or a window that doesn't answer, is unknown. The mirror alone
  trails by a debounce, doesn't cover every kind of pane, and takes `sort` or `set_view_mode` for a focus change the
  window never made.
- **One granted pane call at a time** (`pane_turn`), from the judgement to the answer: two steps back at once are each
  fine alone. A `Sensitive` one doesn't take the turn, since a person can take minutes to answer.
- **The handler holds the pane to what was judged** (`HeldPane`, `ToolCtx::refuse_if_the_pane_moved`, `paneMoved`): the
  folder for `create_folder_in_pane`, `create_file_in_pane`, `multi_rename`, and `list_pane_files`, the entries too for
  `tag_in_pane`, and the one entry for `open_under_cursor` (`onlyPath`, checked by the window as it opens).
- **A pane's own write is judged like the path tools'** (`pane_write`): in the folder a link leads the pane to, never
  over a place outside, and only when undo can reverse it. What would ask there refuses `needsPerson`: a pane tool has
  no question of its own, and `create_folder` does.

What each one touches:

- `initiate_copy`, `initiate_move`, and `initiate_compress` need BOTH panes: their dialog writes into the other one, and
  what it reports names it.
- `nav_back` and `nav_forward` read `TabInfo.history`, the two folders one step away, which the frontend pushes for
  this.
- `open_under_cursor` is judged where the cursor's row leads; `create_folder_in_pane`, `create_file_in_pane`, and
  `tag_in_pane` by each entry they write (none for a `tag_in_pane` with nothing named or selected, which its handler
  refuses).
- `sort` and `set_view_mode` are pane tools: they name a pane, and a sort by tags reads its files.
- `select_volume` lands on the volume's last-used folder, which only the window knows, so the whole volume has to be
  inside, and the window gets the judged volume's id alone. `tab reopen` and a folder-wide tag rename are unknown for
  the same reason.
- `tab close` counts every tab it could land on.
- ⚠️ A person navigating in the moment between the judgement and the window's own step can still put one step
  (`nav_back`, `scroll_to`, a dialog that opens) in the folder they moved to. Nothing is written there, and the dialogs
  a person confirms still stand (`docs/threat-model.md` § Other local processes).

**A tool that filters** (`reach: Filters`) names places it wasn't handed, so it judges each one itself:

- **`search`** and the job tools ask the crate's `CallCtx.scope`: `crates/cmdr-agent-tools/DETAILS.md` § "Under a grant"
  and § "Whose operation it is".
- **`list_volumes`** (`snapshot_volume_map_inside`, which `app_state` shares) lists the volumes with something inside,
  the ones that are away and covered (a saved server under the servers' row), and the favorites whose folder is inside.
  Nothing says how full a volume is.
- **`connect_volume` and `upgrade_smb_to_direct`** refuse `outsideGrant` for a volume `list_volumes` wouldn't list,
  there or not, before anything is dialed. A share at two addresses is reached at the caller's own (`connect.rs`'s
  `Given`), and `opensAt` is left out when it's outside.
- **`favorites`**: a caller has the ones whose folder is inside. The id of another refuses like an id nobody has, and a
  new order leaves the others in their places.
- **`app_state`, `read_resource`, and an outside client's `resources/read`** go through `resources/granted.rs`
  (`resources/DETAILS.md` § Under a grant).
- **`await`** watches through the same judge (`GrantedViews`). A pane outside times out as `paneOutsideGrant` whatever
  it shows and whatever was asked of it. A volume outside has no index, another's operation is unknown, and
  `operations_idle` waits for the caller's own. `afterGeneration` refuses and no answer names a generation: that counter
  moves with every pane.

**What a pane tool says**: `list_pane_files` gives an entry outside no size and no date, and where the pane's order
would say it, puts those entries last. Links go last with them in every order: one that leads to a folder stands among
the folders, and an agent can put a link to anywhere in a folder of its own. In such a pane `move_cursor`, `scroll_to`,
and `select` take no row number (`NO_ROW_NUMBERS`). A pane that went elsewhere than it was sent isn't said to be at a
folder outside, or on which volume (`nav.rs`'s `ack_for` and `still_on_another_volume`). `multi_rename` has no date for
an entry outside, so a mask that asks for one finds none, and counts (`[C]`) a selection in that same order.

**What a reader says**: `list_dir` and `folder_sizes` read the index through `crates/cmdr-agent-tools/DETAILS.md` § "The
index under a grant". `folder_importance` answers `notShown` for a folder that holds one left out, and no generation.
`image_facts` asks only the volumes inside, and gives no coverage, which counts every photo on a volume.

**The file that's read is the one that was judged** (`read/inspect/held.rs`, and `held_rows.rs` on top of it). The door
hands on a place with no link in it, and every open looks that path up again, so a program running as the person could
swap a folder of its own for a link in between, as often as it likes. `inspect_file` holds the file's folder open,
judges where that is, and opens the name in it, following no link (`cmdr_fs::held_folder`), at every open there is.

- A place that leads out by then is `missing`, whether something is there or not.
- An archive is read through a disk that opens the same way (`HeldDisk`), later parts and archives inside it included,
  ❌ never through the volume the panes share. The members of one solid archive don't share a decode then, so they cost
  more, a self-extracting `.exe` reads as a program, and an archive the person unlocked reads as locked. Whether a name
  is an archive's is still asked by path.
- `image_facts` with image indexing off looks at a temp copy, since the engine takes a path.
- `multi_rename`'s media fields read through the same disk (`actions/multi_rename/granted.rs`).
- Where links are a server's to follow, the volume reads the file, as for anyone.
- **`about_item` is `Unscoped`**: Spotlight, code signing, and git open the item by its path, each for itself, so
  nothing can hold them to the file that was judged. Opening it up is a step of the plan
  (`docs/specs/agent-grants-plan.md` § G4c).

**What a grant can't filter yet refuses.** An entry whose answer names places the door doesn't judge declares
`Reach::Unscoped(reason)`. `compare_folders`, `propose_suggestions`, and `unlock` are `Unscoped` because they go past
their path fields: down into folders the grant leaves out, or naming another archive in a refusal. So is
`propose_server`: it says when a server is saved already, and rewrites a waiting suggestion by its id.
`remove_manual_server` asks a person about a server nobody saved too, so only a yes says which exist.

**`ToolCtx` can't be built half-right.** Its caller, agent, scope, and walked places are private, and each constructor
sets them from one source: `for_socket` takes the lookup whole, so a granted caller always comes with its scope, and
nobody else can carry one. `clear` still refuses `needsGrant` for one without.

Tests: `granted_tests.rs` (whole calls through `execute_tool`), `granted_search_tests.rs`, `granted_jobs_tests.rs`, and
`granted_views_tests.rs`, `granted_volumes_tests.rs`, and `granted_reads_tests.rs` (the filters and what a reader says),
`read/inspect/held_tests.rs` (a folder swapped after the door), `agent_path/scoped_tests.rs` (the door over real links),
`crates/cmdr-agent-tools/src/granted/scope_tests.rs`, all over `grant_rig.rs`.

## The access classes

`access` says what the tool does, whoever calls it (decision D49: **one registry, no parallel table**):

- `Read`: reads state.
- `ReadContents`: reads inside files, or image-derived text (`inspect_file`, `image_facts`, `search_photos`), or what
  only Cmdr's Full Disk Access reads about an item (`about_item`). Exactly `Read` for the agent.
- `Propose`: stages a proposal, described below.
- `Memory`: writes only the agent's memory folder.
- `Session`: opens a session to a place the user saved, with stored credentials (agent invariant 7, § The `Session` tier
  below).
- `AppState`: changes what's on screen, never data.
- `Initiate`: opens a dialog or editor a person confirms.
- `LightWrite`: writes with no confirmation, the ONE written exception (`create_folder_in_pane` and
  `create_file_in_pane` with a name, and the path-addressed creates and `tag`).
- `Sensitive`: runs after a person confirms an Ask.
- `AskCmdrOnly(reason)`: reads something only Ask Cmdr may know, on a turn the user started (§ The rule).
- `DevOnly(reason)`: never the agent, and an outside client only in direct mode (§ Direct mode).
- `GrantRequest`: the one access a socket caller with no grant can run (`request_access`, G6a); Ask Cmdr and the HTTP
  door refuse it. No tool declares it yet.

Every class except `Read` and `AppState` is hand-allowlisted (`EXPECTED_*_TOOL_NAMES`), and `DevOnly` is pinned by name.

**Decision: `unlock` is `AppState`, so an archive password goes through the model.** David accepted that: what the
provider keeps is the user's retention policy, and `docs/security.md` § Cloud AI egress (to the user's LLM provider)
lists it among what reaches the provider.

**A tool's class must be honest**, so a tool whose power depends on a parameter gets split: `dialog_confirm` left
`dialog`, and `queue_move_locked` left `queue`. Three can't split, so each takes its upper bound:
`create_folder_in_pane` and `create_file_in_pane` are `LightWrite` (a name creates, no name opens the dialog, and
`admit` answers the same for `Initiate` and `LightWrite`), and `open_under_cursor` is `Sensitive`, with a plan answering
"no ask" when opening would only browse. `tag_in_pane` is the same shape: `Sensitive`, and `plan_tag` asks
(`AskFacts::TagRename`: old name, new name, "every file on this disk") only for `action: rename` with
`scope: spotlight`, which reaches files nobody has open. The count isn't in the question: it needs a Spotlight query,
and a hung Spotlight would hold the question. Colors, `add`, `remove`, and the two folder scopes need nobody.

⚠️ **`Access::Memory` writes only `<data-dir>/ai/memory/`.** Three things hold that: the jail in
`crates/cmdr-agent-memory/` (relative `.md` paths only, no `..`, no symlink along the chain, containment re-checked
against a canonicalized parent); the hand-authored `EXPECTED_MEMORY_TOOL_NAMES` allowlist, which exists for the same
reason the `Propose` one does (no structural check can prove a handler stays in a jail, so a human puts each name there
having read it); and `admit`, which keeps an outside client out off direct mode, since nobody's agreed to a filesystem
write over HTTP. Depth: `crates/cmdr-agent-memory/DETAILS.md`.

## Who's calling (`Caller`, `ToolCtx`)

`policy.rs`'s `Caller` is `Agent { origin }`, `External { direct }` (the debug HTTP door), or `Socket { standing }` (an
outside agent on the agent socket, never direct mode). Dispatch builds one `ToolCtx` per call, through the constructor
for its caller, the only way to make one: `ToolCtx::for_agent` (`crates/cmdr-agent/src/tool_gate.rs`, from the turn),
`ToolCtx::external` (`mcp/handler.rs`, the door), or `ToolCtx::for_socket(lookup, cancel)` (the socket, with the
client's disconnect as its cancel). Who it is and what it may see (`caller()`, `agent()`, `scope()`, `walked()`) can't
be set from outside `policy.rs`. A handler that needs it takes the table's `ctx_params` shape. `ToolCtx::agent` is the
socket caller's `AgentCall` (key, id, label), `None` for everyone else and for a socket peer the kernel couldn't name;
`hosted::call_ctx` hands its `AgentRef`, the scope, and the walked places to the crate's `CallCtx`. Meta tools aren't
tools to either outside caller.

- `Caller::initiator` is who the operation log credits: `Agent` → `agent`, `External` → `aiClient`, whoever confirms it.
  A propose tool stores it on the group (`NewGroup::proposer`), and the approval credits it, so an outside client's
  approved proposal is never Ask Cmdr's.
- `Caller::guarded` is everything but `External { direct: true }`. What a guarded caller opens must arm before a
  keystroke can touch it (`apps/desktop/src/lib/ui/DETAILS.md` § The started-elsewhere guard), since someone may be
  typing elsewhere as it appears. Direct mode is the way out: a test run or a developer's environment said this client
  may go past a person.
- `ToolCtx::stamp` puts both on an event's payload as `initiator` and `guard`. Every opener of a dialog or editor uses
  it, and so does a direct create. `mcp-listeners.ts` reads them failing closed: anything but `agent` is `aiClient`, ❌
  never `user`, and only a plain `false` turns the guard off.
- `dialog open about|onboarding|settings` reaches the main window as `execute-command` down the `mcp` road, which its
  dialog gate lets by, so the About card and the wizard refuse here while another soft dialog is up, naming it in
  `data.blockingDialog` beside `refusal: "dialogOpen"` (`refuse_behind_open_dialog`). The command's usage count says
  `mcp` with no `caller`: the event carries no initiator (`analytics/DETAILS.md` § How each command was triggered).
- A guarded `dialog open onboarding` refuses (`onboardingNeedsPerson`): the wizard isn't a `ModalDialog`, so nothing
  arms it, and it holds the AI setup. A guarded `open_search_dialog` always opens in `filename` mode and says so: its
  default is `ai` with `autoRun`, the nested LLM call `ai_search` is `DevOnly` for.
- **The write commands take a required `initiator`**: `create_directory`, `create_file`, `rename_file`, `move_to_trash`,
  `delete_files`, `trash_files`, `copy_between_volumes`, `move_between_volumes`, `rename_by_move`, `compress_files`, and
  `rollback_operation`. A missing one was recorded as `user`, so provenance failed open. `cancel_write_operation` has
  none on purpose: `apps/desktop/src/lib/file-operations/DETAILS.md` § Rollback asks first.

## The human gate (`ask.rs`, `ask_plans.rs`)

A `Sensitive` tool's table entry names an `ask:` plan, and `execute_tool` runs it through `ask::gate` after the schema
gate and before the handler, only when `admit` answers Ask, so direct mode never reaches it. A test pins plan and
`Sensitive` to each other, both ways.

- **A plan only reads, and runs twice**: once to word the question, and again after a yes. Different facts, or a plan
  that no longer asks, refuse with `data.refusal: "changedWhileAsking"`. So every `Sensitive` tool gets the re-check for
  free: `eject`'s volume, `set_setting`'s old value, `open_under_cursor`'s path.
- **`AskFacts` is typed, and every string in it is `fact_text`**, which is `cmdr_about::text::model_text` (the one
  sanitizer, `crates/cmdr-about/DETAILS.md` § Text from the item): no control, bidirectional-override, or invisible
  characters, since `cod\u{202E}fdp.command` would read as a PDF and a zero-width mark makes one name look like another,
  and bounded by dropping the middle, since a name's end says what it does. The facts reach the person's dialog and the
  re-check's comparison, never a model.
- **A volume in a question goes by the name a person knows** (`ask_plans::volume_name`): its switcher row's name from
  `snapshot_volumes`, else the registered `Volume::name()` (a row the snapshot doesn't carry: a Linux drive past `root`,
  a listing that timed out), and only then its id. The "Turn indexing on?" dialog once showed a raw `vol-…` id on
  Windows, whose snapshot listed `root` alone. `OpenFile.path` is the one exact string, kept for comparing; `shownPath`
  is what a person reads.
- **A path write asks with `AskFacts::PathWrite`** (`ask_plans::path_write_plan`): the crate plans the write
  (`cmdr_agent_tools::write::plan_transfer`: every end placed, the sensitive gate run, the destination's identity and
  each source's fingerprint read, undo's verdict from the engine), and the question shows that plan: action, item count,
  the first names, destination and its volume's name, the clash answer, and whether undo can reverse it. A protected end
  refuses (`protected`, `writeProtected`, …) BEFORE anyone is asked; an end that can't be placed asks nobody, and the
  call answers the miss itself. **The facts carry the whole `WriteIntent`** (`#[serde(skip)]`, `#[specta(skip)]`: the
  dialog sees the words, never fingerprints), so the second read compares it whole, and a link swapped in at the
  destination or a source touched during the question is `changedWhileAsking`. After a yes, `hosted::call_ctx` hands the
  intent to the handler as `CallCtx::agreed`, which the start runs from (`crates/cmdr-agent-tools/DETAILS.md` § The
  transfer layer); the start checks the destination's identity once more (`destinationChanged`). `copy` and `move` name
  it through `plan_copy_items` and `plan_move_items`, and `trash` through `plan_trash_items` (the crate's `plan_trash`:
  a trash has no destination); a `dryRun` asks nobody (`NoAsk`).
  `apps/desktop/src-tauri/src/tool_cells/path_write_tests.rs` drives all three with the app's real rules.
  `extract_archive` names the same question through `plan_extract_archive`, over the archive's top-level entries as the
  sources (the dialog reads as a copy, each item's folder is the archive; `extract_path_tests.rs` drives it with the
  app's real archive routing and rules). `rename` and `compress` plan through `plan_rename` / `plan_compress`: a
  rename's items carry `PathWriteItem::new_name`, so the question lists each old name beside its new one, and a
  compress's question names the archive it makes. `apps/desktop/src-tauri/src/tool_cells/path_write_tests.rs` drives
  them with the app's real rules.
- **A create or a tag under a grant asks with `AskFacts::LightWrite`** (`granted.rs`, § Scopes), the one question that
  isn't a table entry's `ask:` plan, because it depends on the caller's grant. It carries the action, the names as
  given, where links really lead, and what undo can do, or, for a place outside the grant, that Cmdr hasn't looked. The
  judged places ride along unserialized for the re-check.
- **`tag_in_pane` asks only for a rename over the whole disk** (`ask_plans::plan_tag`,
  `AskFacts::TagRename { from, to }`): the question names the old and new tag name and says it reaches every file on
  this disk. The folder scopes, `add`, `remove`, and the color actions answer `NoAsk`. No count: it would take a
  Spotlight query before the question.
- **Answers**: `declined`, `expired` (five minutes), `cancelled` (the turn's Stop, or the client going away), and
  `noWindow`, each in `data.refusal`; another dialog in the way is `refusal: "dialogOpen"` with `data.blockingDialog`.
  One question at a time, in `ToolAskRegistry`: a second is `blockingDialog: "tool-ask"`. A reload wakes the wait
  (`register_known_dialogs`), and the drop guard takes the question down however the wait ends, a dropped future
  included.
- **Before the main window's frontend first registers its dialogs, the answer is `noWindow` at once**
  (`SoftDialogTracker::frontend_registered`, a latch only a background close resets: `forget_frontend`). The window
  exists about 30–40 s before a cold dev frontend mounts, so a call there used to put up a question nothing listened
  for, and wait until the mount woke it.
- **With no window (background mode, `apps/desktop/src-tauri/src/background`), every tool that needs the frontend
  refuses with `noWindow`**, the same `data.refusal` a question gets: `wait_for_ack` and the round trips
  (`mcp_round_trip_parsed`, `resource_round_trip`) check `main_window_visibility::is_windowless()` first, so a pane or
  dialog tool answers at once instead of timing out as `outcome_unknown`. `cmdr://state`'s `window:` line says so up
  front.
- **Decision: raw `emit_to` for the two events**, with the specta structs naming the wire and the types. The specta
  helper panics when events aren't mounted, and one of these sends runs in a destructor.
- **Decision: `open_under_cursor`'s last check is in the frontend**, in `entry-activation.ts::openForTool`, at the
  moment it opens. The plan's re-read leaves a gap a concurrent `move_cursor` could use, so the yes crosses as
  `expectedPath` off `ToolCtx::asked`. With no question asked, a guarded caller sends `mayLaunch: false`: a folder under
  the cursor at plan time must not become a `.command` at open time, launched with nobody asked. `resolveActivation` is
  the one decision chain, shared with Enter, so "what would this do" can't drift from what it does. A document package
  set to Browse is still a file and launches, which is why the plan reads the activation and never the policy.
- **Decision: `set_setting` asks unless the registry says otherwise.** `mcp-describe-setting` reports the facts and
  `setting_plan` decides, so a setting outside the registry refuses, a `mcpAskFree` one needs nobody, and a write that
  changes nothing needs nobody. `mcpSettable` and managed locks refuse first, ask-free or not, and they stay in
  `mcp-main-bridge.ts` too, because direct mode skips the plan.
- **Stop**: `stop_may_abandon` keeps `Sensitive`, `Initiate`, and `LightWrite` to their own bounded end. Stop while the
  question is up answers through the token; Stop after a yes lets the handler finish.
- `dialog_confirm tool-ask` is a direct client's yes, and `dialog close tool-ask` is a no. The dialog's half:
  `apps/desktop/src/lib/tool-ask/DETAILS.md`.

## Direct mode

What lets an outside client use the tools that go past a person (`policy.rs`). It exists so the E2E suite and an agent
driving a dev build can reach everything. The agent never gets it, and ❌ no production user ever has it.

- **On** only in a build that honors the environment (`E2E_HONORED`: debug or `playwright-e2e`), and there only during
  an E2E or capture run (`test_mode::automated_run`) or when `CMDR_MCP_DIRECT_MODE=1` asks (exactly `1`).
  `direct_mode()` reads both per request. A test flips it with `set_direct_mode_for_test`.
- **A release build is never in it**, whatever the environment, `settings.json`, or the Keychain say. Every variable is
  readable in every build, so the build check is the whole guard;
  `a_release_build_is_never_direct_whatever_the_environment_says` pins it.
- **Decision: env only, no setting** (David, 2026-11-03). A Settings switch let a person (or a same-user process that
  wrote `settings.json` and a Keychain item) hand an outside client Cmdr's Full Disk Access with nobody watching. A
  stale `developer.mcpDirectMode` key in someone's `settings.json` parses and turns nothing on; launch reads no Keychain
  item to clean anything up.
- **Off**, a `DevOnly`, `ReadContents`, or `Memory` tool, and `multi_rename`'s media fields, refuse an outside client
  with `data: { refusal: "directModeOff" }` (`admit`), saying the person can do it in Cmdr. `tools/list` still lists
  them.
- **Decision: an outside client reads file contents only in direct mode.** `ReadContents` covers `inspect_file`,
  `image_facts`, `search_photos`, and `about_item`, and `multi_rename`'s media fields refuse the same way, closing the
  side door. `about_item` reads no contents, but as `Read` any process holding `mcp.token` could ask where every file in
  `~/Downloads` came from and when it was last opened, which it can't learn without its own Full Disk Access. Otherwise
  any local process able to read `mcp.token` could read what Cmdr's Full Disk Access reaches, silently. Reading
  `cmdr://` resources stays allowed.
- **On**, an outside client's successful content read lands in the security log, by tool and never by path
  (`McpContentRead`).
- **Off, a `Sensitive` call waits for a person**, and the reply can't say so until it ends: the transport answers in
  plain JSON (`apps/desktop/src-tauri/src/mcp/DETAILS.md`), so no progress note can go out mid-call. What a caller sees
  instead: the MCP `initialize` instructions (`mcp/handler.rs`'s `INSTRUCTIONS`), `tool-ask` under `cmdr://state`
  dialogs, and a `cmdr_tools::ask` INFO line when the question goes up. A client timeout under `ASK_EXPIRY` ends as
  `cancelled` and takes the question down, which reads like a hang (#1204).

**How a QA agent quits a dev app.** Launch it in direct mode (`CMDR_MCP_DIRECT_MODE=1 pnpm dev --worktree <slug>`, from
the worktree); then `quit {}` answers at once: `quitting` with nothing running, the process and its `pnpm dev` wrapper
gone a moment later, or `held` with the copy that holds it, answered by `dialog_confirm {"type": "quit-confirmation"}`
or `dialog {"action": "close", "type": "quit-confirmation"}`, or quitting by itself when the 15 s countdown runs out
(verified on a debug worktree build, `./scripts/mcp-call.sh`, 2026-12-02). Off direct mode, `quit {}` puts the question
in front of a person and waits up to five minutes; with nobody there, stop the app by its pid instead
(`pgrep -fl '<worktree>/target/debug/Cmdr'`, then `kill <pid>`; `apps/desktop/DETAILS.md` § Running).

## The `Session` tier

`upgrade_smb_to_direct` moves a share that's already mounted to a direct session, and refuses `directConnectionOff`
while a person keeps direct connections switched off, for the share or for all of them: no question goes up for this
tier, so ❌ it never overrides a switch. `connect_volume` connects a saved place without taking a pane over;
`select_volume` on one (a pinned server or share in `cmdr://state`) switches a pane to it, and the pane brings it to
life itself (`place-connect.svelte.ts`, through `servers/connect-flow.ts`), with the sign-in sheet for anything missing.
Handler and rules: § Connecting a saved place.

## The `Propose` tier

**The invariant: the agent can propose; only the user can approve.** Approval originates in the frontend as a user
action. There is no tool, and never will be a tool, that approves a proposal. Without that, `Propose` is a write with
extra steps. A `Propose` tool stages a proposal and opens a review surface; it mutates nothing — no filesystem write, no
silent config mutation. That is its entire power.

Three things make it hold rather than merely be intended:

- **A hand-authored allowlist, not inference.** No structural check can prove a handler doesn't mutate, so
  `EXPECTED_PROPOSE_TOOL_NAMES` (in `tests/tool_registry_tests/access.rs`) lists every `Propose` tool by name, and
  `each_hand_authored_class_is_exactly_its_allowlist` fails if an entry is tagged `Propose` without being listed:
  `propose_rename_plan`, `propose_suggestions`, `propose_server`, and `multi_rename`. Widening that power remains a
  deliberate act a human signs off, having read the handler.
- **No schema has a way past a person.** `dialog_confirm` is the one way there is, and it's `DevOnly`:
  `no_schema_has_a_way_past_a_person_and_the_agent_never_gets_the_one_there_is`.
- **Payloads are capped, per tool.** A `Propose` payload must be bounded the way `image_facts` caps at 200 paths: a
  proposal the user can't actually review is one they can only rubber-stamp, which dissolves the invariant. The cap
  can't be enforced generically (payload shapes differ), so each `Propose` tool honours it explicitly and pins it with
  its own test. `multi_rename` caps a proposal at 10,000 renames: a pattern rename is reviewable by its rule plus a
  paged sample, which hand-picked names aren't.

**Consent is unaffected.** Proposals flow agent → user, never to the provider. `Propose` adds no egress, so the
provider-egress question and `CLOUD_AI_CONSENT_VERSION` are unchanged by this tier.

**Param naming is camelCase** (`tabId`, `timeoutSeconds`, `sizeMin`, `onConflict`). Tool names stay snake_case. Don't
add snake_case params; agents pattern-match across tools and every inconsistency is a guessed-wrong call.

## Why the TS parse layer stays separate from the registry

The `mcp_tools!` registry single-sources the **Rust** side (list, dispatch, and what `admit` reads). The frontend's
per-event validate-parse layer in `apps/desktop/src/routes/(main)/mcp-listeners.ts` is deliberately NOT folded in. It's
a transport adapter on the other side of the IPC boundary: it validates the _event payloads_ the handlers emit, not the
tool schemas, and those payloads are unchanged. Folding it into the registry would require generating TypeScript from
the Rust table (a Rust→TS codegen pipeline) — a much larger, separate effort.

## Key decisions about the surface

### Why agent-centric API?

The original design mirrored keyboard shortcuts (43 tools like `nav_up`, `nav_down`). This forced agents to make dozens
of calls to find a file. The agent-centric redesign consolidated to semantic tools (`move_cursor(index=42)`,
`nav_to_path("/Users")`). This reduced round-trips from 6+ reads to 1 (`cmdr://state` resource).

Tool results and resource content are consumed by LLMs, not parsed by code. Output doesn't need to be JSON, YAML, or any
structured format. Anything that reads well to a human and is concise works. Tool results are plain text
(`"OK: Navigated to /Users"`, aligned columns for search results), resources use YAML or plain text. Errors are still
JSON-RPC error objects, but the `content` field is plain text. Optimize for readability and token efficiency, not
parseability.

### Why stateful architecture?

Without state, resources would need to query the frontend on every read (slow, async). Storing state in Rust allows
synchronous reads. The frontend syncs state after meaningful changes (file load, cursor move, selection).

### Why no `fs.read` or `fs.write` tools?

A tool does what a person could do in the UI, through the same gates, so `admit` has a class to judge and a person has a
dialog to read. Reading inside a file is `inspect_file`: bounded, through the viewer, and past `sensitive.rs`. Writing
is a dialog, a question, or a proposal. `apps/desktop/src-tauri/src/mcp/tests/security_tests.rs` pins that no `fs.` or
`shell.` tool exists.

### No `open_select_dialog` twin

**Decision.** We expose `open_search_dialog` but NOT an `open_select_dialog` counterpart for the AI-selection dialog.

**Why.** Coverage: the `select` tool already selects by names, index range, or all, and `ai_search` already runs a
natural-language query — together they cover what the Selection dialog does programmatically, so a dialog-opener adds
little. The Selection dialog IS registered now (`selection-add` / `selection-remove`), so `dialog close` reaches it and
an opener would ack on `SoftDialogAppeared` the same way `open_search_dialog` does; what's left to build is an FE
prefill listener plus the tool/handler/tests. Add it when an agent actually needs to hand a human a pre-filled selection
to review, not for symmetry.

### No `duplicate` tool

**Decision.** The Duplicate command (⌘D, the context menu, the File menu) gets no MCP tool of its own.

**Why.** Coverage again: `initiate_copy` into the folder the items already live in IS a duplicate, and an agent gets
there by pointing the other pane at that folder, which it can already do with `nav_to_path`. A dedicated tool would add
a second name for one operation and a second path into the same engine, for no capability the surface lacks. The human
command exists because a person shouldn't have to arrange two panes to duplicate a file; an agent has no such trouble.

### Why no file-content read tool (`read_file`)

**Decision.** No tool or resource returns a file's raw bytes. `inspect_file`, `image_facts`, `search_photos`, and
`multi_rename`'s media fields are the bounded ways in, and an outside client gets them only in direct mode (§ The rule).

**Why.** File-content access is the privacy + prompt-injection surface that needs real guardrails: size caps, per-read
budgets, a sensitive-path denylist, per-read logging, and explicit consent. The denylist is § The sensitive-content
gate. Don't add a `read_file` tool or a `cmdr://file?path=` resource.

## Why it links tauri

58 files take an `AppHandle`: the pane-driven handlers read managed state (`cmdr-ui-state`'s stores, `AgentDb`), emit
events, and wait for the window's answers. So the crate isn't on `index-crate-isolation`'s app-free list, which would
refuse `tauri`. Cutting it means an emit, a round trip, and the three stores in `FromApp`; until then, nothing here may
name the app, which cargo holds, and a type a core-only binary needs belongs in `crates/cmdr-agent-tools/`.

On Windows, a program that links `tauri` starts only with a manifest that asks for Common Controls v6, so `build.rs`
embeds `windows/test.manifest` in this crate's test programs. Any other crate that comes to link `tauri` needs the same.

## The public surface is capped

`index-crate-isolation` holds the crate to 39 root promises, 24 public modules, and 230 public items in them, methods
included: what the app and `cmdr-agent` name, as the compiler listed it. By purpose:

- **The dispatch**: `execute_tool`, `validate_params`, the declarations, `policy`'s callers and verdicts, `meta`,
  `budget`, `error_codes`, and `refusal_tokens`.
- **What the app fills in**: `from_app`, plus `hosted`'s hooks.
- **The question a person answers**: `ask`'s facts and events, on the wire to the dialog.
- **The rename proposal and its evidence**: the review dialog's commands.
- **`inspect_file`'s rows**: the About card reads through them.
- **The `cmdr://` views, the content gate, and the window events** the app sends or serves.
- **The "go there" seam** `reveal` and `cli` share, on macOS and Windows.

How to find a `pub` nobody uses any more: `crates/cmdr-agent/DETAILS.md` § The public surface is capped. `testing` isn't
counted, since no shipped build has it.

**What says a person agreed stays inside.** `ToolCtx::having_asked` and `holding`, the `asked` field, and `HeldPane` are
`pub(crate)`: a caller above could otherwise stamp its own yes on a call. So is `AcceptedRenamePreflights::record`. A
cell that runs one step of the dispatch by hand goes through `testing::DispatchSteps`.

## Where a cell lives

- **Here**, beside its tool, when it needs no app. `test_support.rs` answers `FromApp`: a map of volumes a cell
  registers, the lexical half of the routing rules, the lower crates' test engine, and nothing saved or indexed.
- **In the app**, under `apps/desktop/src-tauri/src/tool_cells/`, when it needs the real registry with its routes, the
  engine's hooks, the redactor, or a store: every grant, escape, and path-write cell does. They sit under the same
  module path and reach this crate through `cmdr_tools::testing`, behind the `testing` feature. The app's test binary
  hands its own answers over before any test runs (`host_wiring/tools/mod.rs`).

## The tools without an app (`standalone.rs`)

`standalone::execute` runs a tool over a `World` the caller fills in: volume facts, an in-memory volume, a selector
index, a `cmdr-agent-tools` host, a `main.db`, a notes folder. Test builds only; the cleanup eval's synthetic home
(`crates/cmdr-agent/DETAILS.md` § The cleanup eval) answers through it.

- **It runs the handlers' own halves**, ❌ never a second reading of a tool: a handler that fetches from `from_app()`
  splits into the fetch and a function over what was fetched, and both callers use the second.
- **`None` is a tool only the app can answer** (a pane, a dialog, the photo index), ❌ never an invented result.
- Three differences from the app: `inspect_file` reads an archive as a binary (its route is a volume's), `list_volumes`
  knows no space, filesystem, or favorite, and the path door doesn't run, so the caller resolves `~` first.

## Tests (`tests/`)

Directory module split by test category:

- `tool_registry_tests/`: the `mcp_tools!` table's structural tests, one file per property pinned: `schemas.rs` (the
  tool set and each declared schema), `access.rs` (the access classes and what `admit` makes of them across the table),
  `schema_gate.rs` (`validate_params`). Kept out of `table.rs` so the authored table stays lean
- `tool_snapshot_tests.rs`: the exact `tools/list` bytes against `fixtures/tools_list_snapshot.json`
- `tool_category_tests.rs`: tool existence by category, schema checks
- `ack_system_tests.rs`: the primitives the ack contract relies on
- `resource_tests.rs`: resource URI validation, count, mime types (the public `get_all_resources` surface)
- `resource_state_tests.rs`: `cmdr://state` builder: URI/query parsing, pane/tab/file formatting, and exact
  compatibility-policy bytes for recent listing failures
- `resource_log_tests.rs` (in the app's `tool_cells/tests/`): `cmdr://logs` builder: option parsing, line selection,
  `since` filter, and exact compatibility-policy bytes
- `resource_indexing_tests.rs`: `cmdr://indexing` builder: duration/number formatting helpers
- `resource_operations_tests.rs`, `resource_operations_tree_tests.rs`: `cmdr://state` `operations:` builder

## The tool catalog

Each handler is `async fn(&AppHandle<R>, &Value) -> ToolResult` (the `app_params` macro shape; `ctx_params` adds the
`ToolCtx`, and `search` is the only one here authored `params_only`, since it needs no `AppHandle`), reuses a shipped
core, and returns a typed serde shape as the tool-result JSON the model reads.

- **`app_state`** (`read/state.rs`) — both panes (path, cursor item, selection count, view/sort) plus the volume list.
  Built from `PaneStateStore` (`get_focused_pane` returns the SIDE; the path comes from that side's state) +
  `snapshot_volumes`. Not the private `build_state_yaml` — typed data, not parsed YAML. `selectedEntries` lists the
  exact selection only when it's complete AND fits one result; otherwise it's absent with a typed
  `selectedEntriesOmitted` (`outsideWindow` / `tooMany`), never a half list that would read as the whole selection.
  `selectedCount` is always honest, and `list_pane_files` pages the names.
- **`list_pane_files`** (`read/pane_listing.rs`) — up to 200 compact rows from the focused pane's existing Rust listing
  cache. It uses the current selection when present, otherwise the whole folder, and returns the folder as a `location`
  (the exact volume ID plus the one shared parent path `propose_rename_plan` needs). It never queries the index or
  starts a filesystem listing.
- **`list_dir`** (`crates/cmdr-agent-tools/src/read/listing/`, hosted through
  `hosted/{index_reads,live_listing,space}.rs`) — takes `path` + optional `volumeId`, resolved once (§ The location
  contract), then reads THAT volume's index: its immediate children (`Index::list_children`) plus its own recursive size
  stats (`Index::dir_stats`) and a `Coverage` block naming `source: index`. The result echoes `location`. A folder no
  index lists (an unindexed share, or ground the index hasn't reached) is read live once instead, `source: live`
  (`source: archive` inside an archive, § The live source); a resolved volume that isn't connected answers from the
  index its last walk left on disk, `source: offlineIndex` (§ The honesty contract), or `volumeNotConnected` when that
  index doesn't list the folder, and an unplaceable one the resolver's miss. Ordered by `sortBy` (`name` / `size` /
  `modified`) and paged by `limit` / `offset`; names rank the way the panes rank them (`cmdr-collation`, folders first
  under `name`); `type` narrows to files or folders. **`sortBy: "size"` is the disk-usage answer for ONE folder's
  children**; `search` with the same sort ranks a whole drive — see § One tool, both questions. Every number also
  arrives spoken (`sizeHuman`, `modifiedHuman`, `recursiveSizeHuman`, `totalHuman` / `availableHuman`) and a paged
  answer carries a `remainder` — see § Numbers arrive already spoken.
- **`folder_sizes`** (`crates/cmdr-agent-tools/src/read/sizes.rs`, hosted through the same
  `hosted/{index_reads,live_listing}.rs`) — `paths` (1–200, each a read through the path door) + optional `volumeId`;
  one row per path with its `location`, `kind`, size, and `coverage` (the `list_dir` block). Sizes come from the index
  (`Index::entry`, `Index::dir_stats`), else one bounded live stat for a file, else a stored index dated `asOf`; a
  folder the index doesn't cover and a link answer `sizeUnknown` (never walked, never zero). Answers and rules:
  `crates/cmdr-agent-tools/DETAILS.md` § `folder_sizes`. Its table entry is `SubjectSpec::None` (its rail line is the
  param-less label) and `Load::Deferred`.
- **`search`** (`crates/cmdr-agent-tools/src/read/search.rs`, a typed `Tool` run with `host_params`) — find files across
  ONE whole drive by name pattern (glob or regex), size range, modified range, or type, over the same live path a
  person's search takes (`search::run_live_collected`: the index where it covers the scope, a walk for the rest, so an
  unindexed drive still answers). `sortBy` is relevance / size / modified, `limit` defaults to 30 and clamps to 200, and
  `countOnly` answers with the counts and coverage alone. The typed result shape and every rule about its counts:
  `crates/cmdr-agent-tools/DETAILS.md` § The `search` tool.
  - **Names and metadata only, ❌ never contents.** The chain for a contents question is `search` (or `search_photos`)
    to narrow, then `inspect_file` with `find` over the hits. A `modified` is when a file last CHANGED, never when it
    was saved or opened, which the model has to voice rather than round off. Names, paths, sizes, and dates are already
    on the consent screen, so `search` widened no egress and needed no `CONSENT_COPY_VERSION` bump.
  - **One drive per call, and the model loops.** `resolve_target` refuses a scope spanning volumes
    (`ScopeError::SpansMultipleVolumes`), because a fan-out is the only way a search can silently omit a drive. The
    default is the boot volume; another drive is named by its `volumeId` (no scope covers its whole `root`), which also
    reaches a volume that isn't connected, from its index (§ The location contract). The description obliges the model
    to say WHICH drive it covered before offering the others.
  - **What the coverage block obliges the model to say**, field by field: `stillWalking` and `abandonedGround` make the
    list a lower bound (❗ never "no matches"), `permissionDenied` names refused folders and offers Full Disk Access
    only where it would help, `offLimits` names folders the OS keeps closed for good and offers nothing (its note names
    the first 10, leaves the rest to the field, and blames macOS's own protection only on macOS, `off_limits_note`,
    #1434), `declined` explains rather than offers (snapshot trees are nothing to fix), `stillCovering` says those
    results arrive later rather than being lost, `unresolvedScopes` is ❌ never "that folder doesn't exist" (Cmdr can't
    tell a typo from unwalked ground), and `hiddenByExcludes` says the count is filtered. The default system/cache/build
    tier is right for "find my invoice" and exactly wrong for "where is my disk space going", where the hidden folders
    ARE the answer. The system prompt's § Coverage carries the rule; the authored sentences ride in `notes` beside the
    flags.
  - **❌ No `offset`, by decision.** Ranking is top-k, and an offset over a re-ranked run would skip and double-count
    rows. The model narrows instead (a tighter pattern, a smaller scope, a date range), and the description says so.
  - **❌ `ai_search` is `DevOnly`.** It spends an LLM call turning prose into a structured query, and Ask Cmdr is
    already an LLM holding the user's prose: exposing it would nest a second model call, bill two providers, and hide a
    translation the agent can't see or correct, for a schema that rides every turn. The agent writes the structured
    query itself.
  - **❌ No drive-wide content index**, until something measures the gap the `search` → `inspect_file` chain leaves. It
    would be a second index with its own enrichment pass, storage budget, and incremental reconcile, on the scale of
    `media_index`.
- **`find_copies`** (`actions/find_copies.rs`): for up to 20 files (each `path` + optional `volumeId`), the files
  elsewhere holding the same bytes, so "a duplicate" or "already on the NAS" is proved before a trash group (`system.md`
  § Filing and cleanup).
  - **Candidates by size from the index, proof by bytes.** Each connected, indexed volume (or each `scope` place's
    index) gets one index-only size search (`search::run_blocking_on`: the arena, exact `min_size` = `max_size`, files
    only), so there's no size index, no migration, and no stored hash; a NULL-size row (hardlink-deduped) never matches.
    Same size only nominates: `cmdr_sync::content::compare_content` (⌘S's own byte compare) decides, so a stall or
    failed read is `unreadable`, ❌ never `sameSizeDifferent`. Another volume's candidates go first.
  - **❗ A file is never its own copy** (`actions/same_file.rs`). The index spells a path as the disk lists it and a
    model spells it its own way (NFC for an NFD name), so comparing the two as text listed accented files as copies of
    themselves (8 of 88, 2026-12-21). Now the volume's node ids decide (`Volume::reached_node`: local disks, direct SMB,
    NFS), and where a volume names none, two paths alike but for Unicode form or case are one file unless a folder lists
    both names. ❌ Never fold alone: a byte-exact volume holds both forms as two files.
    - `sameFile`: one file at another path, so trashing either frees nothing and neither backs the other up. A hard
      link, a path through a folder link, or one share at two addresses (#335) when `ShareIdentity::redirectable` proves
      it.
    - `maybeSameFile`: two network volumes nothing proves to be different servers (a Samba GUID proves nothing, #1518),
      with one node number, or the same share name and path where ids can't tell. A real mirror on a second server lands
      here until both GUIDs are known: the safe mistake.
    - Not covered: one file through two protocols (SMB and SFTP, or a phone over MTP and ADB), and hard links on a
      volume with no node ids.
  - **❗ `copies` counts distinct files** (`find_copies/distinct.rs`), judged among themselves by the same rule: one
    backup in two indexes (a NAS at two addresses) counted twice reads as "one to spare", and trashing that one takes
    the only backup. A row is one file: its `sameFile` lists its other paths, and its `maybeSameFile` the places nothing
    tells apart from it, so `copyCount` is a floor and a doubt never raises it. A volume that doesn't answer is a doubt.
    A copy that's one file with a place already in the asked file's `sameFile` or `maybeSameFile` joins that list.
  - **An archive file is a file** (`reader_of`): a `.zip` or `.xlsx` path reads its own bytes on the volume holding it,
    original and candidate alike. `VolumeManager::resolve` alone answers it as the folder a pane enters, which read as
    `notAFile`. A place INSIDE an archive still reads through it.
  - **❗ A copy must keep the bytes.** The search's system tier stays on (it holds `.Trash` and the caches), recycle
    folders (``, `#recycle`, `$RECYCLE.BIN`, …) are excluded on top, and a symlink on a local disk isn't a copy (its
    bytes are its target's: trashing the target breaks it). Remote backends aren't asked (their metadata read can't be
    dropped early).
  - **Bounded and honest.** At most 200 rows per volume search, 50 comparisons per file, 1 GiB of candidate bytes and 45
    s per call, all cancelable with the turn's Stop; whatever those leave is `notChecked`, with `stopped` naming the
    budget. `notSearched` names every volume skipped (`notConnected`, `notIndexed`, `indexUnreadable`), ❌ never a
    silent omission: it fans out across volumes where `search` refuses to, because it names each one.
  - **No copies is only as good as the index.** Each `searched` volume carries `list_dir`'s own `coverage` block
    (`IndexVolumeFact::coverage`), the worst standing the call saw, plus `unresolvedScopes` for scope folders the index
    doesn't hold. When a file has no copies and a searched index isn't authoritative, `caveat` says that proves nothing:
    `copies: []` over a stale NAS index once had an agent file a second copy (2026-12-21).
  - **`ReadContents`, `Load::Deferred`.** It returns no byte or hash, but through Cmdr's access it would answer "same
    bytes as that file?" about files an outside client can't read, so an outside client gets it only in direct mode.
- **`important_folders`** (`read/importance.rs`) — top-N or above-threshold across scored volumes, reusing
  `cmdr_tools::resources::importance::{snapshot_top, snapshot_threshold, snapshot_overview}` (which read offline volumes
  too). Every row is a `location` on its volume's root (§ The location contract), with a terse `why` (its top three
  signals) and `folded` (near-duplicate descendants merged into it). `volumeId` scopes to one volume; `under` (a folder,
  on `volumeId` when given, else on the live volume holding it) narrows to one subtree, whose own children then get
  rows, and echoes back as `under`. The overview carries each volume's current generation for staleness, and
  `unplaced: true` for a store scored under an id no volume carries (the Bonjour-addressed share): its rows have no root
  to stand on, so the read skips that store (`RankedScope.among`), ❌ never a row with an invented root. Folding, `why`,
  and `under` live in the snapshot layer: `crates/cmdr-tools/src/resources/DETAILS.md` § The module. An empty ranking
  carries `empty` (`EmptyReason`): no scored volume, a kind never scored (MTP, SFTP, ...), no drive index, still on its
  first pass (no rows AND generation 0; generation alone lies, since only a full pass stamps it), `under` floors,
  nothing reaches `threshold`, or nothing scored there. A named volume with no store answers this way too, ❌ never an
  `invalid_params`.
- **`folder_importance`** (`read/importance.rs`) — `path` + optional `volumeId`; the resolver picks ONE volume and only
  its store answers (`snapshot_path_on`), so `/documents` on one share never answers for another's. Scored (score + the
  ranked rows' `why` + `stale` from asOf vs the volume's current `recompute_generation`), Floored (with reason), or
  Unscored, each with its `location`. A folder with no row floors by its own volume's kind (`floor_kind`), so a share's
  own `Library` or `tmp` isn't called the OS's. Offline-capable: a named saved share resolves and its store still
  answers.
- **`inspect_file`** (`read/inspect/`) — "what's in this file?" for up to 200 paths in one call. Each row: metadata
  (`sizeBytes` + `sizeHuman`, `modified` + `modifiedHuman`), the extension's `mime` beside `content.kind` (so a lying
  extension shows), and a typed `content` per kind. Text is a line window (`startLine` + `maxLines`, default 200, max
  2,000, capped at 16,000 chars and 2,000 chars a line) read through the viewer's own backends, with `encoding`,
  `totalLines` when known, `lineNumbersApproximate` on the ByteSeek fallback, and `truncated` / `linesCut` on the
  window, plus `scanIncomplete` + `bytesScanned` when the private-key check's deadline cut it. With
  `find: { query, regex?, caseSensitive? }` the window is replaced by `find`: the matching lines (up to 50, each
  `{ line, matches, text }` with `text` a 300-char snippet around the first match), `totalMatches`, `matchesCapped` (the
  viewer's 10,000-match cap), `returnedLines` / `truncated`, and `scanIncomplete` with `bytesScanned` / `totalBytes`
  when the deadline stopped the scan. One `find` applies to every text and PDF path in the call. A PDF gives `version`,
  the exact `pageCount`, the Info dictionary's `title` and `author`, and `pages`: a page window (`pageStart` +
  `maxPages`, default 3, max 20; `{ page, text, truncated, unparseable? }` per page, each page trimmed and cut at 8,000
  chars, whole pages only up to the row's 16,000, with `returnedPages` / `truncated`, and `scanIncomplete` +
  `pagesScanned` when the private-key check's deadline cut it), or with `find` the matching lines each carrying `page`
  (`line` counts within the page; `scanIncomplete` + `pagesScanned` when the deadline left pages unchecked).
  `hasTextLayer` is `false` when every decoded page was whitespace (a scan), absent when none decoded; `textUnavailable`
  says `encrypted` (no strings read either), `tooLarge` (over 64 MiB, never parsed), or `unparseable` (the parser
  refused or panicked, contained), with the header `version` still answered. A spreadsheet gives `sheets` (with
  `hiddenSheets` and `chartSheets`) and a `window` of one sheet's rows as text, or with `find` the matching rows of
  every sheet (§ Reading a file the way the viewer does, Spreadsheets). Images give `format` + dimensions, the camera's
  `exif` when the container carries a block (`dateTaken`, `cameraMake`, `cameraModel`, `lens`,
  `orientation { value, spoken }`, `exposureTime`, `fNumber`, `iso`, `focalLength`, and `gps { latitude, longitude }` in
  decimal degrees: a photo's coordinates are a home address, and they egress on request), and point at `image_facts`.
  `fields` (those key names) keeps only the keys named, on every image row and every `photoDates` entry: the way to
  leave `gps` out, and an unknown or empty list is `INVALID_PARAMS` naming the valid ones. An archive (`.zip`, tar, 7z),
  or a directory inside one, lists its immediate children (`format`, `inner`, up to 200 `entries` with `isDir`, `size` +
  `sizeHuman`, `modified` + `modifiedHuman`, `encrypted`, plus `total` / `returned` / `truncated` and
  `hasEncryptedEntries`); with `find`, `nameMatches` takes the listing's place: the entries at any depth whose own name
  matches, each with its `path` from the archive's root. `offset` pages either one (resume with `offset` + `returned`).
  With `photoDates: true` the row adds `photoDates`, when every photo and video under it at any depth was taken (§
  Reading a file the way the viewer does, Photo dates), and a FILE inside an archive is read as its own kind through the
  viewer's bounded temp; empty and binary carry metadata only. Per-path statuses: `ok` / `folder` / `missing` /
  `noVolumeAtPath` /
  `unreadable { permission | io | encrypted | corrupt | unsupported | tooLargeToBrowse | tooLargeToExtract }` /
  `unreachable` / `unsupportedVolume` / `protected { reason, note }` (§ The sensitive-content gate), and every row
  echoes the `volumeId` it's on (§ The location contract). The call reports `total` / `returned` / `truncated` and names
  every path with no row in `unanswered`. One of three disk readers among the handlers (beside `list_dir`'s live source
  and `about_item`'s metadata reads); how it reads and how it times out: § Reading a file the way the viewer does.
- **`about_item`** (`cmdr-agent-tools`' `read/about.rs`, `Access::ReadContents`, `Load::Deferred`) — one file or
  folder's "Tell me about this" facts: `{ location, about, howCmdrKnows, stillGathering?, notes? }`. § What an item is
  (`about_item`).
- **`list_volumes`** (`read/volumes.rs`) — the map a model plans from: `{ volumes, favorites }`. Every volume with
  `root`, `indexStatus` (`fresh`/`scanning`/`stale`/`off`) and, for a remote one, `connectionState`
  (`direct`/`os_mount`/`disconnected`/`needs_sign_in`/`needs_host_key_approval`/`saved`), the tokens straight from
  `snapshot_volumes_from` so they can't drift. A DEVICE row carries `deviceReadiness`
  (`ready`/`waiting_for_authorization`/`unavailable_offline`/`unavailable_no_permissions`) instead: ❗ a phone waiting
  for its "Allow USB debugging?" tap is listed, so without it the row reads as browsable and every call against it is a
  refusal you can't explain. Presence is not a session, which is why it isn't on `connectionState`. Space rides along as
  `totalBytes` / `availableBytes` plus `totalHuman` / `availableHuman`, each pair present exactly when the poller has a
  reading (the same pair `cmdr://state`'s `volumes:` renders; see `resources/DETAILS.md`).
  - **`root`** is the resolver's own (`VolumeFact::root`, the one root rule below), so a row and a `list_dir` on that
    volume can't disagree about where its paths start: a mount point, a scheme root (`sftp://…`, `mtp://…`), or for a
    volume that isn't connected the root it last had (its `connectionState` says so). Absent only on a row no location
    lives on (the synthetic `Servers` row). It's also the scope a `search` of that drive names. ❌ No `mountPath` here:
    a saved share's LAST mount point read as "where it is" is what sent the model to a dead `/Volumes/testshare`.
    `cmdr://state`'s YAML keeps `mountPath` (an outside client's contract).
  - **The offline vocabulary.** A volume that isn't live, whose index database is on disk with a completed scan, reads
    `indexStatus: stale` plus `asOf` (that scan's date, spoken), the same pair `list_dir`'s offline coverage voices;
    with no database it stays `off`. The date comes off the index's read-only opener through the facts shell
    (`IndexSources::stored_as_of`), never by registering the volume. A live volume's status is its index's own.
  - **Rows of one share sit together**, most recently connected first (`known-shares.json`'s `lastConnectedAt`, rows
    matched by share name ignoring case), so the address that worked last is the one a model meets first. Ordering only:
    it claims nothing about the rows being one share.
  - **`favorites`** are folders, not volumes, so they left `volumes` (where they read as `kind: local`, the phone one
    included). Each is `{ name, path, location?, reachable? }`: the saved `path` always, a `location` when it resolves
    as a bare path to a connected volume, and `reachable: false` when nothing connected holds it.
  - **Two sources, one per kind of fact.** `VolumeSummary` is shared with `cmdr://state` and the envelope; `root`,
    `asOf`, and the favorites' locations come from `VolumeFacts` in the pure `to_volume_map`, so a field added for this
    tool can't reach the YAML by accident. `app_state` embeds the same map's `volumes`.
- **`operations_list` / `operations_get`** — the handlers live in `cmdr-agent-tools`
  (`crates/cmdr-agent-tools/src/jobs/log.rs`, run through `host_params`), whose schemas and coverage flags fit either
  caller; golden results pin their answers byte for byte
  (`apps/desktop/src-tauri/src/tool_cells/tests/operation_log_golden_tests.rs`).
- **`operation_status`** — one operation's state by id from the engine, the terminal ring, or the journal, and a
  `waitSeconds` wait (with `untilProgress`, one that also ends on progress) that subscribes to the ring's change signal
  (`crates/cmdr-agent-tools/src/jobs/status.rs`).
- **`create_folder` / `create_file` / `tag`** (`cmdr-agent-tools`' `write/`, `Access::LightWrite`, `Load::Deferred`, run
  through `host_params`) — the path-addressed twins of `create_folder_in_pane`, `create_file_in_pane`, and
  `tag_in_pane`: no pane and no dialog, a `parent` (or tag `paths`) plus optional `volumeId`, `dryRun` on all three, and
  the journal credits the caller (`agent` or `aiClient`). They're their own tools beside the pane ones because the pane
  ones are a round trip through a window (the pane's live path, the person's dialog), which a headless host has none of;
  their rail labels reuse the pane twins' words. The creates map the engine's typed `MutationError`
  (`crates/cmdr-agent-tools/DETAILS.md` § The write tools). **Decision: the pane `create_folder_in_pane` /
  `create_file_in_pane` keep their hand name checks** (`actions/file_ops.rs::execute_create`, and
  `dialog_confirm.rs::commit_name`): those guard a window flow whose failure words come back through the frontend as
  free text, so dropping them would change a shipped tool's wording with no golden to pin it. The new tools have none.
  **A direct create asks the write-target gate** (`sensitive::write_target_gate`: the read rules' credentials and Cmdr's
  data, plus the autostart places, links followed), through the crate's `ContentGate` seam (`hosted/content_gate.rs`)
  for the new tools and `actions/file_ops.rs::protected_target_refusal` for the pane `create_folder_in_pane` /
  `create_file_in_pane` with a name (after a `flush_pane_state`); refusals `writeProtected` (`kind`) and
  `writeTargetUnchecked`. A person naming the entry in the dialog isn't gated.
- **`search_photos`** (`crates/cmdr-tools/src/actions/photos.rs`) — photo search by description (CLIP), in-image text
  (OCR), or Vision tag. Shapes the `media_index` read API into a TEXT-ONLY DTO (path + volume + typed `matchKind` +
  optional score + optional OCR snippet / no image bytes), reuses `media_index`'s own `volume_state` for per-volume
  coverage honesty, and returns a typed status when indexing is off, still building, or the CLIP model isn't installed.
  Photos only in the cloud were never indexed, so `coverage` counts them (`onlineOnlyCount`) and the note says so in one
  clause; they keep `incomplete` true, but aren't "still indexing". Privacy: the OCR snippet + tags it returns are
  image-derived text that egresses to the provider — named in the cloud AI disclosure (see
  `crates/cmdr-tools/src/actions/photos.rs` and `docs/security.md`). **Watch**: when it answers "image indexing is off"
  and the contents half is what the user asked for, the model should offer to turn indexing on. The transcript that
  prompted `search` had it answer "off" eight times and then invent name-search arguments. If transcripts show it still
  doesn't offer, the fix is `search_photos`'s and `search`'s descriptions plus one prompt line, ❌ not a third tool.
- **`image_facts`** (`crates/cmdr-tools/src/actions/image_facts.rs`) — the lookup direction of the same index: given
  paths the agent already has, the FULL stored OCR text (capped at 2,000 characters per file, a cut flagged) plus the
  Vision tags for each. It accepts up to 200 paths but answers as many as fit one result (see § The size contract),
  reporting `total` / `returned` / `truncated` so the caller batches the rest. Backs naming/describing files the user is
  looking at. Same text-only DTO, same coverage honesty (it reuses `photos.rs`'s helpers), and a typed per-path
  `indexed` / `notIndexed` so a not-yet-enriched file is never read as an empty one. Privacy: this is the widest
  derived-content egress the agent has (full recognized text, not a snippet) — same cloud consent gate, same disclosure.
  With image indexing OFF it looks instead (`actions/image_look.rs`): the first 20 paths go through
  `cmdr_index::ImageLook`, the indexing engine with nothing stored, each passing `path_gate_within` and the image-search
  exclusions before a decode. Rows answer `analyzed` / `unreadable` / `excluded` / `protected`, the rest a visible cut.
  Stop ends the batch, and a look past 60 s (a cold model load is ~34 s) ends it too, since its engine thread may be
  stuck. An image only in the cloud is never opened: it answers `unreadable` with a `note` saying why. Same content
  kinds, so no consent bump. A platform with no engine answers `imageIndexingOff` with a note saying so.

- **`list_suggestions` / `get_suggestion_group` / `propose_suggestions`** (`suggestions/`) — the suggested-ops surface
  over the proposal spine: what the agent has already put in front of the user (summaries and counts, never op rows),
  one group's ops paged, and the one tool that stages a sweep or amends a pending group. Access classes, the
  resolve-check-write order, the selector schema, and the last-opened gap: `suggestions/DETAILS.md`.
- **`propose_server`** (`suggestions/server.rs`, `Access::Propose`) — stages a server to save, or a change to a saved
  one, as a zero-op group on the same spine. No secret, no contact with any server, only on a turn the user started, and
  an edit can't move a server or change its account. `suggestions/DETAILS.md` § Proposing a server.
- **`nothing_to_suggest`** (`quiet.rs`) — one argument, a short `reason`, and no effect at all. See § A tool that is
  only a signal.
- **`memory_write` / `memory_edit`** (`memory.rs`) — the two `Access::Memory` tools. See § The two tools that write.
- **`list_ssh_hosts`** (`ssh_hosts.rs`, `Access::AskCmdrOnly`) — the alias names in the user's `~/.ssh/config`, as
  `{ names, returned, total, truncated }`, at most 200. ❗ Names alone: no address, port, account, key path, or word
  that one goes through a proxy, here or in a log. The disclosure says exactly that
  (`ai.cloudConsent.askCmdr.item.sshNames`), so a field added here is a consent change. The file's rules:
  `crates/cmdr-network/DETAILS.md` § SSH config aliases.
- **`connect_volume`** (`connect.rs`, `Access::Session`) — brings a place the user saved to life by `volumeId`. See §
  Connecting a saved place.

## What an item is (`about_item`)

The agent's door to the card (`apps/desktop/src-tauri/src/about/DETAILS.md` § The agent's lookup holds the mechanism).
The handler is the crate's (`crates/cmdr-agent-tools/src/read/about.rs`, a typed `Tool` run with `host_params`) and only
shapes: the app answers the crate's `About` seam (`about/agent_tool.rs`) with `about::lookup::look_up`, which gathers
with the card's own plan, jobs, pool, and budgets, and hands back the one projection (`about::model::for_model`), so the
card and the tool can't disagree, and nothing here serializes a fact.

- **`about` is the projection**: each row `{ state, value }`, a pending one `{ state: "pending" }`, a protected path's
  rows `unknown: protected` beside `contentsStayHome`. Sizes and dates arrive spoken; the removal row comes along.
- **`howCmdrKnows`** maps each planned row to one sentence on where its answer comes from (`how_cmdr_knows`, exhaustive
  over `FactKind`, in the crate), so a model says "recorded as downloaded from apple.com" and "carries a signature
  from", never that it checked an item's own claim.
- **`stillGathering`** names the rows still out at `LOOKUP_DEADLINE` (5 s, past every card budget), ❌ never dropped.
- **On a turn Cmdr started**, a network or device volume, or a backup view, is asked nothing: those rows read
  `refusedInBackground` and a note says the user can ask. The index rows still answer, from their databases. A local
  disk answers in full (a wake asking about the boot disk or an external one wakes no NAS).
- **It never peeks**: contents stay `inspect_file`'s.
- **Why `Load::Deferred`**: its `brief` (one line in the cached prefix) says when to call it; the schema is two
  properties. A model finds it from the brief alone: asked "What is this folder: …/node_modules? What would removing it
  cost?", `claude-haiku-5-5` called `tool_details` for it, then `use_tool`, and answered from the result (verified with
  `agent_llm/live_smoke_test.rs::smoke_anthropic_what_is_this_folder`, real handler, 2026-11-13). It didn't speak to the
  removal cost there, though the result carried it as `removal`, last, behind the folder's child lists. So, cheaply:
  `removal` now leads the projection's rows (`crates/cmdr-about/DETAILS.md` § The model's projection), and the `desc`
  (loaded on demand, outside the cached prefix) asks the agent to pass it on whenever it says what an item is; the
  `brief` already names removal. Not re-run on a real model yet: the eval does that.
- **Gotcha**: an item reached through its volume (a share, a phone) is planned before the volume answers, from the drive
  index's word on whether it's a folder; one the index doesn't hold plans as a file.

## Connecting a saved place (`connect_volume`)

Turns "the NAS isn't connected" from a dead end into one call, without any power an injected filename would want: the
schema is `{ volumeId }` and nothing else, so it can't add a host, take a password, or approve a key. The gate admits it
for the agent only on a turn the user started (§ The dispatch gate), and an outside client counts as one; the promise is
agent invariant 7 in `crates/cmdr-agent/DETAILS.md`.

**One move per standing, the frontend's own** (`apps/desktop/src/lib/servers/DETAILS.md` § The three arms), because the
wrong move is silent: re-dialing a registered volume registers a SECOND one, and dialing one the backoff loop owns races
it.

- Serving (or a local disk) → `alreadyConnected`, no dial.
- Registered and `disconnected` → no dial. It emits `VolumeReconnectRequested`, which the frontend's
  `smbReconnectManager` answers with the same `startCycle` a pane landing there makes, and waits up to `RECONNECT_WAIT`
  (10 s) on `volume_registry::connection_news()` (subscribed BEFORE the emit) for the outcome: `connected`,
  `needsCredentials`, `needsApproval`, `rejected` (a refused guest session), or `stillReconnecting`, whose detail tells
  the model not to poll. With no window listening, the wait ends `stillReconnecting`, which is true.
- Registered and `needs_sign_in` / a host key to approve → `needsCredentials` / `needsApproval`, no dial.
- Not registered (a `saved` row) → the only dial: `saved_servers::connect_saved_place` with no secret and no account, so
  a missing Keychain password answers `needsCredentials` before anything mounts, and every NetFS mount is `NoUI` anyway
  (`crates/cmdr-network/CLAUDE.md`). A Keychain access prompt on a user-started turn is acceptable (invariant 7).
  `connected` echoes the root it landed on, which may have moved (`testshare-2`).

**`opensAt`** beside `location` is where a pane would open the place when that isn't its root: its start folder, or an
SFTP account's home folder (`crates/cmdr-network/src/server_places.rs`'s landing). Added in one step for every arm
(`with_landing`).

**One share, one connect** (`crates/cmdr-agent-tools/src/place/same_share.rs` `connect_target`, on the same
`redirectable` proof every read uses): a member whose same-account sibling is serving answers `alreadyConnected` with
the sibling's `location` and `via` naming the volume asked; with none serving, the dial goes to the member connected
most recently (`known-shares.json`'s `lastConnectedAt`), with `via` when that isn't the one named. Recency is the one
signal for "the address that works from here"; nothing sniffs networks.

**Shared with the pane's dial.** Every saved-place dial is one flight per place
(`crates/cmdr-network/src/dial_flights.rs`): a rail call during a pane's Enter shares that dial's outcome instead of
registering a second volume. Stop drops the call, which leaves the flight; the dial is called off once nobody waits on
it, so Stop never ends a dial the pane still wants. The handler races the turn's token itself, so a stop reads
`outcome: cancelled`.

**The result is always an answer**, `{ outcome, location?, opensAt?, via?, reason?, detail }`: `reason` is the dial's
own outcome name for `rejected` / `unreachable` / `needsApproval`, mapped exhaustively in `connect.rs::classify` (no
`_ =>`, so a new `ServerConnectOutcome` is a compile error there). `refusedInBackground` is the gate's, never the
handler's.

`select_volume` on a saved place also brings it to life, for either caller, and takes a pane over: the pane lands on it
and `place-connect.svelte.ts` dials, with the sign-in sheet for anything missing. § The `Session` tier.

## A tool that is only a signal (`nothing_to_suggest`)

Every other entry here answers a question or stages a proposal. This one exists so a wake can say "I looked, and none of
it is worth your attention" in a form the code can read.

**Why typed rather than phrased.** A wake that finds nothing must leave no thread behind, and deciding that from the
model's wording would classify control flow by text — what `error-string-match` forbids, and what breaks on the first
copy edit or non-English reply. The call resolves to `ToolId::NothingToSuggest`, and that is what the wake path matches
on.

**Why the handler is inert.** A wake and the rail declare the same tools, so the rail sees this tool too. A handler that
deleted the conversation wouldn't be `Read`, and it would delete a USER's thread the moment a rail turn called it. So
the handler acknowledges and returns; the delete lives on the wake path, after the turn (`crates/cmdr-agent/src/wake/`),
and a rail turn calling this changes nothing — `wake/tests/job.rs` pins that.

**Why the `reason` never reaches a log.** It exists for the agent's own memory and is trimmed to `MAX_REASON_CHARS`. ❌
It must never be logged verbatim: `cmdr.log` ships inside error reports, including the auto-dispatched ones the user
never previews, and `redact::RedactionContext::redact_line` is path-shaped, so it does nothing to a sentence about which
of the user's folders were boring. Log that a wake was quiet, never what it said.

**What it costs everyone else.** The schema is prefix, so all 22 declarations are paid on every rail turn: this one is
97 tokens of the fixed overhead (`crates/cmdr-agent/src/chat/DETAILS.md` § What the budgets buy). That's the price of
the wake being able to stay silent, and it's why the description is two sentences.

## The two tools that write (`memory_write`, `memory_edit`)

Everything either tool DECIDES lives in `crates/cmdr-agent-memory/` — the jail, the two caps, the edit's uniqueness rule
— so this file holds only root resolution (`memory::store_for`, which reads the app data dir) and result shaping. That
split is not tidiness: there is no Tauri mock runtime in the tree and every registry handler takes an `AppHandle`, so a
rule placed here is a rule no test can reach. `crates/cmdr-agent-memory/DETAILS.md` § Testing shape.

**A refusal is an `Ok` carrying a typed token, ❌ never a `ToolError`.** A `ToolError` reads as a `problem`, which the
repeat breaker counts, and a model that has to read prose to learn its memory is full will keep writing into a folder
that is saving nothing. So the result is `{ saved: false, refused: <token>, detail: <sentence> }`, where `refused` is
`MemoryRefusal::token()` and the sentence names a next move — a refusal with no next move gets retried verbatim. Same
rule as `error-string-match`, pointed at the model instead of at our own code.

A landed write answers `{ saved: true, path, bytes, remainingBytes }`. `remainingBytes` is what the folder has left
against its 64 KB disk cap, so the model can see pruning coming rather than discovering it at a refusal.

**Decision: both are `Load::Core`.** Why: the prompt names both (save, then prune). Deferred, `memory_edit` was reached
through `use_tool` with no `tool_details` first, so the model guessed the file-edit tools' `old_string` / `new_string`
and was refused once per thread (#1925). Its schema costs about 200 tokens a call; aliasing the snake_case names instead
would have broken the camelCase rule for one tool and still left the schema unseen.

⚠️ **Both are callable from the RAIL, not only from a wake.** "Remember that I keep invoices by year" is what the folder
is for. It is also the mechanism behind the injection risk the prompt fences against
(`crates/cmdr-agent-memory/DETAILS.md` § The injection surface), so it is stated rather than implied.

## Reading a file the way the viewer does (`inspect_file`)

The tool re-derives nothing the viewer already ships. Per behavior, the symbol it calls (`read/inspect/mod.rs`,
`text.rs`, `pdf.rs`, `archive.rs`):

- **Head**: one 64 KB read per file. `encoding::detect_from_head` takes all of it; the classifier takes the first
  `content_kind::CLASSIFY_HEAD_LEN` bytes of the same buffer.
- **Kind**: `file_viewer::content_kind::classify_viewer_content(head, None, true)`. `ext = None` keeps SVG on the text
  path (its markup says more to a model than "an image"); `is_local = true` because the row is already a local file.
  `Image` → `content_kind::media_mime` for the format and `media::read_image_dimensions` for the size (`None` for HEIC).
  `Pdf` → `pdf.rs` (below).
- **EXIF** (`exif.rs`): for a JPEG / TIFF / HEIC / PNG / WebP row (by the format above; GIF and BMP carry none and are
  never opened for it), a second open on a `BufReader<File>` through `cmdr_media_meta::read_photo`, Multi-Rename's own
  reader (by content, walks that never read pixels: `crates/cmdr-media-meta/DETAILS.md` § The readers), then the pure
  `exif_facts` over its `MediaFacts`. **Decision/Why (#1924): one EXIF reader**, so "date taken" means the same thing to
  Multi-Rename and to the agent, and a bounded prefix of a photo inside an archive parses with no file behind it.
  `dateTaken` is `DateTimeOriginal`, else `DateTimeDigitized`, else `DateTime`, the camera's own `YYYY:MM:DD HH:MM:SS`
  with no time zone invented (a blank or malformed date is absent); text is trimmed of spaces and NULs, blank is absent;
  the numbers are `kamadak-exif`'s `display_value().with_unit(())` of a field rebuilt from the reader's rational ("1/250
  s", "f/2.8", "400", "6.765 mm"); `orientation` is the 1–8 code plus a spoken twin from a fixed table (a code outside
  it is absent); `gps` needs BOTH coordinates (three rationals each, signed by the `Ref`, a zero denominator or an
  out-of-range value drops it), six decimals so the JSON carries no float noise. No block, a block that doesn't parse,
  and a block with none of these fields are all "no `exif` key", never an error row; so is a block `fields` cut to
  nothing. Inside an archive the same branch runs on the extracted temp, so a photo in a zip carries its EXIF too. A
  photo the viewer doesn't render (CR3, RAF, ORF, RW2, AVIF, JPEG XL) is still an image row: when the viewer's
  classifier says text, `cmdr_media_meta::photo_mime` (the EXIF reader's own signatures) names its container by the
  bytes, and the row's `format` is that MIME (`image/x-canon-cr3`, `image/avif`, …). The row's size is the reader's (a
  RAW's frame or directory size, never its IFD0 thumbnail), else the `image` crate's header read; a format
  `cmdr-image-formats` marks `states_size: false` (SR2, MEF) gets none. About's look inside reads the same row, so a
  loose CR3 shows its camera details there too.
- **Text vs binary**: `content_kind::looks_binary(head, encoding)`, the seam the viewer doesn't need (it leaves the
  warning to the FE's extension list). UTF-16 is never binary; a NUL or a control-byte share over 5% is.
- **Encoding**: `encoding::detect_from_head` → `FileEncoding::label()` is the string the row carries. Never
  `String::from_utf8_lossy` on the raw bytes: that read every UTF-16 file as binary once.
- **The backend**: `file_viewer::headless::open_text_backend(path, encoding, cancel)`: FullLoad up to 1 MB, else a
  LineIndex built under the cancel flag, falling back to ByteSeek with `line_numbers_exact = false` when the deadline
  flips the flag (`crates/cmdr-viewer/DETAILS.md` § Headless reads). No session, no watcher, nothing to tear down.
- **The window**: `backend.get_lines(Line(startLine - 1), maxLines + 1)`, under a fresh cancel flag (the path's own is
  often already set by the deadline that stopped the line index; `find`'s per-hit line reads do the same). The extra
  line says exactly whether more exist, on every backend, without leaning on `total_lines`. `window_from_chunk` (pure)
  joins with `\n`, strips one trailing `\r` per line (the backends keep it on CRLF files), cuts a line at
  `MAX_LINE_CHARS` (1,000: `linesCut`), stops at `MAX_WINDOW_CHARS` (`truncated`), and answers a past-the-end
  `startLine` with an empty, un-truncated window (the exact backends clamp such a target to the last line; the shaper
  must not present that line as line 50). A window reaching the end of a file that ends in a newline ends with that
  `\n`, read off the last row's `ends_at_newline` (no empty row follows a final newline), and a chunk the private-key
  clean offset cut no longer counts as reaching it. `totalLines` counts lines as the viewer's line numbers do, so "line
  812" means the same thing in both places.
  - ❗ **The backend serves ROWS, and a line past 20,000 bytes is several** (`ViewerRow::continues`). They count as one
    line under one line cap. **Gotcha/Why**: capping each row on its own made `maxLines: 5` on a one-line JSON export
    five 2,000-character pieces with the gaps between them unsaid, 10,000 characters of someone's data to answer "what
    is this file".
  - **Reading on**: `cutAt { startLine, startChar }` is where the first cut line goes on, spelled as the two parameters
    that read it; `startChar` past 1 lifts that line's cap to `MAX_READ_ON_CHARS` (4,000), since the model asked.
    `nextLine` is the first line past the window, absent when the rows read end inside a long line. `startLine` counts
    rows, as the viewer's and `find`'s do, so a `cutAt` on a one-line file can say `startLine: 2`.
- **`find`** (`find.rs`): `file_viewer::Matcher::build(query, SearchMode { use_regex, case_sensitive })` once per call
  at param time (a `MatcherBuildError`, invalid or cross-line regex, is `INVALID_PARAMS` carrying the matcher's own
  text), shared by every path through `TextAsk::Find(Arc<Matcher>)`. Per text row: `headless::open_scan_backend`
  (FullLoad, or ByteSeek with no index: a scan streams from byte 0 and numbers lines exactly, so an index would only
  read the file twice), then `backend.search(matcher, cancel, matches, progress)`, the viewer's own loop, capped at
  `MAX_SEARCH_MATCHES`. Matches are grouped by line in arrival order, the first `MAX_FIND_LINES` (50) lines are fetched
  by `SeekTarget::ByteOffset(match.byte_offset)` (exact on every backend; `Row(n)` is a guess on ByteSeek), `\r`
  stripped, and cut by `snippet_around` to `FIND_SNIPPET_CHARS` (300) around the first match, a third before it, with
  `…` at each cut end. The match column is UTF-16 (the viewer's JS-facing unit) and goes through
  `range_read::clamp_utf16_offset_to_byte`, the one UTF-16→byte conversion in the tree; read as a char index it lands
  twice as far along a line of emoji. `matchesCapped` is `totalMatches ≥ 10,000`; `scanIncomplete` is a flag-stopped
  scan that didn't reach the cap or the end (`bytesScanned` / `totalBytes` say where, spoken twins beside them). A
  `find` row never sets `lineNumbersApproximate` (nothing in it is estimated) and has `totalLines` only for a FullLoad
  file. PDFs, spreadsheets, and archives answer `find` their own way (below); an image row ignores it.
- **PDF** (`pdf.rs`): the one kind the viewer doesn't decode for us, so it rides `pdf-extract` 0.12.0 (which re-exports
  `lopdf` 0.42, so page tree, header, and Info dict come through the same crate) with every parser call inside
  `crash_reporter::contain_panics` (`crash_reporter/DETAILS.md` § The one exemption): the closures wrap the foreign
  calls only, never our shapers. Order: `header_version` over the classifier's head bytes (ours, so the version survives
  a refused file), the 64 MiB `MAX_PDF_BYTES` gate (over it, `tooLarge` and no read), `std::fs::read`,
  `Document::load_mem`, `get_pages()` (its length is the exact count; a tree that panics the parser is `unparseable`),
  `is_encrypted()` (→ `encrypted`, page count kept, Info strings not read: they're ciphertext), then `Title` / `Author`
  through `doc.dereference` + `decode_text_string` (PDFDocEncoding or UTF-16, trimmed, blank is absent). Page text is
  `output_doc_page(&doc, &mut PlainTextOutput::new(&mut buf), n)`, one page at a time, under the deadline, every page up
  front for the private-key check and kept in memory so the answer decodes nothing twice; a refusal or a contained panic
  marks that page `unparseable` and the loop continues. ❗ So does a page whose `Parent` chain loops
  (`parent_chain_ends`, checked before the parser sees the page): `pdf-extract` resolves inherited `Resources` /
  `MediaBox` by recursing up `Parent` unguarded, a stack overflow `catch_unwind` can't contain (found by the `pdf` fuzz
  target, `fuzz/DETAILS.md`). `window_from_pages` and `find_in_pages` are pure over an `extract(page)` closure (tests
  inject page texts): the window trims each page, cuts at `MAX_PAGE_CHARS` (8,000: two dense pages per row; a whole page
  the model can re-ask for by number beats a slice it can't, since there is no offset inside a page), carries whole
  pages until the next would break `MAX_WINDOW_CHARS` (the first always fits); `find` runs the call's `Matcher` per
  trimmed line of each page in order, groups by line with the first match's byte offset feeding `snippet_around_byte`,
  and carries the first `MAX_FIND_LINES`; `matchesCapped` at the viewer's `MAX_SEARCH_MATCHES` is its own reason to
  stop, as on text. Both read only the pages `prescan_pages` checked, and `answer_from_pages` says so through
  `scanIncomplete` + `pagesScanned` when the deadline left some unchecked. `hasTextLayer` is a verdict over decoded
  pages only. The whole file is read into memory (bounded by the gate); nothing is cached between calls.
- **A PDF whose header isn't at byte 0** (`pdf::read_pdf_behind_preamble`): some sites' downloads keep the HTTP headers
  in front of the body, and other readers accept a header anywhere in the first 1,024 bytes, so `read_content` looks
  there once the classifier and the photo sniff have said no. ❗ The header text proves nothing alone (a note about the
  format quotes it), so the parser decides: pages found is a PDF; none found is an `unparseable` PDF on a binary head,
  and the text it is on a readable one. Offsets count from the header (what `lopdf` assumes) or from the file's start,
  so `load_document` tries the second when the first finds no page. The viewer's classifier takes most such files by
  their first two lines (`crates/cmdr-viewer/DETAILS.md` § Media rendering (Image / PDF), `is_pdf_behind_preamble`), and
  this look catches the rest, since only it can ask the parser.
- **Connected remote files**: `VolumeManager::mount_id_for_path` identifies the registered owner before a
  scheme-prefixed path can be refused. A virtual path with no owner → `unsupportedVolume`; a connected owner whose
  `paths_are_os_visible()` is false streams through `materialize_for_inspect` into the shared bounded temp, then runs
  the ordinary per-kind pipeline. Mounted direct SMB stays on `std::fs` even though `supports_local_fs_access()` is
  false; once its mount disappears, the same volume streams through SMB. The 256 MiB cap refuses from the source stat
  before pulling, and the runner's cancel flag stops a pull between chunks and removes its partial temp. A materialized
  row carries no `modified`: the temp's fresh mtime would be a lie about the source.
- **A workbook inspects as its rows; every other OOXML document as an ARCHIVE, deliberately.** `.docx` / `.xlsx` /
  `.pptx` / `.jar` / `.apk` (and `.epub` and friends) are browsable archive suffixes, so `inspect_file` on a Word
  document returns its PARTS (`[Content_Types].xml`, `word/`, `docProps/`) rather than treating it as one opaque file.
  **Decision/Why**: nothing in the agent or viewer reads a Word file or a presentation, so the alternative answer is
  "binary, unreadable"; the part listing is strictly more useful, and `word/document.xml` is genuinely where the text
  lives. It follows from the suffix table, and it is NOT gated on the user's `behavior.archiveEnter.ooxml` setting: that
  setting steers the Enter KEY, while this is the tool's own read. The consent copy already covers those documents' text
  (`apps/desktop/src-tauri/src/ai/DETAILS.md` § Cloud AI consent, Covered, not built); a reader for them goes where the
  workbook's does, at the top of `inspect_archive_path`. A workbook's parts still list under its inner folders
  (`book.xlsx/xl`), and a call with `photoDates` still gets the archive.
- **Spreadsheets** (`spreadsheet/`): `.xlsx` through the archive route, and a workbook under any other name (`.xlsm`,
  `.xltx`, none) from `read_content`, when a zip signature's text sniff said binary. Both read through one
  `ArchiveVolume`, so a workbook in a zip or on a phone works, and a hostile zip directory meets the archive layer's own
  caps. **The package says what it is**: its root relationship names a part whose root element is `workbook`. `.xls`,
  `.xlsb`, `.ods`, and a password-protected workbook (each another container or layout) stay `binary`.
  - **Streamed, under `Caps`** (`package.rs`): 256 MiB unpacked over all parts, 64 MiB and 4,000,000 shared strings, 1
    MiB per tag, text run, or row, 64 levels deep. The deadline's cancel flag is checked per chunk. A stop is typed
    (`stoppedBy`: `time`, `size`, `damage`), keeps the rows read before it, and sets `scanIncomplete` when rows asked
    for are missing.
  - **Stored values only.** ❌ Never a formula's result worked out here, nor its text handed over: one with no saved
    result reads blank and counts in `formulasWithoutResult`. An external relationship is skipped, a part is only ever a
    name in the package's index, and an entity the file declares expands to nothing.
  - **Dates** (`dates.rs`): a date is a day count, and only the cell's number format says so, so `styles.xml` is read
    for which formats show one. Days come out ISO, times 24-hour, durations `H:MM:SS`; the 1904 calendar and the 1900
    one's made-up February 29 included. Other formats (%, currency, decimals) aren't applied, and the row's `note` says
    so.
  - **The window**: `startLine` / `maxLines` are row numbers and rows, `sheet` picks the sheet (any case; default the
    first visible one). A line is the row number, then tab-separated cells from column A, so a gap keeps its place and a
    skipped blank row shows in the numbers. A cell's own line breaks and tabs become a space, so no cell can pass for
    another row. Cut at 1,000 characters a cell, 100 columns, and the row's 16,000 characters, whole rows only past the
    first; each cut is named (`cellsCut`, `columnsCut`, `nextRow`). ❗ It's one string, so
    `crates/cmdr-agent/src/compact` carries it untouched.
  - **`find`** searches the whole text of every cell on every sheet (or the one named), hidden sheets included, and each
    hit has its `sheet` and row number.
  - A cell whose shared string can't be looked up reads `[unreadable]` and counts in `unreadableCells`, ❌ never blank.
- **Archives** (`archive.rs`): the pane's own routing, before any `std::fs`. A path with an archive-named component
  (`cmdr_fs::archive_format::archive_boundary_candidate_at` on the path's app path, a pure string check) goes through
  `VolumeManager::resolve(volume_id, path)` (`block_on` from the blocking thread, as `materialize` does): the shared
  boundary detector confirms the format by name and magic bytes and hands back the on-demand `ArchiveVolume`, or a
  passthrough for a mislabeled `.zip`, which then reads as text or binary. The row is then built from the archive's
  cached index (`ArchiveVolume::index()`, the seam the volume opened for this: `FileEntry` has no `encrypted` field, and
  `list_directory` is a thin map over the same nodes; the key is the inner path the boundary candidate split off): a
  directory node (the root, or one inside) → `Content::Archive` from `index.list(inner)`, a page of
  `MAX_ARCHIVE_ENTRIES` (200) from `offset` on, dirs first as the pane lists them, format from `ArchiveFormat::label()`;
  the archive root's row metadata is the `.zip` file's own `std::fs` stat (crossing `to_native`; an archive with no
  native form, on a phone, reports none), an inner directory's `sizeBytes` is absent (never a zero). A file node →
  refused `unreadable { encrypted }` from the node's flag BEFORE extraction (the tool has no password path), else
  `materialize::extract_if_routed_for_inspect(path, volume_id, cancel)` streams it to the shared bounded temp (the same
  256 MiB refuse-before-extract cap; `TooLargeToPreview` → `tooLargeToExtract`,
  `ViewerError::Archive { failure: Unsupported }` → `unsupported`, every other archive failure → `corrupt`),
  `read_content` runs the normal per-kind pipeline on `temp_file` (so `find` and the window work inside a zip), and
  `TempCleanup` removes `cleanup_dir` in `Drop`, so an early return or a panic can't leak it. A zip inside a zip is
  `binary`: the boundary is the leftmost archive component, as in the pane. The parse errors map typed: `NeedsPassword`
  (a header-encrypted 7z) → `encrypted`, `ArchiveDamaged` → `corrupt`, `NotSupported` (the archive layer's
  unsupported-codec / non-archive collapse) → `unsupported`, `ArchiveTooLarge` (past the archive layer's limits) →
  `tooLargeToBrowse`, as `list_dir` words it: neither of the last two is a damaged file. `materialize` preserves that
  same distinction when the codec refusal appears only at EXTRACT time. The extract step is injected (`ExtractFn`) so
  the tests shrink the cap and watch the temp dir.
- **`find` on an archive matches entry NAMES** (`archive_entries.rs`): files and folders at any depth below the archive
  or the folder asked about, each by its own name (`docs` matches the folder, not `docs/notes.txt`), with the call's one
  `Matcher`. It walks the cached index (`walk_below`, shared with photo dates), so nothing is opened or extracted, an
  encrypted entry's name still matches, and an archive inside the archive counts by its own name. The page sits in
  `nameMatches`, ❌ never `find`: a model that took a name match for a content match would claim a file mentions what
  only its name says. A name is tried as stored, composed, and decomposed (`every_form`): a Mac's archive may hold `é`
  decomposed where a typed query doesn't, and a name copied off a share is the other way around. `total` counts every
  match past the page. The walk checks the path's cancel flag per entry, and a stopped one says `scanIncomplete`, with
  `total` a floor. A workbook's root still answers its rows (Spreadsheets above).
  - **Paging** (`EntryPage`): the listing and the matches share `offset`, and both orders are the index's own, so pages
    neither skip nor repeat. A page is up to 200 entries, cut further by `fit_to_result_budget` when long paths would
    outgrow one tool result. An `offset` past the end returns no entries and the true `total`.
  - **A name of any length**: an archive can record one no disk could hold, and a page always carries at least one
    entry, so a name or path past `MAX_ENTRY_TEXT_CHARS` (4,096, past what macOS or Linux opens) is cut, with `nameCut`.
  - **A matched path leads only into the archive**: the sanitizer drops a `..` name and clamps an absolute one before
    the tree exists, and the next call on it meets `path_gate`, so `.ssh/id_rsa` in a backup's zip matches by name and
    still answers `protected`. Pinned by `a_matched_path_leads_nowhere_but_into_the_archive`.
- **Photo dates** (`photo_dates.rs`, `photoDates: true` on an archive or a folder inside one): every photo and video
  under the folder at any depth (`cmdr_media_meta::media_kind`, music skipped), a folder's own files first, then each
  subfolder's. A name with a time (`IMG_20261128_143012`) dates its entry with no I/O (`cmdr_media_meta::date_in_name`):
  it's the shot itself. A name with a day alone (WhatsApp's `IMG-20261128-WA0001`, never a midnight) is the day the
  photo ARRIVED, so the photo is read and its EXIF date wins, the name's day the fallback (WhatsApp usually strips
  EXIF). **Gotcha/Why**: testing found WhatsApp-named photos whose EXIF said 2010 and 2007, dated 2026 by name, and the
  agent had to read them one by one. A photo whose name has no date or a day alone (or every photo, when `fields` asks
  for more than `dateTaken`) is read: before any byte, its encrypted flag, the 256 MiB refuse-before-extract cap, and
  `sensitive::path_gate` on its full path (a refusal is logged like any other), then a 256 KiB PREFIX of its decoded
  bytes, never extracted to disk, parsed in memory by `read_photo`. A zip opens each entry on its own; a sequential
  archive (`extraction_is_sequential`) decodes ONCE over every wanted entry, as `one_pass.rs` does. EXIF sits at the
  start of every format the reader takes, so a block past the prefix reads as undated, never guessed. The section:
  `media`, `dated`, `fromName`, `fromExif`, `earliest` / `latest`, `days` (a count per day, oldest first, cut at 120
  with `daysTruncated`), and `entries` (`path` relative to the folder, `dateTaken` as `2026-11-28T14:30:12` or
  `2026-11-28`, `source` `name` / `exif`, `unread` for a photo its name doesn't date and whose bytes weren't read:
  `encrypted` / `tooLargeToExtract` / `protected` / `unreadable` / `stopped`, and `exif` with only the keys `fields`
  named besides the date). **GPS never rides along unless `fields` names it** (#210). Bounds, each visible: the path's
  cancel flag (the runner's deadline), 128 MiB of prefixes, and 10,000 photos and videos stop reading with
  `stopped { reason: timeLimit | byteLimit | entryLimit, unread }`; the entries are cut to the row's 16,000 characters
  with `returned` / `truncated`, while the counts and `days` still cover every entry. Egress is what the rest of the
  tool already sends (entry names, a photo's EXIF), only more of it per call: `docs/security.md` § Cloud AI egress.
- **Every other route** (`inspect_routed_path` in `mod.rs`): a file in a repo's virtual `.git` trees has no inode to
  `stat` either, so once the archive branch declines, `volume_registry::app_path_routes_over_its_parent` gates the same
  cancellable route extraction and the row is built from the temp with the ordinary per-kind pipeline. It reports no
  `modified`: the temp was written a moment ago, and quoting its mtime would date a years-old commit as today. A path
  the confirm rejects (a mislabeled `.zip`, a `.git` that isn't a repository) falls through to the plain `std::fs`
  pipeline, and so do the REAL files under `.git/`, which are the parent volume's and keep their own mtime. Snapshot
  contents egress like any other file contents, which the cloud AI disclosure already covers.
- **Statuses from I/O**: `NotFound` / `NotADirectory` → `missing`; `PermissionDenied` → `unreadable { permission }`
  (EACCES and a Full Disk Access refusal are one kind of `std::io::Error`, so the enum doesn't pretend to tell them
  apart); anything else, including a read that panicked → `unreadable { io }`.

**The runner (`runner.rs`).** Every path is its own `spawn_blocking`, `PATH_CONCURRENCY` (4) in flight
(`buffer_unordered`, slots re-sorted into request order). A path's budget is `PATH_TIMEOUT` (5 s) in two phases: the
cooperative window, then the deadline flips the path's `AtomicBool` and waits `CANCEL_GRACE` (1 s) for a partial,
flagged answer (a LineIndex still scanning falls back to ByteSeek in milliseconds), then the row is `unreachable` and
the task is dropped, which detaches it. A thread stuck in a kernel call cannot be cancelled: the tool ABANDONS it,
holding a blocking-pool thread until the syscall returns (the same posture as `commands/file_viewer.rs`'s
`blocking_viewer_op`), so `unreachable` never means "we stopped reading". `CALL_TIMEOUT` (20 s) bounds the call: past it
no new path starts, and each unlaunched path is an empty slot. The policy is a `RunnerConfig` value and the per-path
work an injected `InspectFn`, so the tests drive both phases with millisecond budgets and no hung mount.

**Shared passes (`one_pass.rs`).** Two or more paths inside one archive whose name says sequential access (a 7z, a RAR,
a compressed tar, a cab; `one_pass::groups`, pure) run as ONE unit of concurrency: a blocking thread opens one
`Volume::open_sequential_extract` over every member the per-path read would extract (it passed the sensitive gate,
routes into that archive, and the index calls it a plain, unencrypted file under the 256 MiB cap), streams each into its
own viewer temp, and hands it to the runner as a ready read, which then runs under that member's own `PATH_TIMEOUT`. The
pass gets `PATH_TIMEOUT` to hand over each next member (counted from when the runner asks) and the call deadline over
all; past either, its cancel flips and it's abandoned like a wedged path. Decision/Why: a per-member read of a solid
archive re-decodes the prefix in front of it, so a 200-path batch was O(n²). Every member the pass didn't hand over
(left out by the plan, or everything after a failure, a stall, or an unexpected yield) reads alone afterwards in the
same slot, and the handed-over read is the per-path read's own tail (`archive::row_from_extracted`), so a pass changes
how fast rows come, never what they say. Pinned by `one_pass_tests.rs` (one open for a solid 7z batch, rows equal to
reading alone).

**The `unanswered` contract.** `shape_ok` runs `fit_to_result_budget` over the rows that exist, then names every
requested path with no row in the kept prefix: cut by the size ceiling, never launched, or abandoned without a row.
`total` is the paths asked, `returned` the rows carried, `truncated` is `returned < total`. The model joins rows back by
`path` and asks again for exactly `unanswered`.

**Text-only by construction**: no field on any row can hold bytes; `tests::every_row_shape_is_text_only_no_byte_fields`
walks the serialized result and requires every leaf to be a string, a number, or a flag.

## The sensitive-content gate

`sensitive.rs` is the one gate for every path that yields file contents or image-derived text, for every caller. A
prompt-injected filename could otherwise get `~/.ssh/id_rsa` or Cmdr's `mcp.token` read and sent to the provider. It
blocks contents only: names in these folders may still flow. A new tool that yields contents goes through it.

**The rules** live in `sensitive/rules.rs` (`RULES` and `CREDENTIAL_FILE_NAMES`): case-folded, NFC-normalized component
runs at any depth, so a NAS backup of a home folder counts. Filenames match the last component alone, since a `.env`
FOLDER is a Python venv. `com.veszelovszki.cmdr*` matches every instance's data dir, so a dev build can't read the prod
`mcp.token`. What they cover, per OS, with the evidence: § The protected locations.

- **Every OS's rules run on every OS.** A Mac browsing a backup of a Windows profile must refuse
  `AppData/Local/Google/Chrome` as Windows does, so there's no per-OS table to fall out of step, and nothing a Mac
  protected can stop being protected elsewhere.
- **An app stays anchored** under the per-user dir it lives in (`Dir`: `Library/Application Support`, `.config`,
  `AppData/Roaming`, …) or under a parent only it uses (`.var/app/<id>`, `snap/<name>`). A bare `Notes`, `Chrome`,
  `Mozilla`, or `Arc`, case-folded at any depth, would refuse `~/Documents/notes/*`.
- **A family rule** (`family(…)`) also takes a longer name that continues with a space, `-`, `.`, or `_`: `chrome`
  covers `Chrome Beta` and `Chrome SxS`, `google-chrome` covers `google-chrome-unstable`, and a package folder covers
  its publisher suffix. It never takes a neighbor that only shares a prefix (`EdgeUpdate`, `.config/operator`).
- **Folding is the same on every OS, and it's the strictest one.** Case folds everywhere, though a Linux disk tells
  `.SSH` from `.ssh`: a share or an exFAT drive mounted there doesn't, and refusing the odd twin costs nothing. The
  spellings Win32 opens as one name fold too: a trailing dot or space (`AppData.`), and a named stream (`id_rsa::$DATA`,
  `id_rsa:x`). `.` drops, `..` pops, and `\` separates like `/`. An 8.3 short name (`BRAVES~1`) has no lexical answer;
  `path_gate`'s realpath is what catches it.
- **A per-user dir the host moved has no telling component.** `XDG_CONFIG_HOME=/data/cfg` puts `gh`'s token at
  `/data/cfg/gh`, and a redirected `%APPDATA%` puts a Firefox profile on a file server under any name. The platform seam
  `sensitive/platform/` answers where this OS's environment places them (the XDG variables on every OS, since
  command-line tools follow them everywhere; `%APPDATA%` and `%LOCALAPPDATA%` on Windows), and a rule under that `Dir`
  matches there as well. It reads the environment only, so `classify` stays free of the disk; `path_gate` resolves those
  dirs too, for a dir that's a link. Windows' hidden compatibility junctions (`Application Data`,
  `Local Settings/Application Data`) are spelled in `Dir::spellings`, so they hold without a realpath.

**What no grant can cover is this list plus other apps' containers** (`never_grantable`, one predicate, answering a
`NeverKind`): `~/Library/Containers` and `~/Library/Group Containers`, private app data no file task needs. The read and
write gates read the same predicate and act on every kind but `AppContainer`, so a caller without a grant is refused
exactly what it always was. `sensitive/never.rs` (`AppNeverGrantable`) answers a grant's scope with it: it reads the
data dir, the moved per-user dirs, and home once, then judges a place by its text alone, so a walk can ask before it
touches anything. ⚠️ Under a grant, a FOLDER named `.env` reads as credentials too: whether it's a folder would take a
look. `sensitive/never_tests.rs` holds the gates and the predicate to one corpus.

**Three entry points, by what the caller can afford:**

- `classify(path)`: pure. The whole check for `mtp://`, routed, and `.git` portal paths, and for the DB-only photo
  tools.
- `path_gate(path)`: also checks `config::standalone_app_data_dir()` (a custom `CMDR_DATA_DIR` has no telling component)
  and the path after following symlinks. It resolves the longest prefix that exists, which is what makes
  `~/link.zip/inner` and `~/link-to-ssh/gone` resolve at all. Blocking, so it runs only under a deadline. It takes app
  text and crosses it down once (`app_text::native`), so a name holding an escape is resolved as its own file. ❗ Every
  branch that can't tell where a local path goes FAILS CLOSED (`GateStop::Unresolved`, #1371): text that's no app path
  (relative, empty, or holding a `..`), an app path with no native spelling here, and a path whose every ancestor fails
  to resolve. A `..` is refused, not resolved: through a link it names the target's sibling, only the OS answers it, and
  the agent's path door (`agent_path.rs`) resolves it first, so one reaching the gate is a bug. A scheme path is the one
  typed `ComponentsOnly` reach: its names are the whole check. `inspect_file` answers an unresolved row `unreadable`;
  `multi_rename` refuses the media read (its job's path is read back from the session's folder plus the listed name);
  the card reads it as `unresolved`.
- `path_gate_within(path, budget)`: the same on a thread it abandons at `budget`, failing closed, for a caller with no
  deadline of its own. `multi_rename`'s loader joins its reads, so a hung resolve there would wedge the call.
- `names_gate(path)`: `path_gate` minus the realpath (the rules plus Cmdr's data dir on the path as given), pure, for a
  read that may not touch the volume.
- `resolved_gate(path, real)`: `path_gate` with the caller's own resolve, for a caller that may follow links only so far
  (the card's never enters a share: `apps/desktop/src-tauri/src/about/place.rs`).

**Writes that move existing things go through the same rules, as `ContentGate`** (`hosted/content_gate.rs`, asked by the
crate's transfer layer): `write_source_gate_within` (the read rules plus Cmdr's data dir, links followed, the item's own
name included: a copy of `~/.ssh/id_rsa` is a read by another name, and a link into it is a way to it; ❌ never
`autostart`, since taking an entry out of such a place disables it), `write_target_gate_within` (above, for the
destination folder and every name landing in it), `physical_place_within` (the destination's real path and node, so a
swapped link reads as a different place), `sits_in` (what ground an entry is where it sits, by NAME and where its folder
really is, once per folder and file; a folder protected only when what's UNDER it is: a `.env` FOLDER is walked), and
`lands_in` (what ground an entry would LAND in, by `write_target_gate`'s rules, likewise on both spellings, autostart
included: `app` merging into a repo lands `app/.git/hooks`, which is autostart ground while `.git` itself is walked).
Both answer every kind (`Grounds`: private, autostart, Cmdr's data; or that nobody could look) and are the engine's
protected-entries hook (`protected_entries()`, installed by `lib.rs` through `host_wiring::operations::install`, so this
module never imports the host back), for every agent copy, compress, and move; the engine lets through only what the
person's yes covered, place by place and kind by kind (`crates/cmdr-operations/DETAILS.md` § "An agent's write: answers
at start"). The engine, never these rules, keeps links: it never dereferences one inside an agent's tree. `holds_within`
answers EVERY kind of protected ground UNDER a path (`rules::*_under`): the rules are anchored, so a source above an
anchor loses the name that protected its children when it moves, and a folder landing above one merges into it.
`CmdrData` only where the REAL data dir sits under the path, so a Unity project's `Library` isn't refused with a false
sentence. The fold sees through case (the long s included) and the code points HFS+ ignores in a name.

**Where each tool checks:**

- **The physical spelling** (`sensitive/physical.rs`, the canonical doc for it): the hook judges each entry on its
  folder's REAL place too, because the rules are anchored and a link above an anchor (`~/va` to `~/.var/app`; a
  destination `~/cfg` to `~/.config`) hides a profile or an autostart place from the lexical spelling. A folder not
  created yet resolves by its longest existing ancestor plus the missing tail (a landing's deeper folders are made
  later, as real folders). One `lstat` per new folder (its parent's cached place plus a step; the full walk only for a
  link), the miss on a thread with a 2 s deadline. A folder that doesn't answer fails CLOSED as `Grounds::no_answer`, ❌
  never as private: the engine waits for the share and asks again, so "no answer" isn't remembered (#2594). A place
  nobody may read, or a path too long to ask about, is `Grounds::refused`. A missing folder where the desktop makes one
  per mount (`platform::is_gone_mount`: `/Volumes`; on Linux GVfs's and udisks' folders) is a mount that's gone, so it's
  `no_answer` too, ❌ never a folder yet to be made. An entry that is itself a link is judged as the link.
- `inspect_file`: `inspect_path_with` runs `path_gate` first, on the runner's blocking thread, before anything opens the
  file or materializes an archive entry. `foo.zip/.ssh/id_rsa` is caught on the virtual path. A hung mount makes the row
  `unreachable`, which reads nothing either.
- `image_facts`, `search_photos`: `classify` on stored paths. They run DB-only and promise a dead NAS can't hang them,
  and that's enough: `facts_for_paths` matches paths exactly, so a symlink's path only finds what the index stored under
  that same path (with indexing off, `image_facts` looks live instead, and runs `path_gate_within` on each path before
  the engine opens it). `image_facts` answers a `protected` row. `search_photos` drops the hit and reports
  `protectedHidden`, since a snippet in a hit would leak, and widens its read when hiding left a volume short: the read
  API's own limit would otherwise let a hidden hit eat the answer.
- `about_item` (no contents, but name-level facts only for a protected path): `about::model::gate_within`, the one gate
  both it and the card's AI take go through. On a local disk, `resolved_gate` over a walk that follows every local link
  and never enters a share (a link into `.ssh` is caught, as for `inspect_file`), failing closed to `unresolved`; for an
  item reached through its volume, or on a turn Cmdr started that asked the volume nothing, `names_gate`, since nothing
  there reads contents and the rows describe the path as given (the `image_facts` precedent).
- `multi_rename`: `gated` wraps the loader's reader, so media fields (`tag.comment`, `tag.title`, EXIF) are gated where
  the file is read, on wakes too since `Propose` runs there. A refusal is `ReadError::NotSupported`, not `Io`: a folder
  of refused files mustn't read as a dying volume. The row reads `unreadable`, and `protectedFiles` says why. A read
  whose text fields hold a private key's armor refuses the same way (`holds_a_private_key`).
  - **Gotcha/Why:** taking an open sheet's answers (`adopt_where`) runs no reader, so it would walk past the gate. The
    tool only takes answers when the folder passes the gate, the file is neither protected nor a symlink, and the answer
    holds no armor.

**The private-key check** (`refuse_private_key_text`, both armor lines; `cmdr://logs` reads it too) catches a copy in
`~/Desktop/backup` that no path rule can see. A hit refuses the whole file, and neither `startLine` nor a `find` needle
can skip it. The deadline bounds the check, so "whole file" holds up to where it stopped, and nothing past that comes
back:

- **Text, window and `find`** (`text.rs`, `find.rs`): `prescan_for_private_key` reads the whole file first, through the
  backend's decoder, with its own matcher: `backend.search` returns matches only, so there's no seam to watch the user's
  scan. A head scan isn't enough (it misses a key past 64 KB, and a UTF-16 key slips through raw bytes), and neither is
  a look behind a window (an armored block's body can run past any fixed number of lines). If the deadline stops the
  scan (`StoppedAt`), hits and window rows past its offset are dropped, because a key's body always follows its `BEGIN`,
  and the row says `scanIncomplete`. So on a slow volume or a huge file, a window past what the deadline covered comes
  back empty. Cost: a large file is read twice, and a window that spends the deadline on the scan falls back to
  approximate line numbers.
  - **Gotcha/Why:** the scan reads rows, so armor straddling a segment break (a line past `SEGMENT_BYTES`) is invisible
    to it, as to ⌘F. The window's own check joins rows and covers that inside the window.
- **PDF** (`pdf.rs`): `prescan_pages` decodes every page, whole, under the deadline, and the answer reads only those
  pages. The title and author pass too. A page the parser can't read has no text to check.
- **Spreadsheet** (`spreadsheet/`): every shared string, every string stored in a cell, and the sheet names pass, on
  every sheet, whatever the ask shows; the window's own check sees armor split over neighboring cells. Past a stop
  nothing more is handed over. Comments and formulas' text aren't read, so they're neither shown nor checked.
- **OCR**: `image_facts` reads the full stored text before its cap. `search_photos` reads it behind every text hit,
  because a query matching a key's body gets a snippet with no armor in it.

**A model-chosen host through a path isn't a channel here**: `connect_to_server` is `DevOnly` because a model-chosen
address could exfiltrate, and a path into `/net/<host>/…` would do the same if the autofs hosts map were live. It isn't
(verified on macOS Darwin 27.0.0, `/etc/auto_master` has `/net -hosts` commented out, read-only, 2026-11-02), so nothing
refuses that prefix. `/home` maps to `auto_home`, which names no host from a path.

**Refusals** are typed, never a false "not found", and reach the security log as tool and reason, with no path
(`note_refusal`, coalesced per tool and reason: an injected turn can ask for a thousand files).

### The protected locations

What `RULES` covers, by the promise the consent screen makes (`ai.cloudConsent.askCmdr.protectedContents`, one branch
per OS). The copy names categories; a new CATEGORY is a copy change, a new app inside one isn't. Paths are relative to a
home folder unless they start with `%`. Checked on 2026-11-12 and 2026-11-18 (web search), with the source in
parentheses; a location marked "from memory" wasn't.

- **SSH keys, and cloud and tool credentials** (`Credentials`), all OSes: `.ssh`, `.gnupg`, `.password-store`, `.aws`,
  `.azure`, `.kube`, `.docker/config.json`, `.git/config`, `.cargo/credentials(.toml)`, `.claude/.credentials.json`,
  `sops/age/keys.txt`, and the filenames `.netrc`, `_netrc`, `.npmrc`, `.pypirc`, `.git-credentials`, `.pgpass`,
  `pgpass.conf`, `.vault-token`, `rclone.conf`, `.s3cfg`, `credentials.tfrc.json`, `.env*`. `_netrc` is the Windows
  spelling (LabKey "Create a netrc file"), and `%APPDATA%\postgresql\pgpass.conf` the Windows `.pgpass` (PostgreSQL docs
  § "The Password File"). `.s3cfg` is s3cmd's keys (s3tools kb item 14); `credentials.tfrc.json` is where
  `terraform login` saves its token, in `.terraform.d` or `%APPDATA%\terraform.d` (from memory; the name is unique to
  it). Windows keeps three elsewhere: GnuPG in `%APPDATA%\gnupg` (Gpg4win compendium § 22.1), gcloud in
  `%APPDATA%\gcloud` (a third-party write-up, blog.matrixpost.net), and `gh` in `%AppData%\GitHub CLI`
  (`gh help environment`); `gh` and gcloud sit under `.config` on macOS and Linux. Also: `git credential-store`'s second
  file `.config/git/credentials` (git docs, `git-credential-store`); the registry logins of Podman, Buildah, and Skopeo,
  `containers/auth.json` at any depth, since Linux keeps it in `$XDG_RUNTIME_DIR` (`/run/user/<uid>`) and macOS and
  Windows in `.config` (`podman-login` docs); and the Hetzner Cloud CLI's token in `.config/hcloud/cli.toml`
  (hetznercloud/cli design doc #762).
- **The OS credential store** (`Credentials`):
  - macOS: `Library/Keychains` (present on macOS 27.0.1).
  - Linux: `.local/share/keyrings` (GNOME Keyring) and `.local/share/kwalletd` (KWallet; ArchWiki "KDE Wallet").
  - Windows: Credential Manager's files in `%APPDATA%\Microsoft\Credentials` and `%LOCALAPPDATA%\Microsoft\Credentials`,
    and the DPAPI master keys that open them in `%APPDATA%\Microsoft\Protect` (Microsoft Q&A 6025889, which quotes all
    three). `Microsoft\Vault` (both `AppData` folders, Web Credentials) and `%APPDATA%\Microsoft\Crypto` (the user's
    private keys): GhostPack SharpDPAPI's README and Kraft Kennedy's UE-V roaming write-up both list them.
- **What an organization manages** (`Credentials`), not named on the consent screen: macOS's
  `Library/Managed Preferences` and Windows' `Registry.pol` (Microsoft, "Registry Policy File Format", checked
  2026-12-28). They hold license keys, Cmdr's own `LicenseKey` among them. The whole folder on macOS, since a user's
  profiles also land merged in a `complete.plist` there (from memory; a managed Mac has to show it).
- **Password managers** (`Credentials`), not named on the consent screen: Bitwarden's desktop and CLI data on all three
  OSes, its Mac App Store container, Microsoft Store package, snap, and flatpak (bitwarden.com/help/data-storage), and
  1Password's `Library/Group Containers/2BUA8C4S2C.com.1password`, `%LOCALAPPDATA%\1Password`, and `.config/1Password`
  (1Password support "How to uninstall"; Passware's "Breaking password managers" for the Windows path, the snap's
  `snap/1password/current/.config/1Password`, which the `.config` rule takes, and 1Password 7's
  `Library/Containers/2BUA8C4S2C.com.agilebits.onepassword-osx-helper`). A KeePass database is a file the user keeps
  anywhere, so no rule can name it; it's encrypted, and `inspect_file` reads it as binary.
- **Browser data** (`BrowserData`):
  - Chrome and Chromium, every channel: `Library/Application Support/Google/Chrome*` and `…/Chromium`,
    `.config/google-chrome*` and `.config/chromium`, `%LOCALAPPDATA%\Google\Chrome*\User Data` and
    `%LOCALAPPDATA%\Chromium`, plus the cache twins under `Library/Caches` and `.cache` (Chromium's "User Data
    Directory" doc, which also says the profile follows `$XDG_CONFIG_HOME`).
  - Firefox: `Library/Application Support/Firefox`, `.mozilla`, `%APPDATA%\Mozilla`, and the Microsoft Store package
    `%LOCALAPPDATA%\Packages\Mozilla.Firefox_*` (Mozilla support "Profiles: where Firefox stores your … user data").
    From Firefox 147 a new Linux profile sits at `.config/mozilla` with its cache at `.cache/mozilla` (147.0 release
    notes: XDG Base Directory support).
  - Firefox's forks, each its own folder: Zen's `.zen`, `.var/app/app.zen_browser.zen`, `%APPDATA%\zen`, and
    `Library/Application Support/zen` (Zen docs FAQ, and the arc-to-zen README for macOS); LibreWolf's `.librewolf` and
    `.config/librewolf` (LibreWolf FAQ), `%APPDATA%\librewolf` (filepathgeek.com), and
    `.var/app/io.gitlab.librewolf-community` (Flathub answers 200). The cache twins (`Library/Caches`,
    `%LOCALAPPDATA%`), LibreWolf on macOS, and Zen's `.config/zen` (by analogy with Firefox 147) are from memory.
  - Edge (`Library/Application Support/Microsoft Edge*`, `.config/microsoft-edge*`, `%LOCALAPPDATA%\Microsoft\Edge*`),
    Brave (`BraveSoftware` under the same three dirs), Vivaldi (`Library/Application Support/Vivaldi`,
    `.config/vivaldi*`, `%LOCALAPPDATA%\Vivaldi`), and Opera (`Library/Application Support/com.operasoftware.Opera*`,
    `.config/opera*`, `%APPDATA%\Opera Software` with its cache under `%LOCALAPPDATA%`): third-party sources that agree
    with each other (Brave community 646708, arXiv 2504.17692 appendix A, ZDNET's Opera reset guide), and the macOS
    folders are present on macOS 27.0.1.
  - Safari: `Library/Safari`, `Library/Cookies`, `Library/Containers/com.apple.Safari*`, and
    `Library/Caches/com.apple.Safari*` (present on macOS 27.0.1). Arc: `Library/Application Support/Arc` (present), and
    its Windows package `Packages\TheBrowserCompany.Arc_*` (contextbolt.com's Arc export guide, and arc-export PR 28).
  - Flatpak and snap builds keep everything under one folder per app, so those are whole-folder rules: `.var/app/<id>`
    for `com.google.Chrome(Dev)`, `org.chromium.Chromium`, `com.brave.Browser`, `com.microsoft.Edge`,
    `org.mozilla.firefox`, `com.vivaldi.Vivaldi`, `com.opera.Opera` (each ID answers 200 on Flathub's appstream API),
    and `snap/chromium` (Mozilla bug 1467094), `snap/firefox`, `snap/brave`.
- **Mail, messages, chats, notes, contacts, and calendars** (`MessageStore`):
  - macOS: Apple's `Library/Mail`, `Library/Messages`, the Notes group container, and each app's sandbox container
    (`com.apple.mail*`, `com.apple.MobileSMS*`, `com.apple.Notes*`; all present on macOS 27.0.1); Thunderbird's
    `Library/Thunderbird`; Outlook's `Library/Group Containers/UBF8T346G9.Office/Outlook` (Microsoft Q&A 4736411).
  - Linux: Thunderbird's `.thunderbird` (Mozilla support "Profiles: where Thunderbird stores …"), with its snap and
    flatpak; Evolution's `.local/share/evolution`, `.config/evolution`, and `.cache/evolution` (Evolution help
    `data-storage`); Geary's `.local/share/geary*` and `.config/geary*` (AUR `geary-git` notes); KMail's
    `.local/share/local-mail*`, `.local/share/.local-mail*`, and `.local/share/akonadi` (KDE bug 282160); Claws Mail's
    `.claws-mail`, with its accounts, saved passwords, and IMAP cache (Arch man page `claws-mail(1)`).
  - Windows: Thunderbird's `%APPDATA%\Thunderbird` (same Mozilla page); Outlook's `%LOCALAPPDATA%\Microsoft\Outlook` and
    `Documents\Outlook Files` (Microsoft support "Open and find items in an Outlook Data File"), and
    `%APPDATA%\Microsoft\Outlook`; new Outlook's `%LOCALAPPDATA%\Microsoft\Olk` (Microsoft Q&A 5583625 and 4705397); the
    retired Windows Mail app's `%LOCALAPPDATA%\Packages\microsoft.windowscommunicationsapps_*`, with its mail and
    attachments in `LocalState` (Microsoft Q&A 3809132 and 2756174).
  - Chat apps, all three OSes (#1230): a person reading "Messages" or "email data" expects their chats covered, so they
    ride in this category with no copy change (the promise names a floor, never a ceiling). Their databases are often
    encrypted with the key beside them (Signal's `config.json`), and attachments and caches sit in the clear.
    - Signal: `Library/Application Support/Signal*`, `.config/Signal*`, `%APPDATA%\Signal*` (sherlockforensics.com's
      Signal Desktop write-up, and signalbackup-tools issue 348); `Signal Beta` rides the family rule; snap
      `signal-desktop` and flatpak `org.signal.Signal` from memory.
    - Slack: `Library/Application Support/Slack`, the App Store container `com.tinyspeck.slackmacgap` (Slack help
      "Update the Slack desktop app"), `.config/Slack`, `%APPDATA%\Slack` (the `forensicnomicon` crate's
      `browser_profiles.rs`); the Store package `91750D7E.Slack_*`, snap, and flatpak `com.slack.Slack` from memory.
    - Discord: `discord`, `discordptb`, `discordcanary` under `Library/Application Support`, `.config`, and `%APPDATA%`
      (`forensicnomicon`, and Symantec's Verblecon write-up for the channels); snap and flatpak `com.discordapp.Discord`
      from memory.
    - WhatsApp: the Catalyst app's `Library/Group Containers/group.net.whatsapp*` and
      `Library/Containers/net.whatsapp.WhatsApp` (mole.fit's WhatsApp uninstall page), the Store package
      `%LOCALAPPDATA%\Packages\5319275A.WhatsAppDesktop_*` (Passcape "Decrypting WhatsApp artifacts on Windows"), and
      the older Electron app's `Library/Application Support/WhatsApp` and `%APPDATA%\WhatsApp` (`forensicnomicon`);
      `%LOCALAPPDATA%\WhatsApp` (its Squirrel installer) from memory. No official Linux app.
    - Telegram Desktop: `%APPDATA%\Telegram Desktop` and `.local/share/TelegramDesktop` (telegram-desktop-decrypt's
      README), the older `.TelegramDesktop` (clrn.org); `Library/Application Support/Telegram Desktop`, the Mac App
      Store Telegram's `Library/Group Containers/6N38VWS5BX.ru.keepcoder.Telegram*`, the Store package
      `TelegramMessengerLLP.TelegramDesktop_*`, snap `telegram-desktop`, and flatpak `org.telegram.desktop` from memory.
      Its default download folder (`Downloads/Telegram Desktop`) stays readable: that's the person's files.
    - Element: `Element*` under `Library/Application Support`, `.config`, and `%APPDATA%`, flatpak `im.riot.Riot` (from
      memory).
    - Microsoft Teams: classic `Library/Application Support/Microsoft/Teams`, `%APPDATA%\Microsoft\Teams`,
      `.config/Microsoft/Microsoft Teams` (`forensicnomicon`); new Teams' `Library/Containers/com.microsoft.teams2`,
      `Library/Group Containers/UBF8T346G9.com.microsoft.teams`, and `%LOCALAPPDATA%\Packages\MSTeams_*` from memory.
  - macOS Contacts, Calendar, and Reminders: `Library/Application Support/AddressBook`, `Library/Calendars`,
    `Library/Reminders`, the containers `com.apple.AddressBook*`, `com.apple.iCal*`, `com.apple.reminders*`, and the
    group containers `group.com.apple.contacts`, `group.com.apple.calendar`, `group.com.apple.reminders` (all present on
    macOS 27.0.1, `ls ~/Library`, 2026-11-18). TCC guards them, but Cmdr with Full Disk Access passes TCC. Linux's ride
    with Evolution (`evolution-data-server` keeps GNOME's contacts and calendars there) and KDE's with `akonadi`;
    Windows' People and Calendar went with the Windows Mail package, already covered.
- **Home-anchored rules** (`Dir::Home`): `Library/Calendars`, `Library/Reminders`, `.TelegramDesktop`, and the chat
  apps' `snap/<app>` folders hold only directly under a home folder (`Users/<name>`, `home/<name>`, at any depth so a
  backup of a home counts). **Why**: a project's own `src/library/calendars` or a snap packaging repo's `snap/slack` is
  no app's data, and at any depth those rules refused it. **Tradeoff**: a spelling with no home folder right above (a
  share or phone rooted at the home, a roaming profile, a zip of a home) no longer meets them; the snap ones still meet
  the `.config` rule inside them. Pinned by `sensitive/locations_tests.rs` (`HOME_ANCHORED`).
- **Cmdr's own data** (`CmdrData`) and **a private key in any file** (`PrivateKey`): see above and below.

**Not protected, and why:**

- **What only an administrator can read** (`/etc/shadow`, `/etc/NetworkManager/system-connections`, the Windows SAM
  hive, `C:\ProgramData`): Cmdr runs as the user, so the OS already refuses. An SSH host key carries armor, which the
  private-key check catches.
- **Another app's own data folder** (a chat app, a notes app, a mail client not listed above): no rule knows it. A new
  app inside a category is a new rule here, with its source.
- **A profile someone put elsewhere** (`chrome --user-data-dir=D:\x`, a Thunderbird profile moved through
  `profiles.ini`): nothing in the path says what it is. Only the environment's own dirs are followed.
- **Mail a terminal client keeps in the home folder** (`~/Mail`, `~/Maildir`, `~/mbox`, for mutt, neomutt, Claws Mail's
  mailbox, or a sync tool like mbsync): a bare `Mail` at any depth would refuse every folder a person named that.
- **Other CLIs' tokens** (doctl, Pulumi, flyctl, Wrangler, …): each is a new rule here once its path is checked; a
  pasted private key in any of them is still caught by its armor.
- **Legacy Internet Explorer stores** (`%LOCALAPPDATA%\Microsoft\Windows\INetCookies`, `WebCache`): unverified, and no
  supported Windows browses with them.
- **A path through a Windows 8.3 short name on a volume Cmdr can't resolve** (a stored index path, a phone): the
  realpath step is the only thing that expands one.

## One tool, both questions (`list_dir`)

"What's in this folder" and "where is my disk space going" are one query with two orderings, so they're one tool. A
second by-size tool would have overlapped it on every axis but the sort, and an agent facing two near-identical listing
tools guesses.

**Where `search` draws the line.** `list_dir` ranks the children of a folder the caller names; `search` with
`sortBy: "size"` ranks a whole drive, which is what surfaces a 900 GB VM image eight levels down that no
folder-by-folder walk would reach. Both tool descriptions state that split, and ❌ nothing else does: the `path`
property deliberately carries no disk-space advice, because two places saying it is two places to drift.

Three properties make the size ordering an honest disk-usage answer:

- **Files and folders rank together.** A folder's `size` is its RECURSIVE total from `dir_stats`, not its inode size, so
  it's comparable with a file's. A folders-only ranking hides the case that motivated this: a single ~900 GB sparse VM
  disk image outweighing every folder on the volume.
- **Unknown sorts last, both directions.** A folder with no `dir_stats` row is unknown, not empty. Leading a `desc`
  ranking with it claims "biggest"; leading `asc` claims "smallest". Both are claims the index can't back, so
  `compare_unknown_last` pins it to the tail either way.
- **The enrichment order follows the sort.** Ranking by size needs every child folder's size BEFORE the sort, so the
  `dir_stats_batch` covers the whole folder; any other order pages first and enriches only the surviving rows, so
  browsing a 20k-entry folder costs one small batch. Identical rows either way — only the lookup count differs.

`offset`/`limit` paging rides on a total order (the sort key, ties broken by name), which is what makes "resume with
`offset + returned`" safe: an unstable order would silently skip or double-count rows, and double-counting a folder is
double-counting its bytes.

## The location contract

Every tool that takes a place speaks one shape, placed by one resolver (`crates/cmdr-agent-tools/src/place/resolve.rs`,
Tauri-free and pure over `VolumeFacts`; table tests beside it, the prod story in `transcript_179_tests.rs`). The app
reaches the vocabulary under its old paths (`cmdr_agent_tools::place::{resolve, miss, same_share, share_identity}`
re-export it), gathers the facts in `location/facts.rs` (`facts::now`), and hands them to crate handlers through the
host's `VolumeFacts` seam (`hosted/volume_facts.rs`). `list_dir`, `important_folders`, `folder_importance`, `search`,
and `inspect_file` speak it, `list_pane_files` echoes its folder as a `location`, and `propose_suggestions` places every
destination, selector root, and hand-listed source through it, refusing the call in the miss shape and re-addressing a
write only onto a redirectable sibling (`suggestions/DETAILS.md` § Where a proposal may point).

**Shapes.** An INPUT is the flat pair `path` + optional `volumeId` (`LocationInput`): flat so an AI client's schema
stays two strings, `volumeId` optional so `~/Downloads` or `/Volumes/testshare-1/documents` simply works. An OUTPUT
carries `location`, the wire shape of `Location` (`cmdr_agent_tools::place`, re-exported as
`cmdr_agent_tools::place::Location`), `{ "volumeId", "path" }`, so a result's two fields are a valid next input. `path`
is always the APP path: the string the panes, `search` rows, `inspect_file`, and `propose_suggestions` use. ❌ Never a
share-relative path on the wire; translating into a store's own path space (index-relative, importance-relative) happens
inside the tool.

**Resolution.**

- A leading `~` expands to this machine's home (app paths start with `/` or a scheme, so `~` can mean nothing else).
- **Named** (`volumeId` given): an unknown id is `unknownVolume`. A path under the volume's root resolves, connected or
  not (`live: false` for a saved share: whether it answers is the TOOL's call). A path under a root the volume held
  earlier is rebased onto the current one and answers with `rebasedFrom`; earlier roots are the saved share's last mount
  path plus every root it held this session (`facts.rs::RootHistory`, fed by `on_volume_arrival` and by every facts
  read). Anything else is `pathOutsideVolume` with the volume's `root`.
- **Bare**: the deepest LIVE root that holds the path wins. A path inside a mount area (`/Volumes/<name>` on macOS) is
  never the boot disk's, so with nothing live mounted there it's `noVolumeAtPath`. ❌ No saved-root tier: two saved
  shares can share one last root, and a reused mount point would resolve to the wrong one. Only an explicit `volumeId`
  reaches a not-connected volume.
- **One root rule** (`volume_root`): the live mount (or scheme) root when registered, else the index's `volume_path`
  meta, else the saved row's last mount path. For a volume that isn't live, the facts shell reads the meta (and the last
  scan's date) off its index database through `Index::status`, the read-only opener: nothing is registered or rebuilt to
  answer. `search`'s loader (`search/volumes.rs::read_mount_root`) takes its root from the same function.
- **Facts are in-memory** (`facts.rs`): the registry's live set, the saved-server and saved-share stores, the cached
  device list, and the index's own state. ❌ No `statfs`, mount-table read, or full volume listing, so a resolve can't
  wait on a wedged mount. That's also why the resolver doesn't reuse `resolve_location`'s filesystem arm: its `statfs`
  answers `root` for a dead mount point, exactly the lie this contract exists to stop. The scheme arms read the same
  stores the facts do, with the same deepest-root rule (`app_paths::path_is_under`).
- **A volume is not always its own index.** `ResolvedLocation.index.volume_id` names the index holding the rows: a cloud
  drive in `~/Library/CloudStorage` is its own volume but `root`'s index walks it. A live volume's index is wherever the
  index routes its ROOT; a volume that isn't live has only its own (routing a dead mount point answers `root`).
  `location` keeps the volume's id; index reads use the index's.
- **An importance store keeps its index's paths** (volume-relative, absolute only on a boot disk rooted at `/`), so the
  importance tools translate at one seam (`crates/cmdr-agent-tools/src/place/store_path.rs`, shared with the visit
  recorder): strip the resolved volume's root on the way in, join it back on the way out. A cloud drive's store is
  relative to the drive's OWN root although `root`'s index walks it, so the seam always takes the importance volume's
  root, ❌ never the index's routing.

**Misses** (`crates/cmdr-agent-tools/src/place/miss.rs`) are an `Ok` result, the memory tools' refusal pattern (§ The
two tools that write): `{ miss, location, detail, root?, nearby?, sameShareAs? }`. `location` echoes what was asked
(tilde-expanded), `detail` names a next move. Tokens: `unknownVolume`, `pathOutsideVolume` (carries `root`),
`noVolumeAtPath`, and `volumeNotConnected`, which a tool answers when the volume resolved but none of its sources can
(`volume_not_connected`, shared), plus the live source's own (§ The live source). ❌ Never an empty listing, ❌ never
`authoritative: true` for ground nothing read.

**`nearby` and `candidate`.** Every not-connected miss carries `nearby` (possibly empty) and `sameShareAs` (the volume's
proven siblings, § One share, many ids; empty for a bare path, which names no volume). Each `nearby` entry is
`{ volumeId, name, kind, connectionState?, root, candidate }`, where `candidate` is the requested place re-rooted onto
that volume (`/Volumes/testshare/documents` → `{ smb-192-…, /Volumes/testshare-1/documents }`), so the next call is a
copy, not arithmetic. Picked in order: volumes whose mount name shares the requested `/Volumes/<name>` stem (macOS
appends `-N` to a second mount), else volumes whose root holds the path, else every remote volume; live first, at most
8, never the volume the miss is about.

**One share, many ids** (`crates/cmdr-agent-tools/src/place/same_share.rs`). One NAS reached by its LAN IP and by
Tailscale is two volumes, two indexes, and two importance stores (transcript 179: a 220-folder offline index beside an
unindexed live share). Two rules, both proof-based:

- **Same share**: both record the same server GUID AND the same share name, ignoring case. The GUID names the BOX, so it
  never groups alone, an all-zero GUID is no GUID, and a Samba GUID (its NetBIOS name, `GuidOrigin::NameDerived`) proves
  only a name, so it never groups either (`crates/cmdr-network/src/server_guid.rs`). The crate compares proven facts
  (`ServerGuidFact`: canonical text, `minted`, `signed_in`); the app parses and classifies the stored GUID and folds the
  account first (`apps/desktop/src-tauri/src/location/share_identity.rs` `from_stored`). Where the GUIDs come from, and
  why a probe's only fills: `crates/cmdr-network/DETAILS.md` § "Which server a share is on". ❌ No fuzzy "possibly the
  same". It shows as `sameShareAs: [volumeId]` on `list_volumes` rows, `important_folders`' overview, and not-connected
  misses.
- **Redirectable**: the same share AND the same account (a guest is no account) AND both GUIDs recorded by a session
  that signed in as that account (`serverGuidProof: authenticated` on both rows, or the live session's own proof).
  Another account can see different files on the same share, and a GUID the probe or a guest session filled only says
  what answered a saved address (a hotel network can hand out the NAS's LAN IP), so either sibling stays a `sameShareAs`
  hint and never answers in its place, for reads (`readers`, `preferred_member`, `redirect_group_ids`) and for anything
  that re-addresses a write.
- **Preference is per read** (`list_dir`, `crates/cmdr-agent-tools/src/read/listing/readers.rs`): across the volume
  asked and its redirectable siblings, the first member and source in order live index → live readdir → freshest index
  on disk answers, the volume asked first within each tier. A sibling's answer carries its own `location` plus
  `via: { volumeId }` naming the volume ASKED, misses included.
- **`important_folders` re-addresses** a member's rows onto the member a read prefers (`preferred_member`: live with an
  index, then live, then the freshest index on disk, the scoring volume on a tie), with `via` naming the store that
  scored it, and dedupes by `location`, keeping the higher score. A `volumeId` scope spans the volume's redirectable
  group, since one share's stores hold share-relative paths.

**The two tools that can't take the pair as is.**

- **`search`** (`crates/cmdr-agent-tools/src/read/search/placement.rs`) takes `volumeId` beside its `scope` string,
  shared with AI clients, so it adds rather than reinterprets: with no `volumeId` the scope routes the run as it always
  did, and the resolver only catches an include path under a mount area with nothing mounted there (`noVolumeAtPath`,
  which would otherwise route to the boot disk and walk a folder that isn't the user's drive). ❌ No miss for any other
  bare scope: a phone's or server's scheme path routes by its own spelling, connected or not. With `volumeId`, every
  include path resolves onto that volume (a miss answers the call whole), no scope means the volume's root, and the run
  reads the RESOLVED index (`run_live_collected`'s `on_volume`), because a not-connected share's last root routes to the
  boot disk. A not-connected volume with an index on disk answers from it, leading its `notes` with "isn't connected …
  as of"; one with none is `volumeNotConnected`.
- **`inspect_file`** keeps `paths: string[]` (200 location objects would be a large call for no gain), and every row
  echoes `volumeId` from the volume registry (`read/inspect/place.rs`). A `missing` row under a mount area with nothing
  mounted there is `noVolumeAtPath` instead, and the call carries the resolver's `nearby` ONCE, for the first such row
  (each `candidate` is that path on another volume; the others swap the same prefix). Only `missing` rows read volume
  facts, so a call that found every file pays nothing for placement.

### The live source

`list_dir` on a CONNECTED volume whose index doesn't list the folder (no index at all, like the LAN share in transcript
179, or ground the index hasn't reached), and whose share has no live sibling index listing it either (§ One share, many
ids), answers from one readdir through the volume's provider (`crates/cmdr-agent-tools/src/read/listing/live.rs`), so
the share the user has connected is always listable. `coverage.source: live`, the volume's own `indexStatus` beside it,
`authoritative: true` unless the cap cut it, and a note that folder sizes need an index: folder rows and the folder's
own `size` are ABSENT, never the inode's 4 KB or a `0 B`.

- **Gate first, on the target links resolve to.** For a volume whose paths are `std::fs` paths, `gate_local`
  (`crates/cmdr-agent-tools/src/read/listing/gate.rs`) resolves the target one component at a time from the path's own
  root (`/`, or a drive's or a share's on Windows, #1411), answering app text the roots compare in, and checks each
  place against the Full Disk Access gate BEFORE `lstat` touches it (the host's `DiskAccess::before_touch`, which the
  app answers over `fda_gate::is_fda_pending_runtime` + `tcc_paths::is_potentially_tcc_restricted`). ❌ Never
  `std::fs::canonicalize` first: it stats a link's target to resolve it, which for a link into `~/Documents` (or the
  first touch of a network mount) is the very TCC prompt the gate exists to prevent. Then the resolved target must sit
  under the volume's resolved root with no deeper live root holding it (a link off the volume is refused, naming where
  it lands, ❌ never followed). The folder listed is the PHYSICAL one, spelled under the volume's own root.
- **Never ground the index skipped on purpose.** Every folder from the root down to the target, the leaf included, is
  asked `Index::scan_skips` (the scanner's own `should_exclude`: junk basenames like `.Spotlight-V100` on any volume, a
  root pseudo-filesystem, the boot disk's system prefixes), so a live read and the index answer the same way for one
  folder. ❌ Not search's default-hidden tier (`SYSTEM_DIR_EXCLUDES`): the index lists `node_modules`, so a live read
  must too. A provider-addressed volume (direct SMB, MTP) reaches no local folder, so only this check applies: links are
  the server's. ⚠️ The scanner's pseudo-filesystem probe stats a `proc` / `sys` / `dev` at a volume root's parent, so
  the check runs on the read's blocking thread, under its deadline.
- **One bounded read** (`run_bounded`): its own task on the app's shared runtime (a turn's runtime is single-threaded
  and ends with the turn, and an abandoned read must still finish), `LIVE_READ` = 10 s with a 1 s grace: at 9 s its
  token flips (SMB and MTP stop between round trips), at 10 s it's ABANDONED as `unreachable`. One in flight per volume:
  the slot frees only when the task really returns, so a second call behind a hung mount answers `unreachable` at once
  instead of parking another thread.
- **Stop reaches it.** The turn races every call against Stop (`crates/cmdr-agent/src/chat/DETAILS.md` § Stop reaches
  every tool call); `list_dir` also takes the turn's token off `ToolCtx::cancel`, so the read stops itself and answers
  `cancelled` with its `location` before the turn's generic answer would. The abandoned task frees its slot when it
  returns. An outside client's token is its connection, so hanging up flips the read's token too.
- **The cap**: `LIVE_ENTRY_CAP` = 10,000 entries kept, the first ones in the provider's order (folders first, then
  names), so a capped folder pages over a stable set; the requested sort applies within it, with `truncated: true`,
  `totalIsLowerBound: true`, and `authoritative: false`. An `offset` at or past the cap is refused before reading,
  pointing at a subfolder or `search`. ⚠️ The cap bounds what's KEPT, not what the provider reads: no `Volume` lists in
  pages, so a 200,000-entry folder still materializes once inside the provider, as it does for a pane.
- **The listing is the pane's open** (`cmdr_listing::entries_as_stored`), so a typed path in another Unicode form (an
  NFD `Testföretag AB` against an NFC share) finds the stored spelling. ❗ Through the volume's plain read, ❌ never its
  pane read: a server's share list (`smb://<server>`) answers from the share cache or `NotConnected`, never a dial
  (#324).
- **Inside an archive, the pane's routing serves it.** A path with an archive-named component (`release.zip`,
  `release.zip/docs`; `archive_boundary_candidate_at`, lexical) first gates the ARCHIVE's own path on its volume, since
  the resolve then stats and sniffs it, and only then asks the pane's resolve (`live.rs::LiveRoute`, production
  `VolumeManager::resolve_to_list`). An archive route lists through its `ArchiveVolume` with `coverage.source: archive`
  (no drive index looks inside one); a name that only looks like an archive (a folder `foo.zip`) resolves plain and is
  gated and listed whole. A resolve that couldn't decide an archive (`unconfirmed`, its parent hung) answers
  `unreachable`, ❌ never a plain read off a guess. An archive inside an archive lists through its own route; one nested
  past the depth cap, too large to unpack, or that can't be opened (damaged, or a file only named like an archive:
  `ArchiveDamaged`, or `NotSupported` from an archive route) answers `notAFolder` saying which, ❌ never `unreachable`.

Its misses ride the same shape as the resolver's (`LocationMissResult::on`, `location` naming the volume):
`needsDiskAccess` (the FDA question is open, or macOS privacy refused the read; the `detail` says which), `unreachable`
(past the deadline, another read on the volume still stuck, or the volume dropping mid-read), `notFound` (nothing there,
a link loop, or a link off the volume, whose `detail` names the volume and path to ask instead), `notAFolder` (a file,
or an archive nested too deeply, too large to unpack, or unreadable, whose `detail` says which; each backend words a
file read as a folder its own way, macOS `ENOTDIR` and Windows a missing path, so `live.rs::names_a_file` asks the
volume what is there after a vague failure), `excluded` (names the folder the index skips), `permissionDenied` (the
folder's own permissions: Full Disk Access won't help), and `cancelled`.

**A dropped session points at `connect_volume`, not at the user.** When the volume is a session Cmdr owns
(`connectionState` `direct` or `disconnected`, `live.rs::reconnects`), a mid-read drop's `detail` says Cmdr is
reconnecting it and to call `connect_volume` with its `volumeId` (which waits out the reconnect, § Connecting a saved
place), then read again. An OS mount or a local disk keeps "tell the user". Why: a stale smb2 session failed one read
with "Tell the user it may have disconnected", the agent wrote the NAS off for the whole answer, and the backoff loop
had it back nine seconds later (verified on a dev build, `main.db` conversation 689 plus `cmdr.log` `ConnectionLost`
then `session: established`, 2026-10-28). A location miss carries no `problem` key, so the repeat breaker never refuses
the retry.

## The honesty (coverage) contract

`crates/cmdr-agent-tools/src/read/listing/source.rs::coverage` is the single builder for index freshness honesty: it
reuses `status_token` + `Freshness::is_authoritative` (never re-derives the tokens; the app's `find_copies` reaches it
through `IndexVolumeFact::coverage`) and attaches a plain-language note when a read isn't authoritative or the path
isn't indexed. `authoritative` needs a `fresh` index, a row for the folder, AND no changes missed there
(`crates/cmdr-agent-tools/DETAILS.md` § "When a fresh index missed changes"): a fresh volume vouches for nothing it
doesn't list (a model once read `authoritative: true` beside "isn't in the drive index" and trusted the bool).
`SizeStats::from_dir_stats` carries the exact-vs-lower-bound / stale / has-symlinks flags verbatim from `DirStats`.
Importance staleness is `asOfGeneration < recomputeGeneration`. These are the flags spec §2.4 makes load-bearing; the
system prompt requires the model to voice them.

**`sizeIsUpdating` is the one flag `DirStats` can't answer alone.** A folder's total also moves while a walk is on it,
above it, or below it (the roll-up repairs ancestors), and `DirStats.recursive_size_pending` only knows about that
folder's own draining writes. So `execute_list_dir` resolves the volume's walked ground once and
`IndexStatusResponse::walk_affects` answers per row — the folder's own total and each child folder's, since a walker
deep inside one child leaves its siblings settled. ❌ Reading the pending flag alone calls a folder settled through the
whole walk that's rewriting it, which is when its number is furthest from the truth.

That ground travels as one field of `VolumeView`, beside `enabled`, `freshness`, the `VolumeBlock` the model sees, and
`reach` (which copy of the index answers, below). All are read from the same volume at the same instant, so bundling
them is what stops a `walked_roots` resolved for one volume from sitting beside an `enabled` read from another and
quietly mis-reporting every size on the page.

**An offline answer is dated, stale, and never authoritative.** A resolved volume that isn't connected
(`ResolvedLocation::live == false`) answers through `answer_offline`: the same `Index::list_children` / `dir_stats` /
`dir_stats_batch` cores, which read a volume the host doesn't serve from its database on disk, read-only, with nothing
stood up (`crates/cmdr-index/src/indexing/read/DETAILS.md` § A stopped volume's database answers reads). Its coverage
(`offline_coverage`) is `source: offlineIndex`, `indexStatus: stale`, `authoritative: false`, and `asOf` (the last
completed walk, spoken; absent when it never finished), the one offline vocabulary `list_volumes` speaks too, plus a
note to connect for a live answer. Sizes keep their own flags. Nothing walks a volume with no instance, so nothing is
`sizeIsUpdating`; space is the poller's cache, as for any volume. A folder that index doesn't list (or a volume with no
index on disk) is `volumeNotConnected` with its `nearby`, ❌ never an empty listing. The index maps the app path by the
root its last walk recorded (`volume_path`), which is what the one root rule answers for a volume that isn't live; a
database that predates that meta can't place a path and so answers nothing.

Aggregation (the 12–19 s after a first index's walk, when the drive's folder totals are computed) is deliberately NOT in
that answer: the walker has released its ground by then, and nothing queryable per volume reports it. The `coverage`
block already carries that window (`indexStatus` isn't `fresh`, `authoritative` is false), which is the same warning at
a coarser grain. Revisit if a per-volume aggregation read ever exists.

**A caveat that lives only in a sibling flag is a caveat the model can shed.** A flag is honest only while the reader
carries it alongside the number, and an agent restating "1.8 TB" has already dropped `sizeIsLowerBound: true`. So the
qualifier rides INSIDE the human string (next section), and the flag stays for anything that branches on it.

## Numbers arrive already spoken

The Ask Cmdr agent can't run a script, so every number it might state out loud is formatted before it crosses the wire:
raw bytes and epochs make a model do arithmetic it does unreliably. Each raw field keeps a formatted twin — never one
instead of the other, since the raw value is what anything downstream computes with:

- `ChildEntry.sizeHuman` / `modifiedHuman`, present exactly when `size` / `modified` are. An unknown size gets NO
  string: a `"0 B"` would read as an empty folder, which is the wrong-zero the whole coverage contract exists to
  prevent.
- `SizeStats.recursiveSizeHuman` (always present, the folder's own total).
- `VolumeBlock.totalHuman` / `availableHuman`, present exactly when their byte counterparts are.
- `ListDirResult.remainder` (below).

**Uncertainty is inside the string.** `≥ 1.8 TB` when the number can only be higher (a settled lower bound), `~ 40 GB`
when the error runs in both directions. `human_size` / `size_qualifier` / `qualified_size`
(`crates/cmdr-agent-tools/src/read/listing/`) are the one place that decides; `ChildEntry::new` / `set_size` are the
only ways to set a size, so the number and its string can't drift apart.

Both take the number and its two caveats as ONE `SizeClaim`, which is that contract as a type: `size_human` is derived
from all three at once, and no caller can set a size while forgetting which uncertainty it carries. The flags mean
opposite things (`≥` up only, `~` either way) and used to sit adjacent in an argument list, where swapping them was
silent. A row's `RowKind` (`File` / `Folder` / `SymlinkToFile` / `SymlinkToFolder`) does the same for the other pair:
the wire still carries `isDirectory` + `isSymlink`, but only `RowKind::Folder` earns a recursive total, since following
a link can leave the tree or loop.

**Motion outranks coverage** (`size_qualifier`): a size that is BOTH a lower bound and still updating reads `~`, never
`≥`. `≥` is derived from unscanned subtrees alone, so it can't express the opposite error — an index entry for a subtree
that's already gone, where the truth is far lower — and that's exactly what a running walk is correcting. A folder read
`≥422 GB` on its way down to 56 KB (2026-09-07). Both booleans still ship, so a caller that wants to know which
uncertainty it has can look.

**One formatter, `search::format_size` + `format_local_date` / `format_local_datetime`.** ❌ Never a second one: two
would round differently and the same folder would read two sizes across two surfaces. Every date the model reads is in
the user's zone (`crates/cmdr-agent-tools/src/zone.rs`, the machine's `TimeZone::system()`, each instant with its own
summer-time offset): `format_local_date` writes `YYYY-MM-DD` for a field without a time of day (every `*Human` date,
`asOf`, and the dates in `interpretedQuery`), so it carries no offset; `format_local_datetime` writes RFC 3339 to the
second WITH the offset (`2026-03-29T14:00:00+02:00`, `+00:00` in UTC, never `Z`) for a field that shows a time of day
(`inspect_file`'s `modified`, and every date on a `cmdr://state` row). The offset makes it unambiguous across a
summer-time change and comparable with another zone's stamp, while still reading as the clock the user saw. Raw epoch
fields (`modified` on `list_dir` and `search` rows) stay seconds. `PaneFileEntry` carries seconds for the same reason:
the frontend pushes raw numbers and `resources/panes.rs` formats them, so `cmdr://state` can't drift from the tools.
Like the `search` results table, this path does NOT consult the user's SI-vs-binary units setting; MCP/agent output
stays internally consistent instead of tracking a UI preference. It's base 1024, so it writes IEC symbols (`KiB`, `MiB`,
`GiB`, `TiB`). Its inverse, `search::parse_size`, lets the symbol pick the base (`MiB` = 1,048,576, `MB` = 1,000,000, a
bare `KB` = 1,000), and every typed or model-written size goes through it: `search`'s `sizeMin` / `sizeMax` and the
search AI's `>50mb` / `>2gib` bounds. The selection AI writes raw bytes, so its prompt teaches the same split.

**`exact` on `list_dir`, `search`, and `operations_list` changes nothing in the JSON**, which always holds both forms.
The in-app model reads compact rows with the spoken form alone (`crates/cmdr-agent/src/compact/mod.rs`), and
`exact: true` keeps the raw numbers in them. ❌ Never let a tool's raw numbers leave the compact rows without the
parameter: `raw_numbers_leave_only_where_exact_brings_them_back` holds the two together.

### The remainder: what the page didn't show

A paged listing can say what the rows it left out add up to: `{ count, bytes, human, isApproximate }`, where `count` is
`total - returned` and `bytes` is the folder's own `recursiveSize` minus the sizes on this page (saturating). Without
it, "the other 3,000 files" is a number the model can only invent.

`isApproximate`, deliberately not `isLowerBound`: the bounds run in BOTH directions. An understated folder total pulls
the remainder down, an understated child size pushes it up, and both can be in play at once, so naming a direction would
be false precision. Its string wears `~`, never `≥`.

**Omitted rather than guessed** (`remainder()`), because the model would state a wrong one as fact:

- `count == 0` — this page is the whole folder; a zero would only invite interpretation.
- Any returned child has an unknown size. It's missing from the subtraction, so the difference silently absorbs it.
- No `dir_stats` total for the folder to subtract from.
- A `type` filter is active: `count` would be "folders not shown" while the recursive total still counts every loose
  file, so the pair would describe two populations in one sentence ("the other 3 folders come to 40 GB", where 38 GB of
  it is files that were never in the running).

Rejected: a `summary` sentence field. A model reuses such a string verbatim, which makes it user-facing copy needing
review in every state (scanning, unindexed, lower-bound, empty) — and Cmdr's rule is that human-facing text is
human-written (`AGENTS.md` § Principles, "Humans to humans").

## The size contract: a result never outgrows the caller's context

Every result that carries a LIST is cut to `budget.rs`'s `MAX_TOOL_RESULT_TOKENS` through
`cmdr_tools::actions::fit_to_result_budget`, and reports `total` / `returned` / `truncated` so the model can say what it
saw and ask for the rest. It applies to `list_dir` (children, under the caller's own `limit`), `list_pane_files`
(entries, on top of its 200-row cap), `image_facts` (per-path rows, on top of the 2,000-char per-file text cap),
`search_photos` (hits), `search` (entries, on top of its own 200-row cap), `inspect_file` (per-path rows, on top of the
16,000-char per-row window cap, with the rows it drops named in `unanswered`), the `operations_*` pages, and the
suggested-ops reads (group summaries from `list_suggestions`, the op page from `get_suggestion_group`).

⚠️ **`search` reports `matchCount`, which is NOT the `total` the rest of this list reports.** Everywhere else `total` is
what the page was cut from, so `returned == total` means "you saw everything". A search's engine stops emitting rows at
the row cap while the count keeps rising, so `matchCount` can exceed `returned` by orders of magnitude with nothing
wrong; `coverage.capped` says which, and `matchCountHuman` wears a `≥` (or a `~`, when the index may have missed
changes) so the caveat can't be shed when the number is restated.

**Why a size cut on top of the row caps:** a row cap can't bound a payload. `image_facts` at 200 paths × 2,000
characters is ~100k estimated tokens, and a `list_dir` on a 20k-entry folder had no cap at all. A result that doesn't
fit doesn't just get itself dropped — it pushes the rest of the turn out of the prompt, which is how a bulk-rename turn
lost the very evidence it was reasoning from (`crates/cmdr-agent/src/chat/DETAILS.md` § Budget enforcement). The ceiling
is derived from the CONSERVATIVE default prompt budget, not the resolved model, because a handler doesn't know the model
and may be answering an external MCP client.

The cut is never silent (`image_facts`'s founding principle, now the rule for every tool): the counts cross the wire,
and the system prompt requires the model to disclose "returned of total" whenever `truncated: true`.

## The dispatch gate

`crates/cmdr-agent/src/tool_gate.rs::refuse_unavailable(call_id, tool, origin)` turns `admit`'s answer into a tool
result the model can read, BEFORE `execute_tool`:

- A name outside the table ⇒ `{ available: false, requested, reason }`.
- A call `admit` refuses ⇒ the same, plus the `refusal` token: `refusedInBackground` for a class that waits for a turn
  the user started, `devOnly` for a tool that's never the agent's. A background connect can spin up a sleeping NAS's
  disks for a digest nobody asked for (agent invariant 7). "User-started" follows `docs/design-principles.md` ("An
  approved action is the user's own"): an action the user approved counts as theirs, while a turn the app opens on its
  own (a wake, the follow-up a rejection earns) doesn't. Today no approval opens a turn, so `TurnOrigin` has no
  approved-action origin; a feature that runs an approved card's follow-up through the agent adds one that
  `user_started()` answers `true`.
- Otherwise `None` ⇒ `dispatch` calls `execute_tool` with a `Caller::Agent` context, which asks `admit` again.
  `propose_rename_plan` alone goes around it, for the proposal snapshot its result carries.

A `ToolError` reaches the model with its `data` (`error_content`), since that's the contract and the message only the
human half. Two read differently on purpose: `outcome_unknown` is `{ outcomeUnknown: true, detail }` with no `problem`
key, since the action may still be running and a problem would trip the repeat breaker; and a question Stop took down is
`{ miss: "cancelled", detail }`, the words of any call Stop ended.

**The origin is the turn's, stated by its caller.** `TurnParams::origin` (`cmdr_agent::types::TurnOrigin`) is set by
`send_message` (`text`) and by the wake runner (`wake` / `outcomes`), and reaches every call in `CallContext` beside the
turn's Stop. ❌ Never derive it from the opener: a follow-up rides as `UserTurn::Outcomes` today, and the gate must hold
if that wrapping ever changes.

Every tool × every origin is tested against `admit` (`crates/cmdr-agent/src/tool_gate.rs`), and one scripted turn per
class runs through the real gate (`apps/desktop/src-tauri/src/agent_cells/chat/class_smoke_tests.rs`). What the agent
can do and what it can't finish alone are proven through whole turns with a fake frontend
(`apps/desktop/src-tauri/src/agent_cells/chat/capability_tests.rs`), called directly and through `use_tool`, and against
the real webview (`apps/desktop/test/e2e-playwright/ask-cmdr-capability.spec.ts`).

A refusal's `reason` says what's possible instead. ⚠️ Keep it accurate as the tiers grow: a model told a false limit
either refuses the question or invents the answer.

### A propose result always answers `readyForReview`

`true` when it staged, `false` when it didn't. `crates/cmdr-agent/src/tool_gate.rs::ensure_review_verdict` holds it at
`dispatch`'s single exit: `dispatch` is a two-line wrapper over `route_call`, so every branch funnels through one stamp.

**It is a choke point rather than a stamp at each refusal site** because four sites already have to agree — the schema
gate, `execute_tool`'s flattened `ToolError`, `propose_in_thread`'s, and the rename boundary's own typed refusals — and
the fifth nobody has written yet is the one that would go missing. Two of those four had no verdict when this was found:
a model read a bare `{ problem }` from the gate and told the user its rename plan was waiting in the suggestions panel
while the store held nothing.

Both decisions are typed, never the tool's name or the refusal's wording: the registry's `Access` says which tools owe a
verdict, and `AgentToolResult::reports_a_problem` (on the type, shared with `chat/runtime`'s `dispatch_ok`) tells a
problem from an answer. It fails closed but never overwrites — a result that already answered keeps its own verdict, so
a plan that DID stage can't be reported as staging nothing, which would be the same dishonesty pointed the other way.

`chat/runtime/repeats.rs` keeps a failed result's content whole, so a repeat inherits the verdict too.

### What a gate refusal says

The schema gate (`crates/cmdr-tools/src/params.rs`) runs inside `route_call`, ahead of the branch, so it covers every
agent call. It warns on `agent::tools`, carrying the typed `data` (which properties were wrong) beside the sentence.
Before that line, a plan that never reached the proposal store was invisible: the log held the provider round trips and
the repeat breaker's warn, and characterizing the report meant reading `main.db`'s conversation rows.

The refusal SENTENCE matters as much as the shape, and its rules live with the gate, not here: a per-row property sent
at the top level is a `Misplaced` violation naming the row that takes it, because "propose_rename_plan has no volumeId
parameter. It takes renames." is a true sentence a model cannot act on — it reads as "your rows were fine".

`dispatch` routes one tool around `execute_tool`: `propose_rename_plan`, which needs the evidence scope and returns the
proposal snapshot. Every handler that needs the caller, the thread, or the turn's Stop reads them off `ToolCtx`.

`dispatch` also feeds `propose::evidence::ImageFactsLedger` from every non-elided `image_facts` result. That's what
makes a rename plan's content claim checkable; the guardrail, its refusal shape, and the revocation seam are in
`propose/DETAILS.md`.

## Cross-module symbols the toolset reuses

- `Index::list_children` / `dir_stats` / `dir_stats_batch` — volume-keyed: the caller names the volume the resolver
  placed, so a path can't pick a second index (`crates/cmdr-index/src/indexing/read/DETAILS.md`).
- `cmdr_agent_tools::place` — the resolver every location-taking tool shares (§ The location contract).
- `resources::volumes::VolumeKind::token`: the volume mapper reuses the one kind→token mapping.
- The crate's root exports `Access`, `execute_tool`, `tool_access`, `ToolError`, and `ToolResult` for the agent runtime
  and the transport.

## Where whole calls get tested

This layer covers the success path with per-tool pure-shaper tests (fixtures for the coverage flags) and the refusal
path in full. A whole call through the real handlers needs an app with managed state, which the chat runtime's
`capability_tests.rs` and `class_smoke_tests.rs` build on `mock_app`. The dispatch entry point the runtime calls is
`cmdr_agent::tool_gate::dispatch`; the declaration API is `cmdr_tools::agent_tool_declarations`.
