# MCP resources details

The six read-only views both callers read over `cmdr://`. Read this before any non-trivial work here: editing, planning,
reorganizing, or advising. The tool table beside these: `crates/cmdr-tools/DETAILS.md`. The server and auth:
`apps/desktop/src-tauri/src/mcp/DETAILS.md`.

## The module

Directory module split by resource. `resources/mod.rs` is the shared spine: the registry (`get_all_resources`),
URI/query parsing (`split_uri`, `parse_query`), the `read_resource` dispatch, the `resource_round_trip` helper, and the
`cmdr://state` + `cmdr://dialogs/available` builders. The independently-evolving builders live in their own files:
`resources/logs.rs` (`cmdr://logs`), `resources/indexing.rs` (`cmdr://indexing`: `build_indexing_text`,
`format_duration_human`; counts group through `cmdr_fs::pluralize::grouped`), `resources/importance.rs`
(`cmdr://importance`; tests colocated in `resources/importance/tests.rs`), `resources/operations.rs` (the `cmdr://state`
`operations:` section), `resources/volumes.rs` (the `cmdr://state` `volumes:` section: `build_volumes_yaml` over a
`snapshot_volumes` seam, tests colocated), and `panes.rs` (the per-pane blocks: tabs, cursor, and compact file lines).
`importance.rs`, `operations.rs`, and `volumes.rs` colocate their tests; the rest live in the `tests/` directory (see
below).

