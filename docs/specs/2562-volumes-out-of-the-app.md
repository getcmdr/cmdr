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

Four: `cmdr-volumes` (pieces 1 and 2), `cmdr-network` (4), `cmdr-drives` (5), `cmdr-file-tools` (6). The issue says one
or two. **Why more**: `module-pairs` reads the app crate only, so inside one big crate nothing would keep the layers
apart, and an edit to eject would rebuild 24,000 lines of network. David's call; the pieces are the same either way.

**What stays in the app**: `commands/`, the statics behind `get_volume_manager()` and `host()`, `volume_broadcast`,
`volume_listing`, `device_volumes`, `server_volumes`, `icons`, and whatever holds a window or a menu.

## The pieces, in order

1. **The registry** (`volume_registry`, 3,539 / 3,709) into `cmdr-volumes`.
   - Needs from the app: 1 call to `app_text`, which already lives in `cmdr-fs`, and its route sources, which already
     come in through a seam (`route_sources.rs` names `host_wiring::volume_routes` once).
   - Blocks it: nothing. The static and `get_volume_manager()` stay behind as a few lines, so no caller changes.
   - Why first: `VolumeManager` has to be a type a crate can name before any crate can be handed one.
2. **Discovery** (`volumes`, 5,287 / 3,239) into `cmdr-volumes`.
   - Needs: registry 6, host 3, broadcast 2, and by name `icons` 11 (8 on Windows), `favorites` 9, `fda_gate` 7,
     `restricted_paths` 1.
   - Hand in: the favorites as a list, "is Full Disk Access still pending" as a `bool`, the icon lookup as a function
     beside `SmbShareLabel`. By then `list_locations` has four arguments, so they become one struct.
   - Blocks it: the stored `Favorite` type sits in `favorites` (which uses `mtp`, `adb`, and `analytics`). Move the type
     to `cmdr-fs`, where `FavoriteTarget` is already.
3. **What `network` stands on** (`state_recovery` 1,067 / 850, `secrets` 1,279 / 703), each into a small crate.
   - Needs: `config` 5 (a folder path to hand in), `security_log` 2, `test_mode` 1, and `AppHandle` for the event that
     says a state file was repaired.
   - Blocks it: 19 modules use `state_recovery`, so the app keeps re-exporting it. `network` alone names it 29 times.
4. **The network** (`network`, 24,125 / 23,752) into `cmdr-network`. The largest; two landings.
   - Needs: registry 49, broadcast 21, index 4, listings 3, host 6: 83 calls. By name also `security_log` 7,
     `subprocess` 7, `config` 5, `test_mode` 4, `managed_policy` 3, `favorites` 2.
   - First landing, still in the app: `AppHandle` out of the 25 files that name it. They want a data folder (hand in the
     path) or to send an event (hand in the sender). Then the 83 calls become fields of one struct.
   - Second landing: the move, by script. `cmdr-network`'s border is where a launch list is allowed.
   - Blocks it: pieces 1 to 3, and `keychain` tests that isolate secrets through `crate::test_support`.
5. **The drives' life** (`volume_lifecycle` and the volume wiring, 16,365 / 13,932) into `cmdr-drives`.
   - Needs: registry 26, broadcast 25, listings 15, index 12, host 6, write engine 3: 87 calls.
   - Blocks it: pieces 1, 2, and 4; `log_error!` (9 uses, an app macro: return the failure and log it above); and
     `tauri::async_runtime::spawn`, which works before a runtime runs where `tokio::spawn` panics.
   - Hard to check: eject and the unmount approver need real disk images on a Mac, and Windows' watcher a real Windows.
6. **The file tools** (13,808 / 7,826) into `cmdr-file-tools`. Independent of 2 to 5, so a second builder can take it
   right after piece 1.
   - Needs: registry 9, listings 7, and by name `platform` 35 (16 of them its Windows and Linux `shell`),
     `state_recovery` 8, `open_mock` 7, `icons` 5.
   - Blocks it: `platform`'s shell half has to move below it first. The menus `send_to` and `open_rules` build with
     `tauri::Runtime` stay in the app.

## What to do first

1. Measure on today's `main`: edit one line in `network`, run one of its tests, note the seconds. The issue's numbers
   (about 60 s in the app, 24 s in `cmdr-operations`) are from 2026-12-23.
2. Land piece 1 and measure again. It's cheap, changes no caller, and shows whether a small crate pays off.
3. Then decide on piece 2, and whether piece 6 starts beside it.

## What will bite

- **Tests**: they call `get_volume_manager()` another 186 times and name `crate::test_support` 154 times. A moved test
  makes its own registry, which also ends the state they share today. Budget as much for tests as for code.
- **Cross-platform code**: only `clippy-linux` and `clippy-windows` compile it off its own system, so both run on every
  landing, and the Windows lane before pieces 2, 5, and 6 land.
- **Log targets**: a line's target is its module path, and filters and past reports know the old ones. Every moved file
  keeps its target by name (`volume_lifecycle/CLAUDE.md`).
- **IPC types**: 37 `specta::Type` derives in `network` alone. `bindings.ts` must come out unchanged.
