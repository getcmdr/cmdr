# AI tools (`tools/`)

Every AI-callable tool, for both callers: one authored table, the handlers, and the `cmdr://` resources. `../mcp/` is the
transport for outside clients; `../agent/` is the in-process runtime, with the gated dispatch in `../agent/tool_gate.rs`.

## Module map

- `registry.rs` + `table.rs`: the `mcp_tools!` mechanism and the one authored table, which generates `tools/list`,
  `ToolId`, and the dispatch. `params.rs`: the schema gate. `schemas/`: per-tool `json!` blocks. `error_codes.rs`: JSON-RPC codes.
  `budget.rs`: a result's ceiling. `model_types.rs`.
- `actions/`: the handlers shared with outside clients, with the ack contract. `actions/CLAUDE.md`.
- `resources/`: the read-only `cmdr://` views. `resources/CLAUDE.md`.
- `read/`: the agent's reads (`state`, `importance`, `volumes`, `inspect/`, `about`, …).
- `propose/`, `suggestions/`: staged plans. `propose/CLAUDE.md`, `suggestions/CLAUDE.md`.
- `hosted/`: hosts `cmdr-agent-tools` (path-addressed handlers; `host_params`). `from_app.rs`: all a tool needs of the
  running app, connected once at launch.
- `memory.rs`: the agent's notes (rules: `crates/cmdr-agent-memory/`). `quiet.rs`: `nothing_to_suggest`, a
  pure signal. `connect.rs`: `connect_volume`. `ssh_hosts.rs`: `list_ssh_hosts`. `meta.rs`: the tool-search pair. `sensitive.rs`: the content gate. `policy.rs`: `admit`, `Caller`, `ToolCtx`,
  direct mode. `ask.rs` + `ask_plans.rs`: the one way a tool waits for a person. `mod.rs`:
  `agent_tool_declarations()`.

## Must-knows

- **One table, one axis.** A tool declares only what it does (`access`), and `policy::admit` alone answers Allow, Ask, or
  Refuse. **The agent can start anything. A person finishes anything sensitive.** ❌ No per-caller list: every tool is
  reachable by both callers, or its entry says why not (`DevOnly`, `AskCmdrOnly`, `Load::Meta`). `DETAILS.md` § The rule.
- **Every class but `Read` and `AppState` is hand-allowlisted** (`EXPECTED_*_TOOL_NAMES`).
- **Every entry declares `reach`** (hand-listed in `tests/tool_registry_tests/reach.rs`).
- **`dialog_confirm` is the only way past a person** (`DevOnly`), and `dialog` has no `confirm`.
- **A handler needing the caller takes `ctx_params`** (a sealed `ToolCtx`). A dialog opener's payload goes through
  `ctx.stamp`: it records who started it, and a guarded caller's dialog must arm. `DETAILS.md` § Who's calling.
- **Under a grant, nothing outside it is looked at, and a refusal says the same whether it exists** (`granted.rs`,
  `agent_path/scoped.rs`). ❌ No second walk or never-grantable list. `DETAILS.md` § Scopes.
- **A `Sensitive` tool names an `ask:` plan**, which reads and runs twice, ❌ never a question in a handler. `DETAILS.md`
  § The human gate.
- **`DevOnly`, `ReadContents`, and `Memory` refuse an outside client off direct mode** (`admit`). Direct mode is
  environment-only, debug and `playwright-e2e` builds; ❌ never in release. `DETAILS.md` § Direct mode.
- **A call is checked against its declared schema before a handler sees it** (`params.rs`). Every schema, nested
  ones too, sets `additionalProperties: false`. Params are camelCase, tool names snake_case.
- **Whatever a user can reach, an agent must reach, answer, and OBSERVE**, modals too.
- **What a tool needs of the running app goes through `from_app.rs`**, ❌ never a new `crate::` path out of `tools/`.
- **A handler calls a deterministic core** and only SHAPES the result.
- **A place is `path` + optional `volumeId` in, `location` out, via `crate::location`'s resolver**, a miss a typed `Ok`.
  Inputs first pass `agent_path.rs`. `DETAILS.md` § An agent's path.
- **A list must fit ONE tool result**: `fit_to_result_budget`, reporting `total` / `returned` / `truncated`. ⚠️ `search`'s `matchCount` counts PAST the cap.
- **A core schema and a deferred `brief` are PREFIX**, so a new tool is `Load::Deferred` unless a flow needs it. ⚠️ Every
  declared property needs a `type`, or llama-server refuses the request. `DETAILS.md` § Lazy loading.
- **Every result voices its coverage**, never a wrong zero.
- **A proposal claiming file CONTENTS proves it** via `ImageFactsLedger` (`propose/DETAILS.md`).
- **Only `inspect_file`, `list_dir`'s live read, `about_item`, and `find_copies` read files**, bounded. Contents pass `sensitive.rs`. A new content KIND is a copy change plus a `CLOUD_AI_CONSENT_VERSION` bump.
- **New tool** = table entry + handler and schema + its class's `EXPECTED_*_TOOL_NAMES` + a rail label + the wire fixture.
  `DETAILS.md` § Adding a tool.

Depth: `DETAILS.md`. Read it before any non-trivial work here.