- `cmdr://state`: Complete app state in YAML (both panes, volumes, dialogs, active `listings` cache, `recentErrors`).
  Right after `focused` / `showHidden` it says `window: open` or `window: none  # …` and `backgroundMode: on|off`
  (`background_yaml`, from `background::status`): with no window, the panes are the last ones shown and every tool that
  needs the window refuses with `noWindow` (`crates/cmdr-tools/DETAILS.md`), so an agent learns that before it tries.
  Every `volumes:` entry is a VOLUME, ❌ never a favorite: a favorite is a folder on a volume, listed in `favorites:`
  below, and as a row here it read as `kind: local` (the phone favorite included), so a client saw each one twice
  (`a_favorite_never_appears_in_volumes_and_every_other_row_renders_as_before`; `snapshot_volumes_from` drops them for
  every consumer: this resource, `list_volumes`, the chat envelope, and error-report state history). Every entry is
  uniformly structured (`resources/volumes.rs`, pure `build_volumes_yaml` over a snapshot so it's unit-tested off
  fixtures): `name`, `id`, and `kind` (`local` | `smb` | `sftp` | `webdav` | `s3` | `mtp` | `adb` | `network` |
  `virtual`, where `network` is an OS-mounted NFS, AFP, or FTP share with no dedicated backend; derived from the row's
  `fs_type`, never from the backend's own identity. It matches the frontend's tint classifier (`volumeKindFor`) except
  for `network`, which the tint files under local) always, plus present-when-known `filesystem` (the statfs fs type),
  `readOnly`, `ejectable`, `indexStatus` (`fresh` | `scanning` | `stale` | `paused` | `off`, `paused` showing through
  even though a paused index isn't active, since its sizes still serve; sharing the one `status_token` mapping with
  `cmdr://indexing` so the two can't disagree), and `connectionState` (`direct` | `os_mount` | `disconnected` |
  `needs_sign_in` | `needs_host_key_approval` | `saved`, so agents route `upgrade_smb_to_direct` at the right shares; ❗
  every remote backend carries one, so it is NOT an "is this SMB" test, `kind` is), `deviceReadiness` (`ready` |
  `waiting_for_authorization` | `unavailable_offline` | `unavailable_no_permissions`, a DIFFERENT question from
  `connectionState`: an ADB phone waiting for its "Allow USB debugging?" tap is listed, so without this an agent reads a
  browsable row and gets a refusal it can't explain, while putting presence on the session field would enrol a device
  with no session in a reconnect loop), and `totalBytes` / `availableBytes` (raw bytes, so the reader does its own
  arithmetic) beside `totalHuman` / `availableHuman` (the same numbers through `search::format_size`, the one formatter,
  so a reader that can't run a script never divides by 1,024 in its head; all four present or all four absent). The
  space pair comes from the space poller's cache (`space_summary`), NEVER a `statfs` on the resource-read path: the
  poller holds a live value for every volume something watches (the boot volume permanently, plus whatever the panes
  show), and an unwatched volume omits both fields rather than rendering a zero that would read as a full disk. A volume
  on a real mount point carries `mountPath:`, quoted and verbatim (§ "What renders verbatim"), the counterpart of the
  `root` the agent's `list_volumes` hands over (`crates/cmdr-tools/DETAILS.md` § The tool catalog; that tool emits
  `root` from the location resolver instead, and this YAML keeps `mountPath`, its ai-client contract): it's what a
  client puts in a `search` scope to cover that drive, so a redacted one would be a scope that matches nothing.
  `the_mount_path_renders_verbatim` anchors it. No more bare `- {name}` lines — agents stop guessing which entries carry
  ids. ❗ The snapshot comes from `volume_listing::complete`, the SAME pipeline the app's own volume list and its
  `volumes-changed` push run, ❌ never a second assembly: building its own list from `list_locations` plus a
  hand-appended MTP block is what left every server row out of this resource for as long as servers existed, so the
  `sftp` / `webdav` / `adb` arms of `kind` and every `connectionState` past `disconnected` were unreachable while this
  paragraph advertised them. `indexStatus` resolves by PATH for a local row on a real mount point (a local path →
  `root`, an external drive → its own id, via `get_volume_index_status_for_path`) and by VOLUME ID for every server row
  (one carrying a `connectionState`) and anything rooted at a scheme (`mtp://`, `adb://`, `sftp://`, `webdav://`,
  `s3://`), which no path router can place. ❗ A saved share's path is its LAST mount point: with nothing mounted there
  it routes to `root`, and the row read `root`'s `fresh`
  (`a_saved_share_never_reads_roots_freshness_off_its_dead_mount_path`). On Windows, where each drive is its own volume,
  EVERY row resolves by its id: by path, a mapped drive the registry hadn't adopted yet routed to `root` and read the
  system drive's `scanning` (#1481, `a_mapped_drive_reads_its_own_index_status_and_not_the_system_drives`). Those same
  scheme-rooted rows carry no `mountPath` at all, since a scheme root is not a path a `search` scope can take. Per-pane
  `volumeId` still rides each pane block, and a pane whose mount didn't go through carries `mountError:` (`share`,
  `reason`, `message`) beside it. A pane whose listing isn't settled carries `listing: loading`, `listing: stalled (…)`,
  or `listing: error (see recentErrors)` right after `totalFiles`, which is what tells an empty folder from a stuck or
  failed one. `rowRevision:` sits right above `files:` and names the list those row numbers belong to; `select`,
  `move_cursor`, and `scroll_to` want it back with a number (`crates/cmdr-tools/src/actions/DETAILS.md` § Ack contract).
  It's `none` when nobody could check that rows and revision belong together, and a compact read leaves it out: with no
  rows beside it, a fresh revision would vouch for numbers from an older read. The `listings` section reflects every
  entry in the listing cache (volumeId, path, entry count), by path, ❌ never since when (`build_listings_yaml`: no age,
  no order by it, and no listing id, which the log's own lines would date); `recentErrors` is the last 20
  directory-listing failures with `atUnixMs`, `listingId`, `volumeId`, `path`, `message` (see `listing_errors.rs` and
  the freshness contract below); the `path` and `message` fields are run through `redact::redact_line` and
  `without_folders` before serialization, since failed-listing errors can carry SMB URIs / home paths the user never saw
  rendered. The `favorites:` section (`resources/favorites.rs`) lists the user's favorites (`id`, `name`, `path`, plus
  `volume`, `volumeName`, and `reach` (`ready` | `connects` | `unplugged` | `access_off` | `forgotten` | `not_found`,
  the frontend's and analytics' tokens for `favorites::target::FavoriteReach`) when known) so agents can discover the
  ids the `favorites` tool's rename / remove / reorder actions take and see which favorites a pick can reach right now;
  paths render unredacted like `listings:` (user-chosen navigation targets, not error/log leakage). It reads the
  favorite rows of the SAME completed listing as `volumes:` (`volumes::current_listing`, fetched once per read for both
  sections); when that listing's discovery timed out (its local half, favorites included, is missing), the store's own
  list stands in, without `reach`. A kind's trailing action row (the Servers list's "Add server…",
  `views/trailing-row.ts`) lists last as `+ Add server…  kind=action command=servers.connect` from
  `PaneFileEntry.action`; `totalFiles` never counts it, and `PaneFileEntry::is_action` keeps every file tool off it, by
  cursor and by name (`actions/action_row_tests.rs`). File entries carry a `[tags:red,blue]` marker (colored tags as
  their color name, colorless custom tags by name) when they have Finder tags — mirrored from the FE listing
  (`PaneFileEntry.tags`), filled visible-range-first by `enrich_tags`, zero cost when absent. Supports
  `?include=panes,volumes,dialogs,listings,recentErrors,operations,favorites` projection (defaults to all) and
  `?compact=true` (drops the `files:` list inside each pane while keeping every summary field). Error reports use their
  own process-local typed state history and do not read or alter this functional resource. Example:
  `cmdr://state?include=listings,recentErrors` is the minimal payload for "did the last listing succeed?".
