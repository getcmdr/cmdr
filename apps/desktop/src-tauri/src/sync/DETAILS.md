# Synchronize folders host: details

The comparison, plan, guards, presets' list rules, and grid are `crates/cmdr-sync/DETAILS.md`; the run (its steps,
per-item re-check, queue row, progress) is the write engine's (`crates/cmdr-operations`). This doc covers what the app
adds between them.

## Data flow

1. `sync_open` resolves each side through the volume manager (`session::resolve_sides`: the volume that lists the
   folder, an archive's when one serves it, and the route), refuses roots where one is or holds the other
   (`RootsOverlap`, `facts::roots_overlap`), and opens a session, recording its proposal when an agent or client opened
   the dialog (§ Who a run credits). It answers the id at once; the walk runs on and sends `SyncWalkProgress`.
2. `sync_wait_ready` waits for the job and answers `SyncReady`: the grid's size and counts and the review.
3. The grid (`sync_get_rows`, `sync_set_expanded`, `sync_set_filters`) and actions (`sync_set_action`,
   `sync_reset_action`) work on the comparison in memory. A pick may go past the mode's promise (below).
4. `sync_set_options` re-walks, re-classifies, or re-plans (below); `sync_compare_contents` settles every
   `ContentPending` pair, sending `SyncContentProgress`.
5. `sync_summary` is the confirmation (`SyncReview`); `sync_start` checks the guards again, binds the sources, and hands
   a `SyncRun` to `Operations::start_sync`. From there the run is an ordinary operation.

## Sessions

`session.rs` (contract: its module docs).

- **A job runs outside the session's lock** and swaps its `Compared` (trees, rows, view) in when it lands, so the grid
  stays readable while a re-walk runs and a cancel costs nothing already shown. Readiness is a `watch` channel carrying
  the job's sequence number and outcome; a command that started a job waits for that number, not for "idle".
- **Decision/Why the work is spawned, not awaited in the command**: Tauri drops a command's future when the webview
  goes, and the walk's reads must never be dropped mid-flight (`crates/cmdr-sync/DETAILS.md` § "The walk"). The task
  lives on Tauri's runtime (`app.rs`, the same `LazyLock` shape as `multi_rename/DETAILS.md` § "The app's engine").
- **What `set_options` redoes**: a change to Subfolders or hidden files (or no comparison yet) re-walks; another option
  re-classifies the trees in hand off the async workers (`spawn_blocking`); a mode alone re-plans in place, keeping the
  person's changes (`replan_keeping_changes`; a re-walk or re-classify builds new rows, so it can't). Every plan is
  followed by `reserve_set_aside` and a view refresh. The show filters survive a re-compare; row ids don't (a new view).
- **Decision/Why a comparison generation**: a row id is its pair's index, which a re-walk, a re-classify, or a re-plan
  makes mean another row (or another plan). Every landed comparison and every mode change bumps the session's
  generation; `SyncReady` and each `SyncRowsPage` carry it, and every row-taking command (`sync_set_action`,
  `sync_reset_action`, `sync_set_expanded`) names the generation its id came from. A stale one answers `StaleRows`,
  ❌ never acts on whatever row now has that index. The content pass keeps the generation: it settles verdicts in
  place, and ids keep naming the same pairs.
- **A pick never changes the mode** (`session_action.rs`; the rule is `crates/cmdr-sync/DETAILS.md` § "Picking across
  modes"). It lands through `plan::set_action` and answers the visible rows to redraw (the row, its subtree, and any
  folder a copy pulled). One past the mode's promise shows in the next review as its `modeDeviation` warning, which the
  dialog also wears on the Mode control.
- **A window's rows carry their choices** (`SyncRow::choices`, what a click on the arrow cycles through); the session
  makes a reserved row's (`.cmdr-sync`) its own action alone, since `set_action` refuses it.
- **At most `MAX_SESSIONS` (four)**: the dialog is modal, so one is the norm; the spare cover a reopen while the last
  close is in flight. Opening past the cap closes the oldest and cancels its job. The main window's close ends all
  (`app_lifecycle.rs`).
- **The content pass keeps what it settled when cancelled**, and refreshes the grid before each progress event (at most
  every 250 ms), so a window asked for after an event shows the settled rows.

