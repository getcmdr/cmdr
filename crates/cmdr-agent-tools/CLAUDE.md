# cmdr-agent-tools

The path-addressed agent tools: explicit places in, typed results out, no pane. Handlers and JSON schemas, Tauri-free,
so the desktop app and a core-only binary host the same tools. The app hosts it from `crates/cmdr-tools/src/hosted/`;
build history in `docs/specs/agent-access-tools-plan.md` (#1993).

## Module map

- **host/** (the `Host` and its seams), **place/** (the one resolver), **read/**, **write/**, **jobs/**, **tool.rs** +
  **json.rs** (the typed unit and its one adapter), **schemas.rs**, **budget.rs**. Full map: `DETAILS.md`.

## Must-knows

- ❌ **No `tauri`, no app type, no `AppHandle`.** Held by `index-crate-isolation`. A handler that needs the app gets a
  seam that reports a FACT, ❌ never a word. Adding a seam is append-only; a missing one answers a typed "unavailable".
- **Every tool is a typed `Tool`**: a request type (its derived schema is the input schema), an answer, refusals as
  types, one handler fn calling `json::run::<T>`. The app owns the table entry, its `access`, `admit`, and the gate; ❌
  no `serde_json::Value` in a request, answer, or refusal. Refusal tokens: the app's
  `crates/cmdr-tools/src/refusal_tokens.rs`.
- **Characterize, then move.** Goldens land FIRST and pass unchanged after; ❌ a moved tool's texts don't move a byte
  outside a named, reviewed commit.
- **Time and waits go through the host** (`Host::runtime`, `cmdr_fs::rt`; `clippy.toml` refuses ambient ones). ❌ A wait
  never polls: subscribe before the first read, and a test counts the reads.
- **A path field is declared by its TYPE** (`WriteTargetText`, `WriteSourceText`); the app's path door reads
  `path_fields(tool)`.
- **A write plans first**: undo's verdict is the engine's `plan_reversibility` (❌ never a table here), `dryRun` starts
  nothing, every engine call passes `CallCtx.initiator`, and ❌ no name check here (the engine's `MutationError` maps to
  typed refusals).
- **A transfer runs from what a person agreed to** (`CallCtx::agreed`), ❌ never a re-derived intent. The gate and the
  destination's identity run again at the start.
- **Place a path only through `place::resolve`**; a miss is an `Ok` (`LocationMissResult`), ❌ never a `ToolFailure`.
- **A list fits one result**: `fit_to_result_budget`, voicing `total` / `returned` / `truncated`.
- **The surface is capped** (`index-crate-isolation-ceilings.go`): a new tool adds one fn to `schemas` and one to its
  family's module; raise the ceiling with it, argued in `DETAILS.md` § The public surface.

Why it's shaped this way, the host, each tool, and the surface: `DETAILS.md`. Read it before any non-trivial work here.