- `cmdr://dialogs/available`: Static metadata about available dialogs
- `operations:` (inside `cmdr://state`, also `?include=operations`): every queued, running, or paused write operation
  (copy/move/delete/trash/compress/archive-edit) with `operationId`, `type`, `status`
  (`running`/`paused`/`queued`/`failed`), source/dest summary, and — for running/paused ops — progress, current file
  (both verbatim, § "What renders verbatim"), whole-run average speed, and ETA. **Two-source join**
  (`resources/operations.rs`): membership + lifecycle status come from the operation manager's registry
  (`list_operations`, whose `OperationSnapshot` carries no progress by design); progress/speed/ETA come from the
  separate write-operations status cache (`get_operation_status`), joined by id. A queued op has no status-cache entry,
  so it renders status-only. A retained `failed` row carries `error:`, the failure's typed variant name
  (`source_not_found`, `insufficient_space`, `permission_denied`) taken from its own serde tag. The TAG only: the
  payload's paths already ride the row, and its `message` fields carry raw OS text that would need its own redaction
  pass. Without it an agent read `status: failed` and had to guess between a vanished source, a full disk, and a
  permission refusal, which decide completely different next moves.

A transfer holding a file whose length shows only at its end (a single `.gz`) reads as the progress readout does: its
status-cache bytes are then its WORK (compressed bytes read), so `progress:` shows `OperationStatus.size_estimate`'s
bytes written against `~` the estimated total (or "written so far" before there's one), the percent and `etaSeconds`
stay on the work, `speed:` is left out (it would be the compressed bytes'), and `sizeIsEstimate: true` rides the row
until the size is exact. Backend: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A source of unknown
length". Pinned by `resource_operations_tests.rs::a_size_estimate_reads_as_the_bytes_written_and_says_so`.

A RUNNING row also carries `waitingOn` — `moving`, `paused`, `destination`, `source`, `conflict`, or `unknown` — plus
`stillForSeconds` and `inFlight` when those carry a finding (a zero of either is what a healthy transfer or a table-less
backend always reports, so rendering them would read as a measurement). It comes from `OperationStatus.activity`,
classified live at read time by the ONE classifier the `write-progress` event stream also uses
(`crates/cmdr-operations/DETAILS.md` § "Naming a wait"), so a poller and a subscriber can't disagree. This is what
separates a slow copy from a wedged mount from a transfer parked on a question (`conflict`, whichever `pending…:` block
names it): `status: running` alone reads the same for all three, and `unknown` keeps the wedge shape — nothing moving,
nothing explaining it, the only one worth escalating on — from hiding among the waits that DO have a reason. Absent when
the backend can't classify itself (a local copy keeps no in-flight table), which reads as "can't tell" and never as a
stand-in `moving`.

A running or paused copy, move, or compress also carries `activeFolders:`, which answers "where is it?" past the one
`currentFile`: each folder holding a file in flight (`folder:`, its path relative to the selection, or `(top level)`),
that folder's own `progress:` (the operation line's shape, so "47/60 files" reads alike), and its `files:` in flight
with their bytes. It reads the live transfer tree through the same `transfer_trees().view` the progress dialog uses,
asking `TransferTreeViewRequest::following_the_work()` (the window from the topmost active row, `MAX_LIMIT` rows, with
`ancestors` naming the folders above it), and walks the rows with a by-depth stack to give each active file its folder
path (`active_folders_yaml`, `resources/operations.rs`). Capped at eight files so a parallel SMB copy can't flood a
resource read constantly; the rest count into `moreActiveFiles`, a floor (`≥`) when the window stopped before the tree's
end. Absent while the tree isn't built (queued, scanning), between files, and for operations that build none (delete,
trash, archive edits). Names render VERBATIM, like `pendingConflict:`: a redacted `<dir>/<file>.jpg` can't tell an agent
where the work is, and these are relative names of the user's own selection, which `panes:` already lists by name.