## The review

`review` reads each side's facts now (`facts.rs`) and the settings as given, then runs `plan::summarize` and
`guards::check`. The answer is remembered as the one the frontend shows (every `SyncReady` and `sync_summary`). It
names its plan (`planRevision`, below). Decision/Why read at each review, not at open: the guards exist to catch the world changing under a
plan (a share that went read-only, a drive swapped), and the confirmation is the last look the person gets.

- **Writable**: `Volume` write access with a five-second wait. A slow answer counts as writable: the engine asks again
  at the start and refuses then, so a slow answer costs a later refusal, never a write.
- **Where deletes go** (`SyncDeleteVia`): the OS trash on a volume with a local path (the rule the engine's start
  refuses by); elsewhere `sync.noTrashTarget` picks deleting for good or setting aside into the dated folder. A set-aside
  delete counts in the summary's trash group (it can be taken back) and gets no permanent-delete warning.
- **Decision/Why the start reads the review again and holds it to the one shown**: a trash that went away, a share
  gone read-only, a route, or a setting changed between the review and Start would change where deletes go or what
  the guards say, under a confirmation the person never saw. `start` reads a fresh review (not remembered) and, when it
  isn't the one shown, refuses with `ReviewChanged` carrying it (now remembered as shown); the dialog re-shows the
  review instead of starting.
- **`planRevision` is part of that**: unpick one delete and pick another, and the counts read the same while another
  file goes. `State::plan_revision` is new after every change to what a person could have reviewed: a pick, a reset, a
  re-plan, a re-walk, a re-classify, each pair the content pass settles, the show filters (which only cost the dialog
  one more read). A new writer of the rows sets it too. It's drawn from the store's one counter (`PlanRevisions`), so no
  two sessions share one. Finer than the generation, which only says whether row ids still name the same rows.
- **The plan that runs is the one the guards checked**: `start` reads the drives first, then reviews, compares, and
  drafts under ONE lock (`State::review`, `State::approved`), so no change fits in between.
- **Overlapping roots** (`facts::roots_overlap`): the same volume id, or two volumes with a `local_path()` (one host
  namespace), and one root at or under the other, each as its volume's rows spell it (`Volume::listing_path`: a phone's folder has two spellings), by `AppPath::same_root` and folded names (`fold_name`). Folding on a
  case-sensitive volume refuses two folders that differ only in case: the safe mistake. Refused at open
  (`RootsOverlap`), by the guards (`SideFacts::overlaps_other_root`), and by the engine's start.
- **The removal limit** is `sync.maxRemovalPercent` (`apps/desktop/src-tauri/src/settings/sync.rs`; 100 turns it off). An unknown stored value reads
  as the default, the safer side.

## Deletes past the limit

`TooManyRemovals` is the one refusal a person can answer: the review's switch ("Delete 12 items anyway"), sent as
`sync_start`'s `acceptedRemovalsPlan` (`StartConsent::removals_of_plan`).

- **It names a plan, ❌ never "the limit is off"**: the `planRevision` (§ "The review") of the review it was given on, so
  a word given before a swap, which opens a new session, names nothing after it.
- **What a start answers**: no word, `GuardRefused`. A word for another plan, `ReviewChanged` with the new review. The right word beside any other refusal, `GuardRefused` with all of them
  (`only_the_removal_limit`, an exhaustive match).
- **The session keeps nothing**: each start needs the word again. Who can give it: `sync_start` is the dialog's IPC alone.
  `propose_sync`'s schema has no field for it, `parseSyncAsk` drops one, `Proposal` holds none, and `dialog_confirm`
  doesn't press this dialog.

## From plan to run

`steps.rs` (contract: its module docs).

- **Drafts first, sources bound last.** `draft` turns the rows into copies and deletes with no I/O; `bind_sources` then
  fingerprints each copy's source in its own task. A local source gets a fresh stat held to the walked node (the
  engine's `Local` fingerprint needs the file id and nanosecond time, which a listing doesn't carry); elsewhere the
  walked node itself is the `Remote` fingerprint, so the engine's own re-check compares against the review at no extra
  round trip per file. A copy that changed or left is dropped with its replacement delete and counted
  (`changedSinceComparison`).
