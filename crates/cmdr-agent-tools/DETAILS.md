# cmdr-agent-tools: details

## Why a crate

Many of the app's tools act on a pane's selection and open a dialog for a person, which needs a window. With no window
there are no panes, so an agent couldn't copy a file from A to B at all. The path-addressed family takes explicit places
and answers typed results, and needs no pane, events, or `AppHandle`. A crate keeps that family Tauri-free, so the
core-only binary (#1997) can host the same handlers (`docs/specs/agent-access-plan.md` Decision 8). The pane-driven
handlers stay in the app's `tools/`: `crates/cmdr-tools/DETAILS.md` § The rule, "Decision: a module for pane-driven
handlers, a crate for path-addressed ones".

## Module map

- **host/**: `Host` (plain values as fields; one seam trait per file: `volume_facts.rs`, `disk_access.rs`,
  `log_reads.rs`, `settled_ops.rs`, `about.rs`, `live_search.rs`, `index_reads.rs`, `live_listing.rs`, `space.rs`,
  `tags.rs`, `content_gate.rs`) and `HostBuilder`.
- **place/**: `Location` (from `cmdr-fs`), the one pure resolver over `VolumeFacts`, the miss shape, and the same-share
  proof. The app re-exports it under `crate::location::*` and answers the `VolumeFacts` seam.
- **read/**: the path-addressed reads: `about_item`, `search`, `missed.rs` (when a fresh index can't vouch), `sizes.rs`
  (`folder_sizes`: many sizes, each with its coverage, no live walk), and `listing/` (`list_dir`: the index, one bounded
  live read, or an offline index, with honest coverage; `stat.rs`: the bounded stat both reuse).
- **write/**: the write tools (`create_*`, `tag`, and `copy`, `move`, `trash`, `rename`, `compress`, and
  `extract_archive`) and the transfer layer they run on (gate over every end, held destination). **path_fields.rs**:
  path fields off request types.
- **ctx.rs**: `CallCtx`, `WriteIntent`, `ToolFailure`, `ToolAnswer`. **jobs/**: operations by id (`queue`,
  `operations_list` / `operations_get`, `operations_rollback`, `operation_status`). **schemas.rs**: one fn per tool.
- **tool.rs** + **json.rs**: the typed unit (`Tool`, `WireRefusal`, `Failure`) and its one JSON adapter (decode, run,
  shape, failure mapping, the schema derive).
- **budget.rs**: the one size estimate and result fitter. **shown.rs**, **params.rs**, **index_status.rs**: shapers the
  app's tools share.
- Build history and per-tool decisions: `docs/specs/agent-access-tools-plan.md`.

## What it owns, and what it doesn't

- **Owns**: each path-addressed tool's handler and schema; the `Host` and the call types; the one result fitter and size
  estimate; the shapers more than one tool shares (`shown*`, `is_false` / `is_zero`, `string_list_param`, `status_token`
  / `freshness_token`); the place vocabulary and the pure resolver (`place/`). The plan adds the job shaping and
  `WriteIntent`'s fields.
- **Doesn't own**: the table entries, `admit`, the path door (`agent_path.rs`), the human gate, the sensitive rules, or
  any engine. The crate can't name `ToolCtx`, `ToolError`, `AskFacts`, or `Caller`, so those stay out by construction.

## The host

`Host` follows the write engine's `EngineHost` pattern: a value built by `HostBuilder`, plain values as fields, and only
what the app must answer as a trait (`Arc<dyn Seam>`, one per file under `src/host/`, each reporting facts).

- **The engine is a value**: `Option<Operations>`, `None` before the app installs one, where a job tool answers as an
  engine with nothing running. Tests build one with `cmdr_operations::testing::TestOperations`. An agent's operation
  reaches the window's queue through the engine's own sink factory, so there's no sink seam here.
- **The runtime**: `cmdr_fs::rt::Runtime`, the volume host's in the app.
- **The result budget**: `max_result_tokens`, the app's `MAX_TOOL_RESULT_TOKENS`.
- **`OperationLogReads`** (seam): a fresh read-only journal connection on demand, `Ok(None)` when no journal exists ("no
  history"). Blocking, so handlers call it on the runtime's blocking pool. The app answers it in
  `crates/cmdr-tools/src/hosted/log_reads.rs` (holding its `AppHandle` for the data folder); `operations_rollback`,
  still app-side, reads through the same function.
- **`SettledOps`** (seam): how a recently settled op ended (`SettledOp`: kind, `SettledEnding`, the terminal event's
  counts, the typed error), plus one `watch` signal that changes on every settle AND every park on a question. The app
  answers it from its terminal ring (`crates/cmdr-ui-state/src/terminal_ops.rs`, via
  `crates/cmdr-tools/src/hosted/settled_ops.rs`); the ring stores `SettledOp` itself, so there's one outcome type, not a
  mirror.

The seams, one trait per file under `src/host/`, each `Option<Arc<dyn …>>` on the `Host` (`None` when a host supplied
none, which the caller answers as "unavailable"):

- **`DiskAccess`** (`disk_access.rs`): the Full Disk Access facts a read asks of a native place, as a `DiskAccessFact`
  (`Open`, `Pending`, `Refused`). `before_touch` is asked BEFORE anything stats the place and does no I/O itself
  (`Pending` while the in-app question is on screen and a macOS privacy rule covers it); `after_denial` is asked after
  the OS refused it and may probe the privacy anchor (`Refused` when privacy shut it, `Open` when the folder's own
  permissions did); `holds_full_disk_access` is the quiet grant check, so advice to grant it is offered only when it'd
  help. The app answers it in `apps/desktop/src-tauri/src/host_wiring/tools/disk_access.rs` over `fda_gate`,
  `cmdr_fs::tcc_paths`, and `permissions::check_full_disk_access_quiet`, the sources `list_dir`'s live gate and search's
  refusal note read today. **Decision**: two moment-shaped questions, not one "fact for a place": the pre-touch answer
  must never stat, and the post-refusal one has to (an anchor that opens means the refusal wasn't privacy's), so one
  call couldn't be both prompt-free and right.

- **`LiveSearch`** (`live_search.rs`): the host's one live search. `run(query, on_index, budget)` is blocking (the tool
  calls it on the runtime's blocking pool) and answers a `cmdr_search::run::LiveAnswer` or a typed `LiveSearchError`
  (`ScopeSpansVolumes`, `CouldntStart`); `home_dir()` is what `~` in a scope means. Dates read the host's one calendar
  (`Host::days`, below), ❌ never a calendar of the seam's own. The app answers it in
  `apps/desktop/src-tauri/src/host_wiring/tools/live_search.rs` over `search::run_live_collected`, so an agent's search
  walks exactly like a person's. **Decision**: one seam holding the run AND the home folder, because both are the search
  host's facts. `run_within` is the run for a caller with a grant (§ Under a grant). The calendar is not among them:
  `search` and `list_dir` speak one clock, and a second one would let two tools render the same instant differently.

- **`IndexReads`** (`index_reads.rs`): the drive index by volume id: a folder's children, one entry's row by path, its
  recursive stats, a volume's status (`IndexVolumeFact`: enabled and freshness, and `coverage`, `list_dir`'s own block
  for a host tool that reads the index itself), the ground a walker holds, and whether the scanner skips a path. Plain
  blocking reads, each a fact the index holds. The app answers it over `index_host::index()`.
- **`LiveListing`** (`live_listing.rs`): the registered volume behind an id, and the pane's archive-aware resolve of a
  path (`ResolvedVolume`). The crate gates and bounds the read; the host owns the registry. The app answers it over
  `VolumeManager`.
- **`Space`** (`space.rs`): a volume's capacity and free space as last polled, none when nothing watches it. A listing
  names its volume with the numbers absent, never a zero.
- **The name order** is a value too: `HostBuilder::name_order` takes the write engine's `NameOrder` (the panes' collator
  for the language the person reads now; the app hands in its `AppNameOrder`), and `Host::name_collator()` answers it
  per call (English when a host supplies none). Asked once per call, never per name.
- **Folder placement** is a value: `HostBuilder::directory_sort_mode` takes a fn read per call (the app reads the
  person's `listing.directorySortMode` from the stored settings), so `sortBy: "name"` puts folders first unless they
  turned "folders first" off.
- **The calendar** is a value, not a seam: `HostBuilder::days` takes a `cmdr_search::translate::LocalDays`, and
  `Host::days()` speaks it (UTC when a host supplies none). Every date a tool speaks (`modifiedHuman`, `asOf`) is in the
  user's days; the app hands in `SystemZone`.

- **`Tags`** (`tags.rs`): a tag write over files on one volume (`TagChange`: action, colors, paths, initiator), answered
  as `TagsWritten` (files changed, files already as asked, skips with a typed reason, the journaled operation, and where
  a write stopped partway). The host owns the I/O and the journal, so the window's menu and an agent write tags through
  one path; a host with no Finder tags supplies no seam, and `tag` answers "unavailable". The app answers it in
  `apps/desktop/src-tauri/src/host_wiring/tools/tags/platform/macos.rs` over `macos_write.rs`, the write the pane
  `tag_in_pane` tool makes too. **Decision: the seam's `TagAction` / `TagColor` are plain facts, and the request has its
  own enums** (`crates/cmdr-agent-tools/src/write/tag.rs`), since a request's enums are the tool's own types.

- **`OperationCredit`** (`operation_credit.rs`): which outside agent started an operation, told to the host beside the
  start, for a call whose `CallCtx.agent` is set, and asked back with `agent_of` (§ "Whose operation it is"). Every
  start in the crate makes a `Credited`: before an engine call that takes the operation's id (a create, a one-call
  rename), right after one that answers it (everything else), and for a rollback from the undo's own start hook, so the
  reversal is credited while it waits. The engine never hears of an agent. **Decision: a guard, not a call after the
  start**, because a client that disconnects drops its call mid-await: the credit is there first, and the drop still
  tells the host the call is done starting. A host without the seam credits nothing, and the tools work the same. ⚠️ A
  write tool that starts something new owes a `Credited` and a line in `src/write/credit_tests.rs`. The app's half:
  `apps/desktop/src-tauri/src/grants/DETAILS.md` § "Which agent did it".

**In the app** (`crates/cmdr-tools/src/hosted/mod.rs`): `host(app)` manages a `HostSlot` on the app on first use (so a
test's bare `tauri::test::mock_app()` gets one the same way), builds it in `build_host`, and caches it only once the
write engine is installed. Freezing a host built before `install` would keep its "nothing running" answer forever; the
app can't reach that, since `setup()` installs the engine first. `call_ctx` maps `ToolCtx` onto `CallCtx` (`initiator`
from the caller, `started` from the turn's origin, an outside client counting as person-started), and `tool_result` /
`tool_error` map `ToolFailure` back onto `ToolError` field for field, as plain functions (a `From` would read as a reach
back into `tools`: `scripts/check/checks/DETAILS.md` § "The six traps").

**Decision: `WriteIntent` is a fact a host reads, never builds.** `CallCtx.consent` says where a call stands on a
person's yes (`Agreed(intent)`, `NobodyToAsk` for true direct mode only, `NotAsked` for a call whose ask plan found
nothing to ask about); the type is `#[non_exhaustive]`, so only the tools plan one, from a call's params
(`crates/cmdr-agent-tools/src/write/intent.rs`). Its verdict is the engine's `Reversibility`, its kind the engine's
`PlannedWrite`, its policy the engine's `ConflictResolution` (never `Stop`), so a rule the engine learns reaches every
write; a transfer's expected sources join it with the transfer tools.

## The place vocabulary

`place/` is where a tool's place lives: `Location`, `LocationInput`, the resolver (`resolve`, `volume_root`), the facts
it reads (`VolumeFact`, `VolumeFacts`, `IndexSources`, `RootSources`), the miss shape (`LocationMissResult`,
`MissToken`, `volume_not_connected`), the same-share proof (`ShareIdentity`, `ServerGuidFact`, `Via`, and the
`VolumeFacts` methods `same_share_as`, `readers`, `preferred_member`, `redirect_group_ids`, `connect_target`), and the
wire words (`VolumeKind`, `connection_state_token`). The rules: `crates/cmdr-tools/DETAILS.md` § The location contract.

- **The app keeps what reads its state**: `location/facts.rs` gathers the facts (`facts::now`, the registry, the saved
  stores, the index) and `last_roots.rs` stays; `resolve.rs`, `miss.rs`, and `share_identity.rs` there are re-export
  shims for the app's other callers, while `tools/` names this crate.
- **`store_path.rs`** rebases an app path into a volume's importance store and back, for the tools, the wake loop, and
  the visit recorder.
- **The `VolumeFacts` seam** (`src/host/volume_facts.rs`, `VolumeFactsSource`): `Host::volume_facts()` answers the
  host's snapshot, `None` when a host supplies none. The app answers it in
  `crates/cmdr-tools/src/hosted/volume_facts.rs` over `facts::now`.

## The one walk (`crates/cmdr-agent-tools/src/place/walk.rs`)

`physical_place` crosses a request's path to where it physically is: `request_steps` reads the text, then
`cmdr_fs::physical_walk` goes one name at a time. For each place, the caller's check comes first, then the host's
`DiskAccess::before_touch`, then the look. `list_dir`'s gate calls it with a check that lets everything by; the app's
path door calls it with an agent's scope as the check, so a name past the scope's edge is never touched
(`crates/cmdr-tools/DETAILS.md` § Scopes). ❌ Never a second walk over a request's path.

- **A stop carries where it stopped and the names left** (`PlaceStop`), so a caller can say what a place it never looked
  at would have been.
- **`CallCtx.walked` holds the places the door already walked.** `list_dir`'s gate skips its own walk for one of those,
  or for a place below one. The Full Disk Access question was asked on the way, and `after_denial` still answers a
  refusal.
- **With a scope, a link's row says only that it's a link** (`LinkRows`): the caller can put a link to anywhere in its
  own folder, so "a folder is behind it" would be an answer about a place outside.
- **`CallCtx.scope`** is what the caller was given (`GrantedGround`, `src/host/granted_ground.rs`), `None` for every
  caller without a grant. It answers by name and looks at nothing: whether a place is inside, whether a folder leads
  inside, and a volume's outermost folders inside. ❌ Never read `None` as "a grant of nothing": it's today's caller.

**Decision: a `ShareIdentity` is built from proven facts, ❌ not stored text.** The crate compares a `ServerGuidFact`
(the GUID's canonical text, whether the server minted it, whether a signed-in session recorded it) and an account the
host already folded. Parsing a stored GUID, telling a Samba (name-derived) one by its bytes, and the guest rule stay in
the app (`apps/desktop/src-tauri/src/location/share_identity.rs` `from_stored`, over `cmdr_network::server_guid`), so
the crate needn't own SMB's persisted `GuidProof` (a serde- and specta-exported store field) or a second GUID parser.
The cells that start from stored text (a GUID's spelling, the all-zero GUID, a Samba GUID, a guest sign-in,
`identity_of`) stay in `apps/desktop/src-tauri/src/location/same_share_tests.rs`; the rules over facts are tested here.

**Decision: `VolumeFacts::now` became `location::facts::now`.** An inherent method can't live in the app once the type
is the crate's, so the app's callers read `crate::location::facts::now()` until each tool moves onto
`Host::volume_facts()`.

## The job reads

- **`operations_list` / `operations_get`** moved in from the app unchanged (decision 3 of the plan): same params, same
  texts, same key order. Under the app's `preserve_order` serde_json, `Map::remove` swap-removes, so renaming `opId` to
  `operationId` puts `devSummary` first in a row; the app's goldens pin that byte order
  (`apps/desktop/src-tauri/src/tool_cells/tests/operation_log_golden_tests.rs`).
- **An `operations_list` row says what it worked on**: `from`, `to`, and up to three `names` (`newNames` when they
  changed) from its first items by `seq`, one paged `get_operation` per row. They're examples: `itemCount` says how many
  it did (`itemsSkipped` how many it left out, `null` where the journal doesn't know), and `operations_get` lists them
  all. An operation that journaled no items has none of the four. Its times and bytes are spoken beside the raw ones, on
  the host's calendar.
- **The journal's times are Unix SECONDS**: `startedAt` / `endedAt` in every job answer, and `since` / `until`, so a
  row's `startedAt` goes straight back in as a filter. The engine's live rows (`OperationRow.startedAt` over IPC) are
  milliseconds. ❌ Test these with a real date: `1_000` reads as 1970 either way.
- **`filesDone` is what an operation did, `filesSkipped` what it left out**, ❌ never one inside the other, from the
  settled record and the journal alike. A journal row that doesn't know what was skipped leaves `filesSkipped` out.
- **`operation_status`** reads three sources per call, in this order: the settled record (just finished), the engine's
  live snapshot (queued, running, paused, or a retained failure), the journal (finished long ago). An id in none, or
  journaled as still running with the engine holding nothing, is `unknown`, ❌ never "running".
  - **Decision: `rollbackState` comes from the journal only**, and reads `pending` until the journal holds the op's
    ending (the writer thread finalizes after the terminal event), `notJournaled` when the journal never recorded it.
    Why: invariant 9, a verdict from `plan_reversibility` or the journal, never a guess from the event. A
    `partiallyRolledBack` operation none of whose items came back also says `nothingRolledBack: true`, here and on the
    rows of `operations_list` and `operations_get` (which carry it always), and `operations_rollback`'s `dryRun` doesn't
    call the next try "the rest".
  - **The wait.** Subscribe first, read, then `select!` over the signal (bounded by the deadline) and the call's Stop;
    each wake re-reads once. It returns when the op settles, is unknown, is paused, or parks on a question
    (`pendingQuestion`: `conflict`, `sourcesGone`, `lockedSources`, `unopenableArchive`, the engine's armed slots; the
    last is only the person's to answer), with `waited` only when the deadline (`timedOut`) or the Stop (`cancelled`)
    ended it. A closed signal falls back to waiting out the deadline, ❌ never a spin. A pause and a queued operation
    taken out wake it too.
  - **`untilProgress`** also ends a wait once this operation got on (its state or its counts differ from the first
    read), with `waited: progress`. The caller asks again for the next step. It's held back until 200 ms after the wait
    began, the engine's own cadence, so a caller that asks at once can't spin. The signal is per operation
    (`subscribe(Some(id))`), so a busy neighbour's progress costs this wait no read. `cmdr <verb>` waits this way, and
    an MCP client with a progress token gets the same ticks as notifications
    (`apps/desktop/src-tauri/src/mcp/progress.rs`).
  - `waitSeconds` caps at 55, under an MCP client's usual minute.
  - **No wrong zero**: a total the scan hasn't counted is `null`, and a count the source doesn't keep (the journal has
    no skip count) is left out. Sizes carry `…Human` twins and progress a `spoken` line.

### Whose operation it is (`src/jobs/own.rs`)

A caller with a grant hears of the operations its own agent started and of no other. `own_operations` asks two places:
`OperationCredit::agent_of` for one that's live, the journal's agent table for the rest, both by the caller's
`AgentRef`.

- ❗ **Another agent's operation, a person's, and an id that never was answer byte for byte alike**: `unknown`,
  `unknownOperation`, or `queue`'s line for an id it doesn't hold. ❌ Never "not yours", which says it exists.
- **`operations_list` filters before it counts and pages**, so `total` is the caller's own.
- **`queue`'s sweeps** (`pause_all`, `resume_all`) go over the caller's own, one by one. `cancel` with several ids
  treats one that isn't the caller's as one nobody has: in `operationIds`, not in `changed`.
- **An operation nobody is credited with is nobody's**, so no grant shows it: older history, and the app's own work.

### What `queue` answers (`src/jobs/queue.rs`)

`{ action, operationIds, changed }`, so a script branches on fields and never on a sentence. `action` is spelled as the
request spells it. `operationIds` are the operations the call was about: the ids it named (each once), or the ones a
sweep found running (`pause_all`) or paused (`resume_all`). `changed` lists the ones among them this call changed.

- **An answer means the caller's intent holds.** `changed: []` for one id says it already was that way, so a repeated
  request isn't refused. An action that couldn't happen is a refusal: pausing a queued operation is the everyday case,
  and an agent told it paused would act on a queue that never stopped. An id the queue doesn't hold, a retained failure
  too (`is_controllable`), is refused as `notControllable`.
- **A sweep never says a bare "done".** Two empty lists mean it found nothing to act on. An id in `operationIds` alone
  ended, or was flipped by someone else, before its turn came.
- **`cancel` with several ids refuses none of them.** One that's over or that nobody has isn't in `changed`.
- **`changed` is a list, ❌ not a yes or no**: after a sweep or a cancel of several, a caller has to know which ones.
- `queue_move_locked` (`DevOnly`) still answers a sentence: no command line verb comes of it.

## The typed tool (`tool.rs`, `json.rs`)

A tool is one caller-facing verb over explicit places: a typed request, a typed answer, typed refusals, and a `run` over
the host's seams (`docs/specs/typed-core-plan.md` § 1). Only `shape` and the adapter know the wire.

- **A trait, not a macro**: `Tool`'s associated types give the adapter one generic `json::run::<T>` that reads every
  part typed, the signature stays visible to readers and codegraph, and a compile error points at the tool's own code.
  Static dispatch only (`async fn` in the impl, `+ Send` in the trait), so no `async_trait` and no `dyn`.
- **The request** derives only `Deserialize`, `JsonSchema`, and `Debug`, with `pub(crate)` fields, so a field `run`
  never reads is a compiler warning (a derived `Serialize` or `PartialEq` would read every field and silence it). A cell
  checks a request through its fields, ❌ never `==`. Its filter enums are the tool's own types, never an engine's, so a
  contract changes only on purpose; a cell pins each token to the engine enum's wire spelling. A doc comment on an enum
  becomes its field's description, so those use plain `//`.
- **Decoding** is the adapter's. A bad field is named from the deserializer's path (`serde_path_to_error`), the value it
  got from the params at that path, and what its schema takes, as `refusal: "invalidParams"` with `field`, `got` (absent
  when the field was), and `takes`. A failure at the root names the first required field the params lack, read off the
  schema and the params, ❌ never off serde's message. A clamp stays a clamp: `limit` decodes wide and clamps in `run`,
  where a narrow type would start refusing.
- **The schema is derived** (`json::schema_of`) from the request through `schemars`, then tidied to the keywords every
  provider takes (`type`, `properties`, `required`, `additionalProperties`, `items`, `enum`, `minimum`, `maximum`,
  `minItems`, `maxItems`, `description`): subschemas inlined, every object closed down to the leaves, an `Option` as its
  inner type (and not required), a documented enum's `oneOf` folded into one `enum` with the variants' docs moved into
  the field's description, `default`, `format`, `title`, and `$schema` dropped, and the keys put in the order a model
  reads them. Anything the pass doesn't know stays, so the allowed-keyword cell (`schemas/tests.rs`) fails loudly.
  **Fallback** if a future request can't derive cleanly: the hand `json!` schema stays and a cell pins it to the type
  (properties, types, enums, required).
- **`queue` stays one flat object** (an `action` enum with snake_case renames, and optional ids checked in `run`): a
  serde-tagged enum derives a top-level `oneOf`, which Anthropic refuses.
- **Failures map once**, in the adapter, onto `ToolFailure`: a tool's refusal (`WireRefusal`, internally tagged) puts
  its token in `data.refusal`, its fields beside it, and its sentence in `message`, as -32602; `Failure::InvalidParam`
  is `invalidParams`; `Failure::Unavailable(seam)` is -32603 with `refusal: "unavailable"` and `seam`;
  `Failure::Internal` keeps `data: null`.
- **One refusal key, `data.refusal`.** The token list is the app's `crates/cmdr-tools/src/refusal_tokens.rs`; the
  crate's `refusal_tokens()` is the typed tools' share of it, and the app's cell checks the two agree.
  `unknownOperation` means "no journal row with this id" (as rollback's does); `notControllable` is `queue`'s "not
  queued, running, or paused".
- **Key order**: under the app's `preserve_order`, a typed answer serializes in field order, so fields are declared in
  the goldens' order (`operations_list` rows lead with `devSummary`), and a refusal's tag comes first. The crate's own
  build has no `preserve_order`, so its cells compare values, ❌ never text.

## The write tools (`write/`)

`create_folder`, `create_file`, and `tag`: path-addressed writes with no pane and no dialog. Each plans a `WriteIntent`
first (`crates/cmdr-agent-tools/src/write/intent.rs`: kind, volume, placed sources, destination, policy, and the
engine's `plan_reversibility` verdict), so a `dryRun` answers the plan and the real call runs from the same one.

- **Placing** (`crates/cmdr-agent-tools/src/write/place.rs`): a path goes through `place::resolve` and must land on a
  LIVE volume; a miss is an `Ok` answer with `side: source | destination` beside the location contract's fields, and a
  saved volume that isn't connected is `volumeNotConnected`, ❌ never a try. `tag` takes one volume per call (one call
  is one operation and one undo): paths on two volumes refuse `sourcesSpanVolumes`, naming the groups.
- **The create is the engine's** (`create_directory_managed_as`, `create_file_managed_as`): the check, the write, the
  journal row, and the listing patch all happen there, credited to `CallCtx.initiator`. ❌ No name check here: the
  engine's typed `MutationError` maps onto `CreateRefusal` (`nameEmpty`, `nameNotAllowed` with the validation `reason`,
  `alreadyExists`, `parentNotFound`, `parentNotWritable`, `fileLocked`, `sipProtected`, `readOnly`, `storageFull`,
  `volumeUnreachable`), and what nothing above names (a timeout that may still have landed, a panicked task) is the
  host's `Internal`, with no token. **A dry run can't vouch for a name**: it doesn't touch the volume, so its answer
  says `nameChecked: false`.
- **A parent inside a zip is the engine's archive edit**, an operation of its own: the engine answers that operation's
  id where an instant create answers the new path. The tool tells them apart by the plan's verdict,
  `Not(ZipEditUnsupported)` read before anything starts, and answers `started` with `operationId` (follow it with
  `operation_status`) instead of `created`. Both predicates read the engine's own routing. A cell pins the verdict,
  another the `started` shape; the zip edit itself is pinned by the engine's cells.
- **`tag` never reports an `OK` on nothing done**: every file left alone (an unreadable or undecodable value, a volume
  that stores no tags) is the refusal `nothingTagged`; a partial write answers what changed, the skips (ten named, the
  rest counted), and `stoppedAt` with `notTagged` (that file and all after it) and `next`; files already as asked count
  as `alreadyAsAsked` and journal nothing. A first write the share left in the middle of answers `tagged: 0` with its
  `stoppedAt` and `operationId`, ❌ never "nothing changed": the file may hold the new tags. `clear` takes no colors,
  `set` and `toggle` need at least one.
- **Path fields come from the types** (`path_fields.rs`): `WriteTargetText` (a create's `parent`) and `WriteSourceText`
  (a tag's `paths`) are strings on the wire, marked in the derived schema with `x-cmdr-path`, which the tidy pass
  strips; `path_fields(tool)` walks the raw schema (arrays as `*`, options and branches included) and the app's path
  door answers its `fields(tool)` from it for these tools.

- **A create asks the host's write-target rules first** (`ContentGate::write_target`, the real place: the parent joined
  with the name, in a dry run too): credentials, browser and message stores, Cmdr's own data (a folder named `MEMORY.md`
  would jam the agent's memory), and the autostart places (launch agents and daemons, Login Items,
  `~/.config/autostart`, systemd user units, the shells' startup files, Startup folders, `.git/hooks`: an entry there
  runs later, as the person). Refusals `writeProtected` with `kind`, or `writeTargetUnchecked` when nothing proved where
  the place is; a host with no gate answers "unavailable". The app's rules: `crates/cmdr-tools/src/sensitive.rs`
  `write_target_gate` (`AUTOSTART` in `sensitive/rules.rs`), also asked by the pane `create_folder_in_pane` /
  `create_file_in_pane` with a name. `tag` needs no gate: it only writes tag attributes, and the path door keeps it on
  its volume. It has no rename: the pane `tag_in_pane` tool's `rename` is a managed operation in the app, and its
  `scope: spotlight` (every file on the disk) is the one tag call a person confirms (`crates/cmdr-tools/DETAILS.md` §
  Access classes, `ask_plans::plan_tag`).
- **The engine says which create it did**: `CreateOutcome::{Created(path), ArchiveEditStarted(operation id)}`, so the
  answer never guesses from a string or from the undo verdict (the verdict is still the dry run's `reversibility`).

## `extract_archive` (`crates/cmdr-agent-tools/src/write/extract.rs`)

An extract is a copy whose sources are an archive's top-level entries, so it runs over the transfer layer below and adds
no safety check of its own. `path` is an archive or a folder inside one; `destination`, `destinationVolumeId`,
`onConflict`, and `dryRun` are a copy's. The answer is a copy's with `started: "extract"` / `wouldExtract` (the engine
and the journal call it a copy, so undo and `operation_status` read it as one).

- **`list` builds the copy**: it places the archive and routes through a probe path one name below it (the archive's own
  path reads as a file to the engine's lexical gate), requires an archive route (`notAnArchive` otherwise: a folder
  named `x.zip` is one), opens the archive's index, and names each top-level entry as a source through
  `ArchiveVolume::top_level`, which the window's extract reads too (`crates/cmdr-operations/DETAILS.md` § "Extracting a
  whole archive"). `plan_extract` (the host's ask) and the tool's run share it, so the person's question shows the same
  entries the extract runs. A start after a yes runs the agreed intent, never a re-listing.
- **The gate runs first**: `write_source` on the archive's own path and `write_target` on the destination run BEFORE the
  archive is routed, opened, or listed, so no answer (`notAFolder`, `gone`, `encrypted`, a size) says anything about an
  archive in protected ground: every one is `protected` / `side: source`.
- **The byte budget counts the stream** (`StartAnswers::byte_budget`, enforced in `source_reads.rs` for the per-file
  pipe and in `sequential_extract.rs`): a source that declares no length (a bare `.gz`) is counted at 0 by the survey,
  so the 100 GiB cap is also a running total of bytes really read. A file that passes it fails `StorageFull` and lands
  nothing; later files fail the same way.
- **A top-level link member stays in the archive** (`archiveLinksLeftOut`): the engine's `link` leave-out is per child,
  so a top-level link would otherwise land as a plain file holding its target's text. The job hears the number
  (`Terms::archive_links_left_out`), so its outcome says it too, long after the start's answer.
- **A merge asks about named entries**: where a top-level folder meets an existing folder, `list` walks the archive's
  index and judges each entry at its landing (`ContentGate::lands_in`); the question and the yes carry exactly those
  paths (`Terms::landings` -> `WriteIntent::carried`), not the whole place. The engine's coverage is by path prefix, so
  a listed folder covers what is under it at the start; an archive swapped between the question and the start is the
  accepted local-attacker limit (the top-level fingerprints are the only hold).
- **The dry run is budgeted**: `wouldExtract` is fitted to the result budget (`wouldExtractTotal`,
  `wouldExtractTruncated`) and names are cut at 200 characters, since the archive picks both.
- **What an agent can't extract refuses typed, before anything starts**: an encrypted entry anywhere under the place or
  a header-encrypted archive (`encrypted`: no agent supplies a password, and an engine that met one would park a prompt
  for a person); a file inside an archive (`notAFolder`); a damaged or unreadable archive (`archiveUnreadable`); an
  archive with nothing to extract (`emptyArchive`); more than 1,000 top-level entries, 200,000 entries in all, or 100
  GiB declared (`tooManyEntries`, `tooLarge`; `Limits` in `extract.rs`, a person extracts past them in Cmdr). The byte
  cap is by what the archive declares: free space is the engine's refusal at the start.
- **Hostile names are the layer's and the reader's, in this order**: the reader's sanitizer drops a `..` member or an
  over-deep one from the tree, and a file whose place another entry has. The answer's `archiveEntriesRejected` counts
  those files (❌ not entries: a folder holds nothing to miss), off the same `ArchiveIndex::unlisted_files` the window's
  count is, never named, since a name is untrusted text. An archive holding nothing else refuses `emptyArchive` with the
  same count, ❌ never as an empty one. The reader reads an absolute name as relative, so it lands inside the
  destination. A top-level entry is gated as a source (`.ssh` refuses `protected`, wherever it sits and in whatever
  case) and as a landing (`LaunchAgents` refuses `writeProtected`); a deeper one is judged by the engine where it lands,
  left out and listed in `operation_status`'s `outcome.leftOut`. A link member stays in the archive. ❌ Nothing here
  classifies a name.
- **A bomb is judged from the directory before a byte lands** (`crates/cmdr-agent-tools/src/write/extract/shape.rs`,
  `looksLikeBomb`, with `sign` and the declared and packed sizes): `ratio` (the whole archive past 200 to 1),
  `entryRatio` (one entry past 500 to 1), `nestedArchive` (an entry named like an archive, 16 KiB or more, shrinking
  past 20 to 1: packed data doesn't pack, so that's repetition, the `42.zip` shape), and `overlap`
  (`ArchiveIndex::zip_entries_overlap`: entries sharing bytes, a zip quine's trick, at any ratio). The two ratios need
  64 MiB declared (a small file of zeros is harmless; the byte stop bounds it). Numbers (`zip -9`, 2026-12-20): source
  and docs 1.8–3.6 to 1, a 1.9 MB log 13 to 1, a lockfile 4 to 1, 100 MiB of zeros 1,027 to 1 (deflate's ceiling is
  about 1,032). It outranks the size limit in the walk, so a huge bomb says "unpacks to N from M". **`force: true`**
  skips this and the three limits (`Limits::forced`), nothing else: the gate, the scoped yes, protected ground, and the
  byte budget clamped to the destination's free space less the margin all still run (cells: the refusal, the forced
  extract on a 500 MiB and a 3 MiB fake destination, forced past tiny limits, forced into credentials still
  `writeProtected`).
- **The refusal type wraps the layer's** (`ExtractRefusal`: its own `ExtractOnly`, or a `TransferRefusal`, untagged), so
  the other transfer tools can add their tokens without touching this one and a token means one thing across tools.
- **Cancel is the engine's**, as for `copy`. **Undo reads an original inside an archive through its route**
  (`VolumeLookup::serving`, which the app answers with the volume manager's `resolve`), so rolling an extract back
  removes the landed copies for an agent and a person alike; an archive entry that lists no size (a bare `.gz`) counts
  as there only while the archive file is no newer than the copy, else undo keeps the copy. **The byte budget is also
  clamped to the destination's free space** less a 1 GiB margin (`Limits::margin`), read at the plan from
  `Volume::get_space_info_at`; a destination that reports no ceiling keeps the 100 GiB limit.

## `operations_rollback` (`crates/cmdr-agent-tools/src/jobs/rollback.rs`)

A rollback is a write, so it plans, asks, and runs like one, but over the journal and the engine's own undo instead of a
`WriteIntent`: `plan_rollback` (the host's ask) and the tool's run share `plan_for`, which refuses `stillRunning` for an
operation the engine holds (queued, running, paused) or the journal has no ending of yet (the app's own tag edits, which
the engine doesn't know), then runs `Operations::rollback_gate` (the gate a dispatch runs: `unknownOperation`,
`alreadyRollingBack`, `alreadyRolledBack`, `isARollback`, `notRollbackable` with its reason, `volumeUnavailable`), so a
refusal comes before anyone is asked. The answer is `undo_operations`' tally, credited to `CallCtx.initiator`; `dryRun`
answers what would come back and whether it needs a person's yes, and starts nothing.

An operation that just ended is still on the engine's list for a moment, after its end is journaled and announced, and
`operation_status` calls it settled from then on. A rollback asked for in that moment (the settled record or the journal
says it ended) waits up to a second for `Operations::operation_left_the_list`, then goes on, or answers `stillRunning`
if it's still there, or if the call was stopped meanwhile: nothing had started. ❌ Never roll back before it has left:
it may still hold its place in the queue. One that's really running, queued, or paused is refused at once.

- **Whose operation decides who may say yes.** A person's yes (`Consent::AgreedRollback`, which carries the operation id
  the question named, and the protected ground it named; a yes to another id is the host's break) covers any operation.
  With nobody to ask, a call runs only when NO agent is identified (`CallCtx.agent` is `None`: the debug door in a build
  that honors direct mode, the one source of `NobodyToAsk`) and the operation is its own `Initiator` kind's. Anything
  else, a person's operation, Ask Cmdr's, another kind's, or any identified (socket) agent's, refuses `needsPerson` with
  `startedBy`. Why: "own kind" for a socket agent would let one outside client undo another's unasked. The journal says
  which agent started an operation (`OperationRow.agent`), but recording it loosens nothing: an agent's undo of its own
  work with nobody asked takes a grant, inside its places (#1994 G10, `docs/specs/agent-grants-plan.md`). The question
  names who started the operation and how it ended (`AskFacts::Rollback`, worded from the journal's own one-line
  summary, so a copy cancelled at 2 of 3 reads "Copied 2 items, then canceled (3 planned)").
- **A restore is a write into a place.** A move, trash, or rename taken back puts an entry where it was, so the plan
  walks the journal's restore targets (each moved row's original place, minus places under another, up to 20,000 rows,
  else `restoreUnchecked`) through `ContentGate::write_target`: Cmdr's own data refuses `writeProtected` and an
  unprovable place `writeTargetUnchecked`, whoever agrees; credentials, private data, and places a program starts from
  (a launch agent moved aside to disable it) are `Caution::LandsInProtected`, named in the question. A yes covers
  exactly the cautions it named (`Consent::AgreedRollback::cautions`), a restore into other ground refuses
  `needsPerson`, and with nobody to ask any caution refuses `needsPerson`. A copy's or a create's rollback only removes,
  and a tag's only writes tags, so none checks a landing. The refusal is all-or-nothing, never a skip mid-way: nothing
  has moved when it comes.
- **The data safety is the engine's, reported per reason.** Every item is rechecked against what the operation left and
  skipped on drift, an occupied restore target, a non-empty folder, or a copy whose original is gone or changed (never
  delete the only copy). The answer says `rolledBack` only when the journal's final state is `rolledBack`; otherwise
  `partiallyRolledBack` (some came back) or `nothingRolledBack`, with `skips` (reason, count, the first item's name) and
  a note that nothing was overwritten and a second rollback retries the rest. One that ended before it got to every item
  says `stoppedEarly`, and its note blames no item. ❌ Never "rolled back" for a partial.
- **A running operation refuses.** `queue` cancel stops it and keeps what it wrote; it can be rolled back once it
  settles. The window's own rollback dialog (history, queue row, progress) stays the window's.
- **The wait is bounded** (50 s): the undo runs on the host's runtime as the managed operation it is, and the call
  answers `rollingBack` if it's still going or the call was stopped; `operation_status` (its `rollbackState`) says when
  it finishes. A reversal never outlives a client's call timeout, and a stopped call never stops the reversal.

## The transfer layer (`crates/cmdr-agent-tools/src/write/transfer.rs`, `gate.rs`)

What copy and move (and trash, compress, and rename after them) share. `copy`
(`crates/cmdr-agent-tools/src/write/copy.rs`) is a typed `Tool` over it: its request is `TransferRequest` (`paths`,
`volumeId`, `destination`, `destinationVolumeId`, `onConflict`, `dryRun`), its answer `TransferAnswer`, its refusal
`TransferRefusal`, and its `run` is `transfer::start`. `move` (`crates/cmdr-agent-tools/src/write/move_items.rs`) is the
same shape over `TransferKind::Move` (its `dryRun` answers `wouldMove`, and `started` says `move`). The host's ask calls
`plan_transfer`, and a handler `start_transfer`, over the same request. ❌ A tool adds no check of its own: whatever
keeps a copy or a move safe lives in the layer, so no tool can run around it.

- **`crates/cmdr-agent-tools/src/write/carried.rs`** turns the engine's walk of what a rename or a trash would take
  whole into the cautions the question names (one per source and side, the first entry found, how many more). It matches
  entries to sources on the TYPED spelling (the walk reports `x/p` for `x/./p`), ❌ never raw request text, or an entry
  no caution names would ride a person's yes. The plan's walk takes the call's cancel (`plan_transfer` and `plan_trash`
  take a token; a stopped walk fails closed).
- **`trash`** (`crates/cmdr-agent-tools/src/write/trash.rs`) has no destination, so it has its own small request
  (`TrashRequest`: `paths`, `volumeId`, `dryRun`) and plan (`trash::plan`, which the host's ask calls as `plan_trash`),
  over the layer's own steps: the same placing and one-volume grouping, the same intent, fingerprint, `answers_for`,
  `intent_to_run` (the consent switch), and `held_to_the_yes` (the start's check against what the question showed), and
  the same `TransferRefusal`. What it adds: (1) sources go through `gate::check_leaving_sources`, ❌ never
  `check_sources` alone, since a trash takes a source out of its place whole like a rename (Cmdr's own data refuses
  `holdsCmdrData`; a source above an anchored rule is a caution). (2) **A place with no Trash refuses `noTrashHere` in
  the plan**, before any walk and before anyone is asked, from the engine's own verdict (`plan_reversibility` for a
  trash: `NoTrashHere` where `Volume::has_trash()` is false, `ZipEditUnsupported` for an archive). A source the engine
  can't place at all (`PlacesUnresolved`) is `sourceUnchecked`, ❌ never `noTrashHere`: "retry" is true there, "delete
  it yourself" isn't. A dry run refuses the same. (3) **A folder carries what it holds**: the plan asks the engine for
  every protected entry under each folder source (`Operations::protected_a_move_carries` with no destination), so the
  question names them and the yes covers exactly them; the engine walks again after admission (`local_trash_start`) and
  refuses `HoldsProtected` on one the yes didn't cover, before `trashItemAtURL` runs. The start only re-runs the gate
  and holds the yes (`held_to_the_yes`), since a trash re-walk here would be a second copy of the engine's. (4) Undo's
  verdict is the engine's: `FullyRollbackable` where the platform reports where an item landed (macOS),
  `Unknown(trashLocationUnreported)` on Linux, which never runs under `requires_rollbackable`.

- **`dryRun`** answers a fresh plan (`wouldCopy`: each item's `path`, `name`, and `result`, which is `lands`,
  `skippedTaken`, or `landsBesideTaken`; plus `into`, `onConflict`, `foldersMerge`, the `cautions` a person would be
  asked about, and `reversibility`) and starts nothing: no operation, no journal row, no queue entry. The same gate
  refuses first, so a dry run never says "fine" for what the real call refuses. It asks nobody (the app's
  `plan_copy_items` returns `NoAsk`), and it ignores anything a person agreed to. It shows an agent the `cautions` only
  a person would otherwise see: they're rule-derived, and direct mode's `needsPerson` carries the same list.
- **What stayed behind reaches the agent**: a copy's engine leaves protected entries, links it can't land, and taken
  names out and records them on `write-settled`; the host attaches that skip list to the settled record, and
  `operation_status` answers it as `outcome.leftOut` (`total`, plus each item's `path` and typed `reason`, capped; a
  folder left out whole is one item with `filesInside`, `null` when nobody counted).
- **The journal keeps all of what a job left out** (`SettledOp::for_the_log`, `operations.left_out`): the list, the
  three facts below, the links and swaps the job was never given, and what the trash refused. The app writes it when the
  skip list arrives, so an answer after a restart is the one from before it, less `bytesDone`. ❗ A copy, move, trash,
  or archive edit with no record there, or one this version can't read, says `leftOut: null` (`SkipList::Forgotten`):
  nobody knows, ❌ never nothing. Its counts lack a pipe, what a move left behind, and what the trash refused, so they
  prove nothing. Every other kind counts all of it in `items_skipped`.
- **Originals a move left because their device gives no dates** are `outcome.originalsKept`, and `outcome.next` tells
  the agent that only the user decides about them (`SettledOp::originals_stay`). No tool can answer: the delete takes a
  person.
- **A copy or move that left behind what it couldn't bring over is `partlyDone`, ❌ never `completed`**
  (`crates/cmdr-operations/DETAILS.md` § "Carrying on past a file that fails"). `outcome.notTransferred`, and the same
  object in `operations_get`, has the count of files, the first items with why each stayed, and `notSure`, the ones
  nobody can tell about, which are never cut. It comes with a canceled or failed one too, and from the journal once the
  settled record forgot the operation. `jobs/not_transferred.rs` shapes it: names in fields of their own in their shown
  form, a reason as a kind (❌ never the engine's error, whose words a server or a file's name could have chosen), and
  `truncated` whenever `items` hasn't got them all. A rollback names the not-sure items too (`notSure`), since it leaves
  them alone. `operations_list` filters by `partlyDone`, and `operation_status` and `operations_get` say what it means.
- **What an ending says beside its counts**: `outcome.notConfirmed` (the drive never confirmed the last writes),
  `stayedInSource` (new in the old place since a move began, or maybe holding what its copy doesn't), and
  `archiveFilesLeftOut` (what the whole archive holds that nobody can take out, whatever was picked from it). Each has
  its sentence in `outcome.next`, since "completed" alone reads as "the originals can go". So have `archiveLinksLeftOut`
  and `swapsLeftOut`, which the tool left out before the job began.
- **An operation that did less than asked says how much and what to do** (`SettledOp::left_behind`, the one place that
  words it): `outcome.next`, with `outcome.filesNotDone` for a copy or move. ❗ A stopped move's `leftOut` can be empty
  with hundreds of files unmoved, so it's no answer alone (#2594). Counts and a next step, ❌ never a file's name.
  `await operation_complete` (`crates/cmdr-tools/src/actions/await_condition.rs`) ends with the same words, and waits
  for the skip list like `operation_status` does. Delete, trash, rename, tag, an archive edit, a sync, and an attributes
  change keep no list, so they say only how many; so does an old row of the journal.

- **One plan, one intent** (`plan`): place every end on a live volume (a miss is an `Ok` answer), hold one source volume
  (`sourcesSpanVolumes`), run the gate over every source and every landing, read the destination's identity, fingerprint
  each source, ask the engine for undo's verdict. All of it is the `WriteIntent` (`destination_identity`,
  `expected_sources`, and `destination_is_new`, which the question says: a mistyped folder would be made). A source that
  can't be read refuses `sourceUnavailable`, ❌ never silently dropped: a transfer of nothing must not answer "started".
- **The gate is the host's `ContentGate`, six questions** (`host/content_gate.rs`): `write_target` (may a NEW entry
  appear here), `write_source` (may this item be acted on: links followed, its own name included; ❌ never answers
  `autostart`, since taking an entry OUT of such a place disables it), `place_identity` (the destination's real path and
  node), `holds_under` (every kind of ground under a place, the next point), `sits_in` (what ground an entry is where it
  sits, by name), and `lands_in` (what ground an entry would land in, by name). A copy, move, compress, or rename out of
  protected ground is a read by another name, so every source passes `write_source`, the destination folder and every
  top-level name that would land in it pass `write_target` (a folder named `LaunchAgents` copied into `~/Library` lands
  IN an autostart place), and a rename's new path passes `write_target` (`gate::check_new_path`). A volume's root is no
  item (it has no name to land under). `leave_out_hook` turns `sits_in` and `lands_in` into the engine's
  `ProtectedEntries`, asked of every entry an agent's transfer walks: a copy, a compress, and a move that copies leave a
  hit out, counted `protected` (a left-out child stays in its source folder), and every landing in protected or
  autostart ground counts wherever it lands (`kit/systemd` into `~/.config` never lands `user/*.service`, even with no
  `systemd` there yet), except a repository's hooks in a folder the operation made: a repo copied to a fresh place keeps
  its hooks, while `app` merging into `~/code` never lands `app/.git/hooks` unasked.
- **A move that renames carries folders whole, so it's walked** (`Operations::protected_a_move_carries`): the plan
  collects every entry the engine's walk finds (`WriteIntent::carried`, each with its kinds), and `carried_cautions`
  turns them into one caution per source and side, about the item the person named, with the first entry inside and how
  many more. A start with nobody asked refuses `needsPerson`. A folder on S3 renames by copying, so its move leaves such
  entries out, and the question never offers to take them along.
- **A move that copies says what it leaves** (`WriteIntent::leaves_behind`, the engine's `a_move_leaves_behind`; #2276):
  the question shows it, and the answer carries it as `leavesBehind` (`items`, `total`, `complete`) in a `dryRun` and
  again in `started`, since with nobody to ask the agent is the only one who hears it. Left out when everything moves.
  ❗ It's no caution: it needs no yes, and a yes lets nothing through. What really stayed is `outcome.leftOut`.
- **Ground under a place is a caution, not a name** (`holds_under`, `gate::cautions_under`): a source that MOVES holds
  protected ground when it sits above an anchored rule; a folder LANDING (a source folder meeting a folder already at
  the destination, where folders merge: a copy, or an agent's move between two volumes that aren't both local disks,
  `WriteIntent::folders_merge`) merges into what's under that folder. Each caution names its place and EVERY kind of
  ground there (`.git` is a token in `config` and code in `hooks`). A source holding Cmdr's real data dir refuses
  `holdsCmdrData` whoever agrees; a landing in Cmdr's data is no question, since the engine leaves it out always.
- **A yes covers exactly what the question showed** (`answers_for` → `StartAnswers::agreed`): each place a caution named
  (a source above an anchor, an existing landing) with its kinds, and each entry the walk found, exactly (a walk-found
  caution's place is the source, which must never cover all of it). The engine checks every protected landing and carry
  against that set; with nobody asked, it's empty. The start recomputes the text-level cautions and refuses
  `needsPerson` for ground that wasn't on the question (one that went away is no new risk); what a rename would carry
  isn't walked a third time, since the engine walks after admission.
- **What a person agreed to is what runs** (`start`): with `Consent::Agreed` the start reads sources, destination,
  policy, and verdict from it and never from the request (an intent for another kind of write is the host's break). With
  `NobodyToAsk` (direct mode) it plans from the request, then holds itself to that plan the same way. With `NotAsked`
  (the ask plan saw a miss, so nobody was asked) it plans too, and refuses `changedWhileAsking` if every end now places,
  since a person was never shown this: a volume connected between the ask and the start must not run unasked.
- **Held to what was planned**: the start re-runs the gate over every end (a folder on a source's path may have become a
  link while the question was up), reads the destination's identity again and refuses `destinationChanged` on a
  mismatch, and hands the engine `ExpectedSources` (a source changed after the plan is left out at admission, skip
  reason drift). The host's ask compares two plans whole (identity and fingerprints included), so a swap during the
  question is `changedWhileAsking`. The window left open is the few milliseconds between the start's own re-read and the
  engine opening the destination: no check outside the engine can hold a place open.
- **The engine's answers, never a question** (`answers_for`): the clash answer from the policy (`skip`, `keepBoth`: ❌
  no overwrite), `requires_rollbackable` exactly when the plan said `FullyRollbackable`, `skips_folder_merges`, and the
  agreed ground above, only when a person was asked.
- **Refusals** (`TransferRefusal`, one enum every transfer-family tool shares): `protected` (`side`, `path`, `kind`),
  `sourceUnchecked`, `writeProtected` and `writeTargetUnchecked` (the creates' tokens, one meaning),
  `destinationChanged`, `sourceUnavailable`, `sourcesSpanVolumes`, `holdsCmdrData`, `needsPerson`, `engineRefused` (the
  engine's own typed error).
- **Links**: an agent's transfer never dereferences a link inside a tree. The engine decides per entry from the entry's
  own type: a link it can't land as a link stays at the source, counted `link`, and a share whose listings hide links is
  asked per entry (`crates/cmdr-operations/DETAILS.md` § "An agent's write: answers at start"). A person's transfer
  follows as before. What stays open (pre-4.22 Samba, a selected remote link, hard links) is in `docs/threat-model.md` §
  "8. Cloud AI providers and prompt injection".
- **Which gate fn each start calls**: `check_leaving_sources` for a trash's and a rename's sources (❌ never
  `check_sources` alone); `check_sources` for a compress, which reads in place; `check_new_path` for a new name. The
  engine's compress takes no `ExpectedSources`, so its start re-reads the sources itself.

## The card read (`about_item`)

`read/about.rs`. The tool shapes what the host's card lookup found; the gathering is the app's (`About` seam,
`host/about.rs`), so the card and the tool read one path (`apps/desktop/src-tauri/src/about/DETAILS.md` § The agent's
lookup).

- **The seam reports facts**: `About::look_up(place, user_started, cancel)` answers an `AboutLookup` (the item's
  `Location`, the model's `ModelCard`, the rows the card has, the rows still out, whether the drive wasn't asked) or the
  location contract's miss. A turn Cmdr started (`CallCtx.started == false`) asks no network or device volume.
- **The answer** keeps its words in `shape`: `howCmdrKnows` (one sentence per row, exhaustive over `FactKind`), and the
  two `notes` (`stillGathering`, `refusedInBackground`). A miss is an `Ok` answer.
- **The request refuses by field**: an empty `path`, a `path` or `volumeId` that isn't text, each `invalidParams` naming
  the field (the schema gate's required check passes all three). An empty `volumeId` still counts as absent. Consistent
  with the typed decode.
- **Decision: the biggest-card cell runs here, over a `Speak` of the longest words**, not the app's. The result has no
  list a model could page, so its largest shape must fit whole.

## The `search` tool

`search` is a typed `Tool` (`src/read/search.rs`: `SearchRequest` in, `SearchAnswer` out, `SearchRefusal` for what it
refuses). It runs the same live path a person's search takes, through the host's `LiveSearch` seam (`run_live_collected`
in the app: the index where it covers the scope, a walk for the rest, which writes nothing to the index). Where it
covers (`volumeId`, a scope under a dead mount) is `src/read/search/placement.rs`, through the one place resolver
(`crates/cmdr-tools/DETAILS.md` § The location contract); `ai_search` routes by its scope only.

- **`ai_search` stays in the app**, because it calls the model. It reaches the run and the shaping through the crate's
  `run_search` and `shape_ai_search` (and `row_limit` / `wait_budget`, so its caps are `search`'s), so the two tools
  answer with one typed result.
- **Refusals**, beside the decode failures every typed tool shares (an unknown `sortBy`, a non-integer `limit`, a wrong
  type: `invalidParams`): `badSize` and `badDate` (`field`, `got`), `scopeSpansVolumes` (`volumeIds`), and
  `queryRefused`, each with the sentence the hand handler used. A run that can't start its thread or an index that won't
  open is internal (-32603), no token.
- **The host facts a result is spoken with** ride the answer (`Shaping`: the host's calendar and whether Full Disk
  Access advice would help), so `shape` stays pure over its answer. Full Disk Access is asked only when a refusal needs
  the advice; a host that supplies no such fact offers none.

`src/read/search/result.rs` folds a `LiveAnswer` into the ONE typed JSON shape both search tools answer with. It is
pure, so every rule below is unit-tested against fabricated answers with no harness and no running search.

```
{ targetVolumeId, matchCount, matchCountHuman, returned, truncated,
  entries: [{ name, path, parentPath, isDirectory, sizeBytes, sizeHuman, modified, modifiedHuman, tags? }],
  coverage: { complete, missedChanges?, groundCovered?, stillWalking, foldersFound, capped, hiddenByExcludes,
              permissionDenied[], offLimits[], declined[], stillCovering[], unresolvedScopes[],
              abandonedGround, abandonedLocations, failedRoots[], tagCoverage? },
  notes: [ "…" ] }
```

`ai_search` returns the same object with `interpretedQuery` flattened on top, and the translator's caveat as the first
note.

A `search` whose place doesn't resolve answers the location contract's miss INSTEAD of this object
(`{ miss, location, detail, nearby?, … }`, `noVolumeAtPath` / `unknownVolume` / `pathOutsideVolume` /
`volumeNotConnected`), because no search ran: a caller branches on `miss` being present. `unresolvedScopes` keeps its
meaning (a scope on a volume that resolved, but with no row for that path). `targetVolumeId` is the INDEX that answered,
which for a cloud drive named by its own `volumeId` is `root`. An answer for a volume that isn't connected leads `notes`
with when its index was last walked.

- **`matchCount` is ❌ NOT the `total` the paged tools report.** There, `total` is what the page was cut from, so
  `returned == total` means "you saw everything". Here the engine stops emitting rows at the row cap while the count
  keeps rising, so `matchCount` can exceed `returned` by orders of magnitude with nothing wrong; `coverage.capped` says
  which. `entries` goes through `fit_to_result_budget` on top of the 200-row cap, and `returned` / `truncated` ride out
  with it.
- **`coverage.complete` is the one field to read before saying "that's all of them"**: settled, walk finished (or
  nothing to walk), and `permissionDenied` / `offLimits` / `declined` / `stillCovering` / `unresolvedScopes` /
  `abandonedGround` all clear, no `missedChanges`, and no `tagCoverage` (a search by `tags` the drive's index couldn't
  answer in full). It exists because a conjunction that long is one a model gets wrong once in ten. The fields stay
  beside it, because each one is a different sentence to the user.
- **`capped` and `hiddenByExcludes` deliberately don't clear `complete`.** Neither is ground Cmdr failed to cover: the
  first stopped the rows and not the count, the second is the caller's own filter. Both still make the number a floor,
  which is why `matchCountHuman` wears `≥` for the first and the second always gets a note.
- **The uncertainty rides INSIDE `matchCountHuman`** (`≥ 1,240 matches` versus `1,240 matches`), because a flag a
  sibling field carries is a flag the model sheds the moment it restates the number. It is `≥` whenever ground went
  uncovered or the cap was hit, and `~` when missed changes are all that's in doubt, since they put a count off either
  way. `groundCovered`, present only beside `missedChanges`, tells the two apart for a reader that counts (the rail's
  line, `crates/cmdr-agent/src/line/outcome.rs`).
- **`sizeHuman` / `modifiedHuman` come from `cmdr_search::query::format_size` and the host's calendar**, the dialog's
  own pair. ❌ Never a second formatter. `iconId` is dropped: a model can't render an icon. An absent size stays absent,
  ❌ never `0` (a NULL logical size is a hardlink-deduped row).
- **`notes` keeps the authored prose beside the typed flags**, because one line is genuinely actionable copy no flag
  replaces ("granting Cmdr Full Disk Access … opens them"). Same pattern as `SearchPhotosResult::ImageIndexingOff`'s
  `note`. ❌ Not a `summary` field: it never restates what the fields already carry.

### Under a grant (`src/read/search/granted.rs`)

With `CallCtx.scope` set, the search runs through `LiveSearch::run_within`, and every number in the answer is about the
places inside.

- **It never walks.** What a walk reads, how long it takes, and what it shares with a person's search all speak of
  ground outside. A folder inside that the index doesn't cover is named in `coverage.notIndexed` (20 at most,
  `notIndexedCount` has them all) and the answer isn't `complete`; `list_dir` looks inside one.
- **`coverage.keptToGrant` is always there and always `true`.** ❌ Nothing says that a row was left out, or how many:
  that a name matches outside is the thing not to tell. The guard over each row (`GrantedGround::holds`) drops in
  silence.
- **Folders come without a size, and `sizeMin` and `sizeMax` match files alone**: a folder's total counts what the grant
  leaves out below it.
- **Folder importance orders the rows, minus the folders that hold ground outside** (David, 2026-12-25: an agent gets
  results as helpful as they can be). A folder scores for what's below it too, so a file right in home would move up or
  down with what's in Documents: home, and every other folder above an edge of the grant
  (`GrantedGround::holding_ground_outside`), ranks as one nobody scored.
- **A scope is judged part by part**: an include outside refuses `outsideGrant` with the part as written; a `!` part
  goes through unjudged, since all it can do is take rows of the caller's own away. No scope means everything inside on
  the volume. A volume outside and one nobody has refuse alike.
- **Changes missed outside aren't mentioned**: a rescan due counts only when it touches ground inside.

## The index under a grant (`crates/cmdr-agent-tools/src/read/inside.rs`)

`list_dir` and `folder_sizes` read `inside::index_reads(host, call)` and `inside::volume_facts(host, call)`, ❌ never
the host's own: with `CallCtx.scope` set, those are the index and the volumes with everything outside left out, so
neither tool filters for itself.

- **A folder that holds one left out is added up again** from the parts inside, marks included (a lower bound, still
  moving, stale), one listing per folder on the way down to the edge. ❌ Never the whole total less the part outside:
  the index writes the two at different moments, and the marks would still be the whole folder's. A folder that's wholly
  inside keeps the index's own total, so **a never-grantable place deep in one is still counted** (a repository's
  `.git/config`): finding those would take a walk.
- **An entry outside is a name and a kind**, from the index and from a live read alike, so an order by size or date puts
  it last. The remainder of a paged folder goes unsaid where some of the rows can be outside.
- **No volume outside is named**: not as a share's other address, a miss's `nearby`, or `sameShareAs`. Nor does a
  listing say how full its volume is.
- **`keptToGrant: true` is on every answer**, whatever is out there, so a model says what a total counts.

## When a fresh index missed changes (`crates/cmdr-agent-tools/src/read/missed.rs`)

The OS sometimes drops change events and names a folder to look through again. Cmdr rescans a deep one within minutes
and sweeps the boot disk for a near-root one at most once a day, and the badge stays green meanwhile, both by decision
(`crates/cmdr-index/src/indexing/reconcile/reconciler/rescan/DETAILS.md`). So `fresh` can still list a folder that's
gone, and an agent that trusts it suggests deleting it (#2020). `IndexVolumeFact::missed_on(ground)` is the one answer
every read here asks (#2152):

- **`SignalsLost`**: the volume counted a lost signal since its last full scan. Nothing says where, so it covers the
  whole volume.
- **`RescanDue`**: a rescan is queued or running at, under, or above the ground asked about. Both ways, because a
  folder's total and a search under it hold what's below; a sibling folder keeps its certainty.
- **Who says it**: `list_dir` and `folder_sizes` in `coverage` (`authoritative: false` plus the note, while
  `indexStatus` stays `fresh`: the badge's own word), the app's `find_copies` through `IndexVolumeFact::coverage`, and
  both search tools (`complete: false`, `missedChanges`, and the same note).
- **Who doesn't**: a live read, a volume that lost nothing (byte for byte the answer it always gave), an offline index
  (its own note says more), and a search that walked its whole scope off the drive (`CoverageKind::Live`).
- **The order matters**: every read asks for the index's standing BEFORE its rows, so a rescan that ends in between
  can't vouch for rows read without it. A search can run for a minute, so it asks after its run too, and either answer
  is enough. `LiveSearch::volume_of` names the volume before the run does.
- **Spelling doesn't hide a rescan**: paths are compared folded (`cmdr_fs::name_fold`), since the index finds a folder
  in any case and Unicode form where the OS does.
- **The note names `about_item`**: it asks the disk, answers `notFound` for what's gone, and leaves a cloud-only file's
  bytes alone. ❌ Not `inspect_file`, whose content read downloads one, and ❌ not the `indexing` tool's rescan: a full
  walk of a boot disk takes about 20 minutes and a person's yes.

## `list_dir` (`read/listing/`)

Moved from the app, then typed (a `Tool`, `ListDir`): its words are unchanged, bar the refusals below.

- **Name order is the panes'** (#2107): `sort_and_page` ranks names with `Host::name_collator()` (one `NameKey` per
  row), puts folders first under `sortBy: "name"` in both directions (each group flips on `desc`), and breaks a tie on
  size or date by the collated name, ascending in both directions, as a pane's stable sort over a name-ordered folder
  does. `size` and `modified` still rank folders and files together. A cell holds the order to `cmdr-listing`'s own
  `sort_entries` over mixed-case, accented, and numbered names.
- **The request** (`ListDirRequest`): `path`, `volumeId`, `sortBy`, `order`, `limit`, `offset`, `type`. Its enums
  (`SortBy`, `Order`, `TypeFilter`) are the tool's own, and the derived schema is the old hand one plus `minimum: 0` on
  `limit` and `offset` (a cell pins that). `limit` decodes wide and clamps to 1–1,000 in `ListOptions::of`.
- **No tags or attributes sort.** `list_dir` reads with no window, so there is no tag sweep to wait on; the panes'
  `SortColumn::Tags` and `Attributes` stay pane-only (`crates/cmdr-listing/DETAILS.md` § "Finder tags").
- **Refusals**: one of the tool's own, `offsetPastLiveCap` (with `offset` and `cap`; the sentence is the old one), and
  the shared `invalidParams`. What used to be answered in words with no typed data is `invalidParams` now: an unknown
  `sortBy`, `order`, or `type`, an empty `path`, and a `limit` or `offset` that isn't a non-negative whole number (the
  hand parser ignored those two and listed with the default).
- **The answer** (`ListDirAnswer`): a `Reading` (the folder's page, or the typed miss the place or the read answered
  instead: a miss is an answer) plus `via`, the volume asked when a sibling of its share answered. The cut to the result
  budget and the spoken numbers and dates happen in the pure builders (`build_list_dir`, `build_live_list_dir`), which
  `run` calls: `shape` can't see the host's calendar, and the builders are what the cells pin. `shape` writes the wire
  and appends `via` last.

- **The pipeline**: `mod.rs` (the tool, the paging and sorting, the result types, the index answer), `request.rs` (the
  request, its options, the refusal, and the answer), `readers.rs` (which source answers across a proven share's
  members: live index, then one live readdir, then the freshest stored index), `live.rs` (the bounded read), `gate.rs`
  (the privacy and scanner gate), `live_miss.rs` (the misses a read answers instead of rows), `source.rs` (the
  `coverage` block), and `rows.rs` (a child row and the claim its size carries). The rules: the app's
  `crates/cmdr-tools/DETAILS.md` § The location contract.
- **The privacy gate asks the host's `DiskAccess`** through the one walk (§ The one walk): `before_touch` for every
  place it visits, BEFORE `lstat` touches it; `after_denial` once the OS refuses one. ❌ Never `canonicalize` first.
- **One read per volume, abandoned at the deadline**: `live::run_bounded` claims a slot per volume (`IN_FLIGHT`), runs
  the read on the host's runtime (`Host::runtime`: a turn's runtime ends with the turn, and an abandoned read must still
  finish to free its slot), asks it to stop at the cooperative deadline, and abandons it after the grace. The gate's
  blocking steps run on the same runtime's blocking pool.
- **`Shaping`** carries what the rows are spoken in (the result budget and the calendar), read once per call from the
  host, so `build_list_dir` and `build_live_list_dir` stay pure over their inputs.
- **Cells**: the shapers, the gate, and the bounded run are crate cells (`tests.rs`, `live_shape_tests.rs`,
  `live_tests.rs`); the reads of real folders and archives, and the index tiers over the app's real index, are the app's
  (`apps/desktop/src-tauri/src/tool_cells/tests/list_dir_host_tests.rs` and
  `crates/cmdr-tools/src/transcript_179_tests.rs`, over `crates/cmdr-tools/src/hosted/test_host.rs`), and the whole
  answers are pinned through the dispatch by `apps/desktop/src-tauri/src/tool_cells/tests/list_dir_golden_tests.rs`.

## `folder_sizes` (`crates/cmdr-agent-tools/src/read/sizes.rs`)

How big each of up to 200 files and folders is, with the coverage each size earned. A typed `Tool` (`FolderSizes`:
`FolderSizesRequest` in, `FolderSizesAnswer` out, no refusal of its own; a count outside 1–200 or an empty path is
`invalidParams` on `paths`). `paths` is declared by type (`ReadPathText`), so the path door reads it as a read.

- **Where a size comes from**, per path, in `list_dir`'s own order across a proven share's members: (1) a live index's
  row (`IndexReads::entry`): a folder's recursive total (`dir_stats`), a file's size; (2) one bounded live stat of a
  connected volume, for a path no live index holds a row for, or a file whose row records no size
  (`crates/cmdr-agent-tools/src/read/listing/stat.rs`); (3) the freshest stored index of a volume that isn't connected,
  dated (`asOf`, never authoritative). A path nothing can answer is `volumeNotConnected`.
- **No live recursive walk, no wrong zero.** A folder is never measured live: a stat of one answers its kind and
  `sizeUnknown: notIndexed`. A folder the index holds without a total is `noTotal`, a file with no recorded size
  `noSizeRecorded`; so is a folder nothing has counted into yet (an incomplete total of zero bytes and zero entries, a
  walk still on its way), where "≥ 0 B, 0 files" would read as an empty one. A link earns no total (`link`, whichever
  kind of link it is, and even when the index holds totals under its name): the answer names it, and the caller asks for
  its target. A row without a size has no `size` and no `sizeHuman`, and the answer counts it (`unknown`).
- **Every size says its coverage**: the row's `coverage` is `list_dir`'s own block (`source`: `index`, `live`,
  `offlineIndex`; `indexStatus`; `authoritative`; `asOf`; `note`), the qualifier rides inside `sizeHuman` (`≥` for a
  lower bound, `~` while the indexer can still move it, motion first), and `sizeIsStale` names a total from an older
  epoch. A folder's `fileCount` and `folderCount` come from the same stats, so they're floors whenever
  `sizeIsLowerBound` is. `authoritative` means "the size stated is vouched for": a fresh index that holds the row and
  missed no changes there (§ When a fresh index missed changes), or a stat just now that found a size.
- **`combined`** (more than one path asked, at least one sized) sums the sized rows shown, and wears `≥` when any shown
  row has no size (a floor) or a lower-bound total, `~` when any is moving.
- **The live stat** (`stat_places`) is one bounded task per volume over all of its waiting paths: the host's runtime,
  the one-read-per-volume slot (`Busy` when a `list_dir` read is in flight), the 10-second budget with a cooperative
  stop and a grace, and the call's cancel. Each path passes `gate_entry` BEFORE it's touched: its parent resolves
  through links (the Full Disk Access gate asked at every place on the way), the entry's own place is asked before it's
  stat'ed (an open question answers `needsDiskAccess`), the scanner's skips apply, and the entry's own last name is
  never followed (a link is reported where it sits). Volumes are read one after the other, so a call spanning two dead
  mounts waits for each. A pass that ran out of time answers the paths it didn't reach as unreachable, never blank.
- **A miss is a row**, in the location contract's shape: an unresolved place, a path nothing is at, an unreadable one, a
  drive that isn't connected. One bad path never fails the call.
- **The cut**: `shape` fits the rows to the result budget and says how far it got (`asked`, `returned`, `truncated`,
  `note`); the counts and `combined` read the rows shown.
- **Cells**: the crate's (`crates/cmdr-agent-tools/src/read/sizes/tests.rs`: each source, qualifier, link, unknown, the
  shaped answer, the request; `stat.rs` and `live_tests.rs` beside it: the stat and the entry gate) over a fake
  `IndexReads`, and the app's goldens through the dispatch
  (`apps/desktop/src-tauri/src/tool_cells/tests/folder_sizes_golden_tests.rs`), which run the live tier over a real
  folder.

## The shared helpers

- **One fitter, one estimate.** `fit_to_result_budget` takes the budget as a value; the app's
  `cmdr_tools::fit_to_result_budget` wraps it at `MAX_TOOL_RESULT_TOKENS`. The estimate (`CHARS_PER_TOKEN_ESTIMATE`,
  `estimate_tokens_str`, `estimate_serialized_tokens`) lives here, and `cmdr_agent::chat` measures with it too, so the
  agent's elision and every tool's self-cap still share ONE divisor.
- **The shown-text helpers** are re-exported from the app's `crates/cmdr-tools/src/read/mod.rs`; `shown_location` stays
  there with its only users, the app's pane-driven tools, until a path-addressed tool needs it.
- **Counts group through `cmdr_fs::pluralize::grouped`.** The app's `format_number` was a second copy of it, so it's
  gone rather than moved.
- **Dates**: the formatters already live in `cmdr-search`, as `LocalDays::format_date` / `format_datetime` over a zone
  value. A tool that formats dates takes a `LocalDays` from its host. `zone.rs` holds the desktop's answer, `SystemZone`
  (this machine's calendar, through jiff), for hosts: ❌ a handler here never names it. It isn't in `cmdr-search`, which
  knows no zone, and the app's search, About card, and tools all need the one.

## `rename` and `compress` (`src/write/rename.rs`, `compress.rs`, `start_from.rs`)

Typed tools over the transfer layer's gate and consent; they share its refusal enum (`TransferRefusal`), so a token
means one thing across the family. `start_from.rs` holds what every start shares: which intent runs (`intent_to_run`:
the agreed one, else a fresh plan; `changedWhileAsking` for a `NotAsked` plan that now places), new ground since the
question (`refuse_unasked_ground`), `hold_sources` (the sources as planned, for an engine call that binds none), and
`require_undoable_or_agreed`.

- **A rename is judged at both ends.** Every source passes `check_leaving_sources` (its own name, the ground under it,
  Cmdr's data refused outright) and every new name passes `check_new_path` on `folder/newName` BEFORE anything says
  whether the name is taken (a refusal never leaks what sits in a protected place). The names are the agent's, so each
  first passes `gate::check_agent_name` (`validate_plain_leaf` plus no `\` and no byte-escape code point:
  `nameNotPlain`), which keeps the gate's path really `folder/name`. Case-only renames and chains/swaps inside one call
  are allowed (the engine's batch executor orders them); a name something else holds is `alreadyExists`, two rows onto
  one name too. ❌ Never `force`. One row whose rename is one call runs `rename_managed_as` (instant, `renamed`).
  Several rows, or one that copies (`Volume::rename_work`: an object store's folder or big file), run `start_renames`
  with the answers an agent's move starts with (`transfer::answers_for`), so a rename that runs as a move waits for
  nobody, merges no folder, refuses one holding credentials (`HoldsProtected`, as the operation's end), and answers
  `started` with the operation that really runs. A lone copying row re-asks whether its name is taken right before it
  starts, so it refuses where the one-call rename would. The new names ride `WriteIntent::new_names`, so the question
  lists old and new (`PathWriteItem::new_name`) and the start renames to exactly them. A FOLDER's new name also asks
  about the ground ABOVE it (`gated`: `cautions_under` on the landing, the anchored rules' `lies_above`):
  `~/.config/fsh` renamed to `fish` plants what's in `conf.d` where the shell runs it, and no rule on the new path alone
  sees that. It's a `LandsInProtected` caution, so a person's yes covers exactly it and direct mode refuses
  `needsPerson`. Over-asks for any folder renamed to a name an anchor passes through (`Library`).
- **A compress reads in place and writes one new file.** Sources pass `check_sources`; entries inside a folder are the
  engine's leave-out (`sits_in`), so the archive never carries a `.ssh` or `.env` (counted `protected` in
  `operation_status`' `leftOut`). `destination` is the archive's own path (`.zip` or `.7z`; `format` adds the ending to
  a bare name), gated with `check_new_path` and held to its place (`hold_destination`, the identity of the path's
  longest existing part). It can't sit inside a source. An archive that's there refuses `destinationExists` at the plan
  and the start (replacing one ends undo); a race-born one past that is the engine's, under `requires_rollbackable`
  (`DestinationExists`). The engine's compress binds no sources, so the start re-reads each (`sourceChanged`).
- **Nothing irreversible runs unasked** (`start_from.rs`). A rename and a compress refuse `notUndoable` for any verdict
  other than `fullyRollbackable` (a rename inside a zip, an engine that couldn't say) with nobody asked; a copy and a
  move refuse only a verdict the engine KNOWS is irreversible (`Not(..)`: a copy into an archive), since an unreachable
  check (a flaky share timing out) says nothing about the write. A person who saw the verdict runs any of them. The
  consent rules themselves (`intent_to_run`, `held_to_the_yes`) are `transfer.rs`'s, one copy.
- **The leave-out judges where a folder REALLY is**, for sources and landings alike: `crates/cmdr-tools/DETAILS.md` §
  the physical spelling.

## The public surface

Capped by `index-crate-isolation` at exactly what's exposed (`scripts/check/checks/index-crate-isolation-ceilings.go`):
64 root promises, seven public modules, 103 items in them. Item by item:

- `granted` (one module, 19 items): what a calling agent's grant opens on this computer. `AgentScope` judges a place,
  `read_ground` builds the ground it judges on from facts the host hands in, `Lookup` is one call's standing with its
  agent and scope, and `AgentOps` holds which live operations are an agent's. Keeping grants, looking an agent up, and
  reading this computer are the app's (`apps/desktop/src-tauri/src/grants/`).

- **`pub mod zone` (four items)**: `SystemZone`, `format_local_date`, `format_local_datetime`, `summarize_query`, for
  the desktop host and what sits above it. § The shared helpers.
- **How a contents read is logged (2)**: `ContentTool` and `ProtectedContent`, tokens in the app's security log.
- **Shared shapers (8)**: `is_false`, `holds_escape`, `shown`, `shown_opt`, `shown_location` (the `location` serializer
  the app's pane tools share), `string_list_param`, `status_token`, `freshness_token`. The app's tools and the crate's
  both read them, so one copy (`is_zero` is crate-private: no app tool reads it).
- **`pub mod schemas` (19 items)**: `queue`, `queue_move_locked`, `operations_list`, `operations_get`,
  `operations_rollback`, `operation_status`, `about_item`, `search`, `list_dir`, `folder_sizes`, `create_folder`,
  `create_file`, `tag`, `copy`, `move`, `trash`, `rename`, `compress`, `extract_archive`. One fn per tool, named after
  it, so the app's table names `cmdr_agent_tools::schemas::<tool>()`.
- **`pub mod jobs` (9 items)**: the job tools' handlers, `own_operations` (which operations a caller with a grant
  started, for the host's own views and `await`, so there's one answer), `operations_rollback`'s `plan_rollback` (the
  host's ask plans a rollback against the journal's own gate), and the `RollbackPlan` it answers, which the host words
  as a question.
- **`pub mod read` (9 items)**: the handlers `about_item`, `search`, `list_dir`, and `folder_sizes`; `human_size`, the
  one spoken-size formatter (`≥` and `~` inside the string) the app's about card shares with `list_dir`; and the four
  fns `ai_search` (which stays in the app because it calls the model) reaches the run and the shaping through:
  `run_search`, `shape_ai_search`, `row_limit`, and `wait_budget`.
- **`pub mod write` (19 items)**: the nine write tools' handlers, `LightWrite` and `plan_light_write` (what a create or
  a tag would do and whether undo can reverse it, for a host that decides whether to ask), `plan_trash`, `plan_rename`,
  `plan_compress`, and `plan_extract` (the ask's plan for a tool that doesn't ride `plan_transfer`'s request), and the
  transfer layer's `TransferKind`, `plan_transfer`, and `start_transfer`.

- **Call types (8)**: `CallCtx`, `GrantedGround` (what `CallCtx.scope` answers, which the host implements), `Consent`,
  `WriteIntent`, `ToolFailure`, `ToolAnswer`, every handler's signature, `Caution`, a `WriteIntent` field the host's
  question words, and `WalkedPlaces`, which the host's path door fills.
- **The host (2)**: `Host`, `HostBuilder`. No `HandleType`: `Host` is a struct of values and seams, not a handle with
  behavior.
- **Seams (16)**: `OperationCredit`; `VolumeFactsSource`; `DiskAccess` and its `DiskAccessFact`; `OperationLogReads`,
  `SettledOps`, and the two types a `SettledOps` host fills, `SettledOp` and `SettledEnding`; `IndexReads` and its
  `IndexVolumeFact`, `LiveListing`, and `Space`; `LiveSearch` and its `LiveSearchError`; `About` and the `AboutLookup`
  it answers. A host implements or builds each, so each is a promise by nature; each later seam adds its trait (and its
  answer type, if it has one).
- **The fitter and estimate (5)**: `fit_to_result_budget`, `FittedItems`, `estimate_serialized_tokens`,
  `estimate_tokens_str`, `CHARS_PER_TOKEN_ESTIMATE`. Single-sourced here for the app's agent and tools alike.
- **The `Tags` seam (7)**: the trait and the six types it speaks (`TagChange`, `TagAction`, `TagColor`, `TagsWritten`,
  `TagSkip`, `TagSkipReason`); a host with Finder tags implements it.
- **The `ContentGate` seam (4)**: the trait (six questions: `write_target`, `write_source`, `place_identity`,
  `holds_under`, `sits_in`, `lands_in`), its `WriteTargetRefusal` fact, the `PlaceIdentity` it reads, and
  `leave_out_hook`, the one fn that turns the gate into the engine's protected-entries hook so a single rule feeds both.
  The transfer layer adds `TransferKind`, `plan_transfer`, and `start_transfer` to `pub mod write`: the ask plans the
  intent a person is shown, and the start runs from what they agreed to.
- **The path door's list (3)**: `path_fields`, `PathField`, `PathUse`: the app's path door can't name a crate tool's
  path fields itself, and a list kept beside the tool would be the second definition the types replace.
- **The typed tools' token list (1)**: `refusal_tokens()`, the refusal tokens the crate's typed tools can answer, which
  the app's `crates/cmdr-tools/src/refusal_tokens.rs` checks itself against (one token, one meaning, across every door).
  The unit and the adapter (`Tool`, `json::run`) stay crate-private: the surface is still one handler fn and one schema
  fn per tool.
- **`pub mod place` (23 items)**: the one walk (`request_steps`, `RequestSteps`, `physical_place`, `PlaceStop`), and
  `Location`, `LocationInput`, `ResolvedLocation`, `LocationMiss`, `NearbyVolume`, `resolve`, `volume_root`,
  `RootSources`, `VolumeFact`, `VolumeFacts`, `IndexSources`, `LocationMissResult`, `MissToken`, `volume_not_connected`,
  `ShareIdentity`, `ServerGuidFact`, `Via`, `VolumeKind`, `connection_state_token`. The resolver's whole contract:
  dozens of app callers and every later path tool speak it, so it's one module rather than a facade. `nearby` stays
  crate-private (only the miss builder calls it).

Each later tool adds one fn to `schemas` and one to its family's module (and a family's first tool one public module);
its request type, refusal, and `Tool` impl stay private: raise the ceiling in the same commit, adding the item here.

## Testing

- **Crate cells** build a `Host` over `TestOperations` (`src/test_support.rs`) and park operations with
  `QueuedOperationFixture`, so each cell owns its engine. The engine-not-installed answers are pinned only here: the
  app's test binary always builds an engine.
- **The app's golden cells** (`apps/desktop/src-tauri/src/tool_cells/tests/queue_golden_tests.rs`,
  `operation_log_golden_tests.rs`) run each tool through `execute_tool` on a mock app and pin the whole answer: its data
  or text, or a refusal's code, message, and data. The journal goldens seed a scratch `CMDR_DATA_DIR` per cell (nextest
  is process-per-test) and compare serialized text, so key order counts.
- **`operation_status` cells** use a fake `SettledOps` (a hand-fired signal and a read counter) and a scratch journal: a
  wait whose signal never fires reads exactly twice, which is the no-poll proof. A moved tool's goldens land before the
  move and pass unchanged after it.
- **Wire bytes**: the app's tools-list fixture pins schemas (the app builds serde_json with `preserve_order`, so a
  schema's keys serialize in authored order). The crate's own tests run without it, so ❌ don't compare a schema's text
  here.