A row parked on a Stop-mode name clash also carries a `pendingConflict:` block — `conflictId`, source, destination, both
sizes (`unknown` when the backend couldn't read one, ❌ never a `0` an agent would compare against; `≥` for a folder the
drive index has counted only part of), `destinationIsNewer`, `destinationIsLookAlike` (the destination holds the name in
another Unicode spelling, so the two paths can print identically; an overwrite replaces that entry), and a pointer at
`resolve_conflict`. It comes from `Operations::pending_write_conflict`, i.e. the conflict slot's own armed question,
because `write-conflict` is a broadcast and only reaches whoever was listening. Without it a parked operation reads as
`running` with counters that never move and no way to learn why. Its two paths are rendered VERBATIM, like the rest of
the row: `redact_line` would leave `<file>.txt`, and a clash an agent can't name is one it can't answer — while the same
read already lists that directory by name in `panes:`. A row whose queued operation found some of its sources gone when
admitted carries a `pendingSourcesGone:` block instead (`goneCount`, `totalCount`, the first few gone paths verbatim for
the same reason, and a pointer at the `queue` tool's `continue_without_gone` or `cancel`); it comes from
`Operations::pending_sources_gone` (`crates/cmdr-operations/DETAILS.md` § "Sources that left while an operation
queued"). A move parked before any byte moves on its Locked items carries a `pendingLockedSources:` block
(`lockedCount`, the first few Locked paths verbatim, and a pointer at `queue_move_locked`, or the `queue` tool's
`skip_locked` or `cancel`), from `Operations::pending_locked_sources` (`crates/cmdr-operations/DETAILS.md` § "Moving
Locked items"). A person's compress parked on an archive Cmdr couldn't open carries `pendingUnopenableArchive:`
(`archive`, `limit`, `max`), whose `answerWith` says that only the person can say yes: a caller can cancel it. This is
the discovery surface for the `queue` and `resolve_conflict` tools. A completed or cancelled op leaves both sources
immediately (removal-on-terminal), so its outcome lives only in the terminal-ops ring (below); a FAILED op is retained
by the manager until the user dismisses it, so it keeps appearing here as a `failed` row
(`crates/cmdr-operations/DETAILS.md` § "Retained failures"). (Renamed from `transfers:`; a deliberate wire break.)

- `cmdr://indexing`: Per-volume drive indexing status in plain text (`resources/indexing.rs`). Default: one summary
  block per known (registered) volume — freshness (`fresh`/`scanning`/`stale`/`off`), current phase, live scan progress
  (counts + percent + ETA while scanning), the `overall:` line (the drive row's whole-run "~X left": during the walk,
  this step's elapsed extrapolation plus the crate's remembered `left_after_find_files_ms`; past it, the remembered
  remainder alone, since the status carries no live progress for the active step; "no estimate" when a step ahead has no
  history; nothing for a phased first index), a step checklist while scanning, DB entry/dir counts + file size, and the
  last completed scan. `?volume=<id>` adds a deep debug view for one volume (watcher / live-event stats, DB internals,
  and the phase timeline with triggers); an unknown id returns an honest "no index found". The builders
  (`build_indexing_text` / `build_volume_debug_text`) are pure over an injected `VolumeIndexingSnapshot` (the
  `transfers.rs` snapshot-then-format precedent, `now_unix_s` injected), so formatting is unit-tested without a live
  index; `snapshot_indexing` / `snapshot_volume_indexing` do the reads via `get_volume_index_status` +
  `get_debug_status` (freshness is never re-derived). Volumes come from `all_registered_volume_ids` (root first, then
  sorted). The `?volume=` debug view also carries the guard-activation counters: verification's two teeth
  (`verify_declined_dirs`, `verify_truncated_dirs`) and the reconcile cost budget (`reconcile_budget_subtrees`,
  `reconcile_budget_skipped_dirs`, see `indexing/DETAILS.md` § "The reconcile cost budget"). Those count how often a
  guard FIRED, which nothing else can report. "How common are enormous directories?" is a different question, answered
  by a SQL query over an existing index instead (`indexing/DETAILS.md` § "How to measure pathological directories").
- `cmdr://importance`: Folder-importance scores in plain text (`resources/importance.rs`; which store holds a queried
  folder: `resources/importance/places.rs`), **offline-capable** — the per-volume `importance.db` stores outlive their
  volume's mount, so this answers about unmounted drives (the importance subsystem's headline). Four query modes:
  `?path=<abs-path>` (one folder's `WeightLookup` — Scored with score and `why`, Floored with the typed reason, or
  Unscored), `?top=<n>&volume=<id>` (top-N by score, volume optional ⇒ merged across all scored volumes, `n` capped at
  500), `?threshold=<f>` (folders whose score as shown is ≥ `f`, capped at 100 rows with a truncation note — a low
  threshold can match every scored folder), both ranked modes taking `&under=<path>` (`path` and `under` pass the
  agent's path door first, `typed_query`: `~` expands to the app path of home, a `..` is the volume's answer; with
  `&volume=` naming a store other than `root`, `under` is that store's share-relative path instead, read lexically as
  POSIX with a `..` or `~` refused, since the volume may be offline and the boot disk must not answer it; only that
  folder and below, read through `ImportanceIndex::top_under`'s index-served range), and no query (a usage summary plus
  a per-volume overview: id, kind, generation, folder count, so a blind first read teaches the syntax). Every read goes
  through `ImportanceIndex` (never raw SQLite — the subsystem's consumer-entry-point invariant); scored volumes are
  enumerated from the `importance-{id}.db` files on disk via `read::scored_volume_ids` (MTP is never background-scored,
  so it never appears). The `build_*` builders are pure over the snapshot + an injected `now_secs` (the `indexing.rs`
  snapshot-then-format precedent), so formatting is unit-tested without a live app; `why` opens the index with the
  volume kind's `signal_availability` mask so it weighs the signals as the stored score did (SMB drops Spotlight
  `last_used`). A missing DB reads as empty / unscored, never an error. The resource speaks app paths for the boot disk
  (`BootDisk`: on Windows its store's `/Users/…` is `C:/Users/…` in the query and the answer, and an `under` with that
  drive letter reads that disk alone) and each other store's own path space (volume-relative). A `?path=`, or an `under`
  with no `volume`, on a connected drive or share (`/Volumes/backup/photos`, `E:/photos`) reads that volume's store
  alone (`on_another_disk`, over the same resolver as the tools); any other `?path=` is looked up in every scored
  volume, so a store's own `/documents` still answers, an offline one's too. The agent's importance tools always place a
  call on ONE volume and translate app paths at their own seam (`snapshot_path_on`, `RankedScope.among`;
  `crates/cmdr-tools/DETAILS.md` § The location contract).
  - **Ranked rows fold near-duplicates and say why** (`collapse_descendants`, `why_text`; shared with the agent's
    `important_folders`). A row folds into a kept ancestor on the same volume unless it scores `CLEARLY_HIGHER` (0.05)
    above it, so a project's members and the projects of a "folder of projects" (which scored within 0.01 of its best
    project on the live root volume, 2026-10-26) become one row with a `folded` count instead of filling the list. Some
    folders never absorb, so their children keep rows: the `under` folder (asking under it means listing its children),
    and `$HOME`, its ancestors, and a volume root (else `~` at 0.50 swallowed `Documents` at 0.51). The read window
    starts at `COLLAPSE_OVERFETCH` (8×) rows per wanted row and grows by that factor until folding leaves enough rows,
    capped at `MAX_FOLD_WINDOW` (20,000 per volume): on the live root volume 153 of the top 160 rows sat under one
    folder of projects. `folded` counts only within the window, so it's a lower bound, and `why` is phrased only for the
    rows returned. `why` is the top three signals that added points, in a few words each
    (`projectRoot, changed today, holds projects`), dropping the constant visibility term, a neutral class, and the two
    signals about the person (how often they open the folder, and when they last did): no agent gets those
    (`docs/security.md` § Folder-importance visit signal). `?path=` says the same `why` and ❌ never the scorer's
    numbers, since a score minus its other parts is the visit count. For the same reason a score reads with ONE decimal
    in the views and the tools (`agent_score`): each visit up to ten adds a hundredth, and an agent can read everything
    else the score is made of. ❌ Never compare a threshold with the exact score, or a caller finds it digit by digit;
    only the rows' order goes by it.
- `cmdr://settings`: All settings with current values, defaults, types, constraints, `mcpSettable`, and `mcpAskFree`,
  plus the shortcuts. Fetched via round-trip to the frontend (`mcp-get-all-settings` event), which is why a wake can
  answer `windowSilent`. What it masks: `apps/desktop/src/lib/settings/DETAILS.md` § What the settings resource shows.
- `cmdr://logs`: Tail of the live `cmdr.log` file. A path that ends at a folder reads as a bare `<dir>` here and in
  `recentErrors` (`without_folders`, § "A folder in the log is only a folder"). Query:
  `?since=<iso>&filter=<substring>&limit=<n>`. `limit` defaults to 100, capped at 1000; `filter` is a case-sensitive
  substring match (no regex dep); `since` drops lines whose ISO-8601 timestamp prefix is ≤ the given value (lines
  without a timestamp prefix, like a Rust panic, are kept). Reads the last ~5 MB of the file from the end so a 50 MB
  rotated log doesn't blow up MCP memory. Returns oldest-first. **Each returned line is run through unsalted
  `redact::redact_line`** (in the pure, unit-tested `select_log_lines` helper). It runs the same policy as uploaded
  crash/error reports (complete remote references, structured identities, derived IDs, external-text fields capped at
  200 chars) with bare tokens instead of report-local ones; `apps/desktop/src-tauri/src/redact/DETAILS.md`. The `filter`
  substring matches against the REDACTED line, never the raw one: matching raw text would let a caller probe whether a
  path appears in the log by watching the line count. So `select_log_lines` walks the window newest-first, redacts each
  line, tests the filter, and stops at `limit` matches. A filter on a raw path or name matches nothing; an agent that
  needs one reads the log file itself (`docs/tooling/logging.md`). **The whole window passes `refuse_private_key_text`
  first** (`log_lines_of_window`), since a `limit` or a `since` could pick a key's body and leave its armor behind; a
  hit answers typed `refusal: protected`, lands in the security log as `cmdr_logs`, and holds until the log moves on.

## The `read_resource` tool

`read_tool.rs`, `Access::Read`, `load: Deferred`: how the agent, which has no `resources/read`, follows a `cmdr://`. It
calls the same `read_resource` function, so the text is byte-identical
(`the_tool_and_resources_read_give_the_same_string`), and adds only a bound:
`{ uri, text, truncated, returnedChars, totalChars, nextOffset? }`, cut to `MAX_TOOL_RESULT_TOKENS` as the result's JSON
will cost it, on a whole line where one fits. `offset` is characters, and `nextOffset` is what to pass.

**Decision: `offset`, on top of the design's `read_resource(uri)`.** `cmdr://settings` alone runs past one result, so a
cut with no way on would leave a setting the agent can't reach. A paging parameter works for every view without teaching
each builder a query.

`ResourceError` is the typed answer both callers share: `UnknownUri` (`data.refusal: unknownResource`), `Protected`,
`WindowSilent` (`data.refusal: windowSilent`), and `Unavailable`, a store or file that isn't there. All keep JSON-RPC's
invalid-params code, as `resources/read` always answered.

## Under a grant (`granted.rs`)

`read_resource_as(app, ctx, uri)` is the one way in, for the tool and for an outside client's `resources/read`: it asks
`admit`, then gives a caller with a scope the views below and everyone else the whole ones. `GrantedViews` is the judge
(`app_state` and `await` ask it too): a place counts where it physically is, through the path door's own walk
(`crates/cmdr-tools/DETAILS.md` § Scopes).

- **A view is put together from judged parts, ❌ never cut out of the whole one**, so a section added to `cmdr://state`
  stays out until it has an arm in `granted.rs`, and a new `cmdr://` view is an unknown one.
- **What's missing never says so.** The state opens with one fixed line that it holds only what was given, whatever was
  left out. ❌ No count of rows dropped, no gap in the tab numbers.
- **`cmdr://state`**: a pane outside is `path: outsideGrant` with the tabs that are inside, and reads the same whatever
  it shows. A pane inside keeps its rows, minus every folder's recursive size, what a link leads to, and, for an entry
  that's outside itself, all but its name and kind. In an order by anything but the name, the rows with facts left out
  come last, with row numbers of their own and no `rowRevision`: where such a row stands says how its size or date
  compares. The links do in every order, since one that leads to a folder stands among the folders. Where the window
  holds only part of such a folder, the row under the cursor is the only one listed: how many rows of the caller's own
  fit in that part says where the others stand. `list_pane_files` has them all. No `generation:` (it moves with every
  pane), no volume's space (it counts what's outside), no mount trouble. Volumes, favorites, listings, and viewers are
  filtered by place, and a volume that's away shows when the grant covers it, such as a saved server to connect;
  operations by who started them. No `recentErrors`: its ring is everybody's, so which ones are still in it tells how
  many came after them.
