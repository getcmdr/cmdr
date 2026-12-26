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
`cmdr-file-tools` (6, done), plus the small `cmdr-os-shell` below the last three (how the system is asked about other
apps, and a child process with a deadline). David decided on four on 2026-12-26, where the issue said one or two.
**Why**: `module-pairs` reads the app crate only, so inside one big crate nothing would keep the layers apart, and an
edit to eject would rebuild 24,000 lines of network.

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
   app asks for) and `secrets.rs` (the one store). Both re-export what callers ask, so few changed. § "What piece 3
   taught".
4. **The network** (`network`, 24,125 / 23,752) into `cmdr-network`. The largest; two landings.
   - First landing, still in the app: done. `network` takes everything as arguments, from `network/from_app.rs`'s
     `FromApp`; the app keeps the one instance in `network_host.rs`, answered by `host_wiring/network.rs`.
   - Second landing: the move. What's left, and in what order: § "Piece 4: the move".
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

- **State recovery, in the app**: 31, 25, and 36 s (9). **In `cmdr-state-recovery`**: 3.0, 1.5, and 1.5 s (11).
- **Secrets, in the app**: 43, 24, and 32 s (11 to 20). **In `cmdr-secrets`**: 3.2, 1.6, and 1.5 s (10 to 11).
- **An app test after an edit in `cmdr-secrets`**: 38 s (10), one run.
- **The file tools, in the app**: 30, 28, and 29 s (5).
- **The file tools, in `cmdr-file-tools`**: 5.8, 6.5, and 6.3 s (8 to 9).
- **An app test after an edit in `cmdr-file-tools`**: 52 and 43 s, with the Mac busy (35 to 43), so not to be compared.

So a crate pays off about five to eightfold for the tests that move with their code, and changes nothing for a test that
stays in the app. The app itself is at about half the 60 s the issue names. **Next**: piece 4's second landing.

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

## What piece 4's first landing taught

- **`VolumeHost` answered more than the map knew**: the drive index, the open listings, and the runtime. Only one
  listing call (re-reading the folders open on a volume another backend took over) isn't in it, and rides `VolumeNews`.
- **The registry and its broadcasts always go together**, so they're one value (`LiveVolumes`), which keeps signatures
  short. Look for the pair before handing fields in one by one.
- **Ask lazily for what opens something.** The secret store opens the system keyring on its first read, and the index
  must not be read before it's installed, so a launch list holds an adapter that asks per call, ❌ not the thing itself.
- **nextest hides what tests share.** Run the test binary itself (`cmdr_lib-… network:: --skip switched_off`) to see
  them in one process. No folder or store is shared any more. What's left is two switches a person sets for the whole
  app (direct connections, required encryption): cells that flip them trip one or two of the other 837 per run. Making
  the switches values of a `FromApp` would end that; it changes nothing for nextest, so it's not needed for the move.
- **Handing things in adds lines**: `smb_upgrade.rs` went over the length limit. Its adopter pass now sits in
  `smb_launch_upgrade.rs`, beside its only user.

## Piece 4: the move

**What still names the app**, in code (counted 2026-12-26). `volumes`, `state_recovery`, `secrets::system_keychain_smb`,
and `ignore_poison` don't count: each re-exports a crate, so the script renames them.

- **Answers to hand in**: `test_mode` 4 (whether to adopt the machine's mounts, twice; an E2E run; the stubbed
  share-list refusal, E2E builds only), `security_log`'s two notes (called from `smb_client` and `smb_connect_failure`),
  `managed_policy` 3 (hand in the one `bool` it's asked for), `favorites` 2 (`smb_move_landing.rs`; ❗ they follow
  BEFORE the panes hear, so it's an awaited answer, ❌ not part of `VolumeNews::share_moved`), `after_update` 1,
  `platform::capabilities` 1, `platform::LinuxDistro` 1.
- **Small modules that go below both**: `timestamps` 15 (36 other app files use it) and `native_text` 1. `subprocess` is
  in `cmdr-os-shell` already.
- **`system_saved_password/commands.rs`**: two `tauri` commands, the last `AppHandle` in the module. ❗ That file is
  also the only place that can make a `PersonAsked`, the proof that a person asked for macOS's password. If the commands
  stay in the app, the crate has to let the app make one, and then any app code can: keep it to one public constructor,
  and list it in the root `clippy.toml` beside `read_password`, so clippy refuses every call without an `#[expect]` (it
  goes by the item itself, so a rename or a re-export doesn't slip past, as it would a text search). ❗ A crate with a
  `clippy.toml` of its own doesn't read the root's, so `cmdr-network` gets none, or copies both lines. The other way to
  the password window, "Use saved password" on a mounted share, takes no `PersonAsked` yet: have it take one too.
- **IPC types**: 28 `specta::Type` derives in 20 files stay on the types, as in piece 3. The event payloads are out
  already (`events/network_mapping.rs`).
- **Tests that must stay in the app**, since their subject is above the network: the `smb_switched_off*` suites (write
  engine, viewer), the engine cells of `share_list_volume_test.rs`, and the four SFTP and WebDAV cells that go through
  `commands::servers`. The rest only need `network::testing` to build its registry and host without the app's.
- **`test_support::NetfsFixtureLock`** serves tests on both sides of the cut: `os_mount`'s and `smb_share_back`'s real
  mounts, and `volume_lifecycle`'s `share_back_live_test.rs`. Every one has to take the same lock file.
- The script has to reach strings too: 14 `deserialize_with = "crate::state_recovery::lenient_entries"`.

**Would I cut the move in two? Yes, but not by files.** First a small landing in the app that hands in the answers above
and sinks the two small modules: about ten call sites, reviewable by reading. Then the whole module in one move by
script. Sending the saved lists ahead (about 2,200 lines) isn't worth a landing of its own: a script moves 2,000 lines
as surely as 24,000, and the lists would need their module path, their visibility, and their docs changed twice.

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

- **Tests**: outside `network` they still call `get_volume_manager()` and name `crate::test_support` over a hundred
  times. A moved test makes its own registry, which also ends the state they share today. Budget as much for tests as
  for code.
- **Cross-platform code**: only `clippy-linux` and `clippy-windows` compile it off its own system, so both run on every
  landing, and the Windows lane before piece 5 lands.
- **Log targets**: a line's target is its module path, and filters and past reports know the old ones. Every moved file
  keeps its target by name (`volume_lifecycle/CLAUDE.md`).
- **IPC types**: `network` is full of `specta::Type` derives. `bindings.ts` must come out unchanged.
