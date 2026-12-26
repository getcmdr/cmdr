# Drives, files, and network out of the app crate: the map

Plan for [#2562](https://github.com/getcmdr/cmdr/issues/2562). Counted on 2026-12-26 after #2559: lines as "code /
tests", calls in non-test code by a text scan, so read them as within a few of the truth. The rule for every cut is
#2561's: a function gets what it uses handed in, and a launch list (`FromApp`) exists only at a crate's border.

## What moves, and what holds it

- `network` 24,125 / 23,752, `file_system` 17,491 / 13,169, `volume_lifecycle` 12,682 / 8,589, `volumes` 5,287 / 3,239.
- They call the registry 90 times, the index 16, the listings 25, the write engine 3: 134 calls. Two more globals hold
  them too: `volume_host::host()` (15) and `volume_broadcast`'s functions (48).
- No two of the four use each other both ways, so they layer: `volumes`, then `network`, then `file_system`'s volume
  wiring, then `volume_lifecycle`.
- `file_system` is two things. **Volume wiring** (`volume/`, `git/`, `restic/`, `watcher/`, `mod.rs`, and the
  `index_provider`, `watcher` files; 3,683 / 5,343) belongs with the drives. **File tools** (tags, open with, send to,
  terminal, text editor, sync badges, share; 13,808 / 7,826) hardly touch a volume and can go any time.

## The crates

Four: `cmdr-volumes` (pieces 1 and 2, done), `cmdr-network` (4), `cmdr-drives` (5), `cmdr-file-tools` (6, done), plus
the small `cmdr-os-shell` below the last two (how the system is asked about other apps, and a child process with a
deadline). David decided on four on 2026-12-26, where the issue said one or two. **Why**: `module-pairs` reads the app
crate only, so inside one big crate nothing would keep the layers apart, and an edit to eject would rebuild 24,000 lines
of network.

**What stays in the app**: `commands/`, the statics behind `get_volume_manager()` and `host()`, `volume_broadcast`,
`volume_listing`, `device_volumes`, `server_volumes`, `icons`, and whatever holds a window or a menu.

## The pieces, in order

1. **The registry**: done, in `crates/cmdr-volumes/src/registry/`. The app keeps `volume_registry.rs`: the one instance,
   the installed route sources, and two path gates. What it means for the next pieces: § "What piece 1 taught".
2. **Discovery**: done, in `crates/cmdr-volumes/src/discovery/`. The app keeps `volumes.rs` (the re-export, so callers
   still ask `crate::volumes`) and `volume_discovery/` (what discovery is handed, and Windows' row icons, which are all
   Shell calls). § "What piece 2 taught".
3. **What `network` stands on** (`state_recovery` 1,067 / 850, `secrets` 1,279 / 703), each into a small crate.
   - Needs: `config` 5 (a folder path to hand in), `security_log` 2, `test_mode` 1, and `AppHandle` for the event that
     says a state file was repaired.
   - Blocks it: 19 modules use `state_recovery`, so the app keeps re-exporting it. `network` alone names it 29 times.
4. **The network** (`network`, 24,125 / 23,752) into `cmdr-network`. The largest; two landings.
   - Needs: registry 49, broadcast 21, index 4, listings 3, host 6: 83 calls. By name also `security_log` 7,
     `subprocess` 7 (now in `cmdr-os-shell`, so it needs nothing), `config` 5, `test_mode` 4, `managed_policy` 3,
     `favorites` 2.
   - First landing, still in the app: `AppHandle` out of the 25 files that name it. They want a data folder (hand in the
     path) or to send an event (hand in the sender). Then the 83 calls become fields of one struct.
   - Second landing: the move, by script. `cmdr-network`'s border is where a launch list is allowed.
   - Blocks it: pieces 1 to 3, and `keychain` tests that isolate secrets through `crate::test_support`.
5. **The drives' life** (`volume_lifecycle` and the volume wiring, 16,365 / 13,932) into `cmdr-drives`.
   - Needs: registry 26, broadcast 25, listings 15, index 12, host 6, write engine 3: 87 calls.
   - Eject's Shell calls are in `cmdr-os-shell` already.
   - Blocks it: pieces 1, 2, and 4; `log_error!` (9 uses, an app macro: return the failure and log it above); and
     `tauri::async_runtime::spawn`, which works before a runtime runs where `tokio::spawn` panics.
   - Hard to check: eject and the unmount approver need real disk images on a Mac, and Windows' watcher a real Windows.
6. **The file tools**: done, in `crates/cmdr-file-tools/`, above `crates/cmdr-os-shell/`. The app keeps the menus,
   `file_system/tool_wiring/` (events, the open panel, and the one place that names `state_recovery`), and
   `host_wiring/file_tools/` (the list handed over at launch). § "What piece 6 taught".

## Measured

From saving a one-line edit to a finished test, three runs each, on David's Mac (16 cores, shared with other builders,
one-minute load in brackets), 2026-12-26:

- **`network`, in the app**: 39, 29, and 24 s (7 to 12).
- **The registry, in the app**: 31, 26, and 27 s (8 to 9).
- **The registry, in `cmdr-volumes`**: 3.7, 4.3, and 2.4 s (6 to 7).
- **Discovery, in the app**: 32, 22, and 23 s (8).
- **Discovery, in `cmdr-volumes`**: 9.6, 3.6, and 3.3 s (53 to 55).
- **An app test after an edit in `cmdr-volumes`**: 25 and 25 s (4), after a first build of 102 s.

- **The file tools, in the app**: 30, 28, and 29 s (5).
- **The file tools, in `cmdr-file-tools`**: 5.8, 6.5, and 6.3 s (8 to 9).
- **An app test after an edit in `cmdr-file-tools`**: 52 and 43 s, with the Mac busy (35 to 43), so not to be compared.

So a crate pays off about five to eightfold for the tests that move with their code, and changes nothing for a test that
stays in the app. The app itself is at about half the 60 s the issue names. **Next**: piece 3, then 4.

## What piece 1 taught

- **Look for `tauri::` in the code itself, too.** The count of calls to the app missed one `tauri::async_runtime` spawn.
  A volume host carries the app's runtime (`VolumeHost::runtime`), so it's the way out wherever a host is in hand.
- **The app can't implement another crate's trait for a type that moved.** One `impl VolumeLookup for VolumeManager`
  existed for shared test cells. Look for `impl … for <moved type>` before a move.
- **Shared test files hide callers**: `operations_host/backend_suites` compiles files from `cmdr-operations/tests` by
  path, so a search of the app's folder doesn't find what they use.
- **What was global became an argument, and the tests needed it most**: a registry takes its `RouteSources`, so each
  test has its own git switch and restic hub. That was more work than the move, which was one script.
- **Move in this order**: hand things in (still in the app), then move by script, then the crate's docs and checker
  entries. The first and last are what a person can review.
- **The Windows clippy catches what only Unix tests use**: a helper only a `cfg(unix)` test calls is dead code there.

## What piece 2 taught

- **Look for who else's rule sits in the wrong place.** Whether a favorite's folder may be stat'd lived in `favorites`,
  though only discovery asked. The map counted it as a use; it was a move.
- **A lookup can differ in shape per OS.** macOS draws one place's icon at a time, Windows a whole list under one 400 ms
  wait. One signature for both would have added up to one wait per row, so `RowIcons` is a type each arm names.
- **Resolving one path must not cost what listing does**: it takes `RowSources` alone, so it never reads the favorites.
- **Write the docs before the move.** `missing_docs` is on in the crate, so what a seam exports gets its doc lines
  first, still in the app, and the move commit stays a move.
- **A narrow `clippy -p <crate> --target x86_64-pc-windows-gnu` in the lanes' image** answers in under a minute, long
  before the full lane.

## What piece 6 taught

- **What the crate stands on may need a crate too.** The Shell calls serve icons, drag, and eject as well, so they
  couldn't go into the file tools, and `cmdr-fs` is no place for other apps.
- **The compiler lists the surface.** After the move, make public only what it says the app can't reach, then take back
  what no app file names.
- **A border list that ends the app when it's asked too early finds its own gaps**: four app tests used a tool without
  connecting it, and the message named the missing call.
- **Doc lines on wire types and commands are in `bindings.ts`**, so a path in one can't follow its file, and a field
  that `missing_docs` asks about gets `#[expect(missing_docs)]` below the derive. Put it above, and it cuts a
  `DEFAULT-OK` comment off its derive.
- **One section per dependency**: `cfg-gate` reads a crate listed under macOS and again under Linux as macOS-only. Put
  it under `cfg(unix)`.
- **An integration test that needs a real backend can stay in the app**: moving it would make every test build of the
  crate wait for `cmdr-smb`.
- **Type-checking for Linux and Windows works on a Mac without Docker**: `rustup target add` the two `-gnu` targets,
  give `CC`, `AR`, `windres`, and `pkg-config` stand-ins that do nothing, and run `cargo check --tests --target …`.
  About a minute per round, and no linking or running, so the real lanes still decide.

## What will bite

- **Tests**: they call `get_volume_manager()` another 186 times and name `crate::test_support` 154 times. A moved test
  makes its own registry, which also ends the state they share today. Budget as much for tests as for code.
- **Cross-platform code**: only `clippy-linux` and `clippy-windows` compile it off its own system, so both run on every
  landing, and the Windows lane before piece 5 lands.
- **Log targets**: a line's target is its module path, and filters and past reports know the old ones. Every moved file
  keeps its target by name (`volume_lifecycle/CLAUDE.md`).
- **IPC types**: 37 `specta::Type` derives in `network` alone. `bindings.ts` must come out unchanged.