- **An open dialog is said by its kind, whoever opened it** (David, 2026-12-25: an agent should know the state of the
  app), `agent-grant` and `tool-ask` included. What one is about is said only where that's inside: the file a viewer
  shows, the archive that asks for its password. The viewers of files outside come after the ones that are named.
- **`cmdr://importance`**: a folder outside, or one above a folder the grant leaves out, is dropped before folding and
  counting, since a score sums up what's below. The read goes on past the dropped ones (`first_kept`), so any number of
  them takes no room from what's inside. `?path=` on a folder like that answers `status: notShown`, and one outside
  refuses `outsideGrant`. No generation and no totals.
- **`cmdr://indexing`**: volumes with something inside, as an outline without entry counts. One outside reads like one
  with no index.
- **`cmdr://settings`**: only the types that can't hold a path (`boolean`, `number`, `enum`, `duration`). ❗ By type, ❌
  never by looking at a value: which ones are missing would then say what's in them.
- **`cmdr://logs`** refuses `unscopedTool`: a line can name a place a refusal kept quiet about.
- **`cmdr://dialogs/available`**, the dialogs an agent can use, leaves out `agent-grant` and `tool-ask`, the person's
  own.

## Decisions

### Why YAML over JSON for resources?

LLMs consume resources, not machines. YAML is 30-40% smaller and more readable. The `cmdr://state` resource is optimized
for LLM token usage, not parsing speed.