- **Decision/Why not copy what's there now**: the person approved a specific file. Copying a newer one they never saw
  over the other side is the silent overwrite the review exists to prevent.
- **Decision/Why a run never deletes recursively** (`crates/cmdr-sync/DETAILS.md` § "Decisions"): every delete row is
  its own step, a file by its route and a folder only once it's empty (the engine removes folders last, deepest
  first, and keeps one that still holds anything). A folder COPY is one recursive step only when `plan::acts_whole`
  says so; otherwise its rows land one by one.
- **Decision/Why a type replacement is ONE unit**: its removal (the old file, or the old folder's rows' deletes and the
  folder itself) and every copy landing in its place carry the replaced path (`replacement`). A file onto a folder
  that can't be emptied whole (a row the person kept, entries the walk left out: `acts_whole` false) is held back with
  its removal, never half-removed, and counted (`heldBack`); so is a copy that would land under an entry of another
  kind that stays, and a replacement with no copy left. A plain delete of a conflict's file side still lands the
  copies beneath it, as a unit. `bind_sources` leaves a unit out whole when any copy into it changed at its source, since
  the engine would take the rest for a complete replacement; it checks each again right before (`crates/cmdr-operations/DETAILS.md` § "Synchronize").
- **No step a plan never makes**: `steps::mode_takes` refuses a write in compare-only and a DEFAULT action outside the
  mode's promise (a planner bug; a person's change may go past it), beside the guards; a draft that meets one counts it
  and the start refuses (`guardRefused`, `ActionOutsideMode`).
- **The set-aside folder** is `.cmdr-sync/deleted/<YYYY-MM-DD HHmmss>` under the side's root, stamped at start in the
  machine's offset: it sorts, reads, and takes no `:` (every filesystem accepts it). `reserve_set_aside` keeps the
  comparison off it, since a mirror would otherwise delete it or move it into itself; a row under it answers
  `setAsideFolder` to `sync_set_action`. Any `.cmdr-sync` folder is reserved, at any depth: syncing the folder above a
  synced one meets that run's folder one level down, and those set-aside files exist only on sides with no trash, so a
  mirror's delete there would be permanent.
- **Decision/Why a copy lands under the target's names** (`steps::landing_rel_path`, the step's `landing_rel_path`):
  rows pair by folded name (case, Unicode form), so `Photos/new.jpg` can sit in a row under the right's `photos/`. The
  landing takes the target's path of the nearest row it holds, then the source's names below that. Under the source's
  spelling, a case-sensitive target (SFTP, Samba) would grow a second `Photos/`, and the next mirror would plan
  deletes of everything in `photos/`. The engine refuses a landing that doesn't fold to `rel_path` name by name, so the
  field can only respell, never redirect. The last name counts too: the engine hands the copy the target's own name for
  each file (`synchronize/start.rs`, `CopyItem::landing_name`). Under the source's, a share macOS mounted (it lists every
  accent decomposed) skipped each changed `café.txt` as "changed since the review", and a server that tells cases apart
  got a second `Notes.txt` beside `notes.txt`. Pinned on real HFS+ and APFS disks by
  `crates/cmdr-operations/src/synchronize/real_image.rs`; `an_overwrite_never_takes_the_planned_files_look_alike`
  (`synchronize/tests.rs`) holds that it lands on the planned file when a look-alike sits beside it.
- **Space**: the run refuses a shortfall (`space_shortfall` default); the engine's `SpaceShortfall` isn't public yet,
  so there's no "copy anyway".

## Presets

`preset_store.rs`: `sync-presets.json` in the app data dir, `_schemaVersion` 1, the same shape as the multi-rename
presets file (two locks never held at once, one durable temp+rename write per change). An unreadable or unknown-version
file is set aside through `state_recovery` (`StateFile::SyncPresets`, its toast `stateRecovery.syncPresets.title`),
never saved over. The list rules (cap, name clash, moves) are `cmdr_sync::presets`.

## Last settings

