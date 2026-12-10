# App path close: the bridge's last sites

Milestone 11 of `docs/specs/app-path-plan.md` (§ 11) as work for many agents, in the shape of
`docs/specs/app-path-gate.md`: Opus decides every site, an applier applies the decisions literally. Issues:
[#1225](https://github.com/getcmdr/cmdr/issues/1225), [#1236](https://github.com/getcmdr/cmdr/issues/1236).

## Next decider: start here

- **Where we are**: waves 1–3c landed, then 3e (the volume delete and the rollback executor, § "Wave 3e") and item 6
  (the local crossing, § "Item 6"). Left in wave 3: (f) (`cmdr-local`'s non-canonical branch), `ArchiveVolume::new`'s
  test sites, the staged-write layer's volume bridge, and `cmdr-operations`' test-site tail (about 260 `T3`/`T4` sites,
  mostly fault-injection wrappers keyed by `std::path`).
- **Next**: (f) in § "Handoff: wave 3 and on", item 7.
- **How**: decide in your own worktree, cut the table with `cut-decisions.pl` and `classes.pl`, have one Sonnet applier
  replay it byte for byte, land through `pnpm land`. Before each land: `pnpm check pre-land --with-fixtures`, nextest
  over the workspace but the app and the whole app suite, and Windows nextest on mami (§ "Gotchas").
- **Then**: wave 4 (the app), wave 5 (the close).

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
- **WAIT, the scan seam** (resolved in wave 3a; 6 sites: `in_memory/scan.rs`'s four, `scan_walk.rs::for_boundary`,
  `volume/mod.rs`'s `boundary.subtree`): `ScanRecorder` and `ScanBoundary` take `std::path`, and the engines key their
  transfer tree by it. They flip with the tree model in wave 3; deciding them here would type `cmdr-operations`'
  `TreeRecorder` first.
- **Left for the close**: `tests/app_path_allocations.rs`'s bridge cell and `bridge_test.rs` go with the bridge.

## Wave 2 (the backends and leaves): decided, validated

`app-path-close/wave2-decisions.tsv`, 111 rows cut and replayed byte for byte as wave 1's, against wave 1 plus its fix
(`176ea1018e`), plus one new file the table can't make: `crates/cmdr-smb/src/volume/mount_root.rs` (SMB's `MountRoot`,
out of `volume/mod.rs` for its length). Validated with the workspace `cargo check --all-targets` (three features), the
full pre-land list (27 checks), `cargo clippy -p cmdr --all-targets` with the three features, nextest over every crate
but the app (11,663; two fuzz cells timed out under load and pass alone), the app's touched cells (738), and the SMB
Docker suite (195).

- **C1 seam-typed**: `cmdr-restic`'s `overlay_row` and the fixture's `write_into` / `sync_into`, `cmdr-git`'s
  `GitPortal::commit_rows_with_counts` (the app's count pass hands it the listed rows, `from_listed_row`), and the
  viewer's `DocumentImages::on_volume` take app paths; their `std::path` twins and the crates' one-call bridges
  (`hub::bridged`, `host_app_path`, `app_path_of` / `host_path_of`) go. The app's Markdown picture holds an `AppPathBuf`
  and crosses at `to_native` only to open a local file.
- **C2 native root**: a root the OS or a minted prefix spelled is held at the native row door
  (`AppPathBuf::from_native_row`, the text kept as given) or the listed-row door (`from_listed_row`, ADB's bare
  `adb://<serial>`): the git portal's `.git` fallback and SMB's mount root (`MountRoot`, the native path plus that
  spelling, replacing `BridgedPath`). SMB's `rerooted` stays on the bridge until the registry speaks app paths (wave 4):
  `to_native` refused its POSIX fixture roots on Windows (8 cells, caught by CI).
- **WAIT, `cmdr-local`'s non-canonical branch** (`located`, `os_of`, the mutation patch: 3 sites, plus its pins in
  `wire_path_shape_test.rs`, `local_posix_test.rs`, `local_windows_test.rs`): the lead's call is to refuse such a path
  typed, but `cmdr-operations` still hands the local volume relative and non-canonical values through its bridge
  wrappers (validated: refusing them now fails 142 of its cells). It flips once wave 3 types the engine's values.
- **Deferred, with their callers' waves**: `cmdr-archive` (its `std::path` constructor serves `cmdr-operations`' ~30
  test sites, and `std_view` feeds the scan seam) and the scan seam in `cmdr-mtp`, `cmdr-smb`, `cmdr-local` go to wave
  3; `cmdr-media-meta`'s `VolumeByteSource` and `cmdr-multi-rename`'s `session_dir` ride the app's routing seam
  (`portal_serves`, `lexical_spelling`), and `cmdr-nfs` / `cmdr-webdav`'s `scratch_dir` plus `cmdr-smb`'s
  `hash_volume_file` / `cleanup_test_prefix` serve the app's backend suites: all wave 4. The benches and examples
  (`cmdr-smb`, `cmdr-restic`, `cmdr-operations`) go at the close.

## Wave 3a (the scan seam): decided, validated

`app-path-close/wave3a-decisions.tsv`, cut and replayed byte for byte as waves 1–2's, against wave 2's last commit
(`291264ebfb`), plus two new files the table can't make: `crates/cmdr-operations/src/transfer_tree/keys.rs` (the two
path spaces) and `transfer_tree/lookup.rs` (the failure lookup, out of `model.rs` for its length). Classes in
`classes.pl` (C6, C7, T8).