### What renders verbatim

Decision: the user's own paths and names in `cmdr://state` render VERBATIM: panes (`path:`, `files:`), `volumes:`
(`mountPath:`), `listings:`, `favorites:`, and every `operations:` field (`source:` / `destination:` summaries,
`currentFile:`, `pendingConflict:`, `pendingSourcesGone:`, `pendingLockedSources:`, `activeFolders:`). Why (David's
call, 2026-10-14): an agent connected here is trusted with read-only access, and it exists to serve the user, who asks
it about their files ("what is Cmdr copying right now?"). A redacted `$HOME/Documents/<file>.pdf` answers nothing, and
it protects nothing either, since the same read lists those directories by name. The two summaries are the names the
queue window already shows the user (`crates/cmdr-operations/src/summary.rs`: filenames, `N items`, volume names), not
raw remote URIs. What stays redacted, through unsalted `redact::redact_line`: raw diagnostic text, i.e. `recentErrors`
(`path`, `message`) and `cmdr://logs` lines. That text can carry SMB URIs, credentials, and identities the user never
saw rendered, and an agent reads it to diagnose, not to name things. `resource_operations_tests.rs` anchors the verbatim
summaries and `currentFile`. One exception in the panes: a path or name holding an escape (bytes no text spells) shows
each escape as U+FFFD and says `unaddressable: true` (`path:`, the cursor's `name:`) or `[unaddressable]` (a file line,
a tab), since an agent can't name it back (`crates/cmdr-tools/DETAILS.md` § "An agent's path";
`an_escaped_pane_reads_shown_and_marked_unaddressable`).

### A folder in the log is only a folder

