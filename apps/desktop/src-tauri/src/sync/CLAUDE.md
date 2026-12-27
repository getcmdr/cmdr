# Synchronize folders: the desktop host

The app's host for ⌥⇧F5 over `crates/cmdr-sync` (its `CLAUDE.md` holds the feature's must-knows: read it first). The run
is the write engine's `Operations::start_sync`; the IPC is `apps/desktop/src-tauri/src/commands/sync.rs`, the frontend wrappers
`apps/desktop/src/lib/tauri-commands/sync.ts`.

## Module map

- `session.rs` the dialog's sessions (`SyncSessions`): the walk, the grid, options, the content pass.
  `session_action.rs` a row's pick; `session_start.rs` the review and the hand-off to
  the engine. `app.rs` the app's one store (`app_sync`) and its Tauri emitter.
- `facts.rs` each side's facts for the guards (writable, trash, route), read at each review. `steps.rs` the plan as the
  engine's `SyncStep`s. `preset_store.rs` `sync-presets.json` (`PRESETS`); `last_settings.rs` `sync-last.json`
  (`LAST_SETTINGS`, the dialog's knobs).
- `error.rs` `SyncError`, `wire.rs` the answers and events. Settings: `apps/desktop/src-tauri/src/settings/sync.rs`.
- `walk.rs` the two-folder walk dialog and tool share. `oneshot.rs` one comparison with no session, for the agent's `compare_folders`.
- Tests: `session_test`, `accepted_removals_test`, `run_test` and `one_drive_link_test` (real disk, through the engine), `steps_test`, `preset_store_test`,
  `last_settings_test`.

## Must-knows

- **One job per session, in its own task on the host's runtime**, ❌ never in a command's future: a dropped future
  drops a read mid-flight (it wedges MTP). Commands await readiness; `sync_cancel` ends the job.
- **A job swaps its answer in at the end.** A cancelled re-walk keeps the comparison that was there, and the options it
  compared with commit only when it lands.
- **The run's sources are bound to what the person reviewed** (`steps::bind_sources`): a copy whose source changed
  since the comparison is left out and counted, ❌ never re-read and copied as it is now.
- **A run never deletes recursively**: one step per delete row, folders only once empty; a type replacement is ONE unit
  (`replacement`). ❌ No whole-folder delete step.
- **Row ids carry a generation** and a start holds the run to the review shown (`StaleRows`, `ReviewChanged`). A pick
  never changes the mode or the generation; a mode change keeps the person's changes (`replan_keeping_changes`).
- **Whatever changes the rows or their actions sets `plan_revision`** (`next_plan_revision`): a person's word for
  deletes past the limit is for that revision alone, ❌ never stored, never a boolean. DETAILS § "Deletes past the limit".
- **A `.cmdr-sync/` folder at any depth is a run's own** (set-aside deletes): `reserve_set_aside` plans it `Nothing`
  after every plan, ❌ never let a mirror act on it (syncing a parent meets one a level down).
- **A copy lands under the names the target has** (`landing_rel_path`): rows pair by folded name, ❌ never land under
  the source's spelling (a second `Photos/` beside `photos/` on a case-sensitive target).
- **Facts and settings are read at each review and start**, ❌ never cached at open: a share that went read-only since
  the walk must be caught. Both settings are `ReadAtUse`, so no applier.
- **The app's test build lifts `MAX_SESSIONS`** (its cells share one store in parallel). ❌ Never the real cap.
- **Wire changes show in `bindings.ts`**: regenerate after touching a crossing type (`apps/desktop/CLAUDE.md`).

Sessions, the review, plan to run, presets: `DETAILS.md`.