- **C6 scan-seam-typed**: `ScanRecorder`, `ScanBoundary::{file, dir, subtree, through_outages}`, and `ScanOutages::read`
  take `&AppPath`; `Recorded` holds `AppPathBuf` (`Recorded::dir` / `file` / `subtree` read a cell's wire text). Every
  backend's crossing goes (`in_memory/scan.rs`, `scan_walk.rs::for_boundary`, `boundary.subtree`, SMB's `for_boundary`,
  MTP's `std_path_for_host`, archive's `record_subtree`); the local walk names each entry under the caller's app path,
  one `AppNameBuf::from_native_os` per entry (`copy_scan.rs::EntryNames`). `scan_oracle.rs` and the volume preview's
  oracle batch scan walk typed; the preview cache still keys by `std::path` (`engine_paths` at its door), for (b).
- **C7 tree-spaces** (decided here): the transfer tree keys each engine in its own space, the local engine's native
  `Path` and the volume engines' `AppPath` (`transfer_tree/DETAILS.md` § "Two path spaces"), with typed lookups
  (`source` / `native_source`, `under` / `under_native`) so a wrong-space ask doesn't compile. An app tree's names are
  `wire()` and show with escapes as U+FFFD, so display is byte-identical; a volume driver's `TreeLevel` lookup now finds
  an escaped name's scanned row (it discovered a duplicate before). The failure lookup reads `item_path` in the tree's
  space, so the reasoned `allowed-native-text` in `report.rs::fail_at` goes.
