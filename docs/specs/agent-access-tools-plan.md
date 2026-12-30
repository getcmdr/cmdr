# Path-addressed agent tools: the implementation plan

**The problem**: with no window there are no panes, so an agent can't copy a file from A to B at all. Many of today's
tools act on a pane's selection and open a dialog for a person (`apps/desktop/src-tauri/src/tools/DETAILS.md` § Why
agent-centric API?). This plan builds the second family the umbrella asks for: explicit places in, typed results out, no
pane, in a new Tauri-free crate, so the core-only binary ([#1997](https://github.com/getcmdr/cmdr/issues/1997)) can host
the same handlers later.

**Issue**: [#1993](https://github.com/getcmdr/cmdr/issues/1993). Umbrella and decisions:
[#1213](https://github.com/getcmdr/cmdr/issues/1213), `docs/specs/agent-access-plan.md`. The spike's question 4
([#1990](https://github.com/getcmdr/cmdr/issues/1990)) is answered in
`docs/notes/agent-access/rollbackable-before-start.md`; § Rollbackability folds it in.

**Status**: built (M0–M11), with the corrections in each milestone's Built note. The close-out E2E is
`apps/desktop/test/e2e-playwright/mcp-path-tools.spec.ts`. Four calls were decided by David on 2026-12-19 (§ Decided by
David), all as recommended.

## Loud rules (every milestone, every agent)

- ❌ **No `tauri` in the crate, and no `AppHandle` in any handler.** The crate sees its host as a value of seams. If a
  handler seems to need the app, use a seam that reports a fact, never a word (the `cmdr-operations` host rule).
- ❌ **No second tool for a question an existing tool answers.** A read that already exists path-addressed (`list_dir`,
  `search`, `about_item`, `operations_list`, `operations_get`, `queue`) MOVES into the crate with its answers unchanged
  (decided, David 2026-12-19: decision 3). Two near-identical tools make a model guess (`tools/DETAILS.md` § One tool,
  both questions).
- **Characterize, then move.** Every move milestone's FIRST commit lands app-side golden-result tests (the handler's
  JSON over fakes, for the cases its own tests name) and proves them green before any code moves. The tools-list fixture
  pins schemas only, never results. A moved tool's texts don't move a byte, outside a named, reviewed commit
  (`docs/specs/typed-core-plan.md` TC1's refusal commit moved the five job tools' bad-value sentences, named).
- **The one table stays the one table.** Every new or moved tool is an entry in
  `apps/desktop/src-tauri/src/tools/table.rs` with its `access`; `policy::admit` alone decides. The crate owns handlers
  and schemas, never the entries.
- **Every write passes its `initiator`**, and ❌ never defaults to `user`. **A write a person agreed to runs from what
  they agreed to** (`CallCtx.agreed`), ❌ never a re-derived intent.
- **Every path input passes `agent_path.rs` before the handler**, by declaring its fields in `agent_path::fields`. Every
  content read and every transfer source passes the sensitive gate.
- **A list fits one result** (`fit_to_result_budget`, `total` / `returned` / `truncated`), and **every result voices its
  coverage** as typed fields, ❌ never a wrong zero, ❌ never "done" for an operation that's only queued.
- **No question parks on a person for an agent's operation.** Every agent start carries its answers (M8a), because with
  no window nobody answers.
- ❌ **No permanent delete and no forced rename, anywhere in this family.** Trash only, only where
  `Volume::has_trash()`.
- **Wire style**: camelCase params, snake_case tool names, every schema closes itself (`additionalProperties: false`,
  nested too), every property has a `type`, numbers arrive with spoken twins.
- **English only** for new strings (rail labels, the tool-ask copy), each with a good `@key` description. The translator
  agent does the rest. Tool-ask copy is human-facing: the lead approves it per `docs/style-guide.md`, David reviews
  later.
- **Foreground commands only.** Before each commit: `pnpm check --fast && pnpm check svelte-tests-related`, plus
  `pnpm check clippy` and the Rust tests you touched. `pnpm check index-crate-isolation` and `pnpm check module-cycles`
  on every milestone that touches the crate's dependencies or the app's `tools/hosted/`.

## What's there today (read 2026-12-19, `main` at `4d76603476`)

- **The table** (`tools/table.rs`, mechanism in `tools/registry.rs`): `mcp_tools!` entries with `run: <shape> <path>`.
  Shapes: `app_params`, `app_only`, `params_only`, `sync_app`, `sync_app_params`, `nav`, `nav_params`, `ctx_params`.
  `execute_tool` is generic over the Tauri runtime, and app tests drive it on `mock_app`.
- **`ToolCtx`** (`tools/policy.rs`): `{ caller, cancel, conversation_id, asked }`. Dispatch puts what a person agreed to
  in `asked` (`registry.rs`, the `confirmed` rebinding), and handlers read it there
  (`actions/nav.rs::open_gate_payload`). `Caller::initiator()` maps `Agent` to `Initiator::Agent` and `External` to
  `Initiator::AiClient`.
- **The write engine** (`crates/cmdr-operations`, hosted by `apps/desktop/src-tauri/src/operations_host/`): one
  `Operations` handle, Tauri-free.
  - Starts that return an id at once: `start_volume_copy`, `start_volume_move`, `start_rename_by_move`,
    `start_volume_compress` (`src/routing.rs`), `trash_files_start` (`src/write_start.rs`, the local OS trash, guarded
    by `home_folder_guard`), `start_renames` (`src/rename/bulk/by_move.rs`).
  - Instant: `rename_managed_as` (`src/rename.rs`), `create_directory_managed_as` / `create_file_managed_as`
    (`src/create.rs`).
  - Controls: `pause_operation`, `resume_operation`, `cancel_operation(s)`, `list_operations`
    (`src/manager/queue_api.rs`); `cancel_write_operation`, `resolve_write_conflict`, `pending_write_conflict`
    (`src/state/controls.rs`); `continue_without_gone_sources` (`src/queued_sources.rs`); `answer_locked_sources`
    (`src/locked_sources.rs`); `get_operation_status` (`src/handle.rs`); `undo_operations` (`src/rollback.rs`).
  - Each start takes an `Arc<dyn OperationEventSink>` (the app's `TauriEventSink`), an `Initiator`, and an optional
    `ExpectedSources` (`src/source_binding.rs`: holds an operation to what its caller was promised, after admission).
  - `ConflictResolution` is `Stop` (default; parks on a person), `Skip`, `Overwrite`, `Rename`, `OverwriteSmaller`,
    `OverwriteOlder`. A folder meeting a same-named folder on a move MERGES before the policy is asked
    (`transfer/move_op/same_fs.rs`, `transfer/move_op/cross_fs.rs`, `transfer/volume/move_same.rs`).
- **The journal** (`crates/cmdr-operation-log`): op ids are the engine's ids (UUIDv7); eight `NotRollbackableReason`
  tokens. Read tools open a short-lived read-only connection from the data folder, and a missing DB answers "no history"
  (`tools/actions/operation_log.rs::with_read_connection`).
- **Archives**: an archive path is an app path under its parent volume; the engine routes into it. Extract is a plain
  copy with an `ArchiveVolume` source, journaled as `OpKind::Copy`. A write INTO an archive is a zip edit, journaled
  `ZipEditUnsupported`.
- **Places**: `apps/desktop/src-tauri/src/location/`. `resolve.rs` and `miss.rs` are pure over `VolumeFacts`, except for
  `VolumeKind` / `connection_state_token` (`tools/resources/volumes`) and `ShareIdentity`, which needs
  `ServerGuid::parse`, `origin()`, `GuidProof`, and `known_shares::share_account`. `facts.rs` gathers the facts.
- **The path door** (`tools/agent_path.rs`): `fields(tool)` per tool name with a `Use`; `agent_path_tests.rs`'s
  `PATH_SHAPED` knows `path`, `paths`, `sourcePath`, `under`, `scope`, `parent`.
- **The sensitive gate** (`tools/sensitive.rs`): guards content reads only today.
- **The human gate** (`tools/ask.rs`, `tools/ask_plans.rs`, frontend `apps/desktop/src/lib/tool-ask/`).
- **Settled operations**: `ui_state/terminal_ops.rs`, a ring of FINISHED ops, fed from
  `operations_host/terminal_effects.rs`; `await operation_complete` polls it (`tools/actions/await_condition.rs`).
- **Tags** are written and journaled by app modules (`crates/cmdr-file-tools/src/tags_io.rs`,
  `crates/cmdr-file-tools/src/tags_journal.rs`), macOS only, adapted in `tools/actions/tags.rs`.
- **Live listing runs on Tauri's runtime**: `tauri::async_runtime::spawn` / `spawn_blocking`, `tauri::Error`
  (`tools/read/listing/live.rs`, `gate.rs`).
- **Search**: `SearchQuery` is already in `crates/cmdr-search/src/types.rs`; `LiveAnswer` and `AnswerEnding` are
  app-side (`search/live/collect.rs`). `ai_search` (`tools/actions/search.rs::execute_ai_search`) needs `AppHandle` and
  calls the model. `search/zone.rs` imports `cmdr_search` (`LocalDays`, `SearchQuery`).
- **Shared helpers the moving handlers use**: `fit_to_result_budget` (`tools/actions/mod.rs`);
  `tools::read::{is_false, is_zero, holds_escape, shown, shown_opt, shown_location}`;
  `tools::params::string_list_param`; (`pluralize`, `pluralize_grouped`, and `grouped` are already
  `cmdr_fs::pluralize`); `app_text::{parse, of_native}` (134 app uses); `status_token` / `format_number`
  (`tools/resources/indexing.rs`); the date formatters in `search/zone.rs`; the Full Disk Access fact (`fda_gate`, in
  the listing gate and `search/result.rs`); `cmdr_fs::byte_size::format_size` (already a crate).

## What this plan settles

### 1. The crate: `cmdr-agent-tools`

- **Name**: `crates/cmdr-agent-tools/`, glossed "agent tools by path" in `AGENTS.md` § File structure (decided, David
  2026-12-19: decision 4 covers the tool names; the crate name follows).
- **Owns**: the handlers and their JSON schemas for every path-addressed tool (reads, writes, jobs); the place
  vocabulary and the pure resolver (M1); the job shaping; the result-budget fitter and the shared shapers (M0); the
  `WriteIntent` every write is planned from.
- **Doesn't own**: the table entries, `admit`, the path door, the human gate, the sensitive rules, or any engine.
- **Depends on** (all Tauri-free): `cmdr-fs`, `cmdr-operations`, `cmdr-operation-log`, `cmdr-index`, `cmdr-search`,
  `cmdr-about`, `serde`, `serde_json`, `tokio`, `tokio-util`. Guarded by `index-crate-isolation` with a
  `surfaceGuardedCrates` ceiling at what it exposes.
- **Why not grow `tools/`**: `tools/DETAILS.md` § "Decision: a module, not a crate" was right for pane-driven handlers.
  Path-addressed handlers need no pane, and a crate keeps the core-only binary cheap (`agent-access-plan.md` Decision
  8). M0 amends that section to say both.

### 2. The host seam

**The host is a value** (`cmdr-operations`' `EngineHost` pattern): a concrete `Host` built by a builder. Plain values
stay plain fields; only what the app must answer is a trait (`Arc<dyn Seam>`, one trait per file under `src/host/`,
every seam reporting facts). M0 holds only what `queue` needs; each later milestone adds its own seam.

- **The engine is a value, not a seam**: `Option<Operations>` (it's `Clone`, Tauri-free; `None` before the app installs
  it, where `queue` answers as an engine with nothing running does today). Tests build one with
  `cmdr_operations::testing`.
- **Operation sinks**: reuse the engine's own factory, `EngineHost::operation_sink()`, so an agent's op shows in the
  window's queue like a person's. ❌ No second sink seam.
- **The runtime**: `cmdr_fs::rt::Runtime` (the `VolumeHost`'s), and the crate's `clippy.toml` refuses ambient spawns and
  direct clock reads like its siblings, so M2's waits and M3b's deadlines run on the host's runtime and clock.
- **The result budget**: `max_result_tokens: usize`, a field.
- **`Host` in the app**: built in `tools/hosted/mod.rs::build_host` and managed as `OnceLock<Arc<Host>>`
  (`app.manage(...)` in setup, and in the `mock_app` builder), filled on first use, so a `mock_app` test gets one the
  same way the app does. The app's answers live in `apps/desktop/src-tauri/src/tools/hosted/` (inside `tools/`: they
  reach `sensitive.rs`, `location/facts.rs`, and `ui_state`, and a module outside `tools/` would cycle with the dispatch
  that calls it). `tools-module-boundary` pins `tools/`'s imports of `agent`, and `tools/hosted/` adds none.

**Adding a seam** (the append-only lines, so parallel milestones never edit the same line): one field at the end of
`Host`'s seam block, one builder method at the end of `impl HostBuilder`, one `mod` line at the end of
`src/host/mod.rs`, the trait in its own new file, and one call at the end of `build_host`. A milestone answers its seam
in its own new file under `tools/hosted/`. A seam a host doesn't supply answers a typed "unavailable", never a panic.

The seams, by milestone:

- **`OperationLogReads`**: a read-only connection on demand, `None` when the DB doesn't exist ("no history"). M2.
- **`SettledOps`**: a finished op's outcome (the ring) plus one subscription that fires when an op settles OR parks. M2.
- **`DiskAccess`**: the Full Disk Access fact for a place. M3a adds it (Wave 1), so M3b and M4 both use it and neither
  lands second takes the first's file).
- **`VolumeFacts`**: an in-memory snapshot for the resolver, ❌ never a `statfs`. M1.
- **`IndexReads`**, **`LiveListing`** (archive route, provider readdir), **`Space`**: M3b. **`LiveSearch`**: M4.
  **`About`**: M6. **`Tags`** (read and write a file's tags, journaled): M7.
- **`ContentGate`**: over `sensitive.rs`, for every write's places: `write_source(&AppPath)` (a source the rules name,
  `CmdrData` included, refuses as `protected`: a rename, trash, move, copy, or compress of `~/.aws` or Cmdr's own data
  is refused), `write_target(&AppPath)` (a destination, or a rename's new path, under a credential rule or `CmdrData`
  refuses), the leave-out check, and `place_identity(&AppPath)` (the physical place: realpath, device, inode). M8b1.

### 3. Registering into the one table

The M0 types, as code (names are the plan's; an agent may refine a name, not the shape):

```rust
pub struct CallCtx {
    pub initiator: cmdr_operation_log::types::Initiator,
    pub cancel: tokio_util::sync::CancellationToken,
    /// The turn was user-started; an outside client counts as user-started.
    pub started: bool,
    /// What a person agreed to, when the tool's ask plan asked (M8b1 fills it, from `AskFacts::PathWrite`).
    pub agreed: Option<WriteIntent>,
}

/// The JSON-RPC shape `ToolError` has today: `code`, `message`, typed `data`.
pub struct ToolFailure { pub code: i32, pub message: String, pub data: Option<serde_json::Value> }

/// What `ToolResult` carries today: a JSON value. A text answer is `Value::String`, as `queue`'s are.
pub type ToolAnswer = Result<serde_json::Value, ToolFailure>;

// Every crate handler is one fn over the typed unit (`docs/specs/typed-core-plan.md` § 1): a `Tool` with a
// request type (its derived schema is the input schema), an answer, and refusals as types, run by the adapter.
pub async fn handler(host: &Host, ctx: &CallCtx, params: &serde_json::Value) -> ToolAnswer {
    json::run::<MyTool>(host, ctx, params).await
}
```

- **`WriteIntent` is declared in M0** as an empty struct with its doc (M7 fills it), so `CallCtx` doesn't change shape
  later. It's also what #1994's `admit` will be handed as "what this call does".
- **Grants scope later**: #1994 adds `scope` to `CallCtx` (listings and search return only in-grant places). That's one
  new field, by design not reserved now: what a grant holds isn't designed yet.
- **A new run shape, `host_params`**: the macro arm calls `tools::hosted::run(app, ctx, params, handler)`, which takes
  the managed `Host`, converts `ToolCtx` to `CallCtx`, runs the handler, and maps `ToolFailure` onto `ToolError` with a
  plain function (no `From`: `scripts/check/checks/DETAILS.md` § "The six traps").
- **`agreed`** is filled in `tools/hosted/` from `ToolCtx.asked` (`AskFacts::PathWrite` carries the intent), so the
  start and its `ExpectedSources` come from what the person said yes to.
- **The destination is held too.** The path door runs once, before the ask, so a destination swapped for a link during
  the five-minute ask would land elsewhere. `WriteIntent` carries the destination's `place_identity`; the plan's second
  read and the start each re-read it and refuse `changedWhileAsking` / `destinationChanged` on a mismatch. Direct mode
  has no ask, so the start's check is the one that holds there.
- **Entries stay authored in `table.rs`**, with `schema: cmdr_agent_tools::schemas::<tool>()`.
- **The `ask:` plan stays app-side** (`ask_plans::plan_path_write`): it calls the crate's `intent(host, params)` and
  wraps the `WriteIntent` in `AskFacts::PathWrite`. The gate's two reads compare intents, so a change between them
  refuses `changedWhileAsking`.
- **Why this shape**: the crate can't name `ToolCtx`, `ToolError`, `AskFacts`, or `Caller` (it doesn't depend on the
  app), so a core-only binary supplies its own `Host` and table. Moving the table is #1997's job.

### 4. The place and address shape

- **Input**: the location contract, unchanged. One place is `path` + optional `volumeId`. Several sources are
  `paths: string[]` + optional `volumeId` (one volume for all). A destination is `destination` + optional
  `destinationVolumeId`.
- **Output**: `location` (`{ volumeId, path }`), app paths only.
- **Misses**: the resolver's `Ok` miss shape, plus `side: source | destination` on a write.
- **Per kind** (scheme roots are whatever `list_volumes` reports as `root`):
  - **Local disks**: plain app paths; trash where `has_trash()`.
  - **Network mounts, direct SMB, SFTP, WebDAV, S3, MTP, ADB**: no trash, so `trash_items` refuses `noTrashHere` before
    start, ❌ never a delete. A saved volume that isn't connected is `volumeNotConnected`, pointing at `connect_volume`.
  - **Archives**: as a source, a copy is an extract (rollbackable like a copy). As a destination, or a rename or trash
    inside one, it's a zip edit: not rollbackable, known up front from routing.
- **One source volume per call**: two volumes refuse `sourcesSpanVolumes`, naming the groups. One operation is one
  journal entry and one rollback.

### 5. The job model

Built on the engine's own ids and the existing ring, with no second registry:

- **An id at once**: a long write answers `{ operationId, state, sources, reversibility }` as soon as the engine accepts
  it; an instant write answers its outcome inline with its id.
- **`dryRun: true`** on every write answers the intent alone (placed sources, top-level clashes, `reversibility`)
  without starting, so an agent learns up front what a call will do. Once grants exist, those are the facts `admit` is
  handed; only `admit` says whether a call runs or queues, ❌ never a handler. A dry run's ask plan answers `NoAsk`, and
  it starts nothing: no operation, no journal row, no queue entry, no change on disk.
- **`operation_status`** (new, M2): per id, `state` (`queued`, `running`, `paused`, `settled`, `unknown`), progress with
  spoken twins, `outcome` once settled (counts, the skip list with reasons from M8a, anything stopped before an
  irreversible act from M10a), `rollbackable` with its reason, `startedBy`. `waitSeconds` (0–55) returns on settle or on
  timeout (`waited: "timedOut"`, an answer), through `SettledOps`, ❌ never a poll loop.
- **Pause, resume, cancel**: `queue`, moved (M0). **List**: `operations_list` / `operations_get`, moved (M2).
- **Rollback**: one tool (M10b).
- **Whose operations**: `operation_status` and `operations_get` show every op's paths, the person's too. That's today's
  rule (an outside client already reads names). Once grants exist, #1994 filters these reads by `startedBy` or by the
  grant's places, or they leak names outside the grant.

### 6. Result coverage

- **A start** says what it took: `sources: { total, accepted, refused: [{ path, reason }] }`, typed reasons.
- **A settled write**: done, skipped (each with a typed reason: `conflict` naming the destination's kind and size,
  `protected`, `locked`; paths capped with a count past the cap), failed, stopped, and `rollbackable` with its token.
- **Reads** keep their contracts. `folder_sizes` follows `list_dir`'s.
- **Lists** go through `fit_to_result_budget`.

### 7. Conflict policy (decided, David 2026-12-19: decision 2)

- **`onConflict: "skip" | "keepBoth"`**, default `skip`; `keepBoth` is the engine's `Rename`. ❌ No Overwrite family
  (the journal marks it `Overwrote`), ❌ never `Stop`.
- **Folder meets folder on a move**: skipped as a clash, through the engine's skip-folder mode (M10a), instead of
  today's silent merge, which voids rollback (`DirectoryMerge`).
- **Locked sources** refuse up front with their paths (an op never asks); **sources gone** continue without and report;
  **space shortfall** is `Refuse`.

### 8. Access classes under today's rule

Until grants ([#1994](https://github.com/getcmdr/cmdr/issues/1994)):

- **`Read`**: `list_dir`, `search`, `folder_sizes`, `operation_status`, `operations_list`, `operations_get`.
- **`ReadContents`**: `about_item`. **`AppState`**: `queue`.
- **`LightWrite`**: `create_folder`, `create_file`, `tag_items` (the `mkdir` / `mkfile` / `tag` precedent).
- **`Sensitive`**, with `plan_path_write`: `copy_items`, `move_items`, `extract_archive`, `trash_items`, `rename_items`,
  `compress_items`, and the rollback tool. Direct mode (E2E, dev) runs them with nobody asked.
- Every new tool is `Load::Deferred`.

### 9. Tool names (decided, David 2026-12-19: decision 4)

`copy_items`, `move_items`, `extract_archive`, `trash_items`, `rename_items`, `compress_items`, `create_folder`,
`create_file`, `tag_items`, `folder_sizes`, `operation_status`. Distinct from the pane tools (`copy` opens a dialog).
Moved tools keep their names. #1995 generates `cmdr <verb>` from these.

## Rollbackability (question 4, settled by the note)

- **Known before start**, from kind, policy, top-level collision shape, and volume capabilities: one engine call,
  `plan_reversibility(kind, sources, destination, policy) -> FullyRollbackable | Not(reason) | Unknown(why)` in
  `cmdr-operations` (M8a), over routing, the conflict pre-flight (`conflict_preflight.rs`, budgeted, top-level),
  `has_trash()`, and the compress exists probe. ❌ Not `RollbackSupport` (cancel only) nor `GroupIntent::reversibility`
  (misses merges and conflicts). The intent, the ask facts, `dryRun`, and the start all carry its verdict.
- **Per tool**: copy and extract rollbackable unless into an archive; a same-volume move unless a top-level folder
  collides (M10a removes that by skipping it); a cross-FS local move unless a KeepBoth clash would land beside the
  existing name (a Skip's staged rows are taken back); a cross-volume move like a copy; trash where `has_trash()`;
  rename when not forced; compress when the archive is new; create and tag always.
- **"Rollbackable" is eligibility, not full restoration**: undo skips drifted items and can end `partially_rolled_back`.
  Results say "nothing it did is beyond undo", ❌ never "undo restores everything".
- **Halfway** (a race-born merge or cross-FS clash, Linux's unreported trash location): **stop before the act, keep
  what's done, report the rest.** An op whose preflight said `FullyRollbackable` runs with `requires_rollbackable`; each
  `note_not_rollbackable` site becomes a check BEFORE the irreversible act that skips the item, or stops the op where it
  can't skip cleanly. What ran stays journaled and rollbackable; the outcome lists what stopped. An op a person agreed
  to with `Not(reason)` showing runs without the flag. Queueing the remainder on the proposal spine is #1994's. A
  journal write failure is known only at finalize: the outcome flags it (`JournalIncomplete`), and #1994 decides the
  grant consequence.
- **Linux trash can't stop before the act**: the XDG trash reports where an item landed only after it's trashed. So on
  Linux `plan_reversibility` answers `Unknown(trashLocationUnreported)` for a trash, never `FullyRollbackable`, and the
  ask shows it; it runs only where a person agreed or in direct mode.
- **Engine bug found by the note**: a forced rename over an existing file journals `rollbackable`, filed as
  [#2100](https://github.com/getcmdr/cmdr/issues/2100). This family never forces.

## Milestones

Waves run in order; milestones in a wave run in parallel, one agent and one worktree each. The lead lands parallel
branches one at a time, each rebased on the last.

- **Wave 0**: M0.
- **Wave 1** (after M0): M1 ∥ M2 ∥ M3a ∥ M8a (M8a is engine-only).
- **Wave 2** (after M1; M3b also after M3a; M7 also after M2 and M8a): M3b ∥ M4 ∥ M6 ∥ M7. M4 needs M3a's `DiskAccess`.
- **Wave 3**: M5 (after M3b) ∥ M8b1 (after M7 and M8a).
- **Wave 4** (after M8b1): M8b2 ∥ M10a (M10a is engine-only).
- **Wave 5** (after M8b2 and M10a): M8c ∥ M9a ∥ M9b. `move_items` and `compress_items` never ship without the halfway
  rule: a race-born folder (a move) or a race-born archive (a compress: `ArchiveOverwrite` / `ZipEditUnsupported`) would
  flip a `FullyRollbackable` verdict silently.
- **Wave 6**: M10b, then M11.

**Hotspot files** (append-only; on a rebase conflict keep both sides and regenerate): `tools/table.rs`,
`tools/agent_path.rs` (`fields`), `tools/tests/tool_registry_tests/mod.rs` and `access.rs`,
`tools/tests/fixtures/tools_list_snapshot.json` (`UPDATE_SNAPSHOT=1`, then read the diff),
`apps/desktop/src/lib/ask-cmdr/ask-cmdr-tool-label-keys.ts`, `apps/desktop/src/lib/intl/messages/en/askCmdr.json`,
`crates/cmdr-operations/src/types.rs` (M8a and M10a), the crate's module lines (`src/lib.rs`, `src/read/mod.rs`,
`src/schemas/mod.rs` for M3b, M4, M5, M6, M7; `src/write/mod.rs` for M7, M8b1, M8b2, M8c, M9a, M9b), and the seam lines
in § 2 ("Adding a seam"): every milestone that adds a seam appends exactly one field, one builder method, one `mod`
line, and one `build_host` call, each at the end of its block. M1 adds `volume_facts`; M2 `log_reads`, `settled_ops`;
M3a `disk_access`; M3b `index_reads`, `live_listing`, `space`; M4 `live_search`; M6 `about`; M7 `tags`; M8b1
`content_gate`.

### M0: the crate, the host, and the first moved tool

- **Scope**:
  - The crate per `docs/guides/adding-a-crate.md`: steps 1–4, 6, and 8. Step 5 (browser demo) doesn't apply: `cmdr-demo`
    doesn't link it. Step 7 (fuzz lockfile) doesn't apply: no fuzz target reaches it (it sits above every engine).
    Re-check both if that changes. Step 3's `surfaceGuardedCrates` entry: `HandleType: ""` (`Host` is a plain struct,
    not a handle with methods), ceilings measured by the check at the end of M0 and set to exactly that, with no
    headroom (the house rule; numbers can't precede the code), rationale in the crate's `DETAILS.md`.
  - `src/host/`: `Host` and `HostBuilder` with the fields in § 2 (engine, runtime, result budget); the M0 types in § 3.
  - Shared helpers that two parallel Wave-2 milestones both need, moved once and re-exported where the app uses them:
    `fit_to_result_budget` / `FittedItems` (the app's becomes a wrapper over `MAX_TOOL_RESULT_TOKENS`); `is_false`,
    `is_zero`, `holds_escape`, `shown*`; `string_list_param` (queue uses it); `status_token`, `format_number`; and
    `format_local_date` / `format_local_datetime` into `cmdr-search` beside `LocalDays`, taking the zone as a value (M3
    and M4 both format dates), the system-zone impl staying in `search/zone.rs`. ❌ Not into `cmdr-fs`: `zone.rs`
    imports `cmdr-search`, which depends on `cmdr-fs`. Everything else moves with its first user (`app_text` with M3).
  - `tools/hosted/` with `run`, `build_host`, the `ToolCtx` → `CallCtx` and `ToolFailure` → `ToolError` maps; the
    managed `OnceLock<Arc<Host>>` in setup and in the `mock_app` builder.
  - The `host_params` macro arm. Move `queue` and `queue_move_locked` into `src/jobs/queue.rs`.
- **Files**: new crate (`Cargo.toml`, `clippy.toml`, `src/lib.rs`, `src/host/mod.rs`, `src/ctx.rs`, `src/budget.rs`,
  `src/shown.rs`, `src/jobs/queue.rs`, `CLAUDE.md`, `DETAILS.md`); root `Cargo.toml`;
  `scripts/check/checks/index-crate-isolation.go`, `-ceilings.go`; `apps/desktop/src-tauri/Cargo.toml`;
  `tools/registry.rs`; `tools/table.rs` (two `run:` lines); `tools/hosted/mod.rs` (new); `tools/actions/queue.rs`
  (moved), `tools/actions/mod.rs`, `tools/read/mod.rs`, `tools/params.rs`, `search/zone.rs`,
  `tools/resources/indexing.rs`; `crates/cmdr-search/`; the app setup and the `mock_app` builder; docs (`AGENTS.md`,
  `docs/architecture.md`, `tools/CLAUDE.md`, `tools/DETAILS.md` § "Decision: a module, not a crate" and the run shapes).
- **Intentions**: prove the whole path on a pinned tool. Keep M0 small enough to land in a day; later milestones bring
  their own seams.
- **Landmines**: `queue`'s message texts must not move a byte. `queue.rs`'s tests that use `operations_host::app_engine`
  (the `QueuedOperationFixture` cells) stay in the app as integration tests through `execute_tool`; the pure cells move.
  `module-cycles` and `tools-module-boundary` aren't all in `--fast`: run both.
- **Test plan**: first commit: golden results for `queue`'s actions (pause, resume, cancel, the two answers, unknown
  ids, the engine not installed) through `execute_tool` on `mock_app`. Then: those goldens unchanged after the move;
  crate cells over a `Host` built on `cmdr_operations::testing`; fixture byte-identical; `index-crate-isolation`,
  `module-cycles`, `tools-module-boundary`, `workspace-member-coverage`.
- **DONE**: `queue` runs from the crate in the dev app (pause and resume a real copy over MCP), goldens green, docs name
  the crate and the run shape.

### M1: the place vocabulary and resolver move into the crate

- **Scope**: move into `src/place/`: `Location`, `LocationInput`, `VolumeFact`, `VolumeFacts`, `IndexSources`,
  `RootSources`, `volume_root`, `ResolvedLocation`, `LocationMiss`, `NearbyVolume`, `resolve`, `nearby`, `miss.rs`, the
  pure parts of `same_share.rs`, `share_identity.rs`, `VolumeKind`, `connection_state_token`. `ShareIdentity` takes a
  value built by `facts.rs`: the GUID's canonical text, whether the server minted it, its `GuidProof` (a small enum
  moved with it), and the already-folded account. `crate::location` keeps `facts.rs`, `last_roots.rs`, `store_path.rs`,
  and re-exports the rest. Answer the `VolumeFacts` seam from `facts.rs`.
- **Files**: `location/*`, `tools/resources/volumes.rs` (re-export), crate `src/place/`, `tools/hosted/` (the seam
  answer), `tools/DETAILS.md` § The location contract (paths).
- **Landmines**: tests that build facts through app types stay in the app as integration tests: `resolve_tests.rs` uses
  `facts::RootHistory`, and `same_share_tests.rs`'s cells over `identity_of`, `KnownNetworkShare`, `LiveShare`, and
  `ServerGuid` stay; pure cells move with no assertion changed. `transcript_179_tests.rs` stays untouched and green. A
  Samba `NameDerived` GUID still never groups.
- **Test plan**: moved cells and the app-side cells green, unchanged; fixture unchanged.
- **DONE**: outside `location/`, `tools/resources/volumes.rs`, `tools/hosted/`, and docs, no app file changed, and the
  resolver compiles with no app dependency.

### M2: the job reads

- **Scope**: move `operations_list` / `operations_get` into `src/jobs/log.rs` over `OperationLogReads`. Add
  `operation_status` (§ 5). Answer `SettledOps`: the ring's outcome, plus a subscription fed where the ring is fed and
  where an op parks.
- **Files**: `tools/actions/operation_log.rs` (slimmed to `operations_rollback` until M10b), crate `src/jobs/`,
  `tools/hosted/`, `ui_state/terminal_ops.rs`, `operations_host/terminal_effects.rs` (settle),
  `operations_host/sinks.rs` (the park hook: a conflict, sources gone, or Locked items reaching the sink), hotspots.
- **Landmines**: an id off the ring and not journaled is `unknown`, ❌ never "still running". A wait ends on
  `CallCtx.cancel`. `rollbackable` is `pending` until the op settles.
- **Test plan**: first commit: goldens for `operations_list` / `operations_get` (filters, paging, a missing DB). Then
  `operation_status` cells for each state and outcome, a wait that times out, settles, and is cancelled; a test that
  fails if the handler polls (a subscription that never fires plus a counter on status reads).
- **DONE**: in the dev app, `operation_status` with `waitSeconds` follows a window-started copy and returns on settle.

### M3a: the listing's prerequisites (Wave 1)

- **Scope**: move `app_text::{parse, of_native}` into `cmdr-fs` beside `app_path`, re-exported for the app's 134 other
  uses (confirm the `cmdr-fs` wasm build). Add the `DiskAccess` seam (§ 2, "Adding a seam") and its app answer over
  `fda_gate`, which both M3b and M4 read.
- **Files**: `apps/desktop/src-tauri/src/app_text.rs` (re-export), `crates/cmdr-fs/`, crate `src/host/disk_access.rs`
  plus its seam lines, `tools/hosted/disk_access.rs`.
- **Test plan**: `app_text_test.rs` green unchanged (moved or kept as an app cell); a `DiskAccess` cell per answer
  (pending, granted, refused); the `cmdr-fs` wasm build.
- **DONE**: no behavior change; both pieces ready for Wave 2.

### M3b: `list_dir` moves

- **Scope**: move `tools/read/listing.rs` and `tools/read/listing/` into `src/read/listing/` over `IndexReads`,
  `LiveListing`, `Space` (each added per § 2) and M3a's `DiskAccess`. Switch `tauri::async_runtime::spawn` /
  `spawn_blocking` to the `Host`'s `cmdr_fs::rt::Runtime` (the app's shared runtime: an abandoned read must still finish
  after the turn's runtime ends).
- **Files**: those app files, crate `src/read/listing/`, the three seam files and their append-only lines,
  `tools/hosted/{index_reads,live_listing,space}.rs`, `table.rs` (one `run:`), `tools/DETAILS.md`.
- **Landmines**: the disk-access check runs BEFORE `lstat` touches a place, ❌ never `canonicalize` first. The
  one-read-per-volume slot and the abandon-at-deadline behavior must survive the runtime switch: re-pin them.
  `sizeIsUpdating` reads walked ground from the same instant as the rest of `VolumeView`. Live tests that need
  `volume_host::host` or `test_support` (`live_shape_tests.rs`) stay in the app as integration tests.
- **Test plan**: first commit: goldens for the index, live, archive, offline, and each miss shape. Then goldens
  unchanged; the deadline and single-flight tests re-pinned on the host's runtime; `transcript_179_tests.rs` green.
- **DONE**: `list_dir` runs from the crate on a local disk, an archive, and a connected share in the dev app.
- **Built (2026-12-19)**: typed (`ListDir`, request `ListDirRequest`, its own refusal `offsetPastLiveCap`), with the
  corrections the code asked for. The plan's three seams (`IndexReads`, `LiveListing`, `Space`) gained two host values:
  the calendar (`HostBuilder::days`, a `LocalDays`; dates in rows and `asOf` read on the user's days) and the panes'
  name order (`HostBuilder::name_order`, the engine's `NameOrder`; #2107). `Host::disk_access()` now returns the `Arc`,
  since a spawned read keeps it. `shape` can't see the host's calendar, so the budget cut and the spoken dates happen in
  `run`, in the pure builders the cells pin (invariant 5, loosely held). The index and offline tiers have no golden
  through the dispatch (they need a running or a saved index); `transcript_179_tests.rs` pins them over the app's real
  index. Named wire changes: the bad-param refusals (`invalidParams`; `limit` and `offset` that aren't whole numbers
  refuse where they were ignored), `offsetPastLiveCap`, `minimum: 0` in the schema, and name order (#2107).

### M4: `search` moves

- **Scope**: move `execute_search` and `tools/actions/search/` (placement, result) into `src/read/search/` over
  `LiveSearch` and `DiskAccess`. Move `LiveAnswer` and `AnswerEnding` into `cmdr-search`. `ai_search` stays in the app
  (it calls the model) and calls the crate's search runner for its run and shaping.
- **Files**: `tools/actions/search.rs` (slimmed to `ai_search`), `tools/actions/search/`, crate `src/read/search/`,
  `search/live/collect.rs`, `crates/cmdr-search/`, `tools/hosted/`, `table.rs`.
- **Landmines**: `matchCount` isn't a `total`; no `offset`; one drive per call. `ai_search` and `open_search_dialog`
  keep their `agent_path::fields` entries.
- **Test plan**: first commit: goldens (indexed, unindexed, a spanning scope, each coverage flag). Then unchanged.
- **Built** (2026-12-19, on the typed core): `search` is a typed `Tool` in `src/read/search.rs` over a `LiveSearch` seam
  (the run, the host's calendar, its home folder), with `placement` and `result` moved beside it. `ai_search` stays in
  the app and reaches the run and the shaping through `run_search` / `shape_ai_search` / `row_limit` / `wait_budget`.
  `LiveAnswer` and `AnswerEnding` live in `cmdr-search`; the `AGENT_WAIT_*` budgets are the tool's own. Goldens landed
  first (`tools/tests/search_golden_tests.rs`); two named wire commits changed text: the refusal commit (`badSize`,
  `badDate`, `scopeSpansVolumes`, `queryRefused` tokens; a run that can't spawn is internal, -32603) and the move (a bad
  `patternType`, `type`, or `sortBy`, or a wrong-typed param, is `invalidParams`, where the hand parser defaulted or
  refused in its own words; `limit` and `maxWaitSeconds` gain `minimum: 0` in the schema).
- **DONE**: `search` and `ai_search` answer as before in the dev app.

### M5: `folder_sizes` (new)

- **Scope**: `paths` (1–200) + optional `volumeId`; per row `location`, `kind`, and size with `list_dir`'s `SizeClaim`
  and coverage. Files from the index row, else one bounded stat.
- **Files**: crate `src/read/sizes.rs`, `src/schemas/`, hotspots.
- **Landmines**: ❌ no live recursive walk; unknown is absent, never `0 B`; a symlinked folder earns no total.
- **Test plan**: cells per coverage case and qualifier; the budget cut.
- **DONE**: honest sizes for indexed folders, files, and an unindexed share in the dev app.

- **Built (2026-12-19, on the typed core)**: `folder_sizes` is a typed `Tool` (`src/read/sizes.rs`, request
  `FolderSizesRequest`, no refusal of its own). The code corrected the plan in these ways:
  - **A new index read.** "Files from the index row" had no read behind it: `list_children` answers only a LISTED
    folder, and `dir_stats` is folders only. `IndexReads` gained `entry(volume, path)` over a new `Index::entry`
    (`HandleMethods` 42 → 43; the ceiling raise needs David's OK and is argued in the index handle audit).
  - **The stat is a shared piece, not a file of its own**: `read/listing/stat.rs` (one bounded pass per volume over the
    `list_dir` gate, with a new `gate_entry` that never follows the entry's own last link), because the
    one-read-per-volume slot and the gate live there. The plan's `src/schemas/` file is the crate's one `schemas.rs` fn.
  - **A link earns no size of any kind** (the plan said "no total"): the index's own size for a link is the link's,
    which isn't what anyone asks, so both kinds answer `sizeUnknown: link`.
  - **Unknown is a typed reason** (`notIndexed`, `noTotal`, `link`, `noSizeRecorded`), and the answer counts rows with
    no size (`unknown`) beside the rows with one (`sized`); `combined` sums what's shown and wears `≥` over unknowns.
  - The table entry is `SubjectSpec::None` (a rail line with no subject) with a param-less label, and `Load::Deferred`.
  - Public surface: the schema fn and the handler fn (`SubsystemItems` 46 → 48).

### M6: `about_item` moves

- **Scope**: move `tools/read/about.rs` into `src/read/about.rs` over `About` (returning
  `cmdr_about::model::ModelCard`); `how_cmdr_knows` moves with it; the background rule reads `CallCtx.started`.
- **Files**: `tools/read/about.rs`, crate `src/read/about.rs`, `tools/hosted/`, `table.rs`.
- **Test plan**: first commit: goldens (a local file, a protected path, a background turn on a share). Then unchanged,
  plus `tools/tests/about_item_tests.rs` green.
- **DONE**: `about_item` runs from the crate.

### M7: instant writes and the write plumbing

- **Scope**: `src/write/`: parsing sources and destination, placing both ends (live volume required),
  `sourcesSpanVolumes`, `WriteIntent` (kind, sources, destination, policy, reversibility, expected sources), `dryRun`,
  the start and outcome shapes. Answer the `Tags` seam over `crates/cmdr-file-tools/src/tags_io.rs` and
  `tags_journal.rs`. Tools: `create_folder` (`parent` + `name`), `create_file`, `tag_items` (`needs: Needs::ColorTags`).
- **Files**: crate `src/write/`, `src/schemas/`, `tools/hosted/` (the `Tags` answer), hotspots, `agent_path_tests.rs`
  (`PATH_SHAPED` gains `destination`).
- **Landmines**: `destination` isn't in `PATH_SHAPED` today, so a missing `fields` entry would pass silently. A create's
  `parent` is `Use::WriteTarget`; sources are `Use::WriteSource`. `reversibility` comes from M8a's `plan_reversibility`
  for these kinds too, ❌ never a crate-side table (invariant 9).
- **Test plan**: intent cells (each miss, each side, spanning volumes); create over a temp dir and an `InMemoryVolume`;
  a create onto a taken name refuses `AlreadyExists`, typed; tag over a fake `Tags`; journal rows credit `agent` /
  `aiClient`; a `dryRun` starts nothing (no op, no journal row, no change on disk).
- **DONE**: an outside client creates and tags by path in the dev app, and `operations_list` credits `aiClient`.

**Built (2026-12-19), and where the code corrected the plan**: `create_folder`, `create_file`, and `tag_items` run from
`src/write/`, typed, with the `Tags` seam answered in `tools/hosted/tags/` (macOS only, behind a platform seam).

- `WriteIntent` is filled with the engine's own `PlannedWrite`, `Reversibility`, and `ConflictResolution` (a create or a
  tag carries `Skip`), so no crate table exists. A transfer's expected sources join it with the transfer tools.
- Path fields come from the request types (`path_fields.rs`), as the typed-core plan's § 5 says; `PATH_SHAPED` gained
  `destination`, which `propose_suggestions`' place object needed listing for.
- A dry run of a create can't vouch for a name (the volume checks it at write time): it says `nameChecked: false`.
- A create into a zip is the engine's archive edit: the answer is `started` with that operation's id, told from an
  instant create by the plan's verdict.
- The pane `mkdir` / `mkfile` keep their hand name checks (§ the tools' `DETAILS.md` says why). M8b1 wires
  `ContentGate`'s `write_target` into the creates; M7 alone gates them no further than the engine's own refusals.

### M8a: the engine answers at start (engine-only)

- **Scope** (the note's "skip and report needs from the engine", items 3–5, plus the leave-out hook):
  - **Answers at start**: a start config that never parks on a person: `Skip` or `Rename` only (❌ `Stop` refused
    typed), Locked sources refused up front with their paths, sources gone continue without, space shortfall `Refuse`.
  - **A per-item skip list with a reason**: skipped paths inside folders (capped, count past the cap), with a typed
    `Conflict` reason naming the destination's kind and size, carried on the settled outcome.
  - **`plan_reversibility`** (§ Rollbackability).
  - **The leave-out hook** beside `os_junk_files`: a host-supplied check, per folder and per landed file, whose hits are
    left out and counted with reason `protected` (decided, David 2026-12-19: decision 1). It runs in the transfer walk
    AND in fresh compression's plan walk (`archive_edit/fresh_plan.rs`), or `compress_items ~` makes an archive holding
    `.ssh` that the gate can't see inside.
  - **Declare `requires_rollbackable`** on the start config, with no effect yet (M10a gives it one), so M8b1 compiles.
- **Files**: `crates/cmdr-operations/` (`src/types.rs`, `src/conflict*.rs`, `src/conflict_preflight.rs`,
  `src/locked_sources.rs`, `src/queued_sources.rs`, `src/free_space.rs`, the per-source outcome path,
  `src/archive_edit/fresh_plan.rs`, a new `src/reversibility.rs`, their docs).
- **Landmines**: answer in the config, ❌ never from inside a sink callback (re-entry). The leave-out check is ❌ never
  per chunk. A symlink copies as a link: don't follow it to judge it. The pre-flight is top-level only by design: the
  verdict for a cross-FS move is "any top-level collision ⇒ `Not`".
- **Test plan**: TDD each answer (no question event reaches a recording sink); skip lists with reasons on copy and move;
  `plan_reversibility` cells per kind and volume pair from the note's table (Linux trash `Unknown`; create and tag
  always `FullyRollbackable`, since M7 reads them from here); leave-out cells in a copy and in a fresh compress.
- **DONE**: engine tests green; the person's window behavior unchanged when no answers are passed.

### M8b1: transfer safety and the ask

- **Scope**: answer `ContentGate` (all four checks, § 2; the leave-out check feeds M8a's hook); the destination's
  `place_identity` in the intent, rechecked at the second read and at start; `AskFacts::PathWrite` carrying the
  `WriteIntent`, its tool-ask copy, `ask_plans::plan_path_write`; `CallCtx.agreed` filled from it; `ExpectedSources`
  built from the agreed intent; `requires_rollbackable` set when the verdict was `FullyRollbackable` (the flag's effect
  lands in M10a). No user-visible tool: proven through a test-only write tool registered in a `cfg(test)` table cell (or
  the crate's start path called directly), so nothing half-built reaches `tools/list`.
- **Files**: crate `src/write/{transfer,gate}.rs`, `src/host/content_gate.rs` plus its seam lines, `tools/sensitive.rs`
  (the write entry points), `tools/ask.rs`, `tools/ask_plans.rs`, `tools/hosted/content_gate.rs`,
  `apps/desktop/src/lib/tool-ask/`.
- **Landmines**: the start must use `agreed`, never re-run `intent`, when a person was asked; direct mode has no
  `agreed` and runs from the intent.
- **Test plan**: gate cells (a source under `.ssh`, a folder holding `.ssh`, a `.env` inside, a symlink to `.ssh`, a
  destination under `~/.ssh` or Cmdr's data dir); the ask reads twice and refuses `changedWhileAsking`; a source changed
  after the yes is refused at admission; a destination swapped for a symlink between the two reads refuses, and so does
  one swapped between the yes and the start.
- **DONE**: the layer is green under its tests, and the tool-ask copy is approved by the lead.

**Built (2026-12-19), and where the code corrected the plan**: the layer is `src/write/{transfer,gate}.rs`, the app's
answers are `tools/hosted/content_gate.rs` and `ask_plans::path_write_plan`, and no tool sits on it
(`tools/path_write_tests.rs` drives the pieces a table entry would).

- `ContentGate` has six questions (`holds_under` and `lands_in` joined in review), and `place_identity` takes app text
  and answers a `PlaceIdentity` (`Disk { real, node }` or `Named`), not an `&AppPath` with a device and inode: the node
  is `cmdr_fs`'s `FileId`, which already holds both. `sits_in` and `lands_in` are the engine's protected-entries hook,
  installed through `leave_out_hook`; `operations_host::install` takes it as a parameter, because the module can't
  import the tools that answer it without closing a cycle.
- `write_source` follows links AND judges the item's own name, where the path door leaves a source's last name alone: a
  link into `.ssh` is a way to it. It never answers `autostart`: taking an entry out of such a place disables it.
- **Every top-level name a write would land is gated, not only the destination folder** (a folder named `LaunchAgents`
  copied into `~/Library` lands in an autostart place), and a rename's new path is `gate::check_new_path` for M9b.
  Deeper landings are the engine's, per entry (review round (3) below).
- **The gate runs again at the start**, for every source and landing, beside the destination's identity: a folder on a
  source's path may have become a link while the question was up (a cell pins it).
- `WriteIntent` carries `expected_sources` as well as `destination_identity`, so a source touched during the ask refuses
  `changedWhileAsking` at the second read, and one touched after the yes is left out at admission (skip reason drift).
- `agreed` rides `AskFacts::PathWrite.intent` (`#[serde(skip)]`, `#[specta(skip)]`), so the dialog never sees
  fingerprints. The table's `ask:` fn doesn't receive the tool's name, so there's no single `plan_path_write`: each tool
  adds a one-line wrapper over `path_write_plan(host, kind, params)`.
- Refusals: a source is `protected` (`side`, `path`, `kind`) or `sourceUnchecked`; a destination is `writeProtected` or
  `writeTargetUnchecked`, the creates' tokens. `destinationChanged`, `sourceUnavailable`, `sourcesSpanVolumes`, and
  `engineRefused` complete the family. A source that can't be read refuses instead of dropping out.
- **Review rounds (David's calls, 2026-12-19 and 2026-12-20), for an AGENT's transfer only** (a person's is unchanged,
  pinned by the `a_persons_*` cells): (1) **Nothing protected leaves its place silently.** A copy, and a move that
  copies (across volumes or filesystems), leave protected entries at the source, counted `protected`. A move that
  RENAMES (one filesystem, one volume) can't leave a child behind, so the engine walks the tree after admission and
  refuses (`HoldsProtected` where an entry sits, `LandsProtected` where it would land) before anything moves
  (`cmdr-operations/src/carried_protected.rs`); the plan runs the same walk (`Operations::protected_a_move_carries`),
  collecting every hit, so the question names them and direct mode refuses `needsPerson`. A source above an anchored
  rule (`Library/Containers`) is a caution too (`holds_under`). Anything holding Cmdr's REAL data dir refuses
  `holdsCmdrData` outright; a folder that only looks like its parent (a Unity `Library`) doesn't. (2) **No link inside a
  tree is dereferenced, on any backend**: the volume merge walk decides per entry from the entry's own type (a link it
  can't land as a link stays at the source, counted `link`), where listings hide links (Samba) each entry's stat names
  it first (one that won't answer stays out as a maybe-link), and the native engines treat a link as a leaf and refuse a
  drive that holds none typed. Accepted limits, in `docs/threat-model.md` § "8. Cloud AI providers and prompt
  injection": Samba before 4.23 (its stat follows the link too) and a SELECTED remote link (judged by name, materialized
  like a person's). (3) **Every entry is judged at its landing path** (`ProtectedEntries::lands_in`, the write-target
  rules by name, with each kind of ground), wherever it lands: `kit/systemd` into `~/.config` never lands
  `user/*.service` unasked, even where `~/.config/systemd` didn't exist. Only a repository's hooks are exempt in a
  folder the operation made (`Grounds::repo_hooks`): a repo copied or moved to a fresh place keeps its own hooks, while
  `app` merging into `~/code` never lands `app/.git/hooks` unasked. Accepted: every agent rename of a repo asks (its
  `.git/config` is a credentials rule), and an agent's copy of a repo lands without `config`. (4) **A yes covers exactly
  what the question showed** (`StartAnswers::agreed`, an `AgreedGround`): each place a caution named with its kinds, and
  each entry the walk found. The engine checks every protected landing and carry against it, entry by entry; one outside
  it is left out (a copy) or refuses (a rename), as if nobody agreed. Cmdr's own data is never covered: a yes to
  `Library` into `~` lands the launch agent it named and nothing in Cmdr's data dir. A caution carries every kind of
  ground there (`.git` is code that runs AND a token in `config`), and the question says each, code first. (5) The
  TOCTOU leftovers (the milliseconds before the engine opens the destination, the local copy opening by path, a server's
  `Named` identity) and the fold's limits (NTFS 8.3 short names) are lines in the threat model. (6) The question lists
  the first three items with their folders and the count of the rest, cautioned items first, each caution naming its
  item and, where the walk found them, the first entry inside and how many more; says folders merge for a copy and for
  an agent's move between two volumes that aren't both local disks, and that a taken folder stays where it is for every
  other agent move (`WriteIntent::folders_merge`, `Operations::move_merges_folders`); shows where the destination really
  is; asks about a landing only where a source folder meets an existing folder that would merge; and, with a caution
  showing, says undo can't take back what a synced or shared folder sent (or code that ran). The first Tab lands on
  Decline on every desktop for a dialog an agent started (`trapFocus`'s `entersInDomOrder`); a person's own dialogs keep
  the reading order; the buttons look as David approved. (7) **Known strictness**: an agent's move skips a folder
  meeting a folder (M10a), but the rename walk judges that folder's entries at their landing first, so it can refuse a
  move whose merging folder would have been skipped. Accepted for now (David's call, 2026-12-20).
- The start covers copy and move; trash, compress, and rename starts are M9's, over the gate fns built here.

### M8b2: `copy_items`

- **Scope**: the tool `copy_items` over M8b1's layer.
- **Files**: crate `src/write/copy.rs`, `src/schemas/`, hotspots.
- **Test plan**: copy local→local and local→`InMemoryVolume` with both policies, journal rows, reversibility. A `dryRun`
  starts nothing (no op, no journal row, no queue entry, folder unchanged). Cancel mid-copy keeps what's written and
  journals it (`docs/testing.md` § the write-side rule: cancel and a conflict policy).
- **DONE**: with a window open and nothing selected, an outside client copies by path across two volume kinds after a
  tool-ask yes (none in direct mode), and `operation_status` follows it to the end.

**Built (2026-12-20), and where the code corrected the plan**: `copy_items` is `src/write/copy.rs`, a typed `Tool` whose
request, answer, and refusal are the transfer layer's (`TransferRequest`, `TransferAnswer`, `TransferRefusal`), so it
adds no check of its own and every copy goes through M8b1's gate and scoped yes.

- The table entry is `Access::Sensitive` with `ask: plan_copy_items`, so a person confirms first (an outside client off
  direct mode, and an agent turn), and direct mode asks nobody and refuses what needs a yes (`needsPerson`). No new
  refusal token: the layer's were registered in M8b1. The rail reuses no pane label (`askCmdr.tool.copy.*` says "Opening
  the copy dialog"); `askCmdr.tool.copyItems.*` is new, English only.
- `dryRun` joined `TransferRequest` (so `move_items` has it too). It answers a fresh plan and starts nothing; its `ask:`
  returns `NoAsk`, since nothing runs. The gate refuses first, so a dry run never says "fine" for a refused copy.
- **Review round (2026-12-20)**: `CallCtx::agreed` became `consent` (`Agreed`, `NobodyToAsk`, `NotAsked`), so a call
  whose ask plan saw a miss can't start unasked once the volume connects; `operation_status` answers `outcome.leftOut`
  (the engine's skip list, with typed reasons); `dryRun` names each item's result (`lands`, `skippedTaken`,
  `landsBesideTaken`); the rail's `done` label is neutral ("Handled a copy request"). DONE ran in the dev app (an
  ordinary copy, a copy with a protected entry left out, and a copy behind a person's yes; `operation_status` after
  each), on the boot disk only: the second volume kind is covered by cells (`InMemoryVolume`), not the app.
- Cancel mid-copy keeps what landed and journals it in the engine (`journal_capture_volume_tests`), which `copy_items`
  calls unchanged; no tool-level cell repeats it.

### M8c: `extract_archive`

- **Scope**: `path` (an archive or a folder inside one) + `destination`: a copy of its entries over M8b2's layer.
- **Files**: crate `src/write/extract.rs`, hotspots.
- **Landmines**: an encrypted entry has no password path: refuse typed. Extract is a copy in the journal, so
  rollbackable on a copy's terms.
- **Test plan**: zip and 7z, a nested folder, an encrypted entry, rollback; a member named with `../` and a symlink
  member, end to end through the tool, land nowhere outside the destination (`cmdr-archive` cleans them; this pins it);
  cancel mid-extract.
- **DONE**: extract by path in the dev app.

**Built (2026-12-20), and where the code corrected the plan**: `extract_archive` is `src/write/extract.rs`, a typed
`Tool` that lists the archive's top-level entries and runs them as a copy over M8b1's layer, so it adds no gate of its
own.

- **Path-addressed on the archive, not a source list**: `path` is the archive or a folder inside one; the tool names its
  top-level entries as the copy's sources (up to 1,000, past `copy_items`' 200: a flat photo zip holds hundreds). The
  layer's `plan` / `start` gained `plan_up_to` / `start_up_to` under `Terms` (source cap, byte budget, per-entry
  landings); `plan`, `start`, and every other caller are unchanged. The refusal is `ExtractRefusal` (its own tokens, or
  the layer's untagged), so M9's tokens never meet it. No new host seam: `cmdr-archive` is a direct dependency.
- **Encrypted**: refused BEFORE the start by walking the subtree's index (a header-encrypted 7z fails to open and
  refuses the same way). Without it the engine would park a password prompt for a person.
- **Hostile names** (cells in the crate with `FsGate`, and in the app with the real rules and routing): the reader drops
  `../` and over-deep members, so they are never sources (counted as `archiveEntriesRejected`, never named); an absolute
  name lands inside the destination. A top-level `.ssh` (any case) refuses `protected`, a top-level `LaunchAgents`
  refuses `writeProtected`; deeper ones are left out and listed in `leftOut`. A nested link stays in the archive (the
  engine), a top-level one too (`archiveLinksLeftOut`).
- **Review round (2026-12-20)**: the gate runs on the archive path and the destination BEFORE the archive is opened (no
  answer leaks what's in an archive in protected ground); the byte cap is also a running total on the streams
  (`StartAnswers::byte_budget`, enforced in `source_reads.rs` and `sequential_extract.rs`), so a bare `.gz` bomb stops
  at the cap and lands nothing (cell with a real 8 MiB-inflating gzip, and its control); a merge asks about the named
  entries (`Terms::landings` -> `intent.carried`; the engine's coverage is by path prefix, so a listed folder covers
  what is under it); the dry run is fitted to the budget.
- **Limits are mine, for David to set**: 1,000 top-level entries, 200,000 entries in all, 100 GiB (`Limits`).
- **Undo of an extract**: found broken live (`operations_rollback` skipped every item): the journal's `original_stays`
  read the original through the plain volume, which can't stat inside an archive. Fixed at the root: it reads through
  `VolumeLookup::serving` (the route's volume); a cell rolls back an agent's and a person's extract through the real
  planner. Cancel mid-extract rides the engine's copy cells (no deterministic tool-level cell).
- The tool-ask dialog reads as a copy with the archive as each item's folder; new rail labels
  `askCmdr.tool.extractArchive.*` (English only).
- **Zip-bomb check (2026-12-20)**: a ratio, nested-archive, or overlap shape refuses `looksLikeBomb` before anything
  starts; `force: true` skips it and the limits, never the free-space stop. Signs and numbers:
  `crates/cmdr-agent-tools/DETAILS.md` § `extract_archive`.

### M9a: `move_items` and `trash_items`

- **Scope**: both over M8b1's layer. Trash refuses `noTrashHere` where `has_trash()` is false, before start.
- **Files**: crate `src/write/{move_items,trash}.rs`, hotspots.
- **Landmines**: a trash or move source goes through `gate::check_leaving_sources` (❌ never `check_sources` alone):
  `write_source` plus the ground under it, so Cmdr's own data (the journal) can't be trashed or moved by an agent, which
  would destroy rollback history, and an ancestor of a profile is a caution. A trash is a source leaving its place
  whole, like a rename: it walks with `Operations::protected_a_move_carries`'s rule or asks.
- **Test plan**: same-volume, cross-FS, cross-volume moves with each policy; trash on local, refusal on a remote fake;
  rollback of each; `ContentGate` refuses moving or trashing `~/.aws` and Cmdr's data dir; cancel mid-move; a cross-FS
  move failing partway keeps its source; a race-born folder stops before the merge (M10a's rule, end to end).
- **DONE**: move and trash by path in the dev app, rolled back from the window.

**Built (2026-12-20), and where the code corrected the plan**: `move_items` is `src/write/move_items.rs`, the same thin
typed `Tool` as `copy_items` over `TransferKind::Move` (the layer already held the move's gate, its scoped yes, the
folder skip, and the rename walk from M8b1 and M10a); `trash_items` is `src/write/trash.rs`.

- **Trash has no destination, so it has its own request and plan** (`TrashRequest`, `trash::plan`, the ask's
  `plan_trash`), reusing the layer's steps (`place_source_groups`, `intent_to_run`, `held_to_the_yes`, `answers_for`,
  `fingerprint`) and `TransferRefusal`, which gained `noTrashHere` (registered in `refusal_tokens.rs`). A trash's
  sources go through `check_leaving_sources`; the engine's own verdict says where there is no Trash (`NoTrashHere`), and
  a routed or unresolved source (an archive) refuses the same, in the plan, so the ask and `dryRun` refuse it too.
- **Correction: the engine had no trash walk.** The plan said a trash "walks with `protected_a_move_carries`'s rule or
  asks", but only a rename walked, and a trash took `.env` and `.ssh` under a folder along silently. Now
  `local_trash_start` walks every folder source after admission and refuses `HoldsProtected` on an entry the person's
  yes didn't cover, before `trashItemAtURL` runs (an agent's trash only: a person's never walks), and
  `protected_a_move_carries` takes an optional destination, none meaning a trash (a fold, to keep the `Operations`
  surface at its ceiling). A trash lands nowhere a rule names, so no landing is asked about.
- **Correction: `StartAnswers` reaches a trash** through `WriteOperationConfig::answers` (it was always a field):
  `requires_rollbackable` for a macOS trash, `agreed` for the walk. The start passes them as it does for a copy.
- **Not in the tool cells**: a cross-filesystem move (a scratch folder is one filesystem; `move_agent_tests.rs` pins a
  Skip keeping the source and a clash born after the check, end to end through the engine) and a cancel mid-move
  (`journal_capture_volume_tests`). Real-trash cells are macOS only and hold a `TrashCleanup`.
- Review-worthy: `noTrashHere` also answers an archive source, since an agent's trash never becomes a zip edit. A place
  the engine can't resolve is `sourceUnchecked` (retry), never `noTrashHere`. The plan's walk is cancellable and its
  cautions match sources on the typed spelling (M9a review). The surface ceiling grew by five items (two schema fns, two
  handlers, `plan_trash`).

### M9b: `rename_items` and `compress_items`

- **Scope**: `rename_items`: `renames: [{ path, newName }]` (1–10,000, one parent volume), one row through
  `rename_managed_as`, several through `start_renames`, ❌ never `force`. `compress_items`: `paths`, `destination`,
  optional `format`; an existing archive refuses `destinationExists` (the note couldn't confirm what `Skip` does there).
- **Files**: crate `src/write/{rename,compress}.rs`, hotspots, `agent_path::fields` (`/renames/*/path`).
- **Landmines**: every rename source passes `gate::check_leaving_sources` (`write_source` plus the ground under it) AND
  its new path passes `write_target` (renaming `~/.aws` to `~/aws` would put credentials where `inspect_file` reads
  them). Every compress source passes `write_source`, and each entry passes M8a's leave-out hook (judged where it sits),
  so an archive never re-labels protected contents.
- **Test plan**: single and batch rename, a swap, a taken name refused; `.aws` renamed out and a file renamed into
  `.ssh` both refused; compress to zip and 7z; compressing a folder holding `.ssh` and `.env` yields an archive without
  them, counted; cancel mid-compress; rollback of each.
- **DONE**: both work by path in the dev app.

**Built (2026-12-20), and where the code corrected the plan**: `rename_items` and `compress_items` are
`src/write/{rename,compress}.rs`, typed `Sensitive` tools sharing the transfer layer's gate, refusal enum, and (new)
`start_from.rs` consent rules, which `copy_items`' start now calls too. DONE ran in the dev app (direct mode, a scratch
folder): a rename, a rename into a `.ssh` name and into a `LaunchAgents` place (both `writeProtected`), a compress of a
folder holding `.env` and `.ssh` (the zip holds neither; `operation_status` `leftOut` lists both as `protected`).
`operations_rollback` opens the person's dialog (M10b's), so rollback is proven by engine-level cells.

- **Rename names are the agent's, so they're judged as such**: `validate_plain_leaf` plus no `\` and no byte-escape code
  point (`nameNotPlain`), BEFORE the gate sees `folder/newName`. The new name is gated before "is it taken" is answered,
  so a refusal never leaks what sits in a protected place. Chains, swaps, and case-only renames work; two rows onto one
  name, or a name something holds, refuse `alreadyExists`.
- **A folder rename asks about the ground above its new name** (the review's must-fix): the engine's carried-entries
  walk fits a move into a folder, not a new name in the same one, so `gated` runs `cautions_under` on each folder's
  landing (`fsh` to `fish` plants `conf.d` into an anchored autostart rule). A `LandsInProtected` caution: a scoped yes,
  or `needsPerson` in direct mode.
- **`compress_items` `destination` is the archive's own path** (`.zip` or `.7z`; `format` adds the ending to a bare
  name, a disagreeing one is `invalidParams`), gated and held at the identity of its longest existing part. It can't sit
  inside a source. An existing archive refuses `destinationExists` at plan and start (replacing one ends undo; the
  engine overwrites by design for a person's dialog). The engine's compress binds no sources, so the start re-reads them
  (`sourceChanged`).
- **Nothing irreversible runs unasked** (`start_from.rs`, `notUndoable`), beyond the plan's text: strict for a rename
  and a compress, and for a copy or move only a verdict the engine knows is `Not(..)` (an unreachable check doesn't
  refuse a direct-mode copy).
- **The leave-out judges the physical spelling too** (the review's must-fix, shared by copy, move, and compress):
  `sensitive::sits_in` / `lands_in` also judge each entry on where its folder really is, so a link above an anchored
  rule hides nothing.
- **Corrections**: `WriteIntent::new_names` (a rename's names ride the intent so the question shows them),
  `PathWriteItem::new_name`, six new refusal variants on the shared `TransferRefusal`, and the test rig's journal is
  `TestOperationLog::opened` (undo needs a writer). Not done: a cancel-mid-compress cell asserting more than "whole or
  absent" (the engine's cells cover cancel); a 10,000-row rename runs three gate calls per row at plan time (not
  measured).

### M10a: the halfway behavior and the move fixes (engine-only)

- **Scope** (the note's items 1–2 and its halfway rule):
  - **A Skip that doesn't void a cross-FS move**: the op-log writer message that retracts a staged row (the "Known
    limit" in `crates/cmdr-operation-log/DETAILS.md` § "A staged write records where the file will LIVE"), used by phase
    3's Skip.
  - **A skip-folder-collision move mode**: a top-level folder meeting a same-named folder is skipped and reported, set
    by the agent path, ❌ never a person's default.
  - **`requires_rollbackable`**: each `note_not_rollbackable` site checks BEFORE the act; with the flag, skip the item,
    else stop the op there; the outcome lists what stopped.
- **Files**: `crates/cmdr-operations/` (`transfer/move_op/same_fs.rs`, `cross_fs.rs`, `transfer/volume/move_same.rs`,
  `transfer/staged_write_landing.rs` (`Overwrote`), `archive_edit/remote.rs` (`ZipEditUnsupported`), `journal.rs`
  (`TrashLocationUnknown`), `src/types.rs`, `state.rs`), `crates/cmdr-operation-log/` (`writer.rs`, `capture.rs`), their
  docs. Every `note_not_rollbackable` call site gets the before-the-act check, or invariant 9 can't hold. Linux trash
  never runs with the flag: its preflight is `Unknown` (§ Rollbackability), so `journal.rs`'s site only needs to stay
  honest.
- **Landmines**: a person's move keeps merging as today. A retraction must move the tree summary in its rows' own
  transaction (op-log must-knows).
- **Test plan**: a race-born folder (created after the pre-flight) stops before the merge; a cross-FS Skip stays
  rollbackable; without the flag, behavior is today's. The retraction gets a fault seed in the `write_sequences` fuzz
  target (`docs/testing.md`, "an ordering of write operations nobody wrote"): a fault between the staged row and its
  retraction leaves a journal that never claims rollbackable wrongly.
- **DONE**: engine tests green; `plan_reversibility` stops answering `Not` for those collision shapes.

**Built (2026-12-19), and where the code corrected the plan** (engine only; no tool or app file touched):

- **Folder skip** is the explicit `StartAnswers::skips_folder_merges` bit (default true in `skipping_clashes()`), and
  `ReversibilityQuery::skips_folder_merges` carries it into the verdict; M8b1's literals spread
  `..StartAnswers::skipping_clashes()`. It lives where each engine used to merge: `same_fs.rs`, `volume/move_same.rs`
  (the transfer closure, so a folder born after the resolver's look skips too), and `cross_fs.rs`' phase 3. The skip
  list names the source with a `conflict` / `folder` cause. The per-leaf cross-volume move still merges its folders'
  files: that is a copy's rows, rollbackable, and the plan's file list never touched it.
- **Retraction** is `OpJournal::retract_sources` (writer message `RetractSources`, journal buffer sweep, rows plus
  issued counts plus tree summary in one transaction; a retracted DIR row marks the summary unbuilt instead, since a
  delta can't unset a folder's `self_seq`). It's keyed by source (the item and everything under it), not by a row id,
  because the journal assigns `seq`. Its API stays inside the op-log's public-item ceiling.
- **`requires_rollbackable`** acts at: phase 3 of a staged move (a Skip retracts and stays rollbackable; any other clash
  is skipped instead of renamed aside or overwritten), `staged_write_landing::land` (a swap refuses), and
  `archive_edit/remote.rs` (refuses before the pull). Left alone on purpose: `journal.rs`' `TrashLocationUnknown`
  (Linux, known only after the act; the preflight answers `Unknown`) and `rename.rs`' forced rename (an instant op with
  no answers; the tools never force; #2100). Without the flag a staged Skip still voids, as today: the retraction is the
  flag's, not every answered op's. A person's Skip is unchanged.
- **Correction, staged journal**: `cross_fs.rs` journaled created-folder rows through `remap` for every staged folder,
  skipped ones included, naming the stranger's folder; it now journals `landed_at`'s, which drops them.
- **`plan_reversibility`**: Skip or KeepBoth reads as an agent's move, so a same-volume or same-filesystem folder
  collision is `FullyRollbackable`; a staged move is `FullyRollbackable` under Skip for any collision and
  `StagedConflictResolved` under KeepBoth (the kept name lands beside the existing one, which phase 2's rows don't
  follow); Stop and the Overwrite family keep `DirectoryMerge` and `Overwrote`.
- **Fuzz**: the `write_sequences` volume-engine harness can't reach the local staged move or a same-volume folder clash
  (each name is drawn once per tree), so the retraction's faults are plain cells
  (`transfer/move_op/move_agent_tests.rs`: an unconfirmed or zero-row retraction, and phase 3 failing after one;
  `cmdr-operation-log/src/capture/retract_tests.rs`; a crash pin in `interrupted/tests.rs`). The step oracle can't check
  invariant 9 there either: agent programs run unjournaled, and a journal per program would change the calls the seeds
  pin. The target gained an agent bit (byte 5, bit 7) and two seeds that run answered moves under a fault; 45 s over the
  59 seeds found nothing.

### M10b: rollback

- **Scope**: one rollback tool (decision 3's spirit: one tool per question): `operations_rollback` moved into the crate
  and turned `Sensitive`, asking with `AskFacts::Rollback` (the op and the planner's counts), then `undo_operations`
  with the caller's initiator. The full rollback dialog stays the window's.
- **Files**: crate `src/jobs/rollback.rs`, `tools/actions/operation_log.rs` (removed), `tools/ask.rs`,
  `tools/ask_plans.rs`, `tools/tests/tool_registry_tests/access.rs` (moves from `EXPECTED_INITIATE_*` to
  `EXPECTED_SENSITIVE_*`, having read the handler), tool-ask copy, hotspots.
- **Landmines**: undo verifies each item and skips drift: report the tally, ❌ never "rolled back" for a partial. Double
  rollback is typed (`rolling_back`).
- **Test plan**: first commit: goldens for today's refusals (not rollbackable, unknown id). Then roll back each kind, a
  drifted item, a running op.
- **DONE**: an agent rolls back its own copy by id.

### M11: close-out

- **Scope**: the done-when as an E2E (`apps/desktop/test/e2e-playwright/CLAUDE.md` first): window open, nothing
  selected, copy, move, trash, rename, compress, and extract by path across a local disk and the Docker SMB fixture,
  watch a long transfer by id, cancel one mid-transfer, roll one back, in direct mode. Then the conformance review
  against the invariants and the docs audit (`docs/guides/multi-agent-refactors.md` § The loop, step 5). Tick #1213 and
  update its status.
- **DONE**: E2E green on Linux and macOS, nothing open, durable decisions in the crate's `DETAILS.md`.

## Invariants (the close-out review checks each)

1. No `tauri` in `crates/cmdr-agent-tools/`, held by `index-crate-isolation` (the crate can't name an app type at all,
   so `ToolCtx`, `ToolError`, `AskFacts`, and `Caller` stay out by construction).
2. Every path-addressed tool has one table entry and one `access`; no per-caller list.
3. No pane-driven tool changed; every moved tool's goldens match their pre-move commit.
4. Every write starts with the caller's initiator; a person-agreed write starts from `agreed`.
5. Every path field is in `agent_path::fields`; `PATH_SHAPED` knows every path-shaped name in use.
6. No write takes a protected source (credentials or Cmdr's data) or lands under one; a protected entry inside a copied
   or compressed folder is left out and counted; a destination is held to its physical identity from plan to start.
7. No agent-started op parks on a person; none takes an Overwrite policy, `Stop`, or `force`.
8. No permanent delete is reachable; trash refuses where `has_trash()` is false.
9. Every result's `reversibility` / `rollbackable` comes from `plan_reversibility` or the journal, ❌ never a guess; an
   op that ran with `requires_rollbackable` did nothing beyond undo.
10. Every list fits one result; no wrong zero; no queued op reported as done.
11. Waits subscribe; no handler polls.
12. One resolver, one formatter, one result fitter, one settled-ops ring, one tool per question.

## Decided by David

All four went as recommended (David, 2026-12-19).

1. **A protected entry inside a copied folder**: left out and counted (`protected` in the skip list), or the whole call
   refused. Pick: left out and counted. Changes M8a's hook and M8b1 if refused instead.
2. **Conflict policies for agents**: `skip` and `keepBoth` only, no overwrite until the engine sets an overwritten file
   aside for undo. Changes § 7 and M8a.
3. **Move the existing path reads into the crate** (`list_dir`, `search`, `about_item`, `operations_*`, `queue`) instead
   of second tools. Changes M0, M2, M3b, M4, M6.
4. **The tool names** in § 9. `cmdr <verb>` doesn't inherit them: its verbs are short
   (`docs/specs/cli-output-contract.md`, decided 2026-12-28). Cheap to change only before #1995 ships.
