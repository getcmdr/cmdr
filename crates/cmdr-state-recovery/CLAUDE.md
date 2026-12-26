# cmdr-state-recovery

When Cmdr can't read one of its own state files, it keeps a copy, starts that state fresh, and tells the person once
(#461, the CRA's Annex I Part I (2)(f) "report on corruptions"). No `tauri` and no app: a `RecoveryHost` hears about it.
The app's half (security log, events, the plugin stores' check): `apps/desktop/src-tauri/src/state_recovery/CLAUDE.md`.

## Module map (`src/`)

- `lib.rs`: `set_aside` (rename to `<name>.broken-<local stamp>`, keep the newest three, report), `report` (one word to
  the host plus one queued `StateRecovery`), the queue (`take_queued`), and the test capture
  (`testing::capture_recoveries`, `testing::kept_copies`).
- `host.rs`: `RecoveryHost`, the four things the app hears, and `StateFile`, which file it was.
- `state_file.rs`: `read_state_file` / `write_state_file`, the pair Cmdr's own JSON stores read and write through, and
  `lenient_entries`, the per-entry list reader.
- `unsaved.rs`: `save_list`, the write a list the person built goes through (favorites, both preset stores, every
  saved-server and trust list); a person's change that doesn't land stays pending until a later save or "Try again"
  (`retry`) lands (#1502).
- `person_list.rs`: `PersonList`, what the person knows in each list, and the diff that names changes.

## Must-knows

- **Every store that starts fresh goes through `set_aside`**, ❌ never a bare rename or delete: that's what keeps the
  copy, the record, and the notice in step. What deliberately stays on a plain default: the app's
  `state_recovery/DETAILS.md` § Per store.
- **A file that's there but didn't load is never saved over.** A JSON store reads with `read_state_file` and writes with
  `write_state_file`, ❌ never `fs::read` + `unwrap_or_default` + `durable_write_json`: unreadable (mode 000, `EIO`,
  non-UTF-8) counts as broken, and when the set-aside fails the path is held and every write refuses
  (`StateWriteError::NotLoaded`) until a read succeeds.
- **A list the person built writes through `unsaved::save_list`**, ❌ never `write_state_file` plus a log line. The
  notice is the ONE place the failure reaches the person, so ❌ don't also surface it from an IPC command.
- **`PersonList::person_entries` leaves out what Cmdr changes by itself** (connect times): anything in it raises the
  notice. Lists Cmdr seeds go through `save_seeded_list`.
- ❌ **Never remove a `.json.tmp` in a read**: it's a running save's until the rename. Launch sweeps them
  (`sweep_leftover_temps`).
- **A single invalid VALUE isn't a recovery.** Only a file that doesn't parse at all (or carries an unknown schema
  version) is; a wrong value inside a good file stays the store's to drop with a log warning.
- **Once means the queue drains.** The main window takes everything at start and on each nudge; ❌ don't make the nudge
  carry the recovery, or a race between the two shows it twice.
- **`StateFile`'s tokens are the security log's file format**, and cross IPC. ❌ Never rename one.
- ❌ Never a path to the host (only the `StateFile`); the path is the notice's alone.
- **A doc line on a type that crosses IPC reaches `bindings.ts`**, so some say `expect(missing_docs)`.
- **The public surface is capped** (`index-crate-isolation`): a new name is argued in `DETAILS.md` first.

Flow and decisions: `DETAILS.md`. Read it before any non-trivial work here.