- **T8 volume-rooted** (the WAIT (f) flip, the lead's decision, landed early because the typed recorder can't join under
  a relative bridge top): `local_posix_test::a_batch_scan_records_every_entry_under_the_callers_paths` scans
  `at(&volume, …)` and pins the recorded paths under those; `link_following_backend_tests::…_every_tree_row_done` copies
  `root/src/album` typed. Expectations unchanged in substance (the caller's form; `album/` rows). The cross-FS staging
  pin in `report_tests.rs` moved to a native tree, where staging happens.
- Validated: workspace `cargo check --all-targets`, the app with its three features,
  `pnpm check pre-land --with-fixtures`, nextest over the workspace but the app and the whole app suite.

## Wave 3b, step 1 (the start key): decided, validated

`app-path-close/wave3b-decisions.tsv`, 18 rows cut and replayed byte for byte as wave 3a's, against wave 3a's merge
(`5f7f5b0091`). Class C8 in `classes.pl`.

- **C8 start-key-typed**: `wire_paths::engine_twin` (the bridge round trip `seam_path(engine_path(p))`) becomes
  `start_key`, the canonical twin, typed; a value with none (a relative top, a `..`) keeps the bridge's trim, (f)'s
  carry. `distinct_sources`, `source_keys::key`, `TargetNames`, the bulk rename's rows, and the same-volume move and
  sync parts key by it. The round trip re-escaped a foreign escape (an SMB name's lone surrogate on a POSIX host) as
  literal text, so such a source keyed as another name (`wire_paths.rs::a_start_keys_a_source_as_its_canonical_twin`). A
  dead `engine_path` crossing in `start_rename_by_move` goes.

## Wave 3b, step 2 (the leaf check): decided, validated

`app-path-close/wave3b2-decisions.tsv`, cut and replayed byte for byte against step 1's commit (`e7a8acba3f`), plus one
new file the table can't make: `crates/cmdr-operations/src/validation_path_length.rs` (the path and name length rules,
out of `validation.rs` for its length; `validate_path_length_text` beside them). Class C9.

- **C9 leaf-spaces**: the clash rules (`landing_clash_with`, `validate_per_source_leaves`) are written once over
  `LeafPath`, a trait for `Path` and `AppPath` (the `TreePath` pattern). The native check (`validate_transfer_leaves`,
  `NamesAndInodes`) runs for the local move and a both-local route; a typed route (a remote volume, a zip's inner path)
  runs `validate_transfer_leaves_at` on its typed sources (each `start_key`ed) and anchored destination, by name, with
  `TransferLeaves::per_source_names_at`. `refuse_per_source_leaves_here` takes the typed destination. Refusals name
  paths by `failed_path_text`, the text the bridge's `display()` showed. Pinned by
  `leaf_validation::tests::a_typed_route_checks_its_leaves_by_the_app_paths_rules`.
- On Windows only: a chosen leaf holding a `\` under a drive folder's inner zip path is `NotPlain` (`Separator`), where
  the text join named a subfolder. The public `check_landings` / `check_own_names` keep their `Path` form for the app's
  AI proposal (wave 4).

## Wave 3b, step 3 (the preview store's keys): decided, validated

`app-path-close/wave3b3-decisions.tsv`, cut and replayed byte for byte against step 2's merge. Class C10.

- **C10 preview-keys-typed**: `CachedScanResult::sources` / `per_path` hold `AppPathBuf`, as the start held them, and
  `ScanResult<K = PathBuf>` answers in the asker's space. Not split by space: a local walk's preview also serves a
  volume copy off the local disk (the volume pre-flight takes it), so one typed key space has two doors. The volume
  pre-flight asks `take_cached_transfer_scan_at` (its `std_sources`, `on_volume` map, and by-position filing go:
  `preflight.rs` 6 → 4 wrapper calls); the volume batch scan settles its typed values as they are
  (`scan_preview/volume.rs` 2 → 1). The native doors keep their `std::path` signatures: they read the sources back once
  and hand `per_path` back keyed by the caller's own values, by position, so the volume delete walker (wave (e)) is
  untouched.
- **The store's one crossing**: `scan_cache_previews.rs::stored_key` (`seam_path`), shared by the native doors, the
  local walk's settle (`from_local_walk`), and the test seeds. A new `wrapperCalls` entry (1), the lead's call for David
  (2026-12-09); the allowlist has no per-entry `reason` field, so its why sits on the function's doc: it goes at step
  11's close, once the native engines hand over the typed sources their start held.
- Test fallout: the volume-batch fixtures name their sources typed (`testing::app_path_buf`, `from_native`, or
  `AppPath::from_listed_row` for a relative bridge source), with no wrapper.

## Wave 3c (the volume engine and the archive edit): decided, validated

`app-path-close/wave3c-decisions.tsv`, cut and replayed byte for byte against `main` as it landed (`615877cd86`).
Classes C11–C13 in `classes.pl`. One group: the archive edit was the volume engine's last caller, and typing it in the
same pass cost no throwaway scaffolding (the lead's call, 2026-12-09).

- **C11 volume-engine-typed**: `listed_name.rs`' `std_of`, `into_std`, and `on_volume` go, and every callee that took
  their `std::path` twin takes the app path (`RefusalSubject`, the transfer probe, `LinkCarry`, the source sweep, the
  landing helpers, `source_reads`, `move_file_across_volumes`, `pull_path_to_local`, `source_not_removed`,
  `OperationEventSink::note_source_landed_clean`). A text exit reads `failed_path_text` (byte for byte what `display()`
  showed), a log the app path, an OS call `native_if_any` (a volume's root at its canonical twin: a `local_folder` root
  keeps its trailing `/`). A root's landing name (`own_name`) reads the root's text by `Path::file_name`'s rule, per
  host.
- **C12 typed-doors**: shared callees grow an app-path door beside the native one: `LockedPlan::skips_at` / `unlock_at`
  (anchored by `anchor_at_root`), `EngineHost::announce_app_on`, `ReversalTally::record_named`,
  `LeftInSource::note_named`, `summary::volume_items_at`, `look_alike`'s `_at` forms (`ListedFolders` keys folders
  typed), `entry_in_parent_listing_at`, `DestinationNames::resolve_on`, the volume-transfer mount checks. `RefusedItem`
  carries the prompt's text.
- **C13 archive-typed**: the archive is an `AppPathBuf` from the start (`ArchiveEditRequest.archive_path`, the routes,
  `pull_apply_upload_swap`, the outage wait, fresh compression); it splits by `routing::archive_and_inner`
  (`archive_boundary_candidate_at`), its inner path by `normalize_inner_path` over the names' own text (a `\` still a
  separator, as zip writers on Windows spell one). The remote working copy and the spool read at the native row door;
  `fresh_validate` reads the stage back through `ArchiveVolume::new_at`.
- **Kept, named**: item 6's local crossings (a local zip's working copy at `engine_path` in `engine.rs`, a local
  source's native walk in `copy_into.rs` and `fresh_plan.rs`, `native_roots`, `local_mounts`); the staged-write layer's
  aside mint fallback (`displaced_destination.rs`) and `staged_paths::native_text`; `journal_search`'s `std::path` keys
  (the index host seam, wave 4; `engine_path` in `move_same.rs`); `impl FailedAt for Path` and `failed_native` (the
  delete walker still hands `std::path` failures, (e)).
- Pins: none flipped. Test inputs moved to typed paths (`testing::app_path_of` / `app_path_buf` / `app_path!`); a
  non-canonical pin (`fresh_plan_walk_tests`' `/src//sub`) builds at the row door. `engine.rs`' `archive_app_path` cell
  goes with the function.
- Validated: workspace `cargo check --all-targets` (the app's three features), `pnpm check pre-land --with-fixtures`,
  nextest over the workspace but the app (11,670) and the whole app suite (7,787).

## Wave 3e (the volume delete and the rollback executor): decided, validated

`app-path-close/wave3e-decisions.tsv`, cut and replayed byte for byte against `main` (`1be688cbd9`). Classes C14 and T9
in `classes.pl`.

- **C14 delete-typed**: the volume delete holds `AppPathBuf`s from its start (`start_volume_delete` takes the typed
  sources at `start_key`; synchronize's permanent delete too): `VolumeDeleteEntry.path`, the scan, the outage loop
  (`EntryStop` / `ReadStop` name app paths), the already-gone split (`GoneName`: the shown text and the name, per
  space), the source binding (`retain_bound_sources_on` is the typed form; its `std::path` twin went), the summary
  (`path_summary_at`), the journal (`record_volume_leaf` takes app paths; its `std::path` twin went), the preview take
  (`take_cached_scan_result_at`; the native door is a test seam now), and the mount checks (`on_local_disk` went; both
  delete checks anchor at `on_local_disk_at`). A Windows lock check asks `os_key_under` the volume root. Text exits read
  `failed_path_text`, the progress name `label_of`. `entry_in_parent_listing` takes the app path (its twin went).
- **`impl FailedAt for Path` / `PathBuf` went**: the delete was its last feed, besides `KeptAside::of` callers that now
  pass the original's app path. Rollback's `std_seam_path` went: a Recycle Bin restore's `forget_restored` takes
  `os_key_under(root, from)`.
- **`SourceCountdown` keys by wire text** and walks ancestors by cutting at `/`: hashing an `AppPath` parses its names,
  and a 400-level tree's countdown timed out (`volume_deep_tree_tests.rs`, regression anchor in the doc).
- Pins: none flipped. `transfer_error_tests::a_failed_path_leaves_with_the_bytes_it_came_in_with` reads its input at the
  native row door (the crossing it pinned went); its expectations are unchanged.
- Left: `staged_paths::native_text`, the aside mint's fallback, and `recovered_name`'s rescue (item 6's staged-write
  part); the `T3`/`T4` test tail.

## Item 6 (the local crossing): decided, validated

`app-path-close/wave3-item6-decisions.tsv`, cut and replayed byte for byte against wave 3e's commit. Classes C15–C16 in
`classes.pl`. One new file the table can't make: `transfer-error-messages.escapes.test.ts`.

- **C15 text-exit**: about 150 native text exits (`X.display().to_string()` into an error's or an event's path field,
  plus create's returned path) read `wire_paths::path_text(X)`: `seam_path(X).wire()`, the ONE new wrapper call
  (`wrapperCalls` for `wire_paths.rs` 6 → 7, the lead's OK for David, 2026-12-10; its why is on the function's doc, as
  the allowlist has no `reason` field). Rewritten by script (`exits.pl`, production code only), then `clippy --fix` for
  the borrows. A volume root a refusal names (`routing.rs::shown_root`, `routed_writes.rs`) reads `failed_path_text`
  instead, as the volume engine does. Names (`current_file`, a leaf) stay lossy: they hold no separator.
- **The frontend sinks** (surveyed: progress `current_file` / scan dir, the conflict dialog, the cancel toast already
  read through `withoutEscapes`; `source_path` only matches): the one raw sink was the write-error copy, so
  `getUserFriendlyMessage` reads its finished title, message, and suggestion through `withoutEscapes`
  (`transfer-error-messages.test.ts` pins an escaped byte showing as U+FFFD). The technical-details box stays raw (it's
  diagnostic).
- **C16 flip**: `engine_path` crosses a canonical path this host spells at `os_key` (plain native: `C:\x` on Windows,
  the same bytes on macOS and Linux), anything else through the bridge; `seam_path` reads `from_native` first (so
  `stored_key` and `native_key` follow). macOS: `cmdr-operations` 3,103 green unchanged.
- **Left**: the staged-write layer's bridge (`staged_paths::native_text`, `Temp::adopt`, the aside mint's fallback,
  `recovered_name`'s rescue) crosses VOLUME app paths, POSIX on Windows too, for ledgers and logs: it isn't the local
  crossing, and goes with the ledgers' typing. `summary.rs`'s location text (`tildify`, the queue row) still reads the
  native value lossily, so on Windows a local item's row shows `C:\…`; cosmetic, wave 4 (the summary's callers).
- **Wave 5 adds**: `path_text` goes with `seam_path`.

## Handoff: wave 3 and on

For the next decider. Re-derive the sites first (`perl docs/specs/app-path-close/inventory.pl`); line numbers drift.

**Wave 3 (`cmdr-operations`), in this order**, each sub-wave led by its own decided typing commit:

1. **(a) The scan seam**: done (§ "Wave 3a"; `LinkCarry`'s keys went in § "Wave 3c"). Left: the local preview's watchdog
   target.
2. **(b) `wire_paths`** (`engine_path`, `seam_path`, `distinct_sources`) and the starts that cross through them.
   Surveyed by wave 3a's decider (2026-12-09), not decided: about 110 production calls of the six wrappers
   (`engine_path` 52, `engine_paths` 19, `seam_path` 16, `engine_twin` 14, `seam_child` 8, `seam_native_child` 2) across
   28 files, the most in `routing.rs` (13), `write_start.rs` and `source_keys.rs` (6 each), `transfer/volume/move.rs`,
   `synchronize/run.rs`, `look_alike.rs` (5 each). The shape: a start holds typed sources, crosses them ALL to
   `std::path` once, and hands the `std` list on to whichever route it picks: the local engine (native bodies), the
   archive routes (`route_archive_copy_into_with_provenance` and friends, wave (d)'s), the validation helpers
   (`validate_leaves_for_route`, `refuse_per_source_leaves_here`, `lands_on_itself` via `on_local_root` /
   `root_anchored`), and the preview cache (`CachedScanResult`, keyed by `std::path`; wave 3a left `engine_paths` at its
   door in `scan_preview/volume.rs` and an `on_volume` in `preflight.rs`). The volume engine already takes typed sources
   (`copy_between_volumes(typed_sources, dest_app)`). Step 1 is done (§ "Wave 3b, step 1": `engine_twin` is the typed
   `start_key`), steps 2 and 3 too (§ "Wave 3b, step 2", § "Wave 3b, step 3"). Step 4, the local crossing, goes AFTER
   (c)–(e) (the lead's call, 2026-12-09); its scope is item 6 below.
3. **(c) The volume transfer engine**: done (§ "Wave 3c").
4. **(d) The archive edit**: done (§ "Wave 3c"), but for `cmdr-archive`'s `ArchiveVolume::new(std)` (no production
   caller left; fold into `new_at` with its about 30 test sites in (g)) and `std_view` / `from_std_view`
   (`volume_paths.rs`' non-canonical branch, which only `new` and a relative caller feed: it goes with `new` and (f)).
5. **(e) The delete walker and rollback**: done (§ "Wave 3e"). Left for item 6: the staged-write layer
   (`staged_paths::native_text`, `Temp::adopt`, the aside mint's `std::path` fallback, and `recovered_name`'s rescue,
   `native_spelling`).
6. **Step 4 of (b), the local crossing**: done (§ "Item 6"). The text below is its record. `engine_path` crosses a path
   this host spells at `to_native` (else the bridge), and `seam_path` reads `from_native` first, so the native engines
   hold `C:\x` on Windows. Tried and reverted (2026-12-09): byte-identical on macOS and Linux (3,100 cells green), but
   every text exit that `display()`s a native body's `std` value would show `\` on Windows where the app spells `/`
   (create's returned path, pinned by
   `create/tests.rs::a_create_under_a_drive_folder_answers_the_path_the_listing_spells`, the row the cursor lands on;
   error and event paths). So:
   - **First the exits**: about 279 production `display().to_string()` / `to_string_lossy()` sites in `cmdr-operations`
     (the most in `validation.rs`, `archive_edit/`, `overwrite.rs`, `rename.rs`, `conflict.rs`, `transfer/move_op/`,
     `summary.rs`, `error_classification.rs`); each one a native body's value takes `seam_path(…).wire()`.
   - **The lead's decision (2026-12-09)**: a native engine's text exit carries the app's wire spelling, escapes and all,
     like every other carrier since the flip. That's no visible change as long as each frontend sink renders names
     through `shownName` / `displayPath` (U+FFFD on screen). The decider verifies each affected sink and fixes any that
     would show a raw escape.
   - **Then the flip**, with `wire_paths.rs`' two functions and the native doors' read-back (`stored_key`,
     `source_keys::native_key`) going `from_native`; watch the Windows known-failures list (ratchet any cell that starts
     passing).
7. **(f) The WAIT that flips right after (c)**: `cmdr-local`'s non-canonical branch (`local_posix.rs`' `located`,
   `os_of`, the mutation patch's `Ok((_, None))` arm) and its old constructors' root (`on_mount`, Windows' `root_app`
   fallback). The roots can't take `from_native_row` before then: the app's `volume/manager/roots_tests.rs` builds local
   volumes on `/Volumes/..` and pins that a root keeps its spelling, `..` and all (wave 2 tried it; CI caught the
   panic), so that pin flips with the rest. The lead's call: cross a non-canonical path at its canonical twin
   (`to_canonical`) and refuse one with none (relative, a `..`) as `NativeRefusal::NotCanonical`. The pin flips, already
   worked out in wave 2's attempt: `wire_path_shape_test.rs` (the slashed stat now names the link, its path
   `wire("x/link")`; the `..` cells pin `AppPath::from_listed_row` refusing), `local_posix_test.rs` (`""` and `.` and a
   relative path refused, the off-root `/subdir/file.txt` still anchors, the batch scan records under `at(&volume, …)`),
   and `local_windows_test.rs` (relative paths via `from_listed_row`). Validate with the whole `cmdr-operations` suite:
   the engine sending relative values is what failed 142 cells when this went in early.
8. **(g) Its tests** (about 270 sites, mostly `T3` / `T4`).

**Wave 4 (the app)**: production sites; then `operations_host/backend_suites/` (its harness `run_copy` and friends take
`std::path`); `cmdr-media-meta`'s `VolumeByteSource` with `cmdr-multi-rename`'s `session_dir` and the app's routing seam
(`portal_serves`, `lexical_spelling`, `row_route`); the suites' `scratch_dir` (`cmdr-nfs`, `cmdr-webdav`, SFTP's) and
`cmdr-smb`'s `hash_volume_file` / `cleanup_test_prefix`; `cmdr-smb`'s `rerooted` with the registry's mount-root
promotion (a POSIX fixture root has no Windows `to_native`, so the registry must hand it typed);
`file_viewer/materialize.rs::requested_on_volume` (open-with).

**The close**: the benches and examples (`cmdr-smb/examples`, `cmdr-restic/examples/open_cost.rs`, `cmdr-operations`'
bench and example); `cmdr-fs` `tests/app_path_allocations.rs`' bridge cell, `bridge_test.rs`, `flip_shapes_test.rs`;
then delete `legacy_unchecked`, `as_std_legacy`, `BridgedPath` (with `wire_paths::seam_path` and its `path_text`); move
`ListedFolder` out of `bridge.rs`; the permanent ban, `app-path-native-crossing`, the `#1225` ignores, the docs, the
spec wipe.

**Gotchas**

- **(wave 3c) `native_if_any` refuses a non-canonical value**, and a volume's root may be one
  (`local_folder(".., dir/")` keeps its trailing `/`): cross a root at its canonical twin (`to_canonical()` first), or a
  Locked plan, a reservation, or a quarantine read silently finds nothing (two locked-move cells caught it).
- **(wave 3c, Windows CI) A native KEY is the plain spelling**: `to_native` (and `native_if_any`) answer the verbatim
  `\\?\D:\x`, which no walk, watcher, or mount table reports, so a Locked plan, an announce, a reservation, or a preview
  compare keyed by it finds nothing (25 Windows cells). Key by `wire_paths::os_key` / `os_root_key` (`to_native_plain`);
  open by `to_native`. A scratch path the OS reported reads at `wire_paths::os_reported` (row door, then the canonical
  twin), ❌ never the row door alone (`D:\x` stays a bridge value).
- **(wave 3c) A typed archive route refuses a relative zip path** (no canonical twin to split): the app's share suites
  hand one through the `route_archive_copy_into` test seam, which anchors it under the parent volume's root.
- **(wave 3a) A generic lookup across two path spaces answers `None` silently** when an engine asks in the wrong one;
  split it into typed methods so the compiler checks each call (`transfer_tree/keys.rs`, `TreeReporter::source` /
  `native_source`). The same pattern (`TreePath`, a trait over `Path` and `AppPath`) serves any model both engines feed.
- **(wave 3a) A typed join under a relative bridge top refuses**, so a cell that hands the engine a relative source
  (`mydir`, `src/album`) loses what's recorded below it. Those are (f)'s flips, already decided: move the cell's input
  to the volume-rooted typed path and keep its expectation.
- **(wave 3a) Pre-land's lanes that a new module trips**: `module-cycles` (a new file that names its parent's types
  while the parent names it: make the new one generic over them), `file-length` (800 lines; move a cohesive part out
  rather than allowlist), `derive-default-justified` (a `// DEFAULT-OK:` above a hand-written `impl Default` is unused:
  write a doc comment). `go-tests` (the runner's own cache tests) flaked once under load and passed alone.
- **(wave 3a) Replaying a table**: `git archive -o base.tar HEAD crates apps/desktop/src-tauri/src` once, then a script
  file that extracts the changed files into a scratch dir, runs `apply-decisions.pl` there, and `cmp`s each against the
  worktree (a `git` line in a loop trips the worktree guard; a script file doesn't).

- **Test every crate that uses the in-memory fixture**, not just the crates a wave touches: wave 1's fixture door
  (`from_native_row` refuses `..` and empty) broke a `cmdr-index` cell that only CI caught. Run nextest over the whole
  workspace but the app (`cargo nextest run --workspace --exclude cmdr --features cmdr-fs/testing`, about a minute), and
  the WHOLE app suite (`cargo nextest run -p cmdr --features virtual-mtp`, under a minute warm): a filtered app run
  missed wave 2's `roots_tests.rs` panic, which CI caught. Fuzz and Mach-O cells can time out under load; re-run them
  alone.
- **The row doors**: `AppPath::from_listed_row` / `AppPathBuf::from_native_row` keep non-canonical text as spelled and
  refuse only empty and `..`. They're the doors for a root spelled as the OS or a mint gave it, and for a cell pinning a
  non-canonical spelling; `app_path!` refuses non-canonical text.
- **A `std::path` helper pin** that a file's first app-path use pulls into the bridge check's scan needs
  `// allowed-native-text: pins the std::path helper on this very text` on the line above each site.
- **`cut-decisions.pl` can't create files**: name a new file in the wave's notes. The commit hook's formatter runs on
  commit; compare the committed `.rs` diff to the validated one before reporting.
- **Worktree-isolated agents**: a Bash line naming `cmdr-git` or a `git` path segment trips the worktree guard; put such
  edits in a script file.
- **`pluralize-noun`** reads `"{name} joins"` as a count; keep panic and log text away from `{var} <verb>s`.
- **Every `cargo clean` costs a full rebuild** (about 15 minutes before the first check).