**Decision: in `cmdr://logs` and `recentErrors`, a path that ends at a folder reads `<dir>`, whole** (`without_folders`,
over the redacted line). **Why**: opening a folder logs its path, so a name would let an agent count and date someone's
visits to it, which `docs/security.md` § Folder-importance visit signal promises no agent gets. Keeping what the
redactor left isn't enough: `/Volumes/<volume>` is the one connected drive, `$HOME/Library/CloudStorage/<dir>` the one
cloud folder. It goes by the path's shape, ❌ never by which code wrote the line, so a new line is covered. An
`entries=` count on such a line keeps its number of digits only, since an agent can list the folders and match it.

What an agent needs to diagnose stays: a path to a file with the folders around it, a server's address by itself, web
addresses, error codes, timings, and volume ids. What it loses is WHICH folder a line is about; `cmdr://state` names the
folders that are open, and the user names the one they ask about.

Two gaps, accepted: an unmarked folder with an extension-like ending (`old.git`) reads `<file>.git`, so a site that logs
an opened folder marks it as one (`LogPrivate::dir_path`, `{loadPath}` in the frontend), and `without_folders` can't
know a relative name that isn't under a path key.

## Gotchas

### Every platform's `volumes:` reads the one shared listing

`resources/volumes.rs::snapshot_volumes` runs `volume_listing::list_with_timeout` (2 s) on macOS, Windows, and Linux
alike, then appends the synthetic `Network` root, and ❌ no platform gets a branch of its own. Windows and then Linux
(#1263) each once listed a hardcoded `root` (plus, on Linux, its own MTP block), so an agent saw no external drive,
share, or `Servers` row while the switcher listed them all. Anchors:
`every_drive_the_switcher_lists_is_a_volume_the_agent_sees` (Windows) and
`every_volume_the_linux_switcher_lists_is_a_volume_the_agent_sees` (Linux). A row's `mountPath` and its path-routed
index status key off `path_grammar::is_local_path` in the host flavor, so `C:/` and `//server/share/` count as mount
points the way `/Volumes/X` does. `kind` asks each arm's `volumes::is_smb_fs_type` / `is_network_fs_type`
(`crates/cmdr-volumes/src/discovery/platform/mod.rs`). ❗ A GVFS SMB share's row carries no `fs_type` (GVFS serves every
share through one FUSE mount, `crates/cmdr-volumes/src/discovery/platform/linux/network_mounts.rs`), so until it's
upgraded to a direct session it reads `kind: local`, while the switcher, which also reads the row's `network` category,
tints it SMB.

### View mode affects resource detail

`cmdr://state` shows file details differently based on view mode:

- Full mode: all file info inline (`i:42 f package.json 1.2K 2025-01-10`)
- Brief mode: only cursor file gets details, rest are just names (`i:42 f package.json`)

This prevents overwhelming agents with data they can't see in the UI.

### Directory sizes say how much they're worth

A directory's recursive size is a claim of varying strength, and `cmdr://state` renders the same distinctions the file
list does (`resources/mod.rs`: `recursive_size_text`, `on_disk_marker`; the model itself is
`crates/cmdr-index/src/indexing/writer/DETAILS.md` § "Honest sizes"):

- **`≥4 GB`** — the indexer hasn't finished covering the subtree, so this is a SETTLED LOWER BOUND, not a total. Same
  `≥` glyph as the UI's `LOWER_BOUND_GLYPH`.
- **`~4 GB`** — the number is still moving, so it has no floor to promise (see below). Wins over `≥`.
- **no size at all** — incomplete AND nothing known below yet. `≥0 B` would read as a measurement; the UI shows its
  `<dir>` placeholder for the same reason.
- **`[size-unsettled]`** — the number can still move: a walk is on this dir, above it, or below it (the roll-up repairs
  ancestors), the volume is aggregating, or its own writes are in flight. The "size updating" hourglass, verbatim. A
  status, so it shows with or without details.
- **`[size-stale]`** — exact, but computed at an older volume epoch.
- **`(1 GB on disk)`** — the allocated-blocks total (`recursivePhysicalSize`), included only when it diverges from the
  logical total by BOTH ≥50% relative and ≥200 MB absolute. The threshold is `cmdr_fs::entry::on_disk_differs`, the same
  answer the UI reads off `shownSize.onDiskDiffers`, so the two surfaces never disagree about which folders are worth a
  second look; below it the second number is pure tokens.

**Gotcha**: on-disk counts every hard link and every APFS clone in full, so it is NOT "what deleting this would free". A
`target/` dir with rustc's hard-linked codegen objects, or an APFS-cloned worktree, reports the same bytes twice over.
Deduplicating needs `DISTINCT inode` over the subtree, which doesn't roll up into `dir_stats` the way a sum does.

**Motion outranks coverage, and that's why `~` exists.** `≥` claims a floor, and that claim is derived from unscanned
subtrees alone. It cannot express the opposite error: an index entry for a subtree that's already GONE, where the truth
is far lower. A running walk is busy correcting exactly that, which is how `.claude` once read `≥422 GB` on its way down
to 56 KB (2026-09-07). So while a total moves it wears `~` (approximate, direction unknown) and `≥` waits its turn. The
flags stay separate on the wire, so an agent that wants to know which uncertainty it has still can.

