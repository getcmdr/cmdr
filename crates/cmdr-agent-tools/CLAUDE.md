# cmdr-agent-tools

The path-addressed agent tools: explicit places in, typed results out, no pane. Handlers and their JSON schemas,
Tauri-free, so the desktop app and a core-only binary host the same tools. The app hosts it from `tools/hosted/`; the
plan is `docs/specs/agent-access-tools-plan.md` (#1993).

## Module map

- **host/**: `Host` (plain values as fields; one seam trait per file: `volume_facts.rs`, `disk_access.rs`,
  `log_reads.rs`, `settled_ops.rs`) and `HostBuilder`.
- **place/**: `Location`, the one pure resolver over `VolumeFacts`, the miss shape, and the same-share proof. The app
  re-exports it under `crate::location::*` and answers the `VolumeFacts` seam.
- **ctx.rs**: `CallCtx`, `WriteIntent`, `ToolFailure`, `ToolAnswer`. **jobs/**: operations by id (`queue`,
  `operations_list` / `operations_get`, `operation_status`). **schemas.rs**: one fn per tool.
- **budget.rs**: the one size estimate and result fitter. **shown.rs**, **params.rs**, **index_status.rs**: shapers the
  app's tools share.

## Must-knows

- ❌ **No `tauri`, no app type, no `AppHandle`.** Held by `index-crate-isolation`. A handler that seems to need the app
  gets a seam that reports a FACT, ❌ never a word.
- **Every handler is `async fn(&Host, &CallCtx, &Value) -> ToolAnswer`.** The app's table entry (with its `access`)
  stays in `tools/table.rs` and runs it with `host_params`; ❌ the crate owns no entry, no `admit`, no gate.
- **Characterize, then move.** A tool moving in lands golden results through the app's dispatch FIRST, and they pass
  unchanged after (`queue`'s: `tools/tests/queue_golden_tests.rs`). ❌ A moved tool's texts don't move a byte.
- **Adding a seam is append-only**: one field at the end of `Host`'s seam block, one builder method at the end of
  `impl HostBuilder`, one `mod` line, the trait in its own file, one call at the end of the app's `build_host`. A
  missing seam answers a typed "unavailable", ❌ never a panic.
- **Spawn, wait, and read the clock through the host** (`Host::runtime`, `cmdr_fs::rt`); `clippy.toml` refuses ambient
  ones. ❌ **A wait never polls**: subscribe to a seam's signal before the first read (`operation_status` over
  `SettledOps`), and a test counts the reads.
- **Place a path only through `place::resolve`** over the host's `volume_facts()`; a miss is an `Ok`
  (`LocationMissResult`), ❌ never a `ToolFailure`.
- **A list fits one result**: `fit_to_result_budget(items, host.max_result_tokens())`, voicing `total` / `returned` /
  `truncated`.
- **The surface is capped** (`index-crate-isolation-ceilings.go`): each new tool adds one fn to `schemas` and one to its
  family's module. Raise the ceiling with it, argued in `DETAILS.md` § The public surface.

Why it's shaped this way, the host, and the surface: `DETAILS.md`. Read it before any non-trivial work here.
