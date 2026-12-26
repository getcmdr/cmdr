# cmdr-state-recovery details

Issue #461. Must-knows in `CLAUDE.md`.

## Why its own crate

Every saved-server list of the network's is read and written through here, so it has to sit below that before the
network can leave the app (#2562, `docs/specs/2562-volumes-out-of-the-app.md`). `cmdr-secrets` needs it too, for a
`credentials.enc` this machine can't open.

**What a host hears** (`RecoveryHost`): a file started fresh, the queue has something, the unsaved lists changed, and a
bug of ours to log as an error. The app installs it as `run()` starts, before anything reads a state file. The queue,
the held paths, and the pending saves are per process, as the files are. **Why the plugin stores' check isn't here**: it
opens `tauri-plugin-store` files, and nothing below the app asks for it.

## The public surface

- Reading and writing: `read_state_file`, `write_state_file`, `lenient_entries`, `StateRead`, `StateWriteError`.
- Recovering: `set_aside`, `StateFile`, `StateRecovery`, `take_queued`, and `sweep_leftover_temps` for the launch.
- The host: `RecoveryHost`, `install`.
- `unsaved` and `person_list`, a module each: the lists a person built, what changed in one, and "Try again".
- `testing` (a feature, off in every shipped build): a thread's own capture, and the kept copies.

## Flow

1. A store finds its file unreadable: it doesn't parse, or it carries a schema version this build doesn't know.
2. It calls `set_aside(path, StateFile::…)`. The file moves to `<name>.broken-YYYY-MM-DDTHHMMSS` (local time; a second
   one in the same second gets `-2`), and all but the newest three copies of that file go.
3. `report` tells the host (`file_recovered`, the app's security log), queues a `StateRecovery { file, kept_copy }`, and
   says there's one to take (`recovery_queued`, the app's `state-recovery-queued` event once a window can hear it).
4. The main window calls `take_state_recoveries` at start and on every nudge, and shows one toast per recovery
   (`apps/desktop/src/lib/state-recovery/`). Taking drains, so a recovery shows once, and a later launch with a healthy
   file finds nothing.

## The unsaved-list notice

Which saves end here: the app's `state_recovery/DETAILS.md` § "A save that doesn't land".

- **It names the change, and only the person's.** When a save doesn't land, `save_list` compares the list on disk with
  the one it meant to write (`person_list.rs`), so no mutator says what it did and none can forget to. One added,
  removed, or changed entry is named; several, or a new order, read as "your changes". Each list's `person_entries`
  leaves out what Cmdr updates by itself, so a connect time or a server saved off the mount table raises nothing: it's
  logged, and the next save carries it. **Why**: three mounts by a test run once raised a notice about "your change",
  and it stood for 13 hours. A file that can't be compared raises the notice without a name.
- **Pending, not lost.** An unsaved change keeps `(path, json)` as the list's pending save; one that lands at the same
  path clears it, since each save writes the whole list. `retry` rewrites the pending JSON under the same lock every
  `save_list` takes (`WRITES`), so it can't land an older list over a newer one that landed meanwhile.
- **`manual-servers.json` has no in-memory mirror, so its reads take the pending JSON first** (`pending_json`). From the
  file alone, the next save would write the list without the change, clear the pending one, and close the notice.
- **State, not a queue.** `get_unsaved_lists` answers what's unsaved now and `unsaved-lists-changed` says to ask again,
  so a later save that lands closes the toast. `serial` goes up when the unsaved change differs, so a toast the person
  closed comes back for a new change and stays closed for the same one. `NotLoaded` offers no "Try again": the path is
  held until a later read succeeds.
- **Leftover temps go at launch, once** (`sweep_leftover_temps_of`, after the instance lock and before anything writes).
  A read that swept them took the temp from under a save running beside it, whose rename then answered `NotFound`.
- **Why a notice and not each command's answer**: about 50 mutators (`remember`, `set_pinned`, `forget`, a preset's
  save) write these lists, most from flows that already closed their dialog, some from background work (a reconnect, a
  trust prompt). One channel covers every caller, and none can forget it.

## Decisions

- **A queue, not an event payload.** Most recoveries happen in `setup()`, before any window listens, so an event alone
  would be lost. The nudge carries nothing; the drain is the one source.
- **Timestamped copies, three kept.** A single rotating `.broken` copy would lose the first copy to the second
  corruption, and the first is often the more telling one. Three bound the disk a file that keeps breaking can use.
- **Its own channel, not `security_notices`.** That module's notices never carry a path; this one has to say where the
  copy went.
- **Set aside even when the file is only unreadable.** An unreadable file may be perfectly healthy (a root-owned copy
  after a `sudo` run), but leaving it in place was what let the next save write the empty store over it (#506, #517).
  The rename needs only the folder's permission, so it works on a mode-000 file, and the copy keeps the bytes.
- **Hold, don't delete, when the rename fails.** Deleting a file nobody could read or move would be the data loss this
  module exists to prevent; a held path costs that store's saves for one session.
- **No `#[serde(other)]` catch-alls on the saved-server enums.** `S3ProviderChoice`, `ConnectionMode`, and `AuthOptions`
  cross IPC as specta types, and a catch-all would both widen every frontend `switch` and write a newer build's entry
  back without its fields. Dropping the entry and keeping the copy loses nothing.
