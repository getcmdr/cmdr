# `cmdr-tools`: the AI tools

Every AI-callable tool, for both callers: outside clients (the app's `mcp/`) and Ask Cmdr (`cmdr-agent`). It links
`tauri`, never the app.

## Module map

- `registry.rs` + `table.rs`: `mcp_tools!` and the one table behind `tools/list`, `ToolId`, and the dispatch.
  `params.rs`: schema gate. `renamed.rs`: old names. `schemas/`: `json!` blocks. `budget.rs`: result ceiling.
- `actions/CLAUDE.md`: the handlers shared with outside clients. `resources/CLAUDE.md`: the `cmdr://` views.
- `read/`: the agent's reads (`state`, `importance`, `inspect/`, …).
- `propose/CLAUDE.md`, `suggestions/CLAUDE.md`: staged plans.
- `hosted/`: hosts `cmdr-agent-tools` (`host_params`). `from_app/`: all a tool needs of the running app, connected once
  at launch.
- `standalone.rs`: tools without an app, for tests.
- `memory.rs`: notes. `quiet.rs`: `nothing_to_suggest`. `connect.rs`: `connect_volume`. `ssh_hosts.rs`:
  `list_ssh_hosts`. `meta.rs`: tool search. `sensitive.rs`: the content gate. `policy.rs`: `admit`, `Caller`, `ToolCtx`,
  direct mode. `ask.rs` + `ask_plans.rs`: the one way a tool waits for a person. `lib.rs`: `agent_tool_declarations()`.

## Must-knows

- **One table, one axis.** A tool declares only what it does (`access`), and `policy::admit` alone answers Allow, Ask,
  or Refuse. **The agent can start anything. A person finishes anything sensitive.** ❌ No per-caller list: both callers
  reach every tool, or its entry says why not (`DevOnly`, `AskCmdrOnly`, `Load::Meta`). `DETAILS.md` § The rule.
- **Every class but `Read` and `AppState` is hand-allowlisted** (`EXPECTED_*_TOOL_NAMES`).
- **Every entry declares `reach`** (hand-listed in the app's `reach.rs`) **and `cli`** (`cli.rs`). ❗ Exit 0 means done:
  `exit_code.rs`.
- **`dialog_confirm` is the only way past a person** (`DevOnly`), and `dialog` has no `confirm`.
- **A handler needing the caller takes `ctx_params`** (a sealed `ToolCtx`). A dialog opener's payload goes through
  `ctx.stamp`: it records who started it, and a guarded caller's dialog must arm.
- **Under a grant, nothing outside it is looked at, and a refusal reads the same either way** (`granted.rs`,
  `agent_path/scoped.rs`). ❌ No second walk or never-grantable list. `DETAILS.md` § Scopes.
- **A `Sensitive` tool names an `ask:` plan**, which reads and runs twice, ❌ never a question in a handler.
  `DETAILS.md` § The human gate.
- **`DevOnly`, `ReadContents`, and `Memory` refuse an outside client off direct mode** (`admit`). Direct mode is
  environment-only, debug and `playwright-e2e` builds; ❌ never in release. `DETAILS.md` § Direct mode.
- **A call is checked against its declared schema before a handler sees it** (`params.rs`). Every schema, nested ones
  too, sets `additionalProperties: false`. Params are camelCase, tool names snake_case.
- **What a user can reach, an agent must reach, answer, and OBSERVE**.
- **What a tool needs of the running app goes through `from_app/`**, answered in the app's `host_wiring/tools/`.
- **A place is `path` + optional `volumeId` in, `location` out, via `cmdr_agent_tools::place`'s resolver**, a miss a
  typed `Ok`. Inputs first pass `agent_path.rs`.
- **A list must fit ONE tool result**: `fit_to_result_budget`, reporting `total` / `returned` / `truncated`. ⚠️
  `search`'s `matchCount` counts PAST the cap.
- **A core schema and a deferred `brief` are PREFIX**, so a new tool is `Load::Deferred` unless a flow needs it. ⚠️
  Every declared property needs a `type`, or llama-server refuses the request. `DETAILS.md` § Lazy loading.
- **Every result voices its coverage**, never a wrong zero, and a handler only SHAPES what a core answers.
- **A proposal claiming file CONTENTS proves it** via `ImageFactsLedger` (`propose/DETAILS.md`).
- **Only `inspect_file`, `list_dir`'s live read, `about_item`, and `find_copies` read files**, bounded. Contents pass
  `sensitive.rs`. A new content KIND is a copy change plus a `CLOUD_AI_CONSENT_VERSION` bump.
- **New tool** = table entry + handler and schema + its class's `EXPECTED_*_TOOL_NAMES` + a rail label + the wire
  fixture. `DETAILS.md` § Adding a tool.
- **A cell that needs the running app lives in the app's `tool_cells/`**.

Depth: `DETAILS.md`. Read first.
