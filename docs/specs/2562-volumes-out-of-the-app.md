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

Four: `cmdr-volumes` (pieces 1 and 2, done), `cmdr-network` (4, over the two small ones of piece 3), `cmdr-drives` (5),
`cmdr-file-tools` (6). David decided on four on 2026-12-26, where the issue said one or two. **Why**: `module-pairs`
reads the app crate only, so inside one big crate nothing would keep the layers apart, and an edit to eject would
rebuild 24,000 lines of network.

**What stays in the app**: `commands/`, the statics behind `get_volume_manager()` and `host()`, `volume_broadcast`,
`volume_listing`, `device_volumes`, `server_volumes`, `icons`, and whatever holds a window or a menu.

## The pieces, in order

1. **The registry**: done, in `crates/cmdr-volumes/src/registry/`. The app keeps `volume_registry.rs`: the one instance,
   the installed route sources, and two path gates. What it means for the next pieces: § "What piece 1 taught".
2. **Discovery**: done, in `crates/cmdr-volumes/src/discovery/`. The app keeps `volumes.rs` (the re-export, so callers
   still ask `crate::volumes`) and `volume_discovery/` (what discovery is handed, and Windows' row icons, which are all
   Shell calls). § "What piece 2 taught".
3. **What `network` stands on**: done, in `crates/cmdr-state-recovery` and `crates/cmdr-secrets`; neither links `tauri`.
   The app keeps `state_recovery/` (who hears, the two events, and the plugin stores' check, 440 lines nothing below the
   app asks for) and `secrets.rs` (the one store). Both re-export their crate, so no caller changed. § "What piece 3
   taught".
4. **The network** (`network`, 24,125 / 23,752) into `cmdr-network`. The largest; two landings.
   - Needs: registry 49, broadcast 21, index 4, listings 3, host 6: 83 calls. By name also `security_log` 7,
     `subprocess` 7, `config` 5, `test_mode` 4, `managed_policy` 3, `favorites` 2.
   - First landing, still in the app: `AppHandle` out of the 25 files that name it. They want a data folder (hand in the
     path) or to send an event (hand in the sender). Then the 83 calls become fields of one struct.
   - Second landing: the move, by script. `cmdr-network`'s border is where a launch list is allowed.
   - Blocks it: `keychain` tests that isolate secrets through `crate::test_support`. Pieces 1 to 3 are done.
   - Where to cut, and in what order: § "Piece 4: the two landings".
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

## Measured

From saving a one-line edit to a finished test, three runs each, on David's Mac (16 cores, shared with other builders,
one-minute load in brackets), 2026-12-26:

- **`network`, in the app**: 39, 29, and 24 s (7 to 12).
- **The registry, in the app**: 31, 26, and 27 s (8 to 9).
- **The registry, in `cmdr-volumes`**: 3.7, 4.3, and 2.4 s (6 to 7).
- **Discovery, in the app**: 32, 22, and 23 s (8).
- **Discovery, in `cmdr-volumes`**: 9.6, 3.6, and 3.3 s (53 to 55).
- **An app test after an edit in `cmdr-volumes`**: 25 and 25 s (4), after a first build of 102 s.

- **State recovery, in the app**: 31, 25, and 36 s (9). **In `cmdr-state-recovery`**: 3.0, 1.5, and 1.5 s (11).
- **Secrets, in the app**: 43, 24, and 32 s (11 to 20). **In `cmdr-secrets`**: 3.2, 1.6, and 1.5 s (10 to 11).
- **An app test after an edit in `cmdr-secrets`**: 38 s (10), one run.

So a crate pays off about eightfold for the tests that move with their code, and changes nothing for a test that stays
in the app. The app itself is at about half the 60 s the issue names. **Next**: piece 4, with piece 6 beside it if a
second builder is free.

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

## What piece 3 taught

- **Which store a test gets stays the app's `cfg(test)`.** A crate the app's tests link isn't built with `cfg(test)`, so
  a test arm inside it would hang on a cargo feature: forgotten once, and a test reads a real keychain.
- **Split first, still in the app**: a subfolder with what moves, and a `mod.rs` over it with what stays. The move is
  then one `git mv`, and no caller notices either step.
- **A type that crosses IPC takes its doc lines to `bindings.ts`**, and `missing_docs` wants more of them. Such a type
  says `expect(missing_docs)` with that reason, so the file comes out unchanged.
- **For a move that mustn't change a word, compare by script**: every log call as (level, target, text) and every string
  literal, before and after. It caught nothing here, and that is the evidence.
- **A dependency that leaves the app may have a second user**: `security-framework-sys` was listed for secrets, and
  `about` asks it too.

## Piece 4: the two landings

**The first, in the app, in four steps that each land green**, smallest first:

1. **The data folder.** Three functions resolve it (`server_list_file::load`, and `get_store_path` in `known_shares` and
   `manual_servers`), and most of the 25 files name `AppHandle` only to reach them. Hand in the folder.
2. **The events.** Only `discovery_cache` and `os_mount_notice` emit, and `servers_relist` listens. Hand in one sender
   with a typed method per event; the event types stay in the app if they derive `tauri_specta::Event`.
3. **The runtime**: `tauri::async_runtime::spawn` in ten files. `VolumeHost::runtime` is the way out.
4. **The calls**: registry 49, broadcast, index, listings, host, as fields of one struct, plus the secret store as a
   `&dyn SecretStore`. A moved test then hands in `cmdr_secrets::testing::file_store` over its own folder, which ends
   `isolate_secrets()` for the 49 places in `network` that call it.

**The second is the move**, by script. If it's too big to review, cut it here: the SFTP, WebDAV, S3, and NFS lists with
their trust files (`server_list_file`, `sftp_host_keys`, `sftp_known_servers`, `webdav_certificates`,
`webdav_known_servers`, `s3_known_places`, `nfs_known_places`; about 2,200 lines) need nothing but the folder and
`cmdr-state-recovery`, so they can go first. The SMB lists can't: `known_shares` and `manual_servers` ask the discovery
cache.

- The script has to reach strings too: 14 `deserialize_with = "crate::state_recovery::lenient_entries"`.
- `security_log` stays in the app: its two rejection notes are fields of the struct.

## What will bite

- **Tests**: they call `get_volume_manager()` another 186 times and name `crate::test_support` 154 times. A moved test
  makes its own registry, which also ends the state they share today. Budget as much for tests as for code.
- **Cross-platform code**: only `clippy-linux` and `clippy-windows` compile it off its own system, so both run on every
  landing, and the Windows lane before pieces 2, 5, and 6 land.
- **Log targets**: a line's target is its module path, and filters and past reports know the old ones. Every moved file
  keeps its target by name (`volume_lifecycle/CLAUDE.md`).
- **IPC types**: 37 `specta::Type` derives in `network` alone. `bindings.ts` must come out unchanged.