The UI resolves the same collision by dropping its `≥` and leaving the hourglass to speak (`views/full-list-utils.ts` §
`getDirSizeDisplayState`): there a third glyph would compete with the hourglass in a dense column. **Same rule,
different symbol** — don't "unify" them by putting `~` in the Size column or by dropping the qualifier here.

**Why this is sharper for agents than for people**: someone watching a folder mid-scan sees the hourglass and waits. An
agent reads the number and acts on it, so an uncounted total presented as settled becomes a confident wrong answer (a
129 GB tree reported as 28.8 GB).

**Gotcha — `[size-unsettled]` is only as good as its INPUT.** The frontend computes the whole answer
(`pane-mcp-sync.svelte.ts`'s `inFluxAnswerFor`) and pushes it as `recursiveSizeUpdating`; this file only renders it.
Mirroring the raw per-folder `recursiveSizePending` field instead calls a folder settled through the entire walk that is
rewriting it, which is precisely when its number is furthest from the truth. Pushes are triggered (navigation,
selection, `listing-index-sizes-changed`), not subscribed, so the marker tracks a storm because the storm itself keeps
re-pushing.

### The `sort:` line, and the `relevance` value

Every pane block carries `sort: "<field>:<order>"`, where `field` is one of `name`, `ext`, `size`, `modified`,
`created`, `added`, or **`relevance`**, and `order` is `asc` or `desc`.

`relevance` belongs to a **search-results pane showing the search engine's ranked order**, which is the state such a
pane opens in and returns to after a third click on its active column header. It says the rows are best-match-first,
which is a real order and the one thing the six column names can't express. A user can sort that pane by column like any
other, and then it reports that column instead. What the pane is in, and why the tab's own sort is not the answer:
`apps/desktop/src/lib/search/DETAILS.md` § "The snapshot pane's row order".

❗ Both halves are pushed explicitly by the frontend (`pane-mcp-sync.svelte.ts`). The builder's empty-field fallback to
`name:asc` therefore describes only a `PaneState` no pane ever pushed; ❌ don't lean on it to stand in for a real pane's
order, which is how a ranked result set used to come out claiming it was sorted by name.

The `sort` TOOL still takes only the six column names. An agent puts a search-results pane back into its ranked order by
re-opening the snapshot, not by asking for `relevance`.

**`sortFallback:`** follows `sort:` only when the rows follow another column than the one asked for: a date the location
doesn't record (a USB stick, a share, a search pane) sorts by Modified, while `sort:` keeps the request
(`crates/cmdr-listing/DETAILS.md` § "Requested and effective sort"). A detailed row line adds the date its pane's list
shows when that's Created or Added (`created:<stamp>` / `added:<stamp>`), and only that one: a local folder records all
three, and the Modified date is already on every line. That date is the pane's pushed `displayedDate`, the frontend's
`displayedDateColumn` answer; ❌ don't re-derive it here from `sortField` / `sortFallback`, or MCP and the list can
disagree. Every row date is a local stamp with its offset (`zone::format_local_datetime`, the format rule in
`crates/cmdr-tools/DETAILS.md` § "Numbers arrive already spoken"): the frontend pushes seconds and this builder formats
them.

### Pane state includes pagination

Large directories (50k+ files) are paginated. The `totalFiles`, `loadedStart`, `loadedEnd` fields indicate what's
currently loaded. Agents use `scroll_to` (`index` plus the `rowRevision` they read) to load different regions.

### Resources don't require initialization

Unlike tools (which need a session via `initialize`), resources can be read immediately after server start. This is by
design for debugging with curl.

### Settings are fetched on-demand, not synced

The `cmdr://settings` resource and `set_setting` tool both use round-trips to the main window frontend. This means
settings are always fetched fresh from the source of truth, rather than being synced to a Rust-side store. The tradeoff
is a ~5s timeout if the frontend is unresponsive, but this avoids stale state issues.

## Ordinary resources share the report redaction policy, with bare tokens

The ordinary MCP resources use unsalted `redact::redact_line`: the same policy uploaded crash/error reports get
(complete remote references, structured identities, derived IDs), with bare tokens in place of report-local ones. The
builder seams for logs, operations, and recent listing failures pin the output. The canonical policy and rationale live
in `apps/desktop/src-tauri/src/redact/DETAILS.md` § "Decision: one policy; the context only salts tokens".

## Favorites aren't volumes, in `cmdr://state` too

Decision (#749): `cmdr://state`'s `volumes:` lists volumes only; favorites ride their own `favorites:` section, which
already listed every one of them. As `volumes:` rows they read as `kind: local` (the Pixel's MTP storage, saved as a
favorite, included), so an AI client met each favorite twice and one phone as a local disk. The change is a contract
change for outside clients, deliberately: every other `volumes:` row renders byte for byte as before (`mountPath`
included). The mechanism and its test: the `cmdr://state` entry in `DETAILS.md` § "The module".