`last_settings.rs`: `LAST_SETTINGS`, a one-entry `RecentsFile<LastSync>` in `sync-last.json`, the shape of
Multi-rename's `LAST_SPEC` (`multi_rename/DETAILS.md`). It holds `SyncLastSettings`: the mode, the `CompareOptions`,
and the `SyncShowFilters`, never the folders. A field an older file lacks reads as its default; an unreadable file goes
through `state_recovery` (`StateFile::SyncLastSettings`, its toast `stateRecovery.syncLastSettings.title`). When the
dialog reads and saves it: `apps/desktop/src/lib/sync/DETAILS.md` § "Last settings". The type lives here, not in
`cmdr-sync`: only the app keeps the file, and the crate's public surface stays as is.

## IPC

`apps/desktop/src-tauri/src/commands/sync.rs`, every error `SyncError` (typed; the dialog words it). No total deadline: the long work is the
session's own task and each listing and read carries its own stall limit; a frontend that stops waiting calls
`sync_cancel`. The grid commands are `async` though in-memory, since a filter change re-reads every row.

## The agent's tools

`compare_folders` reads through `oneshot.rs` (`compare_once`): the SAME walk (`walk::walk_trees`) and `classify` a dialog
session's job runs, with no session kept, under a time budget (past it: `TimedOut`, never a partial comparison) and the
caller's cancel. The budget races the work's join handle (`cmdr_fs::deadline::race_detached`), ❌ never a timeout
around the work: past it the task is detached and its walk cancelled, so no volume read is dropped mid-flight. A tool shouldn't hold a session: nobody would close it. `propose_sync` only opens the dialog; the shape of
both tools is `crates/cmdr-tools/DETAILS.md` § "Adding a tool".

## Tests

- `session_test`: sessions over real temp dirs: the grid and review, filters, actions and typed refusals, a pick past the
  mode's promise (the mode stays, the review warns), a mode change that keeps the person's changes, option rework, stale row ids, overlapping roots, a start after the review changed, the content pass and its cancel,
  per-side open errors, the guards and both settings, walk progress, and close and eviction.
- `accepted_removals_test`: the person's word for deletes past the limit: right, missing, stale, from another session,
  beside another refusal, for a plan that reads the same, for one that moves while a start asks the drives, from a drive
  that left, and on an agent's proposal; and the small side, which starts unasked unless it would lose every item.
- `run_test`: starts through the write engine on a real disk: a mirror, set-aside deletes, a skipped row, a target or
  source changed after the comparison, a folder holding hidden entries kept, type replacements as units, and a plan
  with nothing to do.
- `apps/desktop/src-tauri/src/tool_cells/actions/compare_test.rs` covers `oneshot.rs` through the tool (counts, budget, cancel).
- `steps_test`: drafting and the set-aside reserve. `preset_store_test`: the file, its envelope, and recovery.
  `last_settings_test`: one entry across a restart, and an older file's missing fields.
- `apps/desktop/src-tauri/src/settings/sync.rs`'s own tests pin the parse defaults.

## Who a run credits

`session_provenance.rs`. `propose_sync` records a `Proposal` in the backend (`SyncSessions::propose`) and puts its id on the dialog's `mcp-sync` payload: who proposed it (`Caller::initiator()`, never a webview's word), both folders, the mode, and the options it named. `sync_open` takes that id (`None` for a person's own dialog) and no initiator, so the webview can only point at a proposal the backend holds. Every session a dialog opens names the same id, so there is no chain to break: a failed open, a preset re-open after the old session closed, and two opens at once all compare against the one proposal (`provenance_test.rs`). `State::credited` answers at `sync_start`: a person's own dialog is `user`, a proposal its proposer's, and `Initiator::after_review` turns Ask Cmdr's into `agentEdited` when the plan now differs: folders or mode against the proposal, options against the proposal for the keys it named and against what the dialog first opened with for the rest (the person's remembered settings fill those), or any row whose action isn't its plan default. It's a diff, ❌ never a touch: a pick put back, or a preset that lands on the proposed plan, is no edit. An outside client's proposal stays `aiClient` whatever changed (#1994's per-agent identity revisits that). An id the backend doesn't hold (evicted past 32, or made up) credits `aiClient`: fail closed, ❌ never the person. Show filters aren't part of the plan. The id is the webview's relay until TC4b seals it (`docs/specs/typed-core-plan.md`).
