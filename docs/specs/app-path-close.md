# App path close: the bridge's last sites

Milestone 11 of `docs/specs/app-path-plan.md` (§ 11) as work for many agents, in the shape of
`docs/specs/app-path-gate.md`: Opus decides every site, an applier applies the decisions literally. Issues:
[#1225](https://github.com/getcmdr/cmdr/issues/1225), [#1236](https://github.com/getcmdr/cmdr/issues/1236).

- **Done** (phase 1): `cmdr_fs::volume::conformance` takes `&AppPath` (its `_at` twins folded in), every backend's
  conformance cells name their files typed, and S3's `dotted` cells and ADB's climb cell pin that a typed path refuses
  `..` before any request.
- **Left**: every other bridge crossing, then the deletion of `legacy_unchecked`, `as_std_legacy`, `BridgedPath`, and
  `ListedFolder`, the permanent ban, `app-path-native-crossing`, the `#1225` ignores, and the docs.

## The rule that overrides everything

A site that fits no decided form, or doesn't compile under it, is bounced to the lead, ❌ never improvised. The loud
rules of `app-path-plan.md` hold: byte-identical macOS and Linux, never lossy, wire unchanged, no store migrations. ❌
Never edit a pinned expectation to green a conversion.

## The inventory

`app-path-close/sites.tsv`, made by `perl docs/specs/app-path-close/inventory.pl` (2026-12-09, phase 1 applied): one row
per crossing (crate, file, line, lib or test, kind, a lexical first guess, the source line). 925 rows: 43 are the
bridge's and the wrappers' own definitions, the other 882 are sites. The guess is lexical and NOT a decision
(`on_volume` in `cmdr-listing`, `cmdr-viewer`, and `in_flight_sweep.rs` is another function of the same name).

- **Test sites** (511): `T1` an absolute literal (2), `T2` a relative literal a volume reads under its root (82), `T3` a
  `std::path` value in (279), `T4` an app path out to `std::path` (120), `T5` through a wrapper (28).
- **Production sites** (371): `P1` a `std::path` value in (71), `P2` an app path out (80), `P3` through an engine
  wrapper (`std_of`, `into_std`, `on_volume`, `seam_path`, `engine_path`, `std_seam_path`; 154), `P4` a `BridgedPath`
  field (13), `P5` a `ListedFolder` join (53).
- By crate (sites): `cmdr-operations` 504 (232 lib, 272 test), the app 201 (52, 149), `cmdr-fs` 77 (37, 40), `cmdr-smb`
  34, `cmdr-local` 24, `cmdr-restic` 15, `cmdr-mtp` 7, `cmdr-archive` 5, `cmdr-adb` 4, `cmdr-viewer` 3,
  `cmdr-media-meta` 3, and one each in `cmdr-git`, `cmdr-listing`, `cmdr-multi-rename`, `cmdr-nfs`, `cmdr-webdav`.

## The forms (to decide per wave)

- **Native in** (`P1`, `T3` where the value came from the OS: a tempdir, a mount point, `local_path()`): `from_native`
  with a typed refusal, or `cmdr_fs::testing::app_path_of_native` in a test.
- **Native out** (`P2`, `T4` where the path goes to the OS): `to_native` with a typed refusal; in a test, the typed
  value compared directly when the `std::path` was only there to compare.
- **Typed end to end** (`P3`, and `P1`/`P2` pairs that round-trip an engine's own value): the engine's values become
  `AppPathBuf`, each as its own decided commit before its sites convert. The big ones: the volume transfer engine
  (`transfer/volume/listed_name.rs`'s `std_of` / `into_std` / `on_volume`, 112 calls), `wire_paths::engine_path` /
  `seam_path` (42), the archive edit routes, the delete walker, rollback's `std_seam_path`.
- **`ListedFolder` stays** (decided in wave 1): it calls no bridge function, and a non-canonical folder can still exist
  (a listed row an archive or a relative engine top spells, read at `AppPath::from_listed_row`). At the close it moves
  out of `bridge.rs`. The `P5` rows are no sites.
- **`BridgedPath` fields** (`P4`): an `AppPathBuf` field, plus the native `PathBuf` where the body truly opens the OS.
- **Relative and `..` text** (`T2`, and any `P1` fed one): the volume-rooted typed path (`at(&volume, "x")`); a cell
  pinning what a volume does with relative or climbing text becomes a pin of the typed refusal, as phase 1 did.
- **A `std::path` twin of a typed seam** (wave 1: the patcher, the scan walk, `root_echo`): the twin goes, the typed
  form takes the base name, and every caller moves to it. A pin of a non-canonical spelling (a relative folder,
  `/dir/./x`, `/top/`) builds it at `AppPath::from_listed_row`, the row door that keeps such text as spelled; ❌ never
  `app_path!` (it refuses non-canonical text).

## Waves

Bottom-up, so each wave compiles against typed callees:

1. **`cmdr-fs`**: `BridgedPath`, `ListedFolder`'s callers here, `patching`, `scan_walk`, `in_memory`, `remote_paths`,
   `root_echo`, `mkdir_all`, `server_side`, `twin_path`, plus its tests.
2. **The backends and leaves**: `cmdr-local`, `cmdr-smb`, `cmdr-mtp`, `cmdr-adb`, `cmdr-archive`, `cmdr-git`,
   `cmdr-restic`, `cmdr-viewer`, `cmdr-media-meta`, `cmdr-listing`, `cmdr-multi-rename`, `cmdr-nfs` and `cmdr-webdav`'s
   `scratch_dir` (with the app suites that hold its `std::path` form).
3. **`cmdr-operations`**, in sub-waves, each led by its typing commit: (a) `wire_paths` and the starts, (b) the volume
   transfer engine, (c) the archive edit, (d) the delete walker and rollback, (e) its tests.
4. **The app**: production sites, then `operations_host/backend_suites/` (its harness `run_copy` and friends take
   `std::path`, 154 test sites).
5. **Close**: delete the bridge, the permanent ban, `app-path-native-crossing`, the ignores, the docs, the spec wipe.

## Wave 1 (`cmdr-fs`): decided, validated

`app-path-close/wave1-decisions.tsv`, 290 rows cut by `app-path-gate/cut-decisions.pl` with `app-path-close/classes.pl`
against the phase 1 commit (`290f601667`); `apply-decisions.pl` replays the validated tree byte for byte. Validated with
the workspace `cargo check --all-targets` (the app's three features),
`pnpm check clippy clippy-linux clippy-windows demo-wasm rustfmt app-path-std-bridge`, and nextest over `cmdr-fs`,
`cmdr-adb`, `cmdr-sftp`, `cmdr-s3`, `cmdr-nfs`, `cmdr-webdav`, `cmdr-demo`, `cmdr-operations` (5,669 pass) plus the
app's root-echo and saved-server cells.

- **C1 seam-typed** (121): `PatchSource` keeps only `patch_app_path`; the patcher's and the scan walk's `std::path`
  twins go and `patch_*_at` / `scan_*_at` / `fold_batch_at` take the base names, across every backend.
- **C2 remote-root** (20): `RemoteRoot::app_root()` is the root as a listed app path (`from_listed_row`, the text kept
  as built); `app_root_path()` is the same text as a `std::path` value for the callers still anchoring `std::path`
  (`live_server_edit.rs`, `root_anchored`).
- **C3 typed-arithmetic** (21): `root_echo` (the `_at` form, renamed) spells both readings by POSIX app-path arithmetic;
  `create_directory_all` walks its ancestors by `parent()`, its errors carrying `wire()`.
- **C4 fixture-door** (16): the in-memory volume reads a `std::path` fixture argument at `from_native_row` and a link
  target as its own text; `canonicalize` takes app text and answers an `AppPathBuf` (the demo's `realpath`).
- **C5 text-exit** (3), **T1** (57), **T6** (6), **T7** (4), **F** (42): as `classes.pl` names them.
- **WAIT, the scan seam** (6 sites: `in_memory/scan.rs`'s four, `scan_walk.rs::for_boundary`, `volume/mod.rs`'s
  `boundary.subtree`): `ScanRecorder` and `ScanBoundary` take `std::path`, and the engines key their transfer tree by
  it. They flip with the tree model in wave 3; deciding them here would type `cmdr-operations`' `TreeRecorder` first.
- **Left for the close**: `tests/app_path_allocations.rs`'s bridge cell and `bridge_test.rs` go with the bridge.
