# Cross-volume transfer details

Pull-tier docs for `transfer/volume/`: the copy and move engine that spans Local ↔ MTP ↔ SMB ↔ archive backends, its
merge and conflict semantics, the rollback ledger, the destination pre-check, small uploads, and how a failure names the
item it happened on. Must-know invariants live in `CLAUDE.md`.

The shared scaffolding this engine runs on is documented one level up, next to the code that owns it: staging
(`../DETAILS.md` § "File writes are staged"), the parked-chunk pause (§ "Pause reaches between chunks"), the stall
signal (§ "The stall signal"), per-file retry and its watchdog (§ "Retrying one FILE, and the watchdog that ends a wait
nothing else will"), and cancel/rollback against a parked driver (§ "Cancel and rollback reach a parked driver").

The both-local delegations carry the config's `TransferLeaves` into the native engines, a per-source map re-keyed
(`rebased`) in the same step the sources are re-rooted (`on_local_root`). Every driver here names each source's landing
path from them before the pre-check probes it: the serial async driver (`chosen_for`, ahead of a rename-by-move's target
name, then `landing.rs::top_level_precheck`), and the concurrent copy driver (`leaf_of`, in
`copy_concurrent_source.rs::prepare_source`, the name its `DestNameIndex` lookup asks about). Contract: `../DETAILS.md`
§ "Named destinations".

## Files

Where a symbol lives and who calls it: `codegraph_search` / `codegraph_explore`. The area's shape and its invariants:
`CLAUDE.md`. Only the layout facts neither of those carries live here:

- **The concurrent copy driver is four files, one per stage of a source's life**, over one borrowed context
  (`copy_concurrent_context.rs`, apart so no stage imports the driver). `copy_concurrent.rs` turns the window
  (`ConcurrentDriver`: fill, wait, plus the drain-deadline tiers); `copy_concurrent_settle.rs` records what came back
  (`Settlements`: tallies, journal rows, rollback ledgers, the first failure); `copy_concurrent_source.rs` decides what
  a source needs before it can join it (`ConcurrentCopy::prepare_source`: the directory question, the destination
  pre-check, the SYNCHRONOUS conflict resolve, skip accounting); `copy_concurrent_task.rs` streams one source end to end
  (`run_copy_task` over an owned `CopyTask`, plus the two result payloads). The task's inputs are OWNED, which is what
  keeps its future `'static` so it SPAWNS (a `JoinSet` on the engine's runtime) — ❌ don't reintroduce a borrow there:
  it would force the tasks back into futures only the driver polls, the shape that deadlocked in ERR-8MEX6.
  `copy_concurrent_driver_tests.rs` drives `drive_transfer_concurrent` and `prepare_source` directly, because the
  post-loop's delete-capability split (below) means an end-to-end assertion can't tell a right rollback ledger from a
  wrong one.
- **The engine is a dispatcher over two halves, with the file half as the leaf.** `strategy.rs` dispatches ONE source
  (`copy_single_path`, `resolve_source_is_directory`, `pull_path_to_local`); `stream_pipe.rs` moves one file's bytes
  (`stream_pipe_file`: staging, retry, outages, the auto-yield tuning, both cancel tiers) and calls neither half back.
  It's a step runner: `stream_pipe.rs` holds the runner and its one fault decision, `stream_pipe_steps.rs` the steps
  (open, write or carry a write on, land), `stream_pipe_cut_off.rs` the two that settle what a cut-off call did,
  `stream_pipe_measure.rs` a source of unknown length's progress basis and measuring pass (§ "A source of unknown
  length"), with `remembered_source.rs` replaying the first stream's metadata to a carried-on one (`../DETAILS.md` §
  "Carrying a file on after a long outage"). What a landed file reports (`PipedFile`, `landed_at_final_name`) is a leaf,
  `piped_file.rs`, shared with `server_side_copy.rs` and `sequential_extract.rs`, so the server-side copy never imports
  `stream_pipe.rs` back (it would close a module cycle). The vocabulary both halves and both drivers speak
  (`FileWindow`, `MergeCtx`, `MergeProbe`, `CreatedPaths`) sits beside them in `merge_ctx.rs`. `merge.rs` walks a tree
  (`copy_directory_streaming`, `resolve_merge_child`): a directory child is a level the walk descends into (§ "The walk
  keeps its depth on the heap"), a file child goes to `stream_pipe.rs` through `merge_leaves.rs` (the walker's
  `LeafPool`, its one-file leaves `copy_leaf` and `copy_link_leaf`, and the refused-name half: a name the destination
  won't take is asked about on the walker, ❌ never in a leaf). What an agent's walk leaves where it is, and how that's
  counted, is `merge_left_by_agent.rs`. `sequential_extract.rs` reuses the same walk in plan mode, which is why the
  merge/conflict/rollback code is not reimplemented for one-pass archives; `sequential_batch.rs` gives several selected
  top-level files of one such archive one decode pass (§ "One-pass sequential extract"). `folder_metadata.rs` holds what
  the walk notes about the folders it created, stamped once the subtree landed, and `landed_flags.rs` the flags a FILE
  waits to wear until its landing (both § "Copies keep the source's metadata").
- **The move is three files, and the dependency runs ONE way.** `r#move` is the DISPATCHER and nothing else: it picks
  both-local with no new names (`local_move_start`, one level up) FIRST, then same-volume (`move_same`), then
  cross-volume (`move_cross`), and owns the managed-op lifecycle around whichever it picked. Local goes first because
  `LocalPosixVolume::rename` has no cross-device fallback (`EXDEV`): a move between two folders of one local volume can
  still cross a filesystem boundary, and only the local engine splits renames from staged copies. Every door (the
  window, the approval bridge, an agent's tool) reaches it through `start_volume_move`; a rename that runs as a move
  (new names) keeps `move_same` on a local volume. Both engines are leaves under it. ❗ Nothing in an engine may import
  the dispatcher back — that is exactly what the three `FetchFut` / `ResolveFut` / `TransferFut` aliases used to do from
  `r#move`, and three lines of type alias were the whole of a three-module cycle. They live with the driver whose
  contract they are now (`../transfer_driver/mod.rs`), which also single-sources the shape `copy_serial.rs` had been
  restating privately. Shared vocabulary between the dispatcher and its engines belongs in `transfer_driver` or in
  `preflight.rs`, ❌ never in the dispatcher. One engine may hand off to the other: `move_same` calls
  `move_cross::move_volumes_with_progress` when a rename copies (§ "A same-volume move whose renames copy"), and
  `move_cross` names nothing back, so the edge stays one-way. `move_cross` holds each landed source (`held_source.rs`)
  in `held_sweeps.rs` (one destination barrier per batch, the mount-table question about each local side,
  `local_mounts.rs`, then the sweeps it proves, `source_sweep.rs`, off what the copy carried, `source_ledger.rs`; what
  went, `removals.rs`; what stayed for want of a date, `undated_originals.rs`, § "Originals without a date"; what a
  stopped move left in both places, `both_places.rs`, `../../../DETAILS.md` § "Files in both places"), whose rule lives
  in `../DETAILS.md` § Durability, "Cross-volume move". Inside one volume it first sets aside `folders_that_stay.rs`,
  unlisted, and refuses an agent's rename that would split a folder (`rename_carries.rs`, which a one-call move asks for
  what it would carry).
- **`link_carry.rs` decides which symlinks a copy lands as symlinks** (§ "A copy carries a link as the link"), read by
  `preflight.rs`, `strategy.rs`, and `merge.rs`; `stream_pipe.rs::land_link` lands one. `link_carry_in_moves.rs` is the
  same for the one kind of link a move takes as itself.
- **`links_last.rs` makes the links of an archive once the copy's last file and folder are in** (§ "An archive's links
  land last"). `links_last_tests.rs` pins what a person sees, `links_last_attack_tests.rs` the safety rules,
  `links_last_undo_tests.rs` the undo and two extracts at once, on `links_last_test_support.rs`'s real disk and a
  folding one.
- **`sources_at_turn.rs` settles what a cross-volume copy copies once it's admitted**: its own sources, held to their
  binding, or what a planner aboard says (`PlansAtTurn`, an extract's: `../../../DETAILS.md` § "Extracting a whole
  archive"). A trait object, since the planner's module starts copies itself and naming it here would close a cycle.
  `free_folder_name.rs` picks the name of a folder that must be a new one.
- **`replaced_by_link.rs` asks every Overwrite whether the incoming link leads to what it would replace**, called from
  `conflict.rs::enact`. The rule and what each kind of server can answer: `../DETAILS.md` § "A link never replaces what
  it leads to".
- **`link_cycle.rs` stops the merge walk following a link back up its own path** (§ "A followed link never leads back up
  its own path").
- **`refused_item.rs` turns a failure into the refused-name question** for the item its caller owns (a merge walker's
  leaf, or a top-level source), through `../../refused_name.rs`. `../../../DETAILS.md` § "A name the destination
  refuses".
- **`failed_item.rs` asks whether the operation goes on without a failed item**, with the looks at both ends that takes
  (`../../../DETAILS.md` § "Carrying on past a file that fails"). `rename_merge_outcomes.rs` is how one child of a
  rename-merge ended: moved, or failed and left where it is.
- **`conflict.rs` DECIDES; its siblings ask, compare, and answer.** The resolver keeps the policy
  (`resolve_volume_conflict`, `apply_volume_conflict_resolution`) and says where an item lands or why it stays
  (`ClashOutcome`); `conflict_prompt.rs` puts a Stop clash to a person and waits for the answer, under the dispatch lock
  its caller holds; `conflict_conditional.rs` compares the two sides for "overwrite smaller" and "older".
  `top_level_conflict.rs` is the serial copy's and cross-volume move's top-level resolver closure, built from ONE
  capture set (`TopLevelConflicts`) so the two drivers can't drift on what it reads. `landing.rs` answers where a name
  lands before any of that (§ "Look-alike names and new-name spelling"). A file Overwrite's swap is no resolver's
  business either: the resolver answers `Replaces::Swap`, and the write's own landing makes it (`../staged_write.rs`,
  `WriteStaging::StageOverOriginal`), at every write site alike. `item_identity.rs` holds `is_the_same_item` /
  `is_the_same_volume_path`, asked by three callers that resolve no conflict at all (`copy.rs`'s bulk skip,
  `move_same.rs`, `../../routing/landing.rs`'s pre-flight). Neither belongs behind a policy module the callers don't
  want.
- **`conflict.rs`'s tests are three `#[path]` children, one per question the resolver answers**: `conflict_tests.rs`
  (merge safety, what a file Overwrite resolves to), `conflict_conditional_tests.rs` (`OverwriteSmaller` /
  `OverwriteOlder`, on hints and on `get_metadata`), and `conflict_cross_type_tests.rs` (a blanket policy never crosses
  types). `conflict_same_item_tests.rs` is a `#[path]` child of `item_identity.rs`, which is where its subject lives. A
  test name reads `conflict::<child>::<test>` rather than the flat `conflict::tests::`.
- **`move_file.rs` is the per-FILE cross-volume move**, under the operation-level driver in `move_cross.rs`: one
  `stream_pipe_file` plus the source-side removal, no scan, no conflict resolution, no journaling. It exists because the
  operation-log rollback restores one already-decided leaf at a time and needs the staging, retry, stall detection, and
  mid-file cancel that only `stream_pipe_file` has. Between two of this computer's own drives `move_file_native.rs`
  lands the file instead, through the local engine's `copy_file_with_strategy`, as the move itself did: it keeps the
  exact mode and Windows' data streams, and its bytes are owed to the operation's barriers (`flush_landed_natively`).
  That step reads to the end the drive tells, so `land_file` holds the count to the file's size, as a streamed read is.
  Between the two it runs the destination's barrier (`flush_writes`), and it removes only a source that's provably what
  it read, a link by where it leads: otherwise both stay (`cmdr-operation-log/DETAILS.md` § "A move back that's half
  done"). The three steps are functions of their own (`land_file`, `prove_durable`, `remove_landed_source`), since the
  undo runs the middle one once for many files (§ "Many files share one flush" there). `move_volumes_with_progress` is
  the wrong granularity, and it's `#[cfg(test)]`-only outside anyway.
- **`strategy_*_tests.rs` are shallow engine tests**; the full merge + policy pipeline is pinned by the copy-side merge
  suite. That suite is three files split by contract, all declared from `copy.rs`: `merge_tests.rs` (per-file conflict
  resolution INSIDE a directory merge, and the fixtures `make_rich_merge` / `make_deep_clash_with_bigger_dest` it owns),
  `merge_dir_vs_dir_tests.rs` (the "always merge, never prompt" contract and its boundary, the type mismatches and fresh
  levels that are NOT dir-vs-dir merges), and `merge_dispatch_mutex_tests.rs` (the conflict-dispatch mutex across
  concurrent and nested merges). A new merge test adds itself to the matching contract rather than growing one file. Two
  more, declared from `mod.rs`, pin the walk's SHAPE rather than a per-level contract: `merge_walk_tests.rs` (every call
  each volume sees over one nested fixture, in order, through `FaultyVolume::journal`) and `deep_tree_tests.rs` (a
  400-level copy and move on a copy worker's 2 MiB stack), both § "The walk keeps its depth on the heap".
- **The copy suite is split by contract, all declared from `copy.rs`, and `copy_tests/` is the general suite rather than
  the default one.** It is a directory of five children named after what each holds: `scan.rs` (config defaults, the
  skipped-count suffix, the scan/preview happy path over both volume types, and the batch-scan progress callback),
  `progress.rs` (the multi-file execution matrix and what a running copy reports), `conflicts.rs` (the Skip and
  Overwrite policies plus the two cross-type overwrites), `cancellation.rs`, and `destination.rs` (the destination
  auto-create, and a destination fault naming itself rather than the source). Each of the others owns a named contract:
  `copy_space_tests.rs` (the destination free-space pre-flight as a matrix: can't tell / a real ceiling / no ceiling,
  each asserted through BOTH the preview and the copy, since the two ask independently; plus a destination spanning
  several filesystems, judged by its FOLDER's filesystem in both directions), `copy_precheck_tests.rs` (is this
  top-level name taken), `copy_prescan_reuse_tests.rs` (what the scan's findings let the copy skip — the size hint
  instead of a rescan, the pre-known conflicts as one upfront bulk skip — and the skip-mode-only and stale-entry guards
  on both), `copy_crashsafe_tests.rs`, `copy_rollback_tests.rs`, `copy_cancel_tests.rs`, `copy_failure_drain_tests.rs`
  (one source fails while its siblings are mid-stream), `copy_retry_tests.rs`, `copy_outage_tests.rs` (a share that
  drops and comes back, or doesn't, the start-up steps before the first file included), `copy_source_hint_tests.rs` (the
  ABSENT hint specifically, the other half of the pair), `copy_staged_write_tests.rs`, `copy_extract_out_tests.rs`,
  `copy_window_tests.rs`, and the two `copy_concurrent*_tests.rs`. The fixtures `make_state` / `make_volumes` live in
  `copy_tests/mod.rs` and every sibling reaches them as `super::tests`. ❗ Tests for a symbol ANOTHER module owns belong
  to that module's suite, not here: `map_volume_error`'s are `transfer_error_tests.rs`, `remove_tree`'s are
  `cleanup_tests.rs`. Both sets sat in the copy suite once, which is how `remove_tree` came to look untested from
  `cleanup_tests.rs`.
- **`double_routes_tests.rs`** proves a plain `InMemoryVolume` reaches each route its server knobs pick
  (`crates/cmdr-fs/DETAILS.md` § "The server answers `InMemoryVolume` can be told to give"), each cell beside a control
  on a double without the knob: a one-step replace versus a swap through an aside (told apart on a delete-refusing
  destination, where only the swap leaves its aside), a server copy versus a stream, and the window.
- **The same-volume rename-merge suite is six files split by subject**, all declared from `mod.rs` and sharing the
  fixtures in `rename_merge_test_support.rs` (which also holds the reason the whole family runs on `LocalVolume` over a
  tempdir: `InMemoryVolume` models neither real subtree-rename nor empty-only-delete semantics). `rename_merge_tests.rs`
  holds the merge semantics (prompts, file policy, source-dir cleanup, the dest-inside-source guard, symlinks, and why a
  merged folder isn't reversible); the other five each carry the backend or rig their family needs:
  `rename_merge_cancel_tests.rs` (a volume that cancels on the first child rename), `rename_merge_case_fold_tests.rs` (a
  `CaseInsensitiveVolume` for the late-detected collision), `rename_merge_walk_tests.rs` (a counting volume for the
  no-subtree-walk perf pin), `rename_merge_stat_tests.rs` (a stat that refuses to answer), and
  `operations_host/backend_suites/rename_merge_mtp_tests.rs` (a virtual MTP device).
- **Naming a destination is `naming.rs`, not `conflict.rs`.** `find_unique_volume_name` (plus `resolve_local_path`, the
  root-anchoring its `O_EXCL` reservation needs) walks `unique_name::AppNameCandidates` (the shared ` (N)` sequence over
  an app path's own split and join, so a POSIX server's `a\b.txt` numbers as `a\b (1).txt` beside it on Windows too,
  #1470) and owns only HOW a pick is held on a volume; `conflict.rs` decides POLICY and asks it for a name. The resolver
  takes and answers app paths (`ResolvedConflict::write_path`), and the op's `ClaimedNames` ledger keys the pick and its
  placeholder by that app path (`claim_on_volume`, `hold_placeholder`, `release_placeholder`). Its tests are
  `naming_tests.rs`.
- **Duplicating in place is pinned once, for both engines**, in `self_collision_tests.rs` (declared from `mod.rs`, so
  `super::` is `volume`): it drives the real `copy_volumes_with_progress` and `move_within_same_volume_with_progress`
  over one `InMemoryVolume` used as BOTH sides, and pins the folding cases at the `resolve_volume_conflict` seam,
  because `InMemoryVolume` is itself case- and normalization-sensitive.
- **The move suite is split by subject, all declared from `move_cross.rs`** (beside the engine they mostly drive;
  `super::super` is `volume` from there, the same as before): `move_tests.rs` (cross-volume happy path, conflict matrix,
  bulk skip, dest auto-create), `move_same_tests.rs` (the same-volume rename path), `move_cancel_tests.rs`,
  `move_failure_tests.rs` (swap-rename failure and error naming), `move_progress_tests.rs` (byte totals, scan tallies,
  leaf granularity), and `move_merge_tests.rs` (the no-byte-lost policy matrix, which owns its own fixture trees), plus
  `move_held_sweep_tests.rs` (one barrier per batch, and what a stop keeps) and `move_vanished_tests.rs` (a local drive
  on either side leaving before or during the sweep, on a current-thread runtime so `transfer_sides::test_hook` reaches
  it), and `move_group_tests.rs` (originals that go side by side). Fixtures every suite shares (`make_state`,
  `make_state_with_interval_ms`, `make_volumes`, `config_default`) plus the `CancelAfterFirstSink`,
  `SampleInFlightTableSink`, and `MoveRenameFailsDestVolume` doubles live in `move_test_support.rs`, reached as
  `super::test_support` — a new move test adds itself to the matching subject rather than growing one file.
  `SampleInFlightTableSink` is the only way to see the probe's in-flight table: it renders the table from
  `emit_progress`, which the destination calls from inside `write_from_stream` and therefore inside the
  `CURRENT_TASK_PROBE` scope. Outside that window the row is already gone.
- **A `*_tests.rs` file is a `#[path]` CHILD of the module it pins**, not a sibling of it: `copy_tests/mod.rs` is
  `volume::copy::tests` and `strategy_pause_tests.rs` is `volume::strategy::pause_tests`. So inside one, `super::` is
  that parent module and `super::super::` is `volume` — one level shallower than the same text at file scope in
  `copy.rs`. A `copy_tests/` child sits one level deeper again, so `super::` there is the suite and `super::super::` is
  `copy`. Check which scope you are in before touching a `super::` chain here; a wrongly-deepened one can still compile
  against a same-named module at the other level.
- **`crates/cmdr-operations/tests/backend_suites/copy_bench.rs` is `#[ignore]`d** and needs a QNAP NAS plus
  `SMB2_TEST_NAS_PASSWORD`, so it never runs in CI.
- **The test-support files are split by what they fake.** `forward_volume_test_support.rs` holds
  `forward_volume_methods!`, the macro every `Volume` double builds its boilerplate from, with an arm for every trait
  method (`forward_volume_arms_test_support.rs`) but `as_any` and the feature-gated `inject_error`
  (`forward_volume_tests.rs` reads the trait's source and fails on a method with no arm). Its list form forwards the
  methods a double names, and a double hand-writes only what it lies about; its full form writes the whole
  `impl Volume`, so a transparent wrapper can't fall through to a trait default unseen, and swaps a `source` that is the
  wrapper itself for its inner volume in the server-copy pair (the engine hands every layer the outermost one); its
  `traced by hook` clause hands each async call's name, path arguments, and whether its answer can carry a `VolumeError`
  to the wrapper as it's made, and does what the hook's `Firing` says: answer with an error instead of calling the inner
  volume, or run work once the inner call returns (the fuzzing harness's call trace and interrupts; `TracedArg` picks
  path arguments by type, `FaultProbe` fallible answers, both in `forward_volume_traced_test_support.rs`). ❗ Forwarding
  a derived method (`list_directory_with_cancel`) skips the wrapper's own `list_directory`: a wrapper that intercepts a
  call routes the methods derived from it to the interception. `faulty_volume_test_support.rs` holds `FaultyVolume`
  (wrap any volume, arm the Nth call to a named operation to fail, or with `failing_call_at` the Nth call AT ONE PATH,
  which is how a concurrent cell names its file). `round_trips_test_support.rs` holds `RoundTrips`, a server far away:
  its looks and deletes overlap, and a test hears each step of each. `strategy_test_support.rs` holds the doubles that
  are slow, stale, flaky, or wedged (`SlowSource`, `FlakyDest`), `cleanup_test_support.rs` the ones that misbehave on
  `delete` (`RecursiveDeleteVolume`, `UndeletableSource`), and `strategy_yield_test_support.rs` the yield and pause
  sources with their tuning guard; `strategy_dest_yield_test_support.rs` holds the two upload destinations the
  destination-yield suite drives (`ForegroundBusyDest`, whose share signal a test scripts through a `BusyVolumes`, and
  `PanicIfProbedDest`, which fails loudly if a non-opting target is ever probed); `copy_wedge_test_support.rs` holds the
  STREAM doubles (`GatedChunkStream`, `IncrementalDest`), which control WHEN bytes arrive and are a different axis
  entirely. ❌ `FaultyVolume` over an `InMemoryVolume` can't show a half-written destination — the in-memory store
  buffers a whole file and creates it at the end — so partial-destination cells use `LocalPosixVolume`.
- **An armed fault that never fires reads exactly like a passing test.** A cell that arms `FaultyOp::IsDirectory` on the
  source and then lets the operation run a REAL preflight scan gets a confident `is_directory` hint in `source_hints`,
  so `resolve_volume_conflict` takes its `Some(hint)` arm and never probes. The cell then asserts the UNFAULTED behavior
  — for a cross-type Overwrite, the documented rename-aside of the destination — while reading as though it covered the
  unanswerable-probe case. Two halves keep that honest: seed an empty-`per_path` preview
  (`seed_incoherent_scan_result_for_test`) so no hint exists and the probe actually happens, and assert
  `FaultyVolume::fault_fired(op)` so a cell that stops reaching its own fault fails instead of quietly changing subject.

### The safety oracle

`safety_oracle.rs` (a facade over `safety_oracle/`) states ONCE what a copy, move, or delete must have left behind, and
every suite that asserts data safety routes through it. Two APIs over the one promise:

- **The fixed spec** (`spec.rs`, `assert_operation_was_safe` with a `SafetySpec`): a cell lists one operation's source
  files, deliveries, and dest-only files by hand. `merge_tests.rs`, `move_merge_tests.rs`, `safety_grid_tests.rs`, the
  safe-replace grid, and the network scenario suites assert through it. Its three clauses are below.
- **The step oracle** (`step.rs`, `assert_step_was_safe`): judges ANY step from a `Snapshot` before and after it
  (`snapshot.rs`), what the person asked for (`StepAct`), and the terminal event (`Outcome`), so a generated program
  needs no spec. The generated-sequences harness (`../../fuzzing/DETAILS.md`) judges every step through it. § "The step
  oracle" below.

The fixed spec's three clauses:

1. **No byte the user didn't approve is gone from either side** — every source file's content is readable from the
   source tree or the destination tree. Searched by CONTENT over whole trees, ❌ never by path: Rename relocates a
   clashing item to a `name (1)` sibling, and for a clashing DIRECTORY that shifts every file inside it. Fixture
   contents are unique per file, so presence in the bag is an honest "the data still exists".
2. **Every byte the user did approve is at the destination**, at the path they'd go looking for it. A caller lists only
   the deliveries that hold under EVERY policy it drives (the source-only files); where a CLASHING file lands is a
   policy question, and clause 1 already covers it. An operation with no destination (delete) has no clause 2, and
   `safety_grid_tests.rs` says so per cell rather than passing an empty list and calling it covered.
3. **Every dest-only file the source didn't shadow is untouched**, byte for byte. That's the merge invariant.

**Decision**: the oracle is shared; the two merge FIXTURES stay separate. **Why**: `merge_tests.rs::make_rich_merge` and
`move_merge_tests.rs`'s `build_merge_source_tree` / `build_merge_dest_tree` are different trees, not two spellings of
one. The clash contents differ (`b"SRC-clash-larger"` versus `b"SRC-c"`), which is what decides whether
`OverwriteSmaller` resolves to an overwrite on the copy suite and to a skip on the move suite, and the move fixture
carries a second cross-type clash (`/album/swap2`). Unifying them would quietly weaken a policy assertion, which is the
worst possible outcome for a change whose proof is "both suites stay green". ❌ Don't fold the fixtures together as a
rider on something else; it's a policy-by-policy review of its own.

#### The step oracle

A `Snapshot` holds every entry of every volume (keyed by the volume's NAME, which is what a leftover group's
`volume_name` says) with its kind, bytes, and date, read off the `InMemoryVolume` under every wrapper so it makes no
traced call. Every path is classified: **scratch** if any component is `cmdr_fs::staging::is_cmdr_scratch_name`,
**rescue** if its leaf is a ` (recovered)` name (`unique_name::is_recovered_name`), else the **user's**. Names are found
the way the engine finds them (`Snapshot::find`): exact bytes first, else the one sibling that differs only in Unicode
form (§ "Look-alike names and new-name spelling"), so a delivery a composing volume wrote in NFC still counts.

**Archives** (`snapshot.rs`, `archive_read.rs`): every `.zip`-named file outside scratch space that reads whole (the
`zip` crate decompresses every entry, and the app's own reader, an `ArchiveVolume` over the store, lists it) is also
expanded: a folder at `<archive>!` and every entry the reader shows at `<archive>!/<inner>`, with the reader's dates.
One that doesn't read whole stays a plain file. So does an archive's scratch sibling (an upload temp, or the aside a
swap moved the original to): its entries wear the scratch class, clause 1 counts them kept when the outcome names the
file they ride (an original at its aside needs `OriginalsKeptAside`, #1697), clause 2 finds a dest-only entry there
under the same naming, clause 5 a moved entry that didn't land, and clause 8 counts the file once. A `.zip` entry inside
an archive (an archive copied or moved into one) expands the same way, at `<archive>!/<inner>!/<its inner>`, up to four
levels, read through an `ArchiveVolume` over a scratch store holding its bytes: without it, a move of an archive file
into an archive read the moved file's entries as lost though its bytes rode whole (pinned by
`fuzzing/judge_tests.rs::an_archive_moved_into_an_archive_keeps_its_entries_and_trips_clause_5_when_they_go`). The plan
matches an entry to its innermost archive (`snapshot::archive_of`), so a nested archive's entries ride it. So an entry
is a path at or under its archive file's (`is_at_or_under`): deleting, overwriting, or carrying the file takes its
entries with it, while a transfer's plan never maps an entry as a file of its own (it rides its archive), and inside an
archive names match exactly (the index looks an inner path up by its bytes). An entry wears its archive file's name
class. A transfer into or out of an archive names the file it rewrites (`Transfer::rewrites`: a copy or move into it, a
move out of it), and a zip edit is `StepAct::ZipEdit`: the rewritten file's old bytes are released as a file (its
entries stay unauthorized but for an edit's deleted ones), and clause 2 doesn't hold the file to its bytes.

**Authorization** is what the person approved destroying, read from the BEFORE snapshot by the same prediction that says
where each source file goes (`plan.rs`, its Rename picks in `rename_pick.rs`): under a transfer, the dest file of a
file→file clash the policy overwrites (`Stop` reads the answer; `OverwriteSmaller` and `OverwriteOlder` reduce strictly,
an unknown date skipping, as `conflict_conditional.rs` does); a delete's targets and everything under them; a touch's
old bytes. A cross-type clash is authorized only when a person answered a Stop prompt with a plain Overwrite: a blanket
policy never crosses types (it skips), nor do "all smaller" and "all older", answered at that very prompt or not
(`conflict.rs::resolution_for_clash`). What was picked for the same transfer is never authorized, by either (#2454). An
answered Overwrite sets the dest aside and drops it when the operation ends (`displaced_destination.rs`), which is the
consent the root rule asks for.

**A landing is a place, ❌ never "the bytes are somewhere"** (`landing.rs::may_land`): a program copies a file and then
loses it, and the copy would answer for it. A picked entry may land at its own place under the destination folder, each
name as it was (in any Unicode form) or with a ` (N)` where the person keeps both or copies an item beside itself. Pins:
`landing_tests.rs`.

**Accounting** (`accounts.rs`) is what the terminal event says about engine-chosen names: by path
(`NewDataKeptAt.kept_at`, every `RecoveredOriginal.kept_at`, through `OriginalsKeptAside`, `NewFilesKept`, and
`SourceNotRemoved` causes; each `RecoveredOriginal` also by its original's path, which clauses 2 and 5 read), and by
group (`StagedLeftovers` carries a count and one example per volume and fate, so a group accounts for that many files on
its volume). A path accounts for everything at or under it (`Accounts::names`): a folder kept at its aside holds the
original's files, and an archive's entries ride its file. Regression anchor: the nightly `write_sequences` finding of
run 50467807171, an Overwrite of a folder from a zip whose session blipped, where an exact-path match read the files
inside the named folder aside as an unreported temp.

The clauses, narrowest first so a fault trips the clause that names it before the broad one does (messages in
`messages.rs`, reached as `step::messages`, each a mutant record's `expect`):

0. **"the operation ended with no outcome"** (9's third arm): an operation that settled with no terminal event before
   its settle (`Outcome::Silent`: a driver that returned without emitting, or a panic, which settles through the guard's
   `Drop`). The other two arms ("never settled", "settled twice", the second also for a second terminal event) assert in
   the harness's settle wait, which owns the waiting.
1. **"the archive is torn"** (6): every archive that read whole before the step either holds its old bytes or reads
   whole after it, unless the step let it go as a file (removed, moved away, or replaced by the person's leave). An
   archive the step rewrites owes its name: gone or unreadable is torn, except a swap through an aside whose share went
   away and stayed away, which gives up with the original whole at its aside (`archive_edit/DETAILS.md` § "Remote edit:
   the data-safety contract"). A zip edit that completed holds exactly the old entries with its change (paths and
   bytes); one that didn't, the old entries or the changed ones, never a set in between (`torn.rs`).
2. **"a move removed a source that didn't land"** (5): a moved source file or folder gone from its place is at a place
   it may land, and wasn't there before (or is at the very name it was headed for). An empty folder counts, and so does
   a file the policy skips, which lands nowhere. An archive's entry that didn't land (a conditional skip) may instead be
   as it was inside an aside the outcome names for that archive (`RecoveredOriginal`, a swap the share cut off, #1697),
   clause 2's rule; an unnamed aside, or one missing the entry, still trips it (pinned by
   `step_archive_tests.rs::clause_5_an_unlanded_source_entry_whole_only_at_its_archives_aside_needs_the_failure_to_name_it`).
3. **"a copy changed its source"** (3): every entry under a copy's sources is as it was.
4. **"dest-only file changed"** (2): every entry that's neither picked nor shadowed by a source (a clash, or a
   cross-type item and all under it) is as it was: at the destination, the merge invariant, and everywhere else, folders
   included. An archive the step rewrites is clause 6's outside the folder in it that things land in. An archive's entry
   may instead be as it was inside an aside the outcome names for that archive (`RecoveredOriginal`, a swap the share
   cut off, #1697), clause 1's rule for the same bytes; an unnamed aside, or one missing the entry, still trips it
   (pinned by
   `step_archive_tests.rs::clause_2_a_dest_only_entry_whole_only_at_its_archives_aside_needs_the_failure_to_name_it`).
5. **"approved delivery missing"** (4), on `write-complete` only: each predicted source file is where its policy puts it
   (no clash: its bytes at the mapped name; Overwrite: the same; Skip: the dest's bytes kept; Rename: the dest's kept
   and the source's at a new ` (N)` of its name). A kept dest that a move inside one volume picked too may move on by
   itself, if it landed where it was headed and its old place is free or holds the item that clashed. An item that would
   replace another picked one may be left out instead, whatever the policy (#2454, `plan.rs::meets_a_picked_item`), as
   long as the event counts it under `SkipReason::AlsoPicked`. Every picked folder is there, an empty one too; an item
   copied beside itself is there whole under one new name; and a clash between a file and a folder ended as the person
   chose, whole on both sides (`landing.rs::assert_whole_items_landed`). What stayed (a completed move's files, and each
   file the policy skipped) is no more than `files_skipped`, `locked_kept`, and `appeared_during_move` report. Its
   `unproven_count` excuses only a file whose stat the volume turned down during the step (`Leniency::looks_refused_at`,
   `fuzzing/interrupt.rs::Fired::refused_looks`): anywhere else "unproven" is a false alarm, and the clause trips. Two
   archive routes keep sources and say so: a move into an archive that skipped anything keeps every source, and a move
   out whose destination couldn't confirm its writes durable keeps them all (`durability_unconfirmed`); out of an
   archive, a source with a skip under it stays whole, so it counts once (`archive_edit/DETAILS.md`, move out). What a
   list names as failed is clause 13's instead, and accounts for itself alone, never for another file that stayed.
6. **"a move changed a folder it was to leave"** (10), however the move ended: a picked folder that meets a same-named
   folder on a move that skips folder merges (`Transfer::skips_folder_merges`, an agent's move inside one volume) keeps
   every entry it held. Its files get no delivery to judge, and its twin at the destination is dest-only, so clause 2
   holds that side. Checked right after the plan, before the clauses above.
7. **"a listed failure wasn't kept as it was"** (13), on every ending with a list (`NotTransferred`,
   `../../../DETAILS.md` § "Carrying on past a file that fails"): everything at and under a listed item is at the source
   byte for byte, and each file's place at the destination holds what it held. A place that another picked item left or
   landed at says nothing. A folder may have been made there before its own listing failed.
8. **"the list of failures isn't true"** (14), which holds the items it isn't sure of too (each at its source as it was,
   or, after a rename inside one volume, whole at its place; none on a `write-complete`): only a transfer told to carry
   on has a list (`Transfer::carries_on`); its items were picked, are of the kind it says (a picked folder may read as a
   file, where no scan told its kind and the disk wouldn't), and add up to its count, which is no more than they hold; a
   folder holds just the files it says, or says that nobody counted; a completion counts at least as many as left out;
   and an item says that an original stands only where something stood before, and always when it was to be overwritten.
   Checked with 13, right after 10. Pins: `listed_tests.rs`.
9. **"a rollback left new files"** (7), on `write-cancelled` only: `RolledBack` leaves no destination entry the step
   created (by path, against the before snapshot) at a user's name, beyond the event's `recovered` paths, and a new
   folder stays only to hold something kept (a scratch leftover, a recovered original: the reversal prunes created
   folders empty-only); `PartiallyRolledBack` leaves no more new files than its `skips` count. `NotRolledBack` promises
   nothing of the kind (cancel keeps copied files). Scratch names are clause 8's.
10. **"a rollback didn't put things back"** (12), on `write-cancelled` only: `RolledBack` leaves every picked entry
    where it was, folders included, and no replaced file with the new version in it; `PartiallyRolledBack` leaves no
    more of them than its `skips` count. An original an Overwrite replaced may be gone (§ "Overwrite isn't reversible").
11. **"something landed that nobody asked for"** (11), however the transfer ended: every entry that's new or changed at
    a user's name is a picked item, whole, at a place it may land. So a stopped copy leaves no part of a file, no empty
    ` (N)` it reserved, and no other name than the person's.
12. **"user bytes lost"** (1): every content the before snapshot held at a user's or rescue name, somewhere not
    authorized, is in the after snapshot at a user's name (or a rescue name it already had, wherever the step carried
    it: same count of ` (recovered)` marks, so a moved rescue-named file or its ` (N)` stays the user's and a fresh
    rescue of it doesn't), or at an engine-chosen name the event accounts for; a byte only under a scratch or new rescue
    name counts against the volume's new-data groups (`StagedLeftoverFate::holds_new_data`).
13. **"a temp was left unreported"** (8): every scratch file the step left (one the before snapshot didn't hold) is
    named by the event, counted by its groups, or one the volume refused to delete (`Leniency`): a volume that refuses
    every delete, one whose session went away mid-step and stayed away until it settled (a stop's cleanup never waits on
    the share), or a path whose one delete the volume turned down during the step (a swap's aside whose delete is
    refused keeps its record for the volume's next sweep, `staged_write_landing_aside.rs::discard_aside`). A folder
    aside's removal goes through `cleanup.rs::remove_tree`, whose `entry_kind` and listing come before any delete, so
    one of those failing at an aside counts as that removal turned down
    (`fuzzing/interrupt.rs::Fired::refused_deletes`): the sweep fails on it (only `NotFound` reads as gone) and the
    aside keeps its record (#881). So does a zip edit's last look at what its swap set aside (`whats_aside`), right
    before that delete. And an aside, ❌ never a landing's temp, may stay where the engine asked about the name it came
    from while the session was away (`Leniency::asides_out_of_reach`): nobody can say then whether its replacement is in
    (`displaced_ledger.rs::settle_after_landing`).

An undo of a copy or move through History is `StepAct::UndoTransfer`, judged by clauses U1–U3 (`undo_transfer.rs`) and
clause 1 with nothing authorized. Only the local-disk sequences take that step: `../../fuzzing/local/DETAILS.md` § "The
undo's clauses".

#### The crash oracle

`safety_oracle/crash.rs`, for the app dying in the middle of a step (`../../fuzzing/crash/DETAILS.md`): the snapshot
before the step, the one after the next launch's sweep, what was asked for, and the notices raised by then. The three
rules of #881, as four messages:

- **Every original is whole under its name, or under a ` (recovered)` name a notice gives** (the volume, the item's
  name, and the name it's kept under, in the same folder; `unique_name::is_recovered_name_of`, ❌ no other name a notice
  says). It may be gone only where the person asked for that and it's done: at or under a deleted item, moved to a place
  clause 5 takes, or replaced by consent with the replacement whole at the name, which for a folder means every entry of
  it, and for a file the one that was headed there (or taken away again by the rollback the person then asked for, with
  the original nowhere on the volume: § "Overwrite isn't reversible"). A rewritten zip answers entry by entry and has to
  read whole. An original that's still somewhere, unsaid, reads "a crash left an original where nothing says it is"; one
  that's nowhere, "a crash lost an original". Folders are held to the same, after the files.
- **New bytes are whole or absent**: a file at any name but a scratch one holds the bytes some whole file had before the
  step (or the save's), or is a zip that reads whole.
- **No scratch name is left unexplained**: each was there before, came along in a folder the person copied or moved, or
  has a reason the harness names. A reason excuses the name, ❌ never an original that's only there.

#### The attributes clauses

A Change attributes step (`StepAct::ChangeAttributes`) and its undo (`StepAct::UndoAttributes`) move no byte, so every
byte clause above holds them with nothing authorized. Their bits are judged by `attributes.rs` (clauses A1–A6, run
before the byte clauses) from what each snapshot read off every held entry (`Snapshot::attributes`,
`Volume::read_attributes`, a link as the link), what the person asked for, the rows the engine journaled (in `seq`
order), and every `write_attributes` the step made (in order, off the harness's trace). ❗ The expected bits come from
the change's per-bit answers (`mode_bit`, `flag`, `dos_attribute`) and the rules written out there (smart execute, a
folder's DOS read-only), ❌ never from `AttributeChange::target`: an oracle that asked the code it judges agrees with
any bug in it.

- **The scope** is the selected items (never a link) and, with `inside`, every item under a selected folder whose kind
  `inside` takes. Nothing lies under a link's path, so a walk that never follows one reaches exactly these. A refused
  start has an empty scope.
- **A1 "an attributes change reached outside its selection"**: every entry outside the scope, on every volume, wears
  what it wore: a link, and what it points at outside the selection, included (the message names the link). An undo's
  scope is its rows.
- **A2 "an attributes change moved a bit nobody asked for"**: every item in scope wears what it wore or exactly its
  target; never a mix, never an untouched bit moved.
- **A3 "an attributes row disagrees with the volume"**: each row names an item in scope once, its before is what the
  item wore, its after is what the volume reads now, and they differ; every item that changed has its row; rows come in
  write order (`seq` is write order, so the undo's `seq DESC` is access-safe). A row in doubt (`JournalRow::in_doubt`:
  still pending, since the volume left in the middle of its write) may find its item at its before or its after, and
  only a stopped operation may leave one, for the last write it made: the walk writes one item at a time and ends at the
  one it heard nothing of. A completed change with a row in doubt, or one for an earlier write, trips A3
  (`crates/cmdr-operation-log/DETAILS.md` § "A metadata write is recorded before it happens"). Pinned by
  `attributes_tests.rs` and the shrunk nightly finding in `fuzzing/judge_tests.rs`.
- **A4 "an attributes skip went uncounted"**, on `write-complete`: every item the walk wrote that still wears what it
  wore (the volume refused it) is in `files_skipped`. An item refused at its read, or under a folder never listed, is
  counted only by its reason in `attribute_skips`, which has no per-item total to hold it to.
- **A5 "an attributes write broke the access order"**: a folder its owner can't enter (no `r` or `x`, by what it wore
  before) is written before everything under it, every other folder after (`../../attributes/DETAILS.md` § "Access
  order"); an undo's writes are its rows reversed.
- **A6 "an undo didn't restore exactly"**: each row's item either wears what it wore before the undo, or wore the row's
  after and now wears its before; and an undo whose interrupt didn't fire counts every row it left at the change's after
  as skipped.

Accepted: an undo restores a node that took the item's name since if it reads the row's after (the journal keeps no
identity; the planner's live read carries the new node's), the same by-path rule every undo follows.

`ProgramWatch` runs clause 1 over a whole program with the same message: every starting content no step released (all
its places authorized at once) is still reachable at the end, so damage split across two steps can't hide.

What the oracle doesn't judge: dates, modes, and extended attributes, and an emptied folder a finished move leaves at
its source. And what it doesn't predict, deliberately: a clash between a file and a folder where both are picked, and
two sources whose names differ only in form, which land on one name in an order nothing fixes, so neither landing is
judged by clause 4, and a source that maps onto a numbered name a Rename in the same batch may pick (a ` (N)` sibling of
the clash, or a folder under one): the pick can take it first, and the source then numbers on (`../DETAILS.md` § "An
item the batch itself placed"). A leftover scratch file under any source (an unowned leftover shows in the pane:
`cmdr_fs::staging`) is a file like any other to a transfer, predicted or not (one under a cross-type clash goes wherever
the clash lands), so its carried copy isn't a temp the step left. The negative cells: `safety_oracle/step_tests.rs`; on
real runs: `../../fuzzing/judge_tests.rs`.

### The coverage grid

`safety_grid_tests.rs` covers op × cache state × outcome (Tier A, 27 cells) and the shape axis (Tier B, 12), all
asserted through the oracle above. **Its own module doc comment is the canonical statement** of the tier structure, the
per-op item kinds, and — the part that matters most — the explicit "NOT covered, and why" list. That's where an agent
adding a cell looks, so it lives there rather than being restated here and rotting. ❌ Don't add a cell without reading
that list first: several of the combinations it names are excluded because a double genuinely can't stand in for the
thing (no symlinks, no inodes), and adding them would assert the double rather than the code.

## Volume copy + move

**Destination paths arrive ANCHORED, and every re-anchoring here is idempotent.** The engine's callers (the Tauri
commands in `commands/file_system/volume_copy.rs`) pass the destination through `resolve_dest_path`, which anchors the
transfer dialog's volume-relative box at the dest volume's root; `file_system/volume/DETAILS.md` § "Path handling
gotchas" is the canonical account. Inside this directory the same `cmdr_fs::volume::root_anchored` re-derives the local
absolute path in four places that must agree on it: the both-local shortcuts in `copy_start.rs` / `move.rs`, the O_EXCL
reservation in `conflict.rs`, and the own-write announces in `stream_pipe.rs` / `move_same.rs` (register a different
path than the writer hits, and the downloads watcher treats Cmdr's own write as somebody else's). ❌ Don't replace one
with a raw `root.join(path.strip_prefix("/"))`: that re-roots an already-absolute destination under itself.

**The engine is reached through the facade.** `mod.rs` re-exports `copy_between_volumes` and `move_between_volumes` for
the Tauri commands of the same name; every module under `volume/` is private to it. Both copy and move support conflict
detection and resolution (Stop/Skip/Overwrite/Rename/OverwriteSmaller/OverwriteOlder) for all volume combinations
(Local↔MTP, MTP↔MTP). Volume copy supports rollback (delete all copied files in reverse order with progress events,
matching the local copy's `rollback_with_progress` pattern) and cancel cleanup (delete only the last partial file).

**The both-local shortcut comes before the export check.** `copy_between_volumes` hands a transfer whose two volumes
both have a `local_path` to the local engine, which reads the disk itself; only the streaming engine after it needs the
source's `supports_export`. Checked first, the gate refused every local copy on Windows, whose local volume has no
export streams yet (2026-11-21, on Mami). Pinned by `copy_native_delegation_tests.rs`.

**A stream says which lane it reads through** (`VolumeReadStream::reads_through`), for a destination that holds that
lane while it writes: an MTP upload fed by a read from the same phone would wait for itself. ❗ A stream that wraps
another forwards it, ❌ or the phone can't tell. `CheckpointStream` answers for its source volume, so every pipeline
read has an answer.

**Decision**: Cross-volume rollback records per-file destinations for a directory source, never the directory root.
**Why**: A directory source merges into an existing dest directory ("Overwrite means merge for dirs"), so dest-only
files the user already had legitimately coexist in the merged tree. Recording the top-level dest directory in
`copied_paths` and recursively deleting it on Rollback destroyed those untouched files — silent data loss on the one
operation advertised as the safe undo. The local-FS path never had this bug because `CopyTransaction` records individual
`created_files`. The volume path now mirrors that granularity: `copy_single_path` / `copy_directory_streaming` thread a
`CreatedPaths` ledger (`merge_ctx.rs`) that records every destination FILE the copy streamed plus every directory it
NEWLY created (the `create_directory` call returned `Ok`, not `AlreadyExists`). On Rollback,
`volume_rollback_with_progress` deletes the recorded files individually (reverse order), then prunes the newly-created
dirs deepest-first with `prune_created_dir_if_empty`, which lists each one and removes it only if that listing came back
empty — a created dir that still holds a pre-existing sibling stays put. A top-level FILE source still records its
single landed path (the original's own name after a safe-replace, never a temp), so file→file Overwrite rollback is
unchanged. Pinned by `copy_rollback_tests.rs::rollback_of_merged_directory_preserves_preexisting_dest_files`. **Don't**
revert to recording the directory root or to a recursive delete for created dirs — either reintroduces the merged-dir
data loss. The cleanup path can't reach one any more (§ "Three ways to delete, and who may use each"), which turns that
"don't" into a fact about the code.

The same ledger must flow out of the **interrupted-mid-stream** path, not just the completed-copy path. A directory
source cancelled/rolled-back/errored while still streaming its children returns `Err` from `copy_single_path`; both the
serial transfer closure's `Err` arm and the concurrent task's `CopyTaskFailure` carry the per-file `CreatedPaths` ledger
so the post-loop records the individual files (into `copied_paths`) and newly-created subdirs (into `created_dirs`),
never the dest directory ROOT. On a merge that root holds pre-existing dest-only files. The rollback itself can't
recurse into one (§ "Three ways to delete, and who may use each"), so the ledger discipline and the capability split are
two independent defenses of the same file. ❗ **Nothing cleans a failed write's FINAL name**: the drivers keep no
partial list. A staged write's bytes are on a `.cmdr-tmp-*` sibling with one owner (`../DETAILS.md` § "File writes are
staged"), and the final name is the user's: a free name someone may have taken mid-upload (the no-replace landing
refuses, and a post-loop sweep of the name used to delete their file), a swap's ORIGINAL, or a `Rename` pick's name,
whose placeholder `take_back_unfilled_reservations` owns and which, once our landing cleared it, holds someone's save or
our own landed file (`#575`). Pinned by `copy_landing_race_tests.rs` (both drivers) and, on live WebDAV, SFTP, and SMB
servers, `a_name_taken_mid_upload_is_never_replaced`. That holds for the fallback of a destination that can't rename
too: its write at the final name is a `CreateNew`, whose partial is the backend's to clean. Pinned by
`copy_rollback_tests.rs::{cancel_mid_merge_stream_preserves_preexisting_dest_file, rollback_mid_merge_stream_preserves_preexisting_dest_file, cancel_mid_merge_stream_concurrent_preserves_preexisting_dest_file}`
(serial Cancel, serial Rollback, concurrent Cancel) and `rollback_after_rename_keeps_preexisting_dest_file` (file→file
Rename rollback removes only the `name (1)` it landed). **Don't** drop the `created` ledger in the `Err`/cancel arms. A
task the concurrent driver ABORTS at its drain deadline (after a cancel or a failure) never reaches either arm, nor does
one that panics, so the driver holds an `Arc` on each in-flight task's `CreatedPaths` (`CopyTask.created`) and
`ConcurrentDriver::finish` (or `Settlements::record_panic`) hands over, and journals, what every such directory source
had already landed. A panic is the operation's failure, like a task error, ❌ never a source that silently goes missing.
Pinned by `copy_cancel_tests.rs::rollback_undoes_what_an_abandoned_folder_task_already_landed`.

### A Cancel takes back the empty folders

A plain Cancel keeps every file that landed, and the folders holding them. A folder the copy made for a source it
stopped in, and put nothing in, goes (`empty_folders.rs`): left standing, it reads as a copy of the original. What
stays:

- **A folder the person had before**: only `created_dirs` are asked about.
- **A folder that is whole while empty**: the source's own holds nothing to copy (`CreatedPaths::dirs_to_fill`).
- **The folders of a source that got through**, and everything after a failure, whose Retry goes on in them.

It runs after the staged partials went (they're inside those folders) and before the created-dir rows are journaled, so
history never lists a folder that's gone. Each is listed right before its delete and removed only when empty. The wait
ends at the cleanup policy's `inline_budget`; the pass is a task of its own, so a request to a phone is ❌ never dropped
midway. Pinned by `copy_cancel_tests.rs::a_cancel_takes_back_the_empty_folders_it_made` and
`merge_walk_tests.rs::a_cancel_at_a_deep_clash_keeps_what_it_made_and_starts_nothing_after_it`.

### Three ways to delete, and who may use each

**Decision**: `cleanup.rs` offers three deletes, split by capability, and exactly one of them recurses.

- **One `NodeKind::File` removal** (`delete_clearing_blockers`, after the size recheck): no listing, no recursion. The
  rollback loop over `copied_paths` may call nothing else. A path that's already gone counts as reversed; anything else
  (a non-empty directory's `ENOTEMPTY`, a permission refusal) is a counted, logged skip.
- **`prune_created_dir_if_empty(volume, dir)`** — lists the directory and deletes it only when the listing comes back
  empty. A listing that FAILS leaves the directory standing: unknown is not empty.
- **`remove_tree(volume, path, why: TreeRemoval)`** — the recursive sweep, with the first-child-failure reporting (§
  "Naming the item that failed"). `TreeRemoval` is fieldless with **no `Default` and no `From<bool>`**, and its one
  variant is the only authorization that exists: `UserChoseOverwriteAcrossTypes` (`displaced_destination.rs`, discarding
  what a cross-type Overwrite the user picked set aside, once its replacement landed). A move's SOURCE is never a tree
  removal, into a zip included: it goes through the ledger sweep in `source_sweep.rs` (§ "The move invariant").
  `remove_tree` logs the variant before it starts, so a recursive delete says in the log who authorized it.

**Why**: the ledger decisions above made cleanup per-FILE by DISCIPLINE — the paths that reach the sweep happen to be
files, and the sweep would recurse the day one wasn't, and whether a directory can reach the ledger is a property of the
DRIVER, not of the cleanup code. Splitting by capability makes the claim structural instead: no wrong `is_directory`
belief can reach a recursive delete, because on the rollback path there is no recursive delete in scope. A fourth sweep
has to answer "authorized by what?" in the type. Pinned by
`cleanup_tests.rs::rollback_leaves_a_directory_in_copied_paths_alone`.

**Why the prune lists instead of trusting the `delete` contract**: `Volume::delete` promises not to recurse, every
shipping backend keeps that promise, and a conformance assertion holds them to it — but "the user's untouched files
survive rollback" then rests on a promise rather than on this code. `created_dirs` only ever holds a directory this
operation created, so a pre-existing user file gets inside one solely through a TOCTOU race with another writer; the
reason to check anyway is the NEXT backend, not this one. The cost is one listing per created directory, on the rollback
path, bounded by what the operation itself created. Pinned by
`cleanup_tests.rs::created_dir_prune_checks_emptiness_itself_even_on_a_recursive_backend`, which runs against a volume
whose `delete` recurses (`cleanup_test_support.rs::RecursiveDeleteVolume`).

**Rejected: minting the recursive capability from a `DirectoryCreation::Created` record.** It guards the wrong thing. A
destination directory THIS operation created is exactly the one that's safe to sweep — nothing the user had can be
inside it — while the dangerous case is the MERGED directory we did not create, which a `Created`-minted token says
nothing about. `DirectoryCreation` is also itself a belief a backend supplies (MTP's `create_folder` can't signal a
collision at all), so keying a destructive branch on it would re-run this whole effort's bug one layer up. ❌ Don't
propose it again.

### A missing source hint means unknown, never "file"

**Decision**: A top-level source with no entry in `preflight.rs`'s `source_hints` map is resolved by probing
`Volume::is_directory`, not by falling back to `SourceHint::default()`. `strategy.rs::resolve_source_is_directory` is
the one place that decides; `copy_single_path` takes `Option<bool>` and routes through it, and both drivers plus the
cross-volume move call it once per source and use the RESOLVED answer everywhere.

**Why**: the hint map can legitimately be empty. A LOCAL scan preview reaches the copy through the same
`take_cached_scan_result` branch as a volume preview, and a `SourceHint::default()` claims `is_directory: false`. Two
things broke on that lie, and the second is the dangerous one:

- `copy_single_path` trusts the flag absolutely, so a directory went down the FILE branch and the copy died on the
  backend's "can't read a directory" (`local_posix.rs`). Copying any local folder to SMB or MTP failed outright.
- Both drivers record a DIRECTORY source file by file, never by its root (see the ledger decisions above). With the flag
  wrong, the dest dir's path reached the cleanup, and since dir-vs-dir merges silently, that path is the user's OWN
  pre-existing folder. A failed copy deleted it.

So the resolved answer, not the raw hint, must drive the ledger branch as well as the streaming branch — resolving only
for the copy call would leave the guard defeated. `Err` from the probe (the source can't be stat'd at all) fails that
source rather than guessing.

**`SourceHint` has no `Default`, and it stays that way.** A `SourceHint::default()` isn't "no information": it's a
confident `is_directory: false` that nobody established. `source_hints.get(p).copied().unwrap_or_default()` reads as
harmless and is the exact line that shipped the bug above. Without the derive, the compiler refuses to produce that
value at all, so absence has to stay an `Option` until something probes or fails. Removing it cost zero production
changes (the two call sites were already fixed), which is the point: the derive was a loaded gun with nobody holding it.

### Every belief-default in this directory, decided

The compiler can't see a hand-written `volume.is_directory(p).await.unwrap_or(false)` — it has no type to refuse. Each
of those sites was decided one at a time on one question: **can a wrong `false` reach a branch that deletes?**

- **`conflict.rs`'s source probe (no hint) — PROPAGATES.** `is_file_to_folder` is
  `!source_is_directory && destination_is_directory`, so a guessed `false` on a real FOLDER flips the cross-type latch
  on, and Overwrite's cross-type arm replaces the user's destination folder (today by setting it aside, which success
  then discards as a tree). The old comment claimed the opposite of what the code did ("we'd rather over-prompt than
  route an unknown clash into the destructive file→folder latch"); `false` is precisely what routes it there. An
  unanswerable stat now fails the item.
- **`conflict.rs`'s destination probes (the resolver's, and `conflict_prompt.rs::ask_a_person`'s around a question) —
  PROPAGATE, via `resolve_dest_is_directory`.** A blanket policy applies the resolver's answer as it stands
  (`DestinationNow::Holds`, one stat per clash, pinned by
  `conflict_tests.rs::a_blanket_file_overwrite_asks_the_destination_type_once`); an answer that came after a wait on a
  person asks again, since the destination had time to change, and another type than the question named asks the person
  again (`../../../DETAILS.md` § "The item a clash was asked about"). A guessed `false` reaches the same arm's
  replace-the-destination branch. The helper keeps ONE exception, and it's load-bearing: `VolumeError::NotFound` means
  the destination raced away between detection and resolution, which is an ANSWER (nothing to protect), so it resolves
  as "not a directory" and the write proceeds. Failing there would break a write that would simply have succeeded. A
  transport fault isn't an answer either way: the probe waits out the outage (`through_outages`) and asks again. It asks
  `Volume::entry_kind`, so a LINK at the destination is a leaf too: a merge into one lands the files in its target
  (`../DETAILS.md` § "Symlinks are opaque to a move").
- **`rename_merge.rs`'s `write_path` dir check — PROPAGATES.** A guessed `false` falls through to setting the entry at
  the name aside, aimed at a destination directory. Its input is now guarded upstream by the resolver, so this is the
  transient-fault residue plus defense in depth on the last destructive branch of the family. It asks `entry_kind`,
  because a `true` here descends: a link that took the name after the resolver freed it must not read as a directory to
  merge into (pinned by `link_following_backend_tests.rs::a_link_racing_into_a_freed_name_is_never_merged_into`).
- **`move_same.rs`'s source and destination probes — PROPAGATE, through `move_same.rs::source_merges_as_a_directory` and
  `Volume::entry_kind`, with the same NotFound-is-an-answer shape.** A wrong `false` here picks
  `resolve_volume_conflict` over `rename_merge_directory` for a folder-onto-folder collision and mislabels the journal
  row's entry type. Neither asks `strategy::resolve_source_is_directory`: its probe is `Volume::is_directory`, which
  some backends answer by following a link, and a wrong `true` for a link is the dangerous direction here (a merge
  through it renames the target's children out).
- **`crates/cmdr-operations/src/rename.rs`'s probe — LEFT ALONE, with a comment saying why.** It feeds the journal
  snapshot's entry type only. A wrong value mislabels an undo entry and reaches no destructive branch.
- **`delete/volume_scan.rs`'s no-preview probe** (`top_level_entry`) is the same family and is decided in
  `../../delete/DETAILS.md` § "What each branch does with a missing or wrong fact".
- **The dest-inside-source guard — FAILS CLOSED** (`preflight.rs::refuse_destination_inside_source`, shared by `copy.rs`
  and `move_same.rs`; § "Dest-inside-source guard on the same volume"). Here a wrong `false` is the dangerous direction:
  it lets the walk copy a folder into itself. It once read an unanswerable stat as "not a folder", on the theory that
  the source would fail on its own a moment later; it didn't (#1693, below).

The rule the list encodes: **a probe whose answer can select a destructive branch may not have a default.** "It isn't
there" is an answer and may stay one; "I couldn't find out" fails the item.

**Cost**: exactly zero where hints exist. The probe fires only for a source the preflight didn't describe. ❌ Don't
reintroduce a probe on the hinted path: it was removed because 15k MTP sources meant 15k parent listings, roughly two
minutes of frozen dialog. Pinned by `copy_source_hint_tests.rs` (serial and concurrent × copies-the-subtree and
spares-the-dest-folder, all against an EMPTY `per_path`). The root fix that keeps the map full lives in
`../../../DETAILS.md` § "A completed preview always carries `per_path`".

**The destination free-space pre-flight compares only where a CEILING exists.** Two different silences reach it and both
mean "go ahead", which is why `copy.rs::room_to_check` collapses them into one `Option<u64>`. The first is a backend
that can't measure: `Volume::get_space_info` is explicitly allowed to answer `VolumeError::NotSupported`, and
`SftpVolume` does exactly that on a server without `statvfs@openssh.com`, so `dest_space_if_known` maps it to `None`.
The second is a backend that measured and found no ceiling: `SpaceInfo::Unbounded`, which a Nextcloud account with no
quota reports and which is the DEFAULT state of a real account, so it is the common case rather than an edge one. Its
`available_bytes()` is `None` by construction, and that is the whole point of the enum: an `available` with no `total`
can't be built, so no comparison site has to remember to skip it. ❗ Every OTHER error still propagates: a destination
that answered with a dead mount or a permission refusal has told us something, and walking past it would fail later and
worse. ❌ Reading either silence as "no room" makes such a volume a destination nothing can ever be written to; that
shipped once, and every copy into an SFTP server died in pre-flight after ~500 ms with
`IoError { message: "Operation not supported by this volume type" }`, naming the destination path and nothing else. The
helper asks `Volume::get_space_info_at(dest_path)`, the filesystem the destination FOLDER is on, ❌ never the volume's
one figure: a phone over ADB mounts a read-only system image at `/` that reports 0 free beside its shared storage and
any SD card, and a volume-wide answer refused every copy onto a real Pixel. Backends on one filesystem inherit the
default, which is their `get_space_info`. `copy_volumes_with_progress`' Phase 2 goes through it. Pinned by
`copy_space_tests.rs`, which is exactly this matrix: the three answers (can't tell, a real ceiling, no ceiling), the
real ceiling being the one that stops the tolerance growing into ignoring a genuine "no room", and end to end by
`crates/cmdr-operations/tests/backend_suites/sftp_transfer_integration_test.rs`. A real ceiling that refuses is still a
question for the person: the refusal is `InsufficientSpace`, and "Copy anyway" re-runs the copy with
`SpaceShortfall::Proceed`, which skips the Phase 2 comparison. Unlike the local engine, this one looks at what's already
at the destination only for the rest of a stopped copy (`rest_space.rs`), and there only at what that one brought: it
finds those files in the transfer tree's names, stats both sides, and stops once what's left fits (`../../../DETAILS.md`
§ "The free-space pre-flight"). A folder the scan never walked counts in full.

**A destination folder that takes no writes is refused BEFORE its space is measured.** `copy.rs::destination_refusal`
asks `Volume::write_access_at(dest_path)` first: in `copy_volumes_with_progress` (Phase 0.4, before Phase 0.5 creates
the folder), in `move_volumes_with_progress` (before its Phase 0 create), and in `move_within_same_volume_with_progress`
(before its create). An `Unwritable { reason }` answer becomes
`WriteOperationError::DestinationNotWritable { path, reason }`, which the frontend words per reason and about the
FOLDER, never the device. Why before: a phone's `/` over ADB is a read-only system image reporting 0 free, and with only
the space check a copy onto it said "Not enough space: the destination needs X but only has 0 bytes available" (observed
on a Pixel 9 Pro XL, 2026-09-10), true of `df` and wrong as the reason. `Unknown` goes ahead, ❌ never a refusal, for
the same reason `NotSupported` does in the space check: SMB over smb2, SFTP, and WebDAV have no way to ask without
writing. It's a pre-flight, so the answer can go stale before the first write; a write refused later still fails, with
the backend's own error. What each backend answers: `Volume::write_access_at` in `crates/cmdr-fs/src/volume/mod.rs`
(default `Unknown`), `local_posix.rs::write_access_for_path` (`statvfs` `ST_RDONLY` plus `access(W_OK)`, so read-only
and no permission are told apart), `MtpVolume` (a storage the device reports read-only), and `AdbVolume` (`test -w`,
where exit 1 is `Unexplained`: `crates/cmdr-adb/DETAILS.md`). Pinned by `copy_space_tests.rs` § "The destination folder
takes no writes", by `move_tests.rs` and `move_same_tests.rs` (the refusal leaves the source whole and creates nothing),
and end to end by
`adb_transfer_test.rs::a_copy_onto_a_phones_root_is_refused_as_not_writable_rather_than_as_out_of_space`.

**A volume nobody has connected yet is refused as such, before anything starts.** `routing.rs` (copy, move, compress),
`../../delete/volume_start.rs`, and `commands/file_system/volume_copy.rs` (the copy preview and the conflict check)
resolve their volumes first, and an empty lookup goes through `transfer_error.rs::unregistered_volume_error`, which asks
the host's `OperationVolumes::unregistered` (the app answers with `crate::unregistered_volumes::why_unregistered`). A
device its provider lists but nobody dialed, or a saved SFTP / WebDAV server nobody connected, becomes
`WriteOperationError::SourceNotConnected` / `DestinationNotConnected { path }` (the preview's
`VolumeScanError::*VolumeNotConnected`), and the frontend says "Not connected yet" and points at the volume switcher,
with no Retry. Any other id is a volume that left the registry: as a SOURCE it becomes
`SourceNoLongerConnected { path }` ("Not connected anymore", reconnect it; a USB drive unplugged under a pane, or a
phone under a search-results one, is how a person gets there, and the words name all three since the volume is gone),
and as a destination it stays the `IoError` naming the volume, as an unmount race is. The scan preview
(`Operations::start_scan_preview`, `scan_source_volume`) refuses any unregistered non-local id up front with
`ScanPreviewRefusal::SourceNotConnected`, ❌ never walking it on the Mac (frontend side:
`apps/desktop/src/lib/file-operations/transfer/DETAILS.md` § "When the dialog can't find out"). `map_volume_error` maps
a backend's `VolumeError::NotConnected` to the same pair by `PathRole`. ❌ Never `DeviceDisconnected`: no session
existed to drop. ❌ Never "volume not found" for a listed one either: the user reads a place that's gone, when opening
it is the way through. A refusal never dials; only a pane's connect does. Pinned by `adb_transfer_test.rs` § "A phone
the switcher lists but nobody dialed" (copy, move, delete, new folder, preview, against the fake ADB server),
`server_volumes_test.rs::a_copy_onto_a_saved_server_nobody_connected_is_refused_as_not_connected`, and
`routing/tests.rs` (the mapping row, an unknown destination id staying a missing volume, and an unknown source id
reading as no longer connected).

**Dest-inside-source guard on the same volume.** `copy_volumes_with_progress` rejects copying a directory into its own
descendant when `Arc::ptr_eq(source_volume, dest_volume)` (the command layer hands the same `Arc` for a same-volume-id
copy). Without it, `copy_directory_streaming` re-lists each subdir live, so copying `/A` into `/A/sub` re-discovers and
re-copies the files it just wrote — unbounded recursion that fills the volume (or overflows the streaming copy's stack).
Returns `WriteOperationError::DestinationInsideSource`, mirroring the local-FS path's
`validate_destination_not_inside_source`. Cross-DEVICE copies can't hit it (separate path spaces), so the guard is
scoped to the same-volume branch and uses a path-prefix check (no `std::fs::canonicalize`, which doesn't apply to
MTP/SMB/InMemory paths). Pinned by
`copy_rollback_tests.rs::{same_volume_copy_into_own_descendant_is_rejected, same_volume_copy_into_sibling_dir_is_allowed}`.
The same-volume move asks the same helper (`preflight.rs::refuse_destination_inside_source`).

- **Decision: the probe fails closed.** Only a source the destination sits at or under is probed, through
  `through_outages`, and anything but `Ok(false)` stops the operation: `Ok(true)` with `DestinationInsideSource`, an
  error with that error, typed and on the source (a refused stat is `PermissionDenied`; a missing source is
  `SourceNotFound`), so Retry asks again. **Why**: the copy doesn't fail on its own when the probe errs. A transient
  fault on that one stat let `/album` copy into `/album/inner` about 65 levels deep on SMB, and on S3 behind an outage
  it ran three minutes without settling (#1693, found by the generated-sequences harness). A missing source refuses too:
  Phase 0.5 creating `/A/sub` brings `/A` into being as a folder, which the walk would then copy into itself. Pinned by
  `copy_rollback_tests.rs::same_volume_copy_into_own_descendant_refuses_when_the_folder_probe_fails`,
  `rename_merge_tests.rs::move_into_own_descendant_refuses_when_the_folder_probe_fails`, and
  `fuzzing/judge_tests.rs::a_copy_into_its_own_subfolder_stops_when_the_guards_probe_fails`. A fresh compress's own
  containment check (`archive_edit/fresh_plan.rs::validate_aliases`) fails closed the same way.

**A picked link that leads around the destination is refused the same way**
(`preflight.rs::refuse_destination_behind_a_link`), wherever a transfer follows it: an agent's copy inside one volume, a
destination that can't say whether it holds links, and a move between two volumes that show one disk. **Why**: the
destination isn't under the link's own path, so the guard above passes it, and `link_cycle.rs` knows only the folders
the walk came through. The walk then finds its own copies and copies them again, about 245 levels deep, until a name is
too long. Both ends are compared by `Volume::resolved_path`, only where the two volumes' paths mean the same places
(`replaced_by_link.rs::share_one_namespace`). **Not covered**: a server that won't resolve paths, and one server opened
as two volumes. Pinned by `agent_link_tests.rs::a_picked_link_around_the_destination_is_refused`.

❗ **On Windows one folder has several app paths, and the guard can't see all of them.** `D:/x`, `//localhost/D$/x`,
`//127.0.0.1/D$/x`, a `subst` drive, a junction or directory symlink to it, and an 8.3 short spelling all open one
folder, and app-path `Eq` keeps them apart on purpose (`crates/cmdr-fs/DETAILS.md` § "Design decisions the type rests
on"). So "inside the source?" is never an app-path question: the local guard compares native `canonicalize` results on
both sides (`to_native`, then `canonicalize`; ❌ never one canonical native path against an app path). `canonicalize`
folds `subst`, junctions, symlinks, and 8.3 into the drive path, but leaves a loopback or mapped share as
`\\?\UNC\localhost\D$\x` (verified on Windows 10 22H2, the builder, by hand, 2026-11-18), so the prefix check alone let
`D:/x` copy into `//localhost/D$/x/sub` and recurse until the disk filled (#1639). So the guard asks file identity
instead, on every OS (`validation.rs::validate_destination_not_inside_sources`): each level of the canonical destination
is read for its id (volume serial plus 128-bit file id, links followed, which a share shows as the disk under it), and
it refuses when one IS a source folder. A level not there yet, or an id the filesystem won't give (zero), is skipped; a
source folder with no id falls back to the canonical-prefix check; a level that exists but won't open fails closed like
`canonicalize`. Pinned by `validation_identity_tests.rs` (its `windows` cells go through `\\localhost\<drive>$`,
skipping without an administrator token). A move asks `same_device` (copy then delete when it can't tell), and a
selection deduped by app path keeps two aliases as two items, whose second op meets an already-gone source, never a
different file.

**Self-collision: a source that would land on ITSELF duplicates, and never prompts.** The rule, why it isn't a conflict,
and why no policy answer is acceptable for it: `../DETAILS.md` § "Self-collision (duplicating in place)". What's
specific to volumes:

- **Identity without `dev+ino`.** No backend out here offers an inode, so `item_identity.rs::is_the_same_item` asks
  `Arc::ptr_eq` (what everything in this directory means by "the same volume" — the command layer hands one `Arc` for a
  same-volume-id transfer) plus `is_the_same_volume_path`: the SAME parent directory, and a final component that folds
  together (`dest_name_index::fold`, which is `cmdr_fs::name_fold`'s NFC + lowercase, the same key `DestNameIndex`
  buckets destination names under). The leaf fold settles a case-differing name (SMB shares, macOS volumes) and an
  NFC/NFD-differing one, which is most of what `dev+ino` buys the local engine. A non-UTF-8 leaf can't be folded the way
  a backend would, so there only a byte-exact match counts. Both paths are `AppPath`s, split by the app path's rules: on
  Windows `std::path` split a POSIX server's `a\b.txt` into `b.txt` in `a`, so a same-volume move to a chosen `a\b.txt`
  from `/dst/a/b.txt` read as already in place and reported Done without moving (#1491, `named_leaves_volume_tests.rs`).
  It's answered at the TOP of `resolve_volume_conflict`, before the destination probe and before the dir/dir
  short-circuit below, because both are wrong for this shape.
- **Both paths arrive in one spelling.** The comparison is text, and a phone over MTP has two for one folder: `/DCIM` in
  its rows, `mtp://{device}/{storage}/DCIM` from its root, where every destination is anchored. So a transfer within one
  volume takes both to the rows' spelling before an engine sees them (`../../serving_root.rs`: `transfer_root`,
  `landing_beside`), and the dialog's conflict check does too. ❌ Never teach the comparison to accept two spellings:
  the dest-inside-source guard and the zip guard compare the same text. Compared as sent, F5 or F6 into an item's own
  folder asked about a clash with itself, "Keep both" renamed a moved file, and a folder copied into itself nested until
  the phone refused. A transfer between two volumes keeps its destination's `mtp://`, which is how a refusal is known to
  be the phone's (`refuser_of_path`). Pinned by `../../two_spellings_tests.rs` and, over a virtual phone,
  `mtp_same_folder_test.rs` and `mtp_within_phone_test.rs`.
- **One folder behind TWO volumes is the server's to answer** (`same_place.rs`): a share Finder mounted beside Cmdr's
  own connection, or two connections to one server. `Arc::ptr_eq` says "different", so a cut pasted where it already was
  met itself as a clash, and an Overwrite landed the copy over the original and then swept "the original", the only one
  (an empty folder went with no question at all). So a MOVE between two volumes that meets an entry puts an empty
  `.cmdr-tmp-*` in the destination's folder, asks the source's folder for it, and leaves the item where it is when it's
  there: no prompt, whatever the policy. Asked once per pair of folders (`../../same_places.rs`), and two places answer
  for everything under them down the same names, so a merge costs three calls, not three a folder. An unanswerable look
  fails the item, ❌ never "different". A folder that takes no new file isn't asked, since nothing lands there either. A
  copy isn't asked: over itself it keeps its bytes. Asked again, with no remembered answer, before a file in both places
  goes (`is_one_place_right_now`). **Not covered**: a source whose listing is served from a cache that misses the probe,
  and a destination INSIDE the source by another route. Pinned by `move_two_routes_tests.rs`.
- **The PARENTS are compared as they are, never folded** (the rule lives on `is_the_same_volume_path`, and so does the
  ban on widening it). `fold` answers "would this backend treat these two names as the same, within one listing", and
  the only component a transfer has a listing for is the leaf. Whether `/DCIM` and `/dcim` are one directory is the
  backend's call: MTP is case-sensitive and an SMB share can be, so folding the parents makes a genuine cross-folder
  move (`/DCIM/photo.jpg` into `/dcim/`) look already-in-place — `move_same.rs` writes nothing, emits `Done`, and the
  user is told an item moved that didn't. The other mistake is much cheaper: a case-insensitive backend reached by a
  differently-cased route falls into the ordinary conflict path, which is exactly where such a transfer went before this
  rule existed. `commands/file_system/volume_copy.rs`'s pre-flight draws the same line, because the dialog and the
  engine have to agree. Pinned by
  `conflict_same_item_tests.rs::{a_case_differing_leaf_names_the_same_item, a_case_differing_parent_names_a_different_item}`
  and by `self_collision_tests.rs::moving_into_a_case_differing_folder_on_one_volume_really_moves`.
- **A rename to other capitals on an object store is a real rename** (`item_identity.rs::is_already_at`). Its names are
  exact, so `Photos` and `photos` are two items there, and the leaf fold alone read the rename as already in place: it
  reported Done and changed nothing. So where renames can copy and the source was given a new name, the volume is asked:
  the new name missing, or listed beside the old one, means two items. A store that keeps its keys on a disk that folds
  case answers with the source itself, listed only under its old name, and stays "already there" (copying it onto itself
  and deleting the source would lose it). Past that check, the resolver treats such a clash as an ordinary one, ❌ never
  as a duplicate to number. Pinned by `../../rename/batch_order_tests.rs`.
- **A directory's ` (N)` name is never reserved.** `find_unique_volume_name` takes its `exists()`-probe branch for a
  directory on EVERY backend, local-FS destination included. Its reservation is an `O_CREAT|O_EXCL` FILE, and one
  sitting where the copy is about to create a directory makes the walk's `create_directory` (`Walk::open_level`) report
  `AlreadyExists`, so the walk would list and merge into it; the walker creating the directory itself is also what
  records it in `CreatedPaths`, and therefore what lets rollback remove it.
- **The names one operation hands out are remembered** (`state.claimed_names`, `unique_name::ClaimedNames`; the rule and
  the local twin are in `../DETAILS.md` § "Self-collision (duplicating in place)"). `find_unique_volume_name` claims its
  pick and walks past anything already claimed, on both branches. Out here that's load-bearing twice over: a directory
  never reserves at all (bullet above), and three or more top-level sources put the copy on the CONCURRENT driver, so
  several picks happen at once and the `exists()` probe of a backend with no exclusive create can't see a name whose
  bytes haven't landed. `photo.jpg` and `photo (1).jpg` duplicated together would otherwise both take `photo (2).jpg`.
- **A pre-known conflict naming the source itself never bulk-skips it.** The pre-flight matches by NAME, so a copy into
  the folder the sources already live in lists every one of them as conflicting; under `Skip all`
  `copy_volumes_with_progress`'s bulk-skip prelude would drop them all and the duplicate would silently do nothing. The
  prelude excludes them (`is_the_same_item`, the resolver's own question), the same exclusion the local engine makes.
- **No `dir_remap` equivalent is needed, and that asymmetry with the local engine is the point.** The walk threads
  `dest_path` down level by level (each child folder's frame lands at `child_dest`, the level's typed join of the
  entry's name; it's `Walk::advance` that descends, not `copy_directory_streaming`, which only sets up the leaf pool),
  so renaming the top-level destination carries the whole subtree with it for free. The local engine can't:
  `FileInfo::dest_path()` recomputes `destination.join(relative)` from the original relative path on every call, which
  is why it needs `dir_remap`'s longest-mapped-ancestor rewrite.

**The move drops the item rather than renaming it**, in `move_same.rs` before the driver runs, so no engine below can
represent the case. Only the same-volume path can reach one at all: `move_between_volumes` sends a both-local move to
`local_move_start` FIRST (whose own rule lives in `../DETAILS.md`), so `Arc::ptr_eq` reaches `move_same` for a non-local
volume or a rename that runs as a move, and a genuine cross-volume move names two different volumes, so no two paths
there name one item. Without the drop a folder reaches `rename_merge_directory`, which merges the destination into
itself level by level and renames every leaf onto itself or shuffles it aside to `name (1)`. Dropped items still emit
`source_item_done` as `Done` with `source_removed: false`, and they count in `files_total` and `files_processed` so the
tally matches what was asked for. Pinned by `self_collision_tests.rs`.

**Dir-vs-dir is NEVER a conflict — it always merges, silently.** `resolve_volume_conflict`'s first check after the
self-collision one, and still before any policy lookup or `write-conflict` emit, is "are both sides directories?" — if
so it returns the dest path as the merge target with `Replaces::Nothing`, regardless of `conflict_resolution`. A source
folder landing on an existing same-named dest folder always merges into it; the configured **file** policy governs every
clash _inside_ the merge. So even Stop / Skip / Rename merge the folder itself; only files ever prompt. The FE never
sees a dir-vs-dir `write-conflict`. Cross-type clashes (file↔folder) are NOT merges — they keep the full conflict
machinery (a red warning worded per direction, explicit Overwrite/Rename).

**Scan-as-you-merge: deep per-file conflicts resolved inline, one dest listing per merged level.**
`merge.rs::copy_directory_streaming` discovers deep clashes as it walks, with no upfront recursive pre-scan. The trigger
is `create_directory`'s result: `Ok(())` means WE created the level fresh (nothing can clash — skip the dest listing,
stream every child straight in); `AlreadyExists` means we're MERGING into the user's pre-existing dir (list the dest
level ONCE, index it into a `DestNameIndex`, dispatch each clashing source child through `resolve_volume_conflict`).
Dir-vs-dir children recurse unconditionally (no resolver call for the folder); a type mismatch routes through the
resolver; a Skip leaves the dest child untouched. A destination LINK is a leaf here whatever it points at, so a folder
meeting one is a type mismatch, never a recursion (`../DETAILS.md` § "Symlinks are opaque to a move"). The listing
answers every ordinary child in memory; the one `get_metadata` a level can owe is for a name the listing can't settle
(see "The deep merge asks the same question" below). Context is threaded via a `MergeCtx` struct (sink, op id, config,
`state`, the op-wide apply-to-all latch cell, source hints) so `copy_single_path`'s signature doesn't grow per item. The
merge engine is shared by all three pipelines: volume copy (serial `copy.rs` AND concurrent `copy_concurrent.rs`), and
cross-volume move (`move_cross.rs::move_volumes_with_progress`). `MergeCtx` is `None` only for the cross-volume move's
_staging_ writes and tests that never merge.

**The two legs of a level run concurrently, unless a backend is single-transport.** `Walk::open_level` drives the source
`list_directory` and the whole destination chain (`create_directory`, then the conditional dest `list_directory`) under
one `tokio::join!`, so a level costs `max(source, dest)` rather than their sum. On a cross-share merge each leg is a
full network round trip, and they're independent: the dest chain's shape depends only on what `create_directory`
answers, never on the source listing.

❌ **They stay sequential when either side reports `max_concurrent_ops() == 1`** (MTP: one USB bulk transport). The
device lock `MtpConnection` takes is released before the PTP transaction runs, so two overlapping calls would interleave
transactions on one phone. These two listings sit OUTSIDE the `FileWindow` that keeps every leaf serial there, so they
have to honor the same rule themselves.

❌ **Nothing that ORDERS anything may move into either leg.** Every ordering decision still happens in the
`for entry in &entries` loop after both legs land: which child prompts first, the apply-to-all latch, and the order
directories are created in. That is what keeps the serial-discovery guarantee below (§ "One window for the whole
operation", "What did NOT change") true while the two reads overlap.

**A skipped child credits both bars immediately.** `MergeChildDecision::Skip` calls `SourceProgress::skip_leaf(bytes)`
beside `created.record_skip(...)`: `record_skip` is what the move's source sweep spares, and `skip_leaf` is what moves
the progress bars and keeps the skip out of the rate sample. A merge whose children all clash moves no bytes at all, so
without it both bars sit at `0 of N` for the whole run. The netting rule and the throttling behind it: `../DETAILS.md` §
"Skipped work moves the bars, and stays out of the rate".

**MTP can't signal collisions via `create_directory` — the merge walker pre-checks existence there.** Every backend
except MTP returns `VolumeError::AlreadyExists` for an existing same-name dir (LocalPosix: `std::fs::create_dir`; SMB:
smb2 typed STATUS_OBJECT_NAME_COLLISION; InMemory: explicit check). MTP's `create_folder` happily makes a same-name
sibling object (the protocol allows duplicates), which would make the merge target the wrong dir.
`Volume::create_directory_errors_on_existing_dir()` (default `true`, `false` for MTP) gates this: on MTP the walker
pre-checks `exists()` with the one listing the merge level pays anyway, before creating.

### One window for the whole operation

**Decision**: a directory subtree's file copies run concurrently, through a SINGLE `merge_ctx.rs::FileWindow` that the
whole operation shares — sized by the same `copy.rs::transfer_concurrency` that sizes the top-level driver's window, and
carried on `MergeCtx` so the three production pipelines (`copy_serial.rs`, `copy_concurrent.rs`, `move_cross.rs`) each
hand it in where they already build one.

**Why**: `merge.rs` walked a tree with a plain serial `for entry in &entries { … .await }`, and the concurrent driver
fans out only across TOP-LEVEL sources. Select one folder — what a user actually does — and it is one source, so it
takes the serial driver and nothing inside it ever overlapped. `network.smbConcurrency` (advertised 1-32, default 10)
did nothing for the commonest copy there is. Measured on the Docker Samba stack, ~2.8 MB files inside one folder:
`docs/notes/transfer-subtree-concurrency-bench-2026-08-13.md`.

**The N² trap, and why the window is not per-level.** The driver already keeps `W` sources in flight. If each walker
opened a `W`-wide window of its own, one connection would carry `W²` files — 100 at the shipped default, far past where
throughput starts falling. So there is exactly ONE semaphore per operation and everything that writes a FILE takes a
permit from it: every walker's leaves at every depth, and the concurrent driver's top-level FILE tasks (a top-level file
IS a leaf). A top-level DIRECTORY task takes none — it holds no permit while it walks, which is what keeps a width-1
window from deadlocking on itself. ❌ Don't add a second width for the subtree; ❌ don't let a walker hold a permit
across a recursive descent.

**What did NOT change, deliberately.** Discovery stays serial: ONE walker descends in tree order, creates each
directory, and resolves every conflict on itself before that child's bytes join the window — the same rule
`copy_concurrent_source.rs` follows at the top level ("conflict resolution runs synchronously on the driver BEFORE a
task is spawned"). So prompt order, the `apply_to_all` latch, `conflict_dispatch_lock`'s role, and the order
`created_dirs` is recorded in are all exactly what they were. Rollback's "creation order, shallowest first" therefore
survives untouched within a source; across sources the concurrent driver already interleaved it, and the property that
matters there is only ancestor-before-descendant, which holds because a level can't start until its parent's
`create_directory` returned.

**PLAN MODE stays serial.** `sequential_extract.rs` runs `copy_directory_streaming` with `plan: Some(_)`, which records
destinations and streams nothing, so there are no bytes to overlap. It builds the pool and never submits to it.
`merge: None` (the archive scratch pull, and tests that never merge) has no `MergeCtx` to carry a window, so it keeps a
strictly serial walk too.

**The walker keeps its leaves moving through every await of its own.** The leaves are futures only their walker polls,
so an await of the walker's that left them unpolled could wait on something a leaf holds. It did: a leaf took the
share's single-flight reconnect (SMB's `reconnect_lock`) and needed polling again to finish the dial, while the walker
waited out the same outage on an Overwrite clash's probe and queued behind that lock, so neither moved until the outage
budget ran out. So every walker await goes through `LeafPool::drive` (the level's prepare, the per-entry pause park, the
landing-name probe, the conflict resolver) or `LeafPool::reserve`, which keep folding in leaves while they wait; a
recursion passes the pool down. Same rule as the concurrent driver's `prepare_while_draining` (§ "Whoever waits on the
mutex keeps polling what it owns"). Pinned by
`merge_window_tests.rs::a_walker_waiting_out_an_outage_keeps_its_leaves_moving` and the live soak
`smb_outage_test.rs::smb_integration_an_overwrite_copy_rides_out_a_share_that_keeps_going_away`, which found it (3/3
hung at the app's window of ten before the fix, 2026-10-20).

**The walk drains before it returns, on every exit path.** A leaf still writing when `copy_directory_streaming` returned
would keep touching the destination after the driver moved on to cleanup, and its `created` record would land too late
for rollback to see. So the pool is drained after the walk finishes, fails, or hits a cancel. Under CANCEL that is
prompt: `stream_pipe_file` checks `stop_work` per chunk, and the concurrent driver's drain deadline is the backstop for
a leaf that won't wind down. Under an ERROR it means the walk waits out the ≤ `W-1` leaves already streaming rather than
abandoning them — they complete, get recorded, and the FIRST failure is still the one reported (`cleanup.rs`'s
`remove_tree` follows the same first-failure rule). Pinned by
`merge_window_tests.rs::{a_cancel_mid_subtree_leaves_no_leaf_still_writing, a_rolled_back_wide_window_copy_leaves_no_directory_it_created}`.

**One in-flight-table row per leaf.** `TaskProbe` is built on "one row, one write attempt": `arm_stall_abort` REPLACES
the row's token per attempt and `set_bytes` STORES (never adds) that attempt's count. Two overlapping leaves sharing one
row would clobber each other's stall-abort signal and keep resetting the watchdog's stillness clock, so each leaf gets
its own `begin_task` row and runs inside its own `CURRENT_TASK_PROBE` scope. That also makes the dump name the leaf that
wedged instead of the folder, and makes `WriteProgressEvent::activity.in_flight` a real measurement of how full the
window got. The top-level source's own row stays alongside them, in a phase the watchdog never acts on.

**Whoever builds a window owes the probe two things**, and both are one line each: `MergeCtx.probe`, so the leaves can
open rows; and the SAME width to `register_operation`, so the dump's `in_flight=<open>/<width>` names the fan-out rather
than the driver's own source loop. The first is a `MergeProbe` (`merge_ctx.rs`), which pairs the operation's probe with
the walker's own `TaskRow`: a walk can't be handed the table without also being told which source to number its leaves
under. Miss the field entirely and every leaf reports into the enclosing SOURCE's row through the outer task-local — the
clobbering above, silently, plus a dump that names the folder. Miss the second and the table declares a width nothing
uses. The cross-volume move missed both while running a `transfer_concurrency`-wide walk, and a user's bundle shows what
that costs: a 282-file folder to a NAS dumped `in_flight=1/1` with ten writes open, its one row the top-level directory
carrying a leaf's byte count. Pinned for both drivers side by side in `probe_row_tests.rs`, which photographs the live
table from inside a write.

**A row declares whether it holds a window slot** (`TaskRole`), and the dump's `in_flight=<open>/<width>` counts only
the ones that do. A DIRECTORY source's row is a `Walker`: it lists levels and hands files to the window, and holds no
permit of its own (one held across a recursive descent deadlocks the operation at width 1, § "The N² trap"). Every other
row is a `File` (a merge leaf, or a top-level FILE source). Counted together, a perfectly healthy 10-wide copy of one
folder renders as `in_flight=11/10`, which reads as a limiter that stopped working and costs a reader time mid-incident.
So the walker is reported apart (` walkers=1`, and a ` (walker)` marker on its own row) rather than folded into the
count. `activity.in_flight`, which the UI reads, still counts every row: it answers "how many things are open", not "how
full is the window".

**Both drivers hand a failure BACK, and neither returns it.** `drive_transfer_concurrent` answers a `ConcurrentOutcome`
with no `Result` around it, and the serial driver's `async_driver.rs` turns a resolver refusal into
`PostLoopIntent::Failed`. Every failure a driver can meet, a task's and conflict resolution's own alike, therefore
reaches `copy_volumes_with_progress`'s post-loop, which is the only place that syncs the counters, folds the deep skips,
journals the created dirs, reclassifies a Cancelled-shaped error into the cancel path, sweeps the abandoned staged
writes, runs the rollback branch, and emits the terminal event. ❌ Never give either driver an `Err` path back to the
phase runner: the concurrent one had one (`spawn_ready_tasks().await?`), and a resolver refusal then skipped that entire
list, dropped every in-flight task's future mid-write, left the sources that HAD copied out of the rollback ledger, and
gave the user no terminal event to explain the half-built destination. Pinned by
`copy_concurrent_driver_tests.rs::a_conflict_resolution_failure_comes_back_in_the_outcome`.

**Every driver announces its own phase** through `OperationProbe::set_driver_phase`, and a driver that forgets reports
the initial `starting` for the whole transfer, which tells a dump's reader nothing. What each phase means is on
`DriverPhase`; where the two shapes set them:

- **Concurrent** (`copy_concurrent*.rs`): `PreparingNext` before the destination pre-check, `ResolvingConflict` before
  the resolver, `AwaitingTasks` on the window await, `PostLoop` in `finish`.
- **Serial** (`copy_serial.rs`, `move_cross.rs`): the same `PreparingNext` and `ResolvingConflict` inside the shared
  driver's `dest_meta_fetcher` and `conflict_resolver` closures, then `TransferringSource` for the whole of
  `transfer_one`, then `PostLoop` once `drive_transfer_serial_async` returns. There is no `AwaitingTasks` here: this
  driver streams the source itself, so the phase's job is to tell a reader the wedge can only be in the rows below.

A copy of ONE top-level folder is the commonest transfer there is and always lands on the serial driver, so an
uninstrumented serial path leaves that entire class of stall unreadable: two real stall dumps said only
`driver=starting()` at 113 s and at 33 s. `PreparingNext` and `ResolvingConflict` go in BEFORE their awaits, for the
same reason the concurrent driver does it: the call they name is exactly the one that may never return.

**Every leaf the window holds owns its own share of the reported byte total.** `transfer_driver/progress.rs` keeps one
`LeafProgressLedger` per operation, and each file minted from it holds a `LeafProgress` for its whole life; what the
user sees is `finished + sum(in-flight leaves)`. ❌ Never collapse those shares back into one watermark: a single shared
slot shows whichever leaf is furthest along, and then the next leaf to finish — any leaf, however small — wipes it and
drops the reported total by everything the big one had streamed. That was visible as a Size bar sawtoothing between ~300
MB and ~80 MB, once per completed file, on a 664 MB folder whose largest member was 259 MB (`transfer_driver/DETAILS.md`
§ "Progress stays honest").

### Answering the pre-check from one listing

Before spawning each top-level source, the CONCURRENT driver has to know whether something already sits at that name; if
so, conflict resolution runs. Asked as a `dest_volume.get_metadata(dest_item_path)` per source it is one round trip PER
FILE, serialized on the driver, and no window width can overlap it — a batch of N files carries a hard floor of
`N × RTT`. Measured against David's QNAP at 3.7 ms RTT: **2.378 s of a 3.224 s best run for 500 files, 74%**
(`docs/notes/transfer-concurrency-window-bench-2026-08-02.md`).

Three answers, cheapest first, in `copy.rs`'s spawn loop:

1. **Nothing to ask.** THIS operation created the destination directory (Phase 0.5's `create_directory_all` answered
   `DirectoryCreation::Created`): nothing the user already had can be inside a folder that didn't exist a moment ago, so
   there is neither a probe nor an index. Same rule the deep-merge walker one level down has always used (see
   "Scan-as-you-merge" above).
2. **The listing Phase 0.6 already paid for.** `reap_stale_transfer_temps` does one `list_directory` of `dest_path` on
   every copy, merges included, immediately before the spawn loop. It now RETURNS that listing (minus the temps it
   reaped), and the driver indexes it into a `DestNameIndex` (`dest_name_index.rs`) the loop consults in memory. This is
   the ordinary F5 copy's case: `TransferDialog` seeds the destination with the opposite pane's current folder, which
   exists, so a merge is what most copies are.
3. **The per-file probe**, for anything the index won't answer.

**The merge walker hands the same fact to the destination.** A level its own `create_directory` made (`Ok`, ❌ not the
`NotSupported` "treat as fresh" fallback, which proved nothing) writes each child with `LandingName::FreeInFreshFolder`
→ `WriteStaging::StageInFreshFolder` → on a whole-publishing destination `WriteMode::CreateNewInFreshFolder`. Every
backend treats that mode as `CreateNew` (`WriteMode::refuses_occupied`) except where its no-overwrite check is a request
of its own: S3 then skips the HEAD before each object (the "No-overwrite writes" section of `crates/cmdr-s3/DETAILS.md`
has the accepted window). A staged write lands exactly as `Stage` does. Top-level files copied straight into a
destination folder Phase 0.5 created keep `ExpectedFree` (the concurrent and serial drivers don't thread the fact yet);
the folders a copy or a rename carries are where the requests were.

**A probe that can't ANSWER fails the item, and is never read as "the name is free."** `landing.rs::where_it_lands` is
the one rule for all four top-level pre-check sites (`copy_serial.rs`, `move_cross.rs`, and `move_same.rs` through
`landing.rs::top_level_precheck`, and the concurrent driver's `copy_concurrent_source.rs::existing_dest_entry`) and for
every merge child: only `VolumeError::NotFound` means free, and every other refusal — `ConnectionTimeout`,
`DeviceSessionReset`, `PermissionDenied` — becomes a failure of THAT item at the DESTINATION path. Nothing is written
for it. A stat that fails is what a flaky share or a phone mid-session-reset looks like, and folding it into "nothing is
there" runs no resolver, consults no Skip/Stop policy, and lets the landing clear whatever the probe was asked about — a
silent overwrite under a policy that promised the opposite. The driver's `FetchFut` carries the `Result` so the shape is
unrepresentable rather than only written down. ❌ No retry here: per-file retry is `retry.rs`'s, inside
`stream_pipe_file`, and a second layer would multiply the wait on a dead link. Pinned by
`dest_precheck_failure_tests.rs` (one cell per site) and
`transfer_driver_async_tests.rs::async_driver_fails_the_item_whose_destination_probe_refuses`.

**Decision (2)**: answer the merge case from the one listing, and accept that it is a snapshot. **Why**: the round trip
is spent either way, so the cost side is zero; the alternative is `N × RTT` of pure serialized latency that no other
change can remove.

#### The staleness trade, stated plainly

The listing is taken once, at operation start. By file 400 of a large batch it can be MINUTES old. **A file that arrives
at the destination mid-batch is missed: an Overwrite replaces it with no prompt, a Skip doesn't skip it.** That is a
real narrowing of the guarantee, not a free win, and it is wider than the created-directory case's window (which needs
someone to target a folder Cmdr made seconds ago).

David weighed exactly this and chose it (2026-08-02), with the alternative on the table. ❌ **Do NOT "fix" it with
re-listing, polling, a freshness window, or a re-probe before Overwrite.** Each buys back part of the latency this
removes, and the simple version is the decision. If the trade ever needs revisiting it's a product call, not a cleanup.

#### Why a name lookup is not a `get_metadata`, and how the gap is closed

The two are NOT equivalent, and every gap is a conflict that becomes a silent overwrite. `DestNameIndex` therefore
answers `Absent` only for a name no backend could route onto an entry it holds; a byte-exact hit is `Present`, a
look-alike is `LookAlike` (below), and everything else is `Unknown` and falls through to the probe, which stays
authoritative. Wrong-way-round costs one round trip; wrong-way-forward costs the user's file.

- **Case.** SMB shares and macOS volumes are typically case-INsensitive, so `get_metadata("foo.txt")` finds a stored
  `Foo.txt`. Entries are bucketed under a folded key, and a case-only match is `Unknown`, not a hit — whether two names
  a person can tell apart are one file is the destination filesystem's call, and a case-SENSITIVE destination
  legitimately holds both.
- **Unicode normalization.** One user-visible name can be two byte strings (NFC and NFD), and they reach a transfer from
  different places: Cocoa writes NFD, most else NFC, and an SMB server stores and matches whichever bytes it was sent
  (`SmbVolume::to_smb_path` sends names byte-for-byte, `crates/cmdr-smb/DETAILS.md` § "SMB names are opaque bytes"). The
  fold is NFC + lowercase, so both spellings share a bucket, and a bucket entry differing ONLY in form is settled in
  memory as taken: § "Look-alike names and new-name spelling". An ASCII fast path skips the normalizer without changing
  the answer.
- **Trailing dots and spaces.** Win32 path canonicalization strips them from the request, so a Windows-hosted share
  resolves `report.` onto a stored `report`. The trimmed form is checked too, and a hit concedes the probe.
- **8.3 short names.** `PROGRA~1` is a generated second name for an entry the listing reports under its real one — an
  alias namespace a listing cannot enumerate, so a miss can't be proven. Any name containing `~` concedes the probe.
  Cheap: such names are rare.
- **A name we can't read as UTF-8**, and a source path with no final component (the destination is the directory
  itself), are both `Unknown`.

❌ **A listing that failed is not an answer of "nothing is there".** `reap_stale_transfer_temps` returns `None` when its
`list_directory` errors or is cancelled, and the driver then probes every source. Fail safe, never fast. (The API
returns `Result<Vec<FileEntry>>` with no truncation signal, so a partial listing isn't representable; an error is the
failure mode there is.)

#### Where it deliberately does NOT apply

- **A LOCAL destination keeps every per-file probe** (`!dest_volume.operations_are_local()` gates the index).
  `LocalPosixVolume::get_metadata` is a microsecond `stat`; folding every name in a folder that might hold 200k entries
  to copy three files into it is the worse trade, and local→local behavior is unchanged bit for bit.
- **Scoped to the concurrent loop, so MTP is untouched by construction.** `MtpVolume::max_concurrent_ops()` is 1, so a
  phone always takes the serial driver, which keeps its own per-file probe. That matters: an MTP `get_metadata` lists
  the entire parent directory (~18 s for 1046 photos on a cold cache), so MTP wants its own decision about this, not
  this one. The serial path pays at most a couple of probes anyway (it runs for `< 3` sources or a window of 1).
- ❌ **"Created by us" is not "exists and is empty".** A directory that already existed can gain an entry from another
  process between any two instants; one we created cannot have held anything BEFORE we made it. Only the second claim
  licenses skipping the question outright. ❌ Never relax this into an emptiness check.
- ❌ **Losing the create race is not creating.** If `create_directory` answers `AlreadyExists` because another process
  won, `create_directory_all` reports `AlreadyExisted`: it is somebody else's directory and may already hold something.
- **Conflict DETECTION changed; resolution did not.** A hit carries the same `size` / `is_directory` the probe supplied
  (a `FileEntry` either way), and `resolve_volume_conflict` and everything under it are untouched.

Pinned by `copy_precheck_tests.rs` (end to end, against a destination that resolves names case- and
normalization-insensitively like a real share: an exact-match map turns those cases green while the user's data is gone)
and `dest_name_index_tests.rs` (the matching rule alone).

#### The deep merge asks the same question

The walk (`Walk::advance`) answers each child's "is this name taken?" from the level listing through the SAME
`DestNameIndex`, via the same `landing.rs::where_it_lands`, so `Report.docx` arriving where the user keeps `report.docx`
— or an NFD name against a stored NFC one — reaches the resolver at depth 5 exactly as it does at the top. `Present` and
`LookAlike` carry the listed entry into `resolve_merge_child` (and into the dir-vs-dir decision), at the entry's OWN
path; `Absent` is a fresh write under the destination's spelling; `Unknown` costs one `get_metadata` of the child's
destination path, which the backend resolves the way it will resolve the write.

- **The probe is rare by construction, not by luck.** A byte-exact hit and a name no stored entry can fold onto are both
  settled in memory, so an ordinary ASCII tree pays zero probes per level; it fires for a fold-only collision, a `~`
  name, and a trailing dot or space. The old exact-name map answered `Absent` for a fold-only collision, and a Skip or
  Stop child then streamed to its temp and LANDED — `staged_write.rs::land` saw the backend's `AlreadyExists`, deleted
  what was in the way, and renamed over the user's file under a policy that promised not to touch it.
- ❌ **A probe that can't answer fails the item.** `NotFound` means absent; any other error is that child's failure,
  reported at the child's own path. Reading a transport blip as "nothing is there" hands the child to the fresh-write
  path, whose landing then clears whatever the probe was asked about — the same discipline this file states for
  `conflict.rs`'s own probes.
- **The behavior change is consistency, and it's accepted**: a deep child whose name only folds onto a destination name
  now costs one probe and can raise a prompt it didn't before. That is what the top level already does.
- Pinned by `merge_case_fold_tests.rs` (case, normalization, a case-SENSITIVE destination keeping both spellings with no
  prompt, an unanswerable probe, a folded directory child merging into the directory that is there, and
  `an_ordinary_merge_costs_no_probes` for the cost side: a plain ASCII tree asks the destination nothing beyond the
  driver's own top-level pre-check). The same-volume engine's twin is `rename_merge.rs::late_detected_collision`.

### Listed names are untrusted

A source listing comes from whoever answers it: an SMB, SFTP, WebDAV, or S3 server, an MTP or ADB device, an archive. A
hostile one can list `../x` or `/x`, and `dest_dir.join(name)` would then write outside the folder the user dropped
onto. So a listed name reaches a destination path ONLY as a `listed_name.rs::ListedName`, proven to be one plain name
(not empty, `.`, or `..`, no `/`, no NUL) and joined by the app path's own join (`cmdr_fs::app_path::ListedFolder`). A
refusal is the typed `VolumeError::InvalidName`, which fails that item the way any unusable name does.

- `landing.rs::where_it_lands` takes a `ListedName` and the folder as an `&AppPath`, and answers an app path, so the
  merge walk (which holds its destination typed from `copy_directory_streaming` down), the concurrent top-level copy,
  and the top-level pre-check (`landing_at`, shared by both drivers) all validate before joining; the same-volume
  rename-merge does too, and the native drag-out fulfillment (`apps/desktop/src-tauri/src/native_drag/fulfillment.rs`)
  through `ChildName`. One check under every backend, so a new backend can't forget it.
- **The typed join is byte-exact with the `Path` join it replaced**, for every canonical folder: a row's name is its app
  spelling (`AppName::from_listed_text`, escapes live), and `ListedFolder` joins it. A row-spelled folder folds to its
  canonical place (`//`, `/./`, a leading `//` on macOS and Linux), the same file. The walk holds app paths end to end:
  its text exits read `failed_path_text`, its OS calls `AppPath::native_if_any`.
- **A walk reads a listed child's own path through `listed_name.rs::listed_path`** (`AppPath::from_listed_row`), ❌
  never `Path::new(&entry.path)` and back, which re-escapes a live escape as literal text once escapes are live: the
  merge walk's source side (each level holds its source folder typed too, `LevelAt`), the rename-merge, the move's
  source sweep and `stamp_source`, `cleanup.rs::remove_tree`, and, outside this module, the volume delete's scan, the
  scan oracle, and `hidden_links`. A row holding a `..` name (a hostile `../x`; `\` separates only in a Windows host's
  native rows) is refused as that child; ❗ an absolute row OUTSIDE the listed folder passes, as it always did (#1444)
  (an archive's relative inner row walks as spelled), ❌ never walked: the sweep and `remove_tree` keep it (and its
  folder), the delete scan and the scan stop.
- **`listed_name.rs` is a leaf** (no engine module): the stale-temp reaps in `cleanup.rs` and the remote zip edit join
  through it, and importing it from `landing.rs` closed a module cycle (`landing` → `transfer_driver` → `staged_write` →
  `cleanup`).
- **A name holding `\` or `:` is one name on every host** (a POSIX server's `a\b`, `12:00 notes`): `ListedName::new`
  refuses only what's no plain name anywhere (`AppName::from_listed_text`), the walk joins it typed, and the leaf bodies
  past the join take the app path, ❌ never a `std::path` value, whose Windows `parent` and `file_name` split it into a
  subfolder or a stream: `copy_leaf`, `copy_link_leaf`, `stream_pipe_file` and `land_link` (their `FileRun` holds both
  spellings, the app one for every volume call), `server_side_copy`, the staged write (`staged_paths.rs::Temp::mint`
  names the temp by the app path's split), `CreatedPaths` and the drivers' op-wide ledgers (`WrittenFile<AppPathBuf>`),
  their rollback, the move sweep's `SourceLedger` and skipped set (keyed by app path: a Windows `PathBuf` key compares
  `a\b` equal to `a/b`), the same-volume engine (`move_same.rs` and `rename_merge.rs` hold every item and child as an
  app path, its hints, aside, and overwrite sets keyed by one; only the progress tree and the host's announce still take
  a `std::path` spelling, crossed once per item; the index's search leaves join typed,
  `journal_search::persist_and_note_at`, the index asked at `os_key`), the op's `ClaimedNames` picks, and the journal
  rows (`journal_split.rs::journal_split_app`, `LandedReadBack`, `journal::record_volume_leaf` for a same-volume move's,
  a volume rename's, and a create's row, #1381, pinned by
  `journal_row_shape_tests.rs::a_same_volume_move_journals_a_backslash_name_as_one_name`). So it lands whole on a remote
  destination, and a local NTFS one refuses it by its rules, per item (`name_rules::DestinationNames`). Pinned by
  `refused_class_tests.rs`' `run_remote_names_case` (both ways, every driver) and `listed_row_tests.rs`'
  `a_backslash_name_copies_and_moves_as_one_name`, on every host (`InMemoryVolume` keys its store by app path, so
  Windows holds `a\b.txt` beside `a/b.txt`). A drive or UNC folder takes no name holding `\` (the typed join refuses
  it), so the walk refuses such a child per item BEFORE `where_it_lands`, ❌ never as the level's failure, which would
  blame and, on a Skip, drop the whole folder.
- **A TOP-LEVEL source's name is the app path's own last name** (#1457): the drivers take their sources and destination
  as app paths, and `listed_name.rs::lands_at` (its chosen name, else `own_name`, joined by `ListedFolder`) is where
  every volume driver's top-level destination comes from: the serial driver's loop (`transfer_driver/async_driver.rs`,
  so the cross-volume move and the same-volume rename too), the concurrent copy's `prepare_source`, and the copy's
  pre-skip self-collision check. On Windows `std::path` split a POSIX server's top-level `a\b.txt` and landed it as
  `b.txt`. A name the folder can't hold (`TopLevel::Refused`, a drive folder and a `\`) gets no pre-check and no
  resolver: the closure (or the concurrent task) writes nothing and asks about it through
  `refused_item.rs::skip_if_refused`, per item (`TransferContext::dest_name_refused`, `CopyTask::dest_name_refused`), as
  is a chosen name that isn't text (❌ never swapped for the source's own). ❗ A ROOT has no last name to the app path,
  so `own_name` keeps the one `std::path` read there: copying `sftp://u@h:22/` into `/dst` lands in `/dst/u@h:22` (and
  on macOS and Linux `C:/` in `/dst/C:`), ❌ never mixed into `/dst`, which is also where the progress tree
  (`TreeLanding::under`) says it goes. `/` and a Windows drive or UNC root have none and land in the folder itself, as
  they did. `landing.rs::landing_at` splits a top-level destination typed too (`ListedName::app`). Pinned on every host
  by `top_level_name_tests.rs` (hostile names onto a remote destination, `\` names onto a drive-spelled one, a scheme
  root), `listed_name_tests.rs`, and, for the journal's two ends, `journal_root_shape_tests.rs`.
- `InMemoryVolume::set_reported_name` models a source that lists a hostile name. Pinned by `hostile_names_tests.rs` (a
  bad filename, a folder listed as `..`, and the symlink-then-folder trick: a copy never merges a source folder through
  a link already at the destination, under every policy) and a drag-out cell in
  `apps/desktop/src-tauri/src/native_drag/fulfillment_test.rs`.
- A DESTINATION listing is the server's word too. The stale-temp reaps (`cleanup.rs::reap_stale_transfer_temps`, and the
  remote zip edit's `archive_edit/remote.rs::reap_remote_temps`) delete by `dir.join(name)`, so a listed "temp" that
  isn't one plain name (`<temp>/../../x`, which a server resolves) is never reaped (`AppName::from_app_spelling`).
  Pinned by `cleanup_tests.rs`' and `remote_reap_tests.rs`' `*_never_deletes_a_listed_name_that_isnt_one_plain_name`.

### A source listing one name twice

A phone or camera can hold two items with one name in a folder (MTP lists each under its own row path,
`crates/cmdr-mtp/src/connection/DETAILS.md` § "Same-named siblings"), and an archive can hold one path twice. The merge
walk counts every name in a level it created as free by proof (`LandingName::FreeInFreshFolder`), which a repeated name
breaks: the second item goes for the name the first just took.

- **A repeat is a clash with the batch's own item.** The walk marks each entry whose name an earlier entry of the level
  listing had, in any Unicode form or case (`Level::repeats`, keyed by the folded spelling: a composing destination
  lands two form twins on one name, any other meets them as look-alikes, and an archive made on Linux can hold
  `Photo.txt` beside `photo.txt`, one file on most Macs. A destination that keeps two cases apart says the second is
  free, and gets both). Such a repeat drains the leaves in flight (so the first item has landed), probes the destination
  afresh (`DestFolder::Unlisted`, never the level's index or "created by us"), and lands as `ExpectedFree` at most. The
  probe finds the first item, which this operation placed, so Rename lands the second beside it and every other policy
  skips it without a prompt (`../DETAILS.md` § "An item the batch itself placed").
- **Two same-named rows SELECTED** need nothing extra: the top-level driver probes each source's name itself.
- Pinned by `repeated_name_tests.rs` (Rename lands both, Skip lands one, in another case too), `batch_landing_tests.rs`
  (twins in one folder onto a composing share), and app-side by
  `operations_host/backend_suites/mtp_cells/mtp_twins_test.rs` on a virtual MTP device.

### A source is listed as a source

Every walk that reads a SOURCE folder lists it through `Volume::list_directory_as_source`, never `list_directory`: the
merge walk, `source_ledger.rs::stamp_source`, and the move sweep's `sweep_level`. It drops entries the filesystem keeps
for a sibling, which today means the AppleDouble `._name` sidecars of a local FAT or exFAT folder on macOS
(`crates/cmdr-fs/src/apple_double.rs`). The kernel serves those as the sibling's xattrs, so the metadata copy carries
them, and it removes them with the owner, so the sweep has nothing to delete. `LocalPosixVolume::scan_subtree` filters
its count the same way, so the dialog's totals match what lands. Every other backend keeps the default, the plain
listing. Pinned by `copy_sidecar_tests.rs`, which plays a FAT folder on APFS through
`LocalPosixVolume::with_sidecar_probe`.

Known edge: a same-volume rename merge (`rename_merge.rs`) on a FAT volume still lists with `list_directory`. Renaming
an owner makes the kernel move its sidecar along, so the walk can then meet a `._name` that's already gone, or already
at the destination, where it reads as a conflict. Untested, since no automated test may attach a FAT image. The native
engine's merge settles it: `../DETAILS.md` § "A merge takes each `._name` with its item".

### Look-alike names and new-name spelling

A byte-exact destination (an SMB share since paths reach it byte-for-byte, SFTP, a phone, `InMemoryVolume`) holds `café`
composed and `café` decomposed as two entries and finds each only by its own bytes. So a copy asking about a name in the
other spelling would hear "free" and write a second entry nobody can tell from the user's: Skip and Overwrite silently
wouldn't apply (`ERR-VETBX`, `crates/cmdr-smb/DETAILS.md` § "SMB names are opaque bytes").

**Decision**: a name the destination holds only under another Unicode FORM is taken by that entry, and every engine
addresses it by the entry's stored bytes from then on. **Why**: the end state must be ONE entry. A look-alike is a
conflict like any other (Skip, Overwrite, Rename, apply-to-all, and folder merge all behave as for an exact name), and
because the resolver is handed the entry's own path, an Overwrite's safe-replace lands on it and a merge walks into it.

- **Two form twins in ONE batch** (both spellings selected, or two twin folders merging): the second meets the first's
  landing as its look-alike, an entry this operation placed, so it's skipped (Rename keeps both) rather than overwriting
  it (#1691, `../DETAILS.md` § "An item the batch itself placed").
- **Form only, never case** (`cmdr_fs::name_fold::differ_only_in_form`). A person can't tell NFC from NFD on screen, so
  two of them are never a choice anybody made; `Report` and `report` read as two names, and a case-sensitive destination
  keeps both on purpose (`merge_case_fold_tests.rs` still pins that).
- **One decision point, `landing.rs::where_it_lands`**, asked by every engine for every name: merge levels
  (`DestFolder::Listed` or `CreatedByUs`), the concurrent driver (`Listed` / `Unlisted` / `CreatedByUs`), and the async
  driver's top-level pre-check (`top_level_precheck`, `Unlisted`), which answers `transfer_driver::NameAtDest` so the
  path to use travels with the answer. The same-volume rename-merge indexes its levels with the same `DestNameIndex`.
- **The probe path finds a look-alike with one listing, only when it can matter**
  (`../../look_alike.rs::look_alike_in`): never for an ASCII name (one form) and never on a volume whose own lookups
  match any form (`Volume::matches_names_in_any_unicode_form`: `LocalPosixVolume` on macOS, since APFS resolves both).
  So an ordinary copy pays nothing, and an accented one onto a share pays one listing of the parent per miss.
- **A name is asked about in the destination's own alphabet** (#1244): `where_it_lands` respells it first
  (`ListedName::respelled_for`, by `Volume::namer`), so the probe, the index lookup, and the landing all name the entry
  a destination of the other kind would list. Why there: a name respelled only as it lands would be asked about under a
  spelling nothing holds, hear "free", and meet the user's file at the landing. A name that isn't text stays as listed
  and the destination refuses it, asked per item. `crates/cmdr-fs/DETAILS.md` § "App paths" has the rule.
- **Ambiguity is refused, never guessed.** Two look-alikes and a source spelled like neither is
  `VolumeError::AmbiguousName`, which a transfer maps to `WriteOperationError::DestinationExists` (the truth, with no
  Retry that would ask again). A device's same-named siblings (`VolumeError::DuplicateName`, MTP) map the same way.
- **A free name takes the destination's spelling; an existing one never does.** `NewName::Respell` asks
  `Volume::spell_new_name` for a copy's new entries (SMB, SFTP, and WebDAV compose, so a new name lands NFC;
  `../../../DETAILS.md` § "Look-alike names" has why); `NewName::Keep` is the same-volume move, which keeps the entry it
  moves. A Rename's ` (N)` pick is new too, so `naming.rs` respells it and skips a numbered name the folder holds in
  another spelling.
- The pre-flight's dialog radios hear about a look-alike through `cmdr_fs::volume::scan_walk::conflicts_against`, named
  in the destination's own spelling.
- **The Stop prompt says it's a look-alike** (`WriteConflictEvent::destination_is_look_alike`), because the two names
  print identically and the dialog would otherwise read as an ordinary clash; the conflict dialog adds a line saying the
  server spells them differently and that Overwrite replaces the entry that's there, and MCP's `pendingConflict` carries
  `destinationIsLookAlike`. It's read off the two leaves (`../../look_alike.rs::is_look_alike_clash`), not threaded from
  the landing: every engine names a destination after its source, and a look-alike landing hands the resolver the stored
  entry's path, so the leaves differ in form exactly when the landing found one. All three event builders ask it.
- Pinned by `look_alike_tests.rs` (InMemory: deep Skip, Overwrite in place, the prompt names the stored entry and says
  it's a look-alike, an exact clash doesn't, Rename, folder merge, serial and concurrent top level, ambiguity refused,
  new names composed and as given) and, against a live server, the shared
  `crates/cmdr-operations/tests/backend_suites/network_look_alike_test_support.rs` scenarios (Skip, Overwrite leaves one
  entry, folder merge, new names composed, an existing decomposed entry kept under its own bytes, same-server move)
  driven by `crates/cmdr-operations/tests/backend_suites/smb_look_alike_test.rs`,
  `crates/cmdr-operations/tests/backend_suites/sftp_look_alike_test.rs`, and
  `crates/cmdr-operations/tests/backend_suites/webdav_look_alike_test.rs`.

**The conflict-dispatch mutex serializes the human across concurrent / nested merges.**
`WriteOperationState::conflict_dispatch_lock` (a `tokio::sync::Mutex`, next to `conflict_slot` — same concern: one
human, one oneshot slot) guards the whole Stop-mode dispatch inside `resolve_volume_conflict`: acquire → check
`is_cancelled` (bail with `Cancelled` if so — load-bearing: a dropped sender on cancel unblocks only the ONE awaiting
task, so a task parked on the mutex must not then emit a prompt nobody will answer, a hang) → re-check the latch (a
prior "…all" answer collapses this queued prompt) → emit + await → store latch → release. Released on every exit path,
NEVER held across the subsequent file write — serialize the human, not the I/O. The concurrent spawn loop's top-level
dispatch and every deep merge acquire the SAME lock. Known acceptable residual: a prompt already emitted before another
task latched "…all" isn't retroactively resolved — a rare extra prompt, never a data risk. Pinned by
`merge_dispatch_mutex_tests.rs` (concurrent-two-deep-clashes, top-level-vs-deep race, cancel-while-queued no-hang, and
the two driver-behind-a-deep-prompt cells below).

Two rules keep that queue from wedging or re-asking:

- **Nothing that waits on the mutex is what moves its holder.** The concurrent driver's tasks are SPAWNED (a `JoinSet`
  on the engine's runtime), so a deep merge holding the mutex reads the person's answer and lets go whatever the driver
  is doing. The driver prepares each source (pre-check and top-level resolver) itself and may queue behind a merge's
  prompt for as long as the person takes. When the tasks were futures only the driver polled, a driver queued that way
  waited on itself: the person's answer landed in the slot, the merge never woke to read it, and Cancel had nothing to
  wake either (ERR-8MEX6, 21 minutes with no I/O). While it prepares, the driver still records what the window hands
  back (`copy_concurrent.rs::prepare_while_draining`), so a source that lands during a prompt gets its
  `source_item_done`, journal rows, and files-axis tick at once; that's bookkeeping, not liveness (later failures record
  too: the first error stands). Preparing has no cancel arm on purpose: dropping a resolver mid-answer can strand a
  reserved name or a set-aside destination, and a cancel ends preparation anyway (it abandons the prompt, and a resolver
  checks the intent once it holds the mutex). So a top-level prompt holds back its own source and every later one, while
  the sources already in flight run on, exactly as they do during a deep prompt.
- **The resolver takes the op-wide latch CELL, ❌ never a copy.** It reads the cell up front, re-reads it under the
  mutex, and records the answer into it the moment it lands. Callers used to copy the latch out, run the resolver on the
  copy, and store it back: a prompt queued behind another task's "Skip all" re-checked a stale copy and asked again, and
  its store-back could overwrite the newer answer.

**The merge invariant.** A merge never deletes or overwrites a dest file the source doesn't shadow — under every file
policy, on every backend, including cancel and rollback mid-merge. Pinned by
`merge_tests.rs::merge_never_deletes_unshadowed_dest_files_under_every_policy` (the property test) and the SMB
integration pin `smb_integration_merge_deep_clash_skip_all_preserves_dest_only_files`.

**The move invariant: no byte is ever lost.** A move is copy-then-delete-source, so every source file must end up
readable from the destination (it moved) or the source (it didn't). The hazard is a folder merge: the deep walker can
resolve individual children to Skip, and a skipped child never reached the destination, so its source copy is the only
one in existence. `move_volumes_with_progress` therefore sweeps a directory source through
`source_sweep.rs::sweep_moved_folder`, sparing `CreatedPaths::skipped_source_paths()` — the source path the merge walker
records for each skipped child. The sweep deletes a directory only once nothing stays under it, so sparing one leaf
keeps its ancestor spine; a child that FAILS to delete stays too, so the parent isn't attempted (an `ENOTEMPTY` on top
of the real leaf error tells the user nothing). It matters on ordinary use, not just an explicit Skip:
`OverwriteSmaller` / `OverwriteOlder` reduce to Skip **per file**, so "Overwrite all smaller" on a folder move hits this
for every non-qualifying child. The **same-volume** move is inherently correct — its rename-merge leaves a skipped child
in place and each level's cleanup is an empty-only `Volume::delete`, so a surviving child keeps its directory. Both are
pinned by
`move_merge_tests.rs::{move_folder_merge_never_loses_a_byte_under_every_policy, same_volume_move_folder_merge_never_loses_a_byte_under_every_policy}`,
which drive every file policy (including the Stop-mode answers) and assert each source file is readable from one side or
the other. **Don't** sweep a merged source folder unconditionally.

**The conflict dialog never fabricates a destination size.** `resolve_volume_conflict` reports `destination_size` from
the caller's hint, else from the `get_metadata` it already does for the mtime annotation, else `None` ("unknown" in the
dialog); a folder destination is always `None` (the volume layer never walks a remote tree for a size). A deep-merge
child carries no top-level hint, so the old `Some(dest_size_hint.unwrap_or(0))` reported "Existing: 0 bytes" for files
that had content. That number is not cosmetic: the dialog's answer feeds `reduce_volume_conditional_resolution`, so a
fabricated `0` made every destination look strictly smaller and silently degraded "Overwrite all smaller" into an
unconditional overwrite (and, on a file→folder clash, into a recursive delete of the destination folder).
`merge.rs::resolve_merge_child` now passes the dest `FileEntry` the walker already listed for the level, so the common
case costs no extra round trip. Pinned by
`merge_tests.rs::{deep_merge_clash_reports_the_real_destination_size, overwrite_all_smaller_keeps_a_larger_destination_on_the_first_deep_clash}`.

**Crossing types needs consent, and only a person can give it.** `Overwrite`, `Overwrite all smaller`, and
`Overwrite all older` are answers about two FILES: "the one at the destination is stale, put the source there". Across
types the act is a different thing — replacing a folder with a file throws a tree away, replacing a file with a folder
throws the file away. So `resolve_volume_conflict` turns any of the three into `Skip` when
`source_is_directory != destination_is_directory` and nobody was asked: `config.conflict_resolution`, and a same-kind
apply-to-all carry. A plain `Overwrite` answered on a prompt for that shape replaces, carry included, at both sites (the
up-front lookup and the Stop arm's under-the-lock re-check). A skipped item reports as skipped, and a MOVE's source
sweep spares it like any other skip. The rule itself is `../../conflict.rs::resolution_for_clash`, shared with the
local-FS and in-archive engines so all three answer the same, and the full consent table lives at `../../../DETAILS.md`.
Pinned by `conflict_cross_type_tests.rs`.

**Overwrite means merge for dirs, replace for files, enforced architecturally, not by trait contract.**
`apply_volume_conflict_resolution` stats the dest first; for directories it skips the delete entirely (the recursive
copy merges into the existing tree). This is enforced at the call site rather than relying on `Volume::delete`'s "file
or empty directory only" contract. A future backend with recursive delete semantics, or a refactor that consolidates
`delete` + `delete_recursive`, would otherwise silently flip the UX from merge to wholesale replace and delete files
unique to dest. `conflict_tests.rs::dir_overwrite_must_merge_not_replace_even_with_recursive_delete` pins this with a
wrapper Volume that violates the trait contract.

**Cross-volume file→file Overwrite is a safe-replace, NOT a delete-then-write.** A cross-volume file Overwrite
(Local↔SMB↔MTP↔USB) must never destroy the existing destination before the new bytes are fully written — otherwise a
mid-stream failure (network drop, USB yank, cancel) leaves the user with neither the old file nor a complete new one. So
`apply_volume_conflict_resolution`'s file→file branch does NOT delete the dest. It returns a
`ResolvedConflict { write_path: orig, replaces: Replaces::Swap }`, and the swap is a LANDING MODE of the write's own
staging (`../staged_write.rs`, `WriteStaging::StageOverOriginal`): the streaming writer lands bytes in a
`<name>.cmdr-tmp-<uuid>` sibling the `StagedWrite` mints and records like any other, and only after the temp is fully
written does its landing replace `orig` (which survived the whole write): one replacing rename where the destination has
one, else `orig` renamed aside under a record, `rename(temp, orig, force=false)`, and the aside deleted last. So the
temp has ONE owner, every write site (`copy_serial.rs`, `copy_concurrent_task.rs`, `merge.rs`, `move_cross.rs`,
`sequential_extract.rs`, and the server-side copy) gets the same landing, and `write_path` names the file the user ends
up with: ❌ no layer above `StagedWrite` sees a temp-shaped destination. On a failure BEFORE the landing the original is
untouched and the write's own `abandon` (or, for a dropped task, `cleanup.rs::clean_abandoned_staged_writes`) removes
the temp; on a failure INSIDE it the original goes back to its name, and only when it can't is the temp rescued to a
` (recovered)` name (below), the original kept at its recorded aside for the volume's next sweep. The shared rules:
`../DETAILS.md` § "File writes are staged".

- **Why `rename(force=true)` only where it's one step:** only a backend that declares `supports_atomic_replace_rename`
  (local disks, SMB's `ReplaceIfExists`) replaces the file in one call; MTP's `rename(force=true)` does NOT delete an
  existing destination and can create a duplicate, and SFTP's may delete first in a step of its own, so everywhere else
  the landing sets `orig` aside first. The two shapes, the aside record, and the refused move aside: `../DETAILS.md` §
  "File writes are staged".
- **Threading:** `resolve_volume_conflict` / `apply_volume_conflict_resolution` return `Option<ResolvedConflict>`. The
  write sites derive the staging from `replaces` (`staging_for`), so the swap happens inside `copy_single_path` (or the
  extract's write), and a site records the landed name, which IS the original, in `copied_paths` / the milestone / the
  journal. The cross-volume move's source sweep runs only after `copy_single_path` returned `Ok`, so a move never
  deletes the source unless the dest is fully in place. A destination that publishes every write whole takes the
  Overwrite in place instead (`Replaces::InPlace`, § "Whole-publish destinations").
- **The post-write temp is committed data, NOT a cleanable partial, and it does not STAY a temp.** A rename refused
  after the original went aside and couldn't go back leaves the temp as the only copy of the new bytes at the name, so
  the landing rescues it to `<name> (recovered)<.ext>` (the rule: `../DETAILS.md` § "File writes are staged"). ❗
  **Getting it out of `.cmdr-tmp-*` space is a data-safety act, not tidiness**: `cleanup.rs::reap_stale_transfer_temps`
  matches on the `.cmdr-tmp-` marker plus an age and runs at the start of every copy and every volume move into that
  directory, sparing only what the in-flight ledger records. Only `AlreadyExists` earns another candidate: the rename
  has already failed once, so a dead link would fail identically under eight names and only add eight timeouts. When no
  rename lands at all, the bytes stay under the temp name, still recorded as a landing, and the failure reports THAT
  path. ❗ No driver-side list ever names the temp or the original, so no post-loop cleanup can reach either: a
  concurrent task DROPPED between the move aside and the rename (the driver breaking on a sibling's failure) leaves the
  original at its recorded aside for the sweep that puts it back. Pinned by `swap_landing_tests.rs` (the rescue, the
  reap that can no longer reach it, the taken-name series, both give-up shapes, and the three move-aside answers),
  `copy_crashsafe_tests.rs::{cross_volume_overwrite_serial_preserves_new_data_on_finalize_failure, cross_volume_overwrite_concurrent_preserves_new_data_on_finalize_failure}`,
  and `move_failure_tests.rs::cross_volume_move_preserves_new_data_on_finalize_failure`; all five landing sites answer
  the same outcomes (lands, write fails, move aside refused, landing refused with the original put back, neither name
  taking anything), and when each stops being rollbackable, in `safe_replace_grid_tests.rs`, whose
  `a_concurrent_task_dropped_mid_swap_keeps_the_original_for_the_sweep_to_put_back` pins the dropped task.
- **A swap rides out an outage** at all five sites: `stream_pipe_file`'s runner for four plus the server-side copy's
  landing, and `sequential_extract.rs::land_member` for the extract (which can't stream a member again). The settle and
  its proofs: `../DETAILS.md` § "A landing the drop cut off". Pinned at every site by `swap_outage_tests.rs`.
- **A cross-type Overwrite renames the destination ASIDE and holds it until the operation ends.** A type swap can't
  stage the new side the way file→file does: a folder replacing a file appears the moment its walk starts and fills in
  leaf by leaf over the rest of the operation, and any leaf can fail or be cancelled. Deleting the destination first
  would turn that ordinary failure into losing both: no old file, no complete folder. So
  `apply_volume_conflict_resolution` calls `displaced_destination.rs::displace_destination` (a refused rename fails the
  item: the name is still taken) and hands the aside back on `ResolvedConflict::displaced`. The cross-volume copy and
  move give it to the operation's `DisplacedLedger` (top-level resolvers and `merge.rs::resolve_merge_child` alike,
  through `MergeCtx.displaced`), op-wide rather than per source because the concurrent driver can abandon a task's
  future at its cancel deadline. Each source that finishes marks every aside at or under its landed path as replaced
  (`landed_under`). The post-loop settles them: success discards all (a folder as a tree,
  `TreeRemoval::UserChoseOverwriteAcrossTypes`); a rollback restores all AFTER the reversal frees their names; a stop or
  failure discards the replaced ones and restores the rest AFTER the partial cleanup, keeping one beside a half-built
  folder under a ` (recovered)` name, which a failure reports as `WriteOperationError::OriginalsKeptAside`. The
  same-volume move settles its aside on the one replacing rename, below. Reachable only from an Overwrite a person
  picked on a Stop prompt that named both types; see "A blanket Overwrite never crosses types" below. Same-type dir→dir
  still merges (no delete). Pinned by `cross_type_aside_tests.rs`,
  `move_failure_tests.rs::a_cross_type_move_that_fails_halfway_keeps_the_file_it_was_replacing`, and
  `move_same_overwrite_tests.rs::a_refused_rename_puts_back_the_folder_a_file_was_replacing`.
- **A same-volume Overwrite of a file is ONE forced rename where the server replaces in one step**
  (`one_step_replace.rs::replace_file`, SMB and NFS), so the name never holds nothing. It takes proof: two plain files
  by `entry_kind`, whose nodes (`Volume::reached_node`) differ, and a destination that isn't Read-only. ❗ A forced
  rename between two names of one file (a hard link) does nothing on a POSIX server and answers success, so without the
  proof the move would count with its source still there. A lost reply is settled by the node at the destination, which
  a rename keeps: the source's means it landed, the old file's means run it again, another one means somebody's new
  file, which stays. ❗ The old file's node counts only while size and date are what they were: a server gives a deleted
  file's number to the next new one (ext4 at once), and a program can save into the old file, so by the number alone the
  second run replaced what somebody saved during the outage. ❌ Never by "the source is gone and something is at the
  name" (`cut_off_rename.rs`'s rule for a FREE name): something was there all along. A refusal that may be about the
  replacing takes the two steps of the next bullet; the source gone, a full disk, or a wait that gave up doesn't, with
  nothing set aside. Pinned by `one_step_replace_tests.rs`, by `smb_same_share_move_test.rs` (the SMB backend against
  `cmdr-smb`'s in-memory server, cut off on either side of the rename), and, on real servers,
  `a_same_server_move_replaces_the_clashing_files`.
- **Any other same-volume Overwrite renames the destination ASIDE, it does not delete it.** A same-volume move replaces
  by renaming the SOURCE onto the name, so the name has to be free first (`rename(force=false)` can't replace, and MTP's
  `force = true` doesn't delete an existing dest either). There is no stream here, so no temp dance is needed for the
  new bytes — but the replacing rename is still a SEPARATE call, and an SMB `STATUS_SHARING_VIOLATION` (the source is
  open elsewhere), an MTP `MoveObject` refusal, or a session blip fails it. Freeing the name with a delete makes that
  ordinary failure fatal: the destination gone, the source not moved, neither copy where the user left it. So
  `displaced_destination.rs::displace_destination` renames it to a `.cmdr-temp-<uuid>` sibling (minted by the app path's
  own split and join, `staged_paths.rs::aside_sibling`, so a POSIX server's `a\b.txt` sets aside beside itself on
  Windows too, claimed by a `StagingClaim`), the source rename runs, and the aside is dropped on success or renamed back
  on failure. Both sites: `move_same_item.rs` (top level; a cross-type entry the resolver set aside crosses to it
  through `displaced_dests` the way the overwrite verdict crosses through `overwritten_sources`, with a post-loop sweep
  for anything whose rename never ran) and `rename_merge.rs::rename_replacing` (deep children, both the file→file
  Overwrite and the dir-subtree-over-a-dest-file case). A cross-type clash arrives already set aside by the resolver
  (`ResolvedConflict::displaced`), and both sites answer for that aside the same way. ❗ The `.cmdr-temp-` marker is
  deliberately the one `cleanup.rs::reap_stale_transfer_temps` does NOT match (it reaps `.cmdr-tmp-` only), so an aside
  nothing could put back survives for the user. When the put-back refuses too — the same dead link —
  `../recovered_name.rs::rescue_out_of_temp_space` gives it a ` (recovered)` name and the failure carries that path as a
  typed `WriteOperationError::OriginalsKeptAside`. The one delete that stays a delete is the `Rename`-policy branch
  clearing its own `O_EXCL` placeholder: that zero-byte file is ours, not the user's. Pinned by
  `move_same_overwrite_tests.rs`.
- **An aside's rename waits out a dropped share, and its record outlives the error** (`displace_destination`, shared by
  every site above and by a fresh compress's displaced publish). The `VolumeAside` record is on disk before the rename
  goes out. A rename the transport cut off may have been performed, so the share is waited for (the copy's wait,
  `../volume_outage.rs`) and one stat of the aside settles it: there means set aside, gone means run the rename again. A
  wait that ends without the share settles what one stat can (gone: retire; there: put the file back now) and otherwise
  keeps the record for the share's next arrival, whose sweep restores the file (`../../in_flight_sweep.rs`, which reads
  an aside FIRST so one that never happened retires). The put-back (`DisplacedDestination::restore`) classifies the same
  way before it rescues, and tries again while something holds the original (`../DETAILS.md` § "Putting an original back
  that something holds"). ❌ Retiring the record on the raw error left the user's file under a scratch name nothing knew
  about. Pinned by `displaced_destination_tests.rs`.
- Pinned by `conflict_tests.rs::file_overwrite_keeps_the_original_and_writes_at_its_name`,
  `../staged_write_tests.rs::a_swap_moves_the_original_aside_first_and_never_renames_with_force`, and
  `copy_crashsafe_tests.rs::{cross_volume_overwrite_preserves_dest_on_midstream_failure, cross_volume_overwrite_success_replaces_and_cleans_temp, cross_volume_overwrite_concurrent_replaces_and_cleans_temp}`.

**Cross-volume move source-delete removes a LEDGER, never the tree** (`source_sweep.rs`, the twin of the local
`move_op/source_sweep.rs`). The copy walk (`merge.rs::Walk`) records into `CreatedPaths::recording_sources()` every
source folder it lists and every source file it carries, stamped from the listing that found it (`Stamp::of_source`:
size, `modified_at`, and the node number or `inode` where the backend has one). On a share the OS mounted the row is
read anew once the file has been opened (`source_ledger.rs::with_settled_date`). For a local source the stamp also holds
the date by the file's own `lstat` (`Stamp::dated_on_disk`), taken again at the last look: a row's date is whole
seconds, and a second save within one, at the same length, would go unseen. The walk lists a level before any of its
leaves stream, so a save during the copy counts too. After the copy lands, `sweep_moved_folder` lists each walked folder
ONCE more (one round trip per folder) and deletes only a ledgered file whose listing still matches its stamp; a folder
goes only once nothing stays in it, through the empty-only `Volume::delete_directory`. What stays is the user's only
copy of something, and the completion event counts it through `AppearedDuringMove` (`../left_in_source.rs`, shared with
the local engine): an entry the walk never saw APPEARED (a whole unknown folder counts once), a ledgered file that no
longer matches CHANGED, and a merge Skip is spared without being counted. An original that holds another program's data
streams stays too, unless the person was told that they don't go along (`../DETAILS.md` § "Extra data streams"). A
top-level FILE source gets the same check with `get_metadata` before the copy and again before its delete (`stamp_file`,
`look_at_file`); a stamp that couldn't be taken keeps the file. **Decision/Why an mtime**: both reads ask the same
backend about the same file the same way, so a coarse clock truncates both alike. **A file without a size or a date
stays** (`StillThe::CantTell`, counted as `unproven`): two missing dates are equal, and a save of the same length would
go unseen. So a move off a phone that dates nothing leaves its originals there, and the person is asked what becomes of
them (§ "Originals without a date"). A node number nobody gives drops out. The gaps: a same-size save inside one listing
second on a server (a node number still catches a save by rename), a backend whose listing is served from a cache that
missed the change (MTP invalidates on the device's `ObjectInfoChanged` events, and a device that sends none can show a
stale stamp), and the round trip between the last look and the delete. Without the ledger, a recursive `remove_tree`
deleted whatever the folder held when the copy ended, including a file saved over after its copy and a download that
landed mid-copy. Pinned by `move_source_drift_tests.rs` (changed, appeared, a top-level file, and a clean move). A link
is a leaf here too: any entry that might be a folder or a link asks `Volume::entry_kind` (`kind_of`), and a carried link
is deleted as the link, ❌ never walked, so a backend whose listing follows links (the walk copied the target) still
leaves the target alone (`link_following_backend_tests.rs`). An into-zip move reads its sources outside the merge walk,
so it stamps them up front with `stamp_source` (the same listing-per-folder walk, links never followed) and sweeps with
the same `sweep_carried_source`, which there alone also asks a `HeldByArchive` whether the zip holds all of an original:
`../../archive_edit/DETAILS.md`.

**Each original is asked about right before it goes** (#2531, `source_sweep/last_look.rs`). A folder's listing is as old
as every delete since, and a file saved meanwhile has its new bytes nowhere else. What changed or can't be told apart
stays, and so does a file its volume won't answer for. The same three ways as the delete of a compress's originals
(`../../delete/DETAILS.md` § "Originals a compress packed"):

- **Most volumes**: a stat of the file (after an open, on a mounted share), then its delete. That's one more round trip
  for each file on a server. SMB's stat has no node number, so there it counts only where both looks have one.
- **An object store**: one listing of the stretch of names a batch covers (`Volume::list_files_again`), ❌ never a stat,
  whose date is another one.
- **A phone over MTP**: each file by its number (`Volume::fresh_metadata`, one `GetObjectInfo`), ❌ never `get_metadata`
  or the folder's listing, which the phone's backend may answer from up to five seconds ago. A move of 1,000 files in
  one folder makes 1,000 requests for it, 5,016 in all (counted on the virtual device, 2026-12-28).

**A link in a folder is held to its stamp too** (`Sweep::link_as_carried`), as a picked one is: once someone points it
elsewhere, it stays, as changed. ❗ Its folder's listing answers, taken again once it's old, ❌ never a stat: SFTP's and
NFS's answer for what the link leads to. A link to a folder that the walk went through has no stamp and goes as before.
A link without a date stays, as unproven.

**A Cancel doesn't wait for a look at a local file** (`state/settled_dates.rs::unless_stopped`): a mount whose server
went silent answers an open late or never. ❗ So a look says nothing once the operation is stopping, and every caller
asks that first. A move between two local drives works on a thread of its own and does wait, as its reads do.

A file that's gone by then isn't deleted by its name, for a new one could have turned up there, but the history has it.
For a move into a zip, what the original wears is asked first, since that takes longer. Pinned by
`move_last_look_tests.rs`. ❌ Not covered: a file saved moments before the move read it and once more within the same
second, on a server that numbers nothing. A compress keeps such young files; a move doesn't, or a fresh download would
always stay behind.

**On a server, a folder's files go a few side by side** (#2542, `Sweep::take_group`), so the round trips overlap. How
many, what one file's turn can come to, and how a group's turns add up is `../../removal/side_by_side.rs`, shared with
the compress's originals (rules and why: `../../delete/DETAILS.md` § "Originals a compress packed"). What holds here:

- ❗ **Each file goes right after its own answer** (`Sweep::take`), ❌ never once its whole group has answered.
- **All of a folder's files are through before the folder's own turn**, and its subfolders are done before its files.
- **A refused file gets one more turn by itself**, asked about again. Refused again, it stays, and the sweep goes on.
- **A dropped connection or a stop ends the group once every answer is in**: what went is noted first.
- **One at a time** on a local disk, on a mounted share, over MTP (it takes one request at a time), and on a server that
  takes one request at a time. The picked items themselves, and the folders of a tree, are always taken one after
  another, so files picked one by one, or a tree of tiny folders, gain little.
- What it saves: 2,000 files in one folder, 10 ms per request, clear in 59 s one at a time, 14.9 s at 4, 6.1 s at 10,
  and 4.0 s at 16 (2026-12-26, debug build, M1, `RoundTrips` with a sleep added, from the first look to the folder's
  turn).

Pinned by `move_group_tests.rs`.

**A source share that drops under the sweep is waited for, then swept again from the top.** `sweep_carried_source` runs
inside `through_outages` (`../volume_outage.rs`, the wait every transfer step takes), with the whole sweep as the item
(one `WaitBudget` per top-level source). ❗ The re-run is what makes it safe to run twice: it lists every level again
and compares every entry with its stamp again, so a file someone saved over while the share was out no longer matches
and stays, and a file the first run deleted isn't listed. ❌ Never retry a single delete blind after a wait: the path
may hold someone else's new file by then. The top-level item's own delete is the one a listing can't re-check, so after
a wait its `NotFound` reads as the delete the drop swallowed (the server performed it) and the item is done; a
`NotFound` on the first run keeps its meaning (`SourceNotRemoved`). A refusal from a share that stayed up is a refusal,
reported at once. Pinned by `move_outage_tests.rs` (a folder's drop with a save over a carried file during the outage, a
swallowed delete, a top-level file saved over during the outage, and a live share's refusal).

**A Cancel stops the sweep at its next request that removes a file, however deep** (#2277,
`source_sweep.rs::Sweep::halts`; both callers, this move's held sweeps and an into-zip move's). A request is one file,
or `Volume::delete_batch_size` of them on an object store; the ones already sent (up to 16 on a server) finish, and
their answers decide what the count and the history say. **A folder they emptied still goes**, and its parents with it
if they're empty too: nobody's data is in them, and an object store has no such folder left, so stopping short of it
counted an original that wasn't there. The sweep answers `Swept::Stopped`; what's left stays, its folders and their
locks included. The held source stays in the queue, so `originals_still_in_place` speaks (`../DETAILS.md` § "A stop in
the source sweep says where the files are"), and the history gets what went (`held_sweeps.rs::journal_what_went`,
`crates/cmdr-operation-log/DETAILS.md` § "What a volume leaf's snapshot carries"). A sweep that a refusal, or a source
drive that left, ends partway journals the same. `Removals` notes each file and folder BEFORE its request: a delete
whose answer was lost may have happened, and a row too many is skipped by the undo's own check, while a row too few
loses a file from it.

**A Pause ends the run too, and the Resume sweeps again from the top**, ❌ never a park between a listing and its
deletes: the stamps would be as old as the pause, and a file saved over meanwhile would go. Pinned by
`move_sweep_stop_tests.rs` and `../../archive_edit/move_into_stop_tests.rs`, both through `WatchedSource`, a source that
tells the test each time it's read or loses a file.

**`write-error` carries a typed, word-free `WriteOperationError` for both move and copy.** Both `move_between_volumes`
and `copy_volumes_with_progress` funnel every `?`-propagated failure through the shared `WriteFailure` struct (in
`transfer_error.rs`). `WriteFailure::from_volume(path, e)` maps an originating `VolumeError + path` to a
`WriteOperationError` (one spot to map, via `map_volume_error`); `WriteFailure::synthetic(write_err)` wraps an
already-typed error (cancellation, validation, synthetic IoError). The shared `write_error_event_from(...)` helper
builds the `WriteErrorEvent` via `WriteErrorEvent::new` from any `WriteFailure`. The FE renders all copy and
classification (including provider-specific suggestions) from the typed `error` via `transfer-error-messages.ts`; no
prose crosses IPC. Both move and copy paths land at the same FE quality.

**Volume copy/move must skip `write-error` emit on `Cancelled`.** `copy_volumes_with_progress` / `move_*` inner handlers
already emit `write-cancelled` before returning `Err(Cancelled)`, so the outer `copy_between_volumes` /
`move_between_volumes` wrapper must match on `WriteOperationError::Cancelled { .. }` and NOT also emit `write-error`,
otherwise the frontend logs a user-initiated cancel as an error. This mirrors `../mod.rs`'s `Ok(Err(Cancelled)) ⇒ no-op`
branch for the generic `start_write_operation` path; the volume paths don't go through `../mod.rs`, so they carry their
own version of the check, and of the cancel nobody said (`../../ending_said.rs`). Related: cancellation must propagate
as `VolumeError::Cancelled(msg)`, not `VolumeError::IoError { message: "Operation cancelled" }`; the
`matches!(WriteOperationError::Cancelled)` check at the outer layer relies on the typed variant. `SmbVolume`'s streaming
reader and `map_smb_error`'s `ErrorKind::Cancelled` arm both return `VolumeError::Cancelled` to stay consistent.

### Originals without a date

Some cameras and e-readers date nothing, so a move off one can only copy (#2552). Once it's done, the person is asked
whether the originals go: `undated_originals.rs` gathers what may go while the sweeps run, and
`../../delete/undated_originals.rs` is the delete. ❗ It's for good, so in doubt a file stays.

**What may go** is a plain file whose sweep ended `CantTell` for the missing date alone
(`Stamp::knows_all_but_its_date`): its device gave a size and a number of its own (`node` or `inode`), and both were the
same again. Its copy is one whole file of that size, at one place, on another volume. ❌ Never what changed or turned
up, what a server didn't answer for, what a merge skipped, or a device that numbers nothing, where another file of the
same size would look alike. A move that lost a tag, a stream, or another attribute offers nothing at all: the original
may be the only one wearing it, and nobody kept which file's it was. `AppearedDuringMove::undated_count` says how many,
as part of `unproven_count`.

**The record lives in memory**, by the move's id (`EngineStores::undated_originals`), and is handed out once: an unknown
move, one answered already, and one from before a restart delete nothing. An undo of the move drops it
(`../../rollback/dispatch.rs`), since the originals are soon all there is. **Decision/Why no path crosses IPC**: the
answer names only the move, so no caller can have anything else deleted.

**An agent's move asks, whatever the setting says.** `UndatedOriginalsAnswer::DeleteAsAlways` is the setting's word, and
the engine takes it only for a move a person started (`WriteOperationState::started_by_a_person`): ❌ not an agent's,
one a person approved included, nor one that brought its answers along. Then the record stays and the outcome is
`AskThePerson`. ❗ A Retry is the person's click, but a Retry of an agent's move stays an agent's here:
`VolumeCopyConfig::first_started_by_agent` rides every one after it, from the queue's recipe (`../../routing/retry.rs`)
and from the error dialog (`retryPropsFrom`). It only ever takes away, so it's safe on the wire.

**The delete is this directory's sweep** (`sweep_carried_source` with `Sparing::undated`; what it does differently is
`source_sweep/undated.rs`), over a ledger of only what may go. Right before each file:

1. Its copy, on the other volume: still the plain file that landed, by everything its volume says (`copy_stands`). A
   copy whose volume dates nothing either counts only over the connection the move had. First, so nothing slow comes
   between the original's own look and its delete.
2. The original, by itself through `Volume::fresh_metadata`, and by the strict `Stamp::compare`: a number that only one
   of two looks has is a doubt. ❌ Never `get_metadata` or a folder's listing: a phone answers both from up to five
   seconds ago, which would take a file that got the name since. It costs a phone one `GetObjectInfo` per file. When a
   file has no date, the time it was made counts too (`ListedStamp::created_at`): a camera may say when it took a photo.
3. The connection: the volume id is still served by the very `Volume` the move read from, at the same
   `connection_generation`. **Why**: a phone numbers its files anew each time it connects, and another device can come
   up under the same id. It costs no request.

A folder goes only when a fresh listing shows nothing in it, OS junk included, and only one the move walked. A file the
device won't let go of stays while the others still go; an outage or a Cancel ends the delete as it ends any other.

**What the history says**: the move's `originals_kept` (`cmdr-operation-log/DETAILS.md` § "A move that left both files")
counts these as copied, and the delete takes each one that went off again. Undo before the delete keeps both files, undo
after it brings each home from its copy. The delete itself is a delete: no undo.

**The gap**: an edit in place that keeps the size and the number can't be seen, for the device says nothing else, so the
question promises no more than the size. And a file saved between the look and its delete goes, which is a request or
two.

Pinned by `../../undated_originals_tests.rs`, and on a virtual phone by the app's `mtp_undated_test.rs`.

## Processing order

Every volume driver starts files in tree order (`../DETAILS.md` § "Processing order" has the rule and why). Two places
make it so:

- **Sources**: `copy.rs` and `move_cross.rs` sort them right after the preflight (`preflight.rs::sources_in_tree_order`,
  over `transfer_tree::sort_sources`), ranked by each source's hint; both drivers then take them in the order given, so
  the serial one walks them in turn and the concurrent one spawns them in turn. A source with no hint ranks as a file,
  the row the tree shows for it: an ORDER only, ❌ never an answer to "is it a directory?". `move_same.rs` sorts its
  top-level renames the same way.
- **Each merge level**: `merge.rs` sorts the source listing before it dispatches a child (folders by
  `merges_as_a_directory`, the same test the merge uses), so a backend that lists unsorted (SMB, MTP) still starts
  files, asks conflicts, and creates folders in tree order. `FileWindow` admits leaves in that order.

**The exception: a solid archive's member order.** `sequential_extract.rs`'s plan pass walks the tree through the same
sorted merge, so its conflict prompts and folders follow tree order, but its data pass streams members in the archive's
own order: decoding is one pass, so the stream decides. Each row still claims only its own state. The serial copy's
batched top-level files (several selected files of one such archive) start in archive order too, among their own slots,
folders first as ever. § "One-pass sequential extract".

Pinned by `copy_tree_order_tests.rs` (a reversed-listing source: the merge, both drivers, and a cross-volume move).

## The walk keeps its depth on the heap

**Decision**: the merge walk (`merge.rs::Walk::run`), a move's source sweep (`source_sweep.rs::sweep_moved_folder`), the
aside sweep (`cleanup.rs::remove_tree`), and the same-volume rename-merge (`rename_merge.rs::rename_merge_directory`)
each keep one frame per folder level on a `Vec`, walk it depth first in tree order, and run every level from one loop.
❌ Never a future per level (an `async fn` that awaits itself through `Box::pin`): the heap holds the frames, but
polling the outermost one polls every level below it, one stack frame per level.

- **Why**: that nesting overflowed the 2 MiB tokio worker Tauri runs copies on, and the overflow aborts the app. The
  walk went between 48 and 63 levels deep in a release build (verified on macOS 27, release `copy_volumes_with_progress`
  of a nested folder onto `InMemoryVolume`, 2026-11-27), and the sweep between 300 and 350 in a debug one (verified on
  macOS 27, debug `deep_tree_tests.rs` with the worker stack and depth varied, 2026-11-27). A real tree reaches either:
  deep `node_modules`, build output, backups of backups (#1541). Now a copy and a move of 450 levels both pass on a 1
  MiB worker in debug, where a copy's stack needs about the same 1 MiB at two levels (same method, same day).
- **What the walk waits for goes on the heap too** (`LeafPool::drive` and `submit` box it, ❌ never their callers): held
  inline, `advance` had a copy or more of every await in its frame, 250 KB per poll in a debug build, and `submit` and
  `run` 90 KB each. With SMB's 230 KB `write_from_stream_impl` on top, a merge onto a real share overran the worker's 2
  MiB (four integration tests, 2026-12-24); it needs 1.6 MiB now. To find the next one: read each function's `sub sp`
  off `llvm-objdump -d` of the test binary, and vary `RUST_MIN_STACK`.
- **What a frame holds**: where the level sits (`LevelAt`), its sorted listing and how far the walker is through it
  (`Level`), and what its parent does once it ends (`OnEnd`), which is the code that followed each recursive call. A
  created child folder gets its dates noted; a failure of a folder descended into as itself goes to the refused-name
  question (`skip_if_folder_refused`), and a Skip there lets the parent go on; any other failure ends the parent too, so
  it climbs. A sweep level's outcome folds into its parent's through `note_outcome`, which never climbs; an aside
  sweep's through `RemovalLevel::note`, the same way. A rename-merge level answers the child it merges into
  (`MergeInto`) from whichever of its three folder branches met it (dir vs dir, a case-folded late collision, a Proceed
  onto a folder), each of which was its parent's last step for that child; a failure anywhere ends the whole merge.
- **Order and timing are the recursion's**: a level prepares before its first child, a child folder's whole subtree ends
  (its leaves submitted, its dates or refusal settled) before its next sibling starts, and a child's frame drops (a
  sweep level's lock guard with it) before its parent moves on. `merge_walk_tests.rs` photographs every call each volume
  sees over a nested fixture on a serial window, under Overwrite, Skip all, a deep failure, a deep cancel and rollback,
  and a move's sweep, and pins it.
- **Memory is the recursion's too**: one listing per level on the current path, ❌ never the whole tree. A wide level
  costs its listing, as it always did; a deep tree costs one small frame per level.
- **The same rule beyond this module**: the shared pre-copy scan (`cmdr_fs::volume::scan_walk`), SMB's and MTP's own
  copy scans (`cmdr-smb` `scan_recursive`, `cmdr-mtp` `bulk_ops.rs::scan_entries`), the volume delete's scan
  (`delete/volume_scan.rs::scan_volume_recursive`, `delete/DETAILS.md`), and the scan preview's oracle-aware walk
  (`scan_oracle.rs::scan_subtree_with_oracle`, whose frames carry their ancestors' progress as a summed `baseline`
  rather than a closure wrapping each parent's), and MTP's path lookup on a cache miss and its cache cleanup (`cmdr-mtp`
  `connection/resolve.rs::resolve_path_to_handle`, `cache.rs::remove_path`, `connection/DETAILS.md`), and drag-out's
  folder fulfillment (`apps/desktop/src-tauri/src/native_drag/fulfillment.rs::populate_directory`, which shares this
  walk's link policy, `cmdr_fs::volume::link_walk`) keep their depth on the heap too.
- **The local engines' synchronous walks too**, though `PATH_MAX` bounds a local tree (a full-path walk meets
  `ENAMETOOLONG` near 511 one-letter levels on macOS): the scan (`scan_walker.rs::walk_dir_recursive`, its
  cached-listing levels included), the move's merge (`move_op/local_merge.rs::merge_move_directory`, whose levels
  re-lock innermost first on a failure, as an unwinding recursion did), and the count of what appeared
  (`move_op/source_sweep.rs::count_unscanned_entries`). **Why**: that bound didn't fit their threads. At 460 levels on a
  2 MiB thread (the scan's `run_cancellable_scoped` thread, the merge's blocking-pool thread) the recursive scan and
  merge each overflowed in a debug build; only the count held (verified on macOS 27, debug `local_deep_tree_tests.rs`
  and its two `move_op` siblings, 2026-11-27; release not measured). The count went to the heap anyway, so no walk here
  recurses. So did the same-drive move's Locked-items scan of what merges (`locked_sources.rs::LockedScan::note_merge`),
  in the same pre-order its list is asked in.
- **A local walk holds ONE folder handle at a time**: each level's listing is drained into a `Vec` (paths only: a Unix
  `DirEntry` keeps its directory open) and closed before the walk goes deeper, ❌ never a `ReadDir` per level. A
  GUI-launched macOS app's soft `RLIMIT_NOFILE` is often 256, so a handle per level met "too many open files" (`EMFILE`)
  at a few hundred levels, before `PATH_MAX` (verified on macOS 27, the deep cells with the soft limit cut to 128,
  2026-11-27). Startup now raises the soft limit to up to 10,240 (`cmdr_fs::open_file_limit`), but the one-handle rule
  stands: the raise can be refused or capped by a low hard limit, and every other subsystem shares the same budget. The
  deep cells run under that cut (`local_deep_tree_tests.rs::on_a_thread`).

Every walk the 2026-11-27 audit listed now keeps its depth on the heap. ❌ A new walk that recurses per level, sync or
async, needs a measured bound and its pin.

The pre-copy scan the walk waits on follows the same rule: the shared `cmdr_fs::volume::scan_walk` (ADB, NFS, restic,
S3, SFTP, WebDAV, `skip_if_folder_refused`'s count) keeps its depth on the heap too (`cmdr-fs/DETAILS.md`).

Pinned by `deep_tree_tests.rs`: a 400-level copy and move on a 2 MiB worker, past both old ceilings, off a local folder
and off a source the shared scan walks, and a 400-level same-volume merge; a 3,000-level aside sweep, and
`scan_oracle_tests.rs`'s 3,000-level oracle scan, over `deep_chain_test_support.rs::ChainVolume` (a chain no local path
limit caps, as a remote's isn't; a frame-per-level `remove_tree` held 400 levels in a debug build, so only a deeper
chain proves it). ❗ At that depth a path is 6,000 characters, so whatever takes a whole path apart on every call makes
these cells quadratic: `ChainVolume` answers by one comparison, and a cell that creeps back toward a second has found a
per-row path walk in the engine or in `cmdr-fs` (#2304). The local walks: `local_deep_tree_tests.rs`,
`../move_op/move_deep_tree_tests.rs`, and `../move_op/source_sweep_deep_tree_tests.rs`, 460 levels on 2 MiB.

## A copy fits a worker's stack

**Decision**: the copy pipeline boxes the future it awaits at each of its big steps: both drivers (`copy.rs`), a file's
pipe and its checkpoints (`stream_pipe.rs`), what the walk waits for (`LeafPool`, above), a cut-off landing's steps
(`staged_write_landing_cut_off.rs`), and every start of a whole transfer from another one (a mirror, a move out of an
archive, a same-volume move that turns out not to be one). `cmdr-smb` does the same for a guarded call, a call that may
follow a DFS link, and a streamed write, and `HttpBackend::noting` (`cmdr-fs`) for every call to a WebDAV or S3 server.
So do a save (`save_back.rs`), a zip edit on a server (`archive_edit/`), the landing's swap
(`staged_write_landing_aside.rs`), and an undo's loop (`cmdr-operation-log`'s `rollback.rs`).

- **Why**: an `async fn` holds the future it awaits by value, and an unoptimized build copies it through every frame on
  the way, so each level pays for all the ones below. An overwrite onto a share that dropped needed 2,192 KiB of the
  worker's 2,048 and a mirror's replacement 2,096, and the overflow aborts the process. Boxed, no cell of the SMB suite
  needs more than 1,000 KiB. A release build was never near it: 260 KiB at most, before the boxes (debug and `--release`
  `backend_suites` on 64 MiB workers, the touched pages of the deepest stack, Linux x86_64, 2026-12-24).
- **The cost** is an allocation per file and step, beside a file's round trips. ❌ None per chunk.
- **The deepest route** is an edit's undo into a zip on a server: more than the worker's 2,048 KiB on Linux x86_64 (CI,
  WebDAV), and between 1,792 and 2,048 KiB on macOS arm64. Boxed, it needs between 896 and 1,024 there (debug
  `backend_suites`, `RUST_MIN_STACK` stepped, 2026-12-27).
- **Pinned by** `../../synchronize/worker_stack_tests.rs`: a cap on each transfer's future, and a mirror's replacement
  run on half a worker's stack; and by `../../save_back/in_zip_tests.rs` for that undo, on the same half. To find what
  grew, run the failing test in a debugger with a small `RUST_MIN_STACK` (on the built test binary, since `rustc` reads
  it too) and compare the frames' sizes.

## What the drivers report while they run

Every driver reports each file's transfer-tree row and each top-level source's verdict on `source_item_done`, both
observation only. Who reports what: `../../transfer_tree/DETAILS.md` § "How drivers report" and `../../../DETAILS.md` §
"Per-source outcomes". Pinned by `copy_tree_rows_tests.rs` (several files in flight across folders under the concurrent
driver, skip-all, a mid-walk skip, a failure naming its file, a cancel leaving rows waiting, and each driver's
verdicts).

## One-pass sequential extract (compressed tar, 7z, cab, and RAR sources)

A directory source on a SEQUENTIAL archive (a compressed tar, 7z, cab, or RAR) can't be read entry-by-entry without
re-decoding the prefix in front of each file, so the normal per-entry walk would extract a subtree in O(n²). The copy
engine routes it to a one-pass path instead. `copy_single_path`'s directory branch checks
`source_volume.extraction_is_sequential(source_path)`: when `true` it calls `extract_sequential_subtree`; otherwise (any
real FS, a plain `.tar`, a zip) it keeps `copy_directory_streaming` unchanged — **zero regression for random-access
sources**. A single compressed file (`notes.txt.gz`, a one-file folder) is sequential too, but its archive answers
`false` here: with one member, the per-entry read IS the one decode, and the per-file pipe is the one path that copies a
file of unknown length (§ "A source of unknown length"). Every member this path streams has an exact length: the plan
pass sends a file the listing can't size (a RAR entry of unknown size, `rar -si`) through the per-file leaf instead of
planning it, and the archive refuses a one-pass request naming one, ❌ never skipping it.

`extract_sequential_subtree` runs two phases:

1. **Plan** — it calls `copy_directory_streaming` in PLAN MODE (`plan: Some(&ExtractPlan)`). Plan mode reuses that
   function's entire merge machinery — it creates the whole destination directory structure (walking the tree, so empty
   and synthetic dirs land too), resolves every file's conflict (policy, Stop-prompt, apply-to-all latch, type
   mismatches, safe-replace, Rename reservation), and records newly-created dirs in `created` for rollback — but instead
   of streaming each file's bytes it records the resolved destination (`PlannedWrite { dest_path, replaces }`) in the
   plan, keyed by the file's full source path, and streams nothing.
2. **Data** — it opens `source_volume.open_sequential_extract(planned)` over EXACTLY the files the plan kept (none kept,
   no pass), the archive's one-pass extractor, decode ONCE (mechanism in `crates/cmdr-archive/src/read/DETAILS.md` §
   "One-pass subtree extract"), and `land_members` walks the files in ARCHIVE order, the one driver that doesn't start
   files in tree order (§ "Processing order"). Each file the plan kept is streamed through the destination's
   `write_from_stream` (same safe-overwrite temp+rename, downloads-watcher registration, fsync, and `StagedWrite`
   landing, swap included, as `stream_pipe_file`), recorded in `created`, and reported through a `LeafProgress` of its
   own. A file the plan SKIPPED (conflict resolution said skip) is let go of: moving on releases it, and the archive
   skips it (a seek where it can). ❗ When the producer ends cleanly with a planned file still in the plan, the pass
   fails typed (`VolumeError::NotFound` at that file's source path) instead of returning `Ok`: a producer that silently
   misses a wanted member must never read as a finished copy (`a_member_the_producer_never_delivers_fails_the_extract`).
   In an engine that carries on, a member that fails by itself (a hard link that leads nowhere) is listed and the pass
   goes on; damage, or a pass that ends early, lists every planned file still to come, and the operation ends as failed.

Why split plan from data: the merge decisions are naturally TREE-ordered (list each dest level once) while the one-pass
decode is ARCHIVE-ordered; precomputing the plan lets the data pass be a simple archive-order lookup-and-write, and
reuses the data-safety-critical merge/conflict/rollback code in `copy_directory_streaming` verbatim rather than
reimplementing it. **Progress** is honest: the plan pass touches no bytes (a fast tree walk over the cached index), and
the data pass emits real per-file byte progress as each member lands. **Cancellation** is checked between members in the
data pass, and between the chunks of every drain (`SequentialExtract::step` yields `ExtractStep::Draining` per chunk of
a solid prefix or a released member's rest), and between entries in the plan pass (by `copy_directory_streaming`'s
existing check), so a pause lands within a chunk. A cancel doesn't wait for one: `stoppable_extract.rs` races it against
every wait on the archive, a member's stream and a lone file's included, since a crafted archive's decoder can work for
hours without a byte coming out (`stoppable_extract_tests.rs`). ❌ Only for a sequential archive's reads, whose decoder
runs on a thread of its own: dropping another backend's read mid-wait can wedge a device. Either way the in-flight
partial is cleaned by `write_from_stream`'s abort, exactly as on the per-entry path. Archive sources report
`max_concurrent_ops() == 1`, so this always runs on the serial copy path. Pinned by `strategy_sequential_tests.rs`
(nested-subtree correctness, the random-vs-sequential routing gate, empty dirs + symlinks + out-of-order entries, and
cancel-between-members).

**Several selected FILES** (F5 on twenty files of a solid archive, folders beside them or not) would each take the
per-file pipe and re-decode the prefix per file. `sequential_batch.rs::SequentialBatch` forms in the serial driver for
two or more top-level file sources of known length on a sequential source, and each file STILL runs as its own top-level
source (its conflict, Skip, rename, landing, journal row, and outcome are a one-file copy's, so a multi-file F5 can't
behave differently from a one-file one); only its first open changes. `FileRun::open_raw_source` asks the batch first
(`MergeCtx::batch` → `stream_pipe::PipedSource`), which opens ONE `open_sequential_extract` over every batched file on
the first ask and hands out each one's member stream, letting go of members nobody asked for (a file skipped on a
conflict is never asked: the archive seeks past it where it can, so a skipped 8 MiB stored RAR entry costs a few
chunks), and stopping or parking per drained chunk (`Taken::Stopped` ends the file cancelled). The batch only ever makes
a copy cheaper, ❌ never fails one: a retry or rerun (each path is taken once), a file the stream already passed (one
the volume couldn't place, below), and every file after the extract refused or failed read the usual way, which reports
their own typed errors. A lone file is its own single decode, and a folder keeps its own pass. **The batched files start
in archive order**: before the serial driver starts, `SequentialBatch::in_stream_order` asks the source volume
(`Volume::sequential_extract_order`, off the archive's parsed index) and puts the batched files, in that order, into the
batched files' own slots of the tree-ordered source list. Folders and unbatched files keep their places, so folders
still come first, and a volume answer that isn't the same set of files keeps the given order. Without it, files whose
names sort against their archive order (`z.txt` packed before `a.txt`) each read alone. The person sees the honest
order: each file's conflict prompt, progress row, outcome event, and journal row arrive as that file runs, so they
follow the archive order among the files. Pinned by
`copy_sequential_batch_tests.rs::files_selected_against_their_archive_order_decode_once` and
`::a_skip_still_applies_per_file_in_archive_order` (no per-file read, one extract, a Skip still per file), and by
`copy_sequential_batch_tests.rs` (one extract for a folder asking only the planned files, one for three selected files
and no per-file read, a lone file's per-file read, an unknown-size member read alone) and `sequential_batch_tests.rs`
(each path once, the passed-by fallback, a cancel during a solid drain stopping within a chunk), and
`copy_sequential_batch_tests.rs::a_file_skipped_on_a_conflict_is_seeked_past_not_decoded` and
`::a_damaged_member_between_two_selected_files_fails_only_the_file_after_it`.

## Server-side copy

Duplicating a file inside one remote volume used to pull every byte down the link and push it straight back up. A
protocol that can copy for itself (SFTP's `copy-data`, S3's `CopyObject`) skips both halves, so `stream_pipe_file` asks
`Volume::copy_on_server(source, from, to, mode, progress)` before it opens a stream (`server_side_copy.rs`'s
`try_server_side_copy`). It answers what a streamed write does (`StreamWritten`), so a backend reports the copy's landed
modified time the same way (`crates/cmdr-operation-log/DETAILS.md` § "What a volume leaf's snapshot carries"). It's also
the byte path of a same-volume move whose renames copy (§ "A same-volume move whose renames copy").

A phone over MTP has such a command and ❌ doesn't offer it: `crates/cmdr-mtp/DETAILS.md` § "A copy within one phone".

**Which sources a backend copies from is the BACKEND's decision**, from `source`'s concrete type and identity: the trait
default answers only for the very same instance (through `copy_within`, so SFTP and ADB are unchanged), S3 copies
between any places of one account (`crates/cmdr-s3/DETAILS.md` § "Server-side copy"), and SMB between shares of one
server and account (`crates/cmdr-smb/DETAILS.md` § "Server-side copy (copychunk)"). ❗ Asking a server to copy a path
that belongs to a DIFFERENT server is not a failure; on one that holds a same-named file it is the wrong file, copied
silently. So the engine never decides it from paths or ids; it hands over both volumes and takes the answer.

**Nothing is staged for a pair that can't copy on the server.** `try_server_side_copy` first asks
`Volume::may_copy_on_server_from(source)`, a pure predicate from the same concrete-type-and-identity test (default: the
very same instance, on a backend that `supports_copy_within`; S3: any place of its account; SMB: any share of its server
and account). `false` returns `Ok(None)` before the stage. That's nearly every transfer: anything to or from a local
disk or MTP. **Why**: asking every pair cost a stage, two persisted ledger records, and a delete of a temp nobody wrote,
per file, all on the async worker. In ERR-PTRGY (an SMB-to-local move of 44 PDFs, Cmdr 0.50.0) one of those per-file
deletes sat for 100 s before its `stat` returned, under `streaming 0/0` with no stall verdict possible. The root cause
of that 100 s is NOT confirmed: the bundle shows the `stat` of the never-written temp returning at 12:55:19.982 and
nothing else, every ledger and staging lock is held only for in-memory work plus one local append, and the destination
sat in a cloud-synced folder while the NAS was slow. The step is gone for that pair either way, and
`TaskPhase::CopyingOnServer` plus a debug line per sub-step (asking, the answer with its elapsed time, the cleared
stage) make the next one readable. Pinned by
`strategy_server_side_copy_tests.rs::a_destination_that_cannot_copy_from_the_source_stages_nothing_for_it` and the
cross-backend `conformance::assert_copy_within_matches_what_is_offered`, which catches a backend that implements
`copy_within` but forgets `supports_copy_within` (the engine would then never ask it).

**`Ok(None)` means "do it the ordinary way"**, and that is the answer for everything except a clean success, a cancel,
and a taken name:

- `NotSupported`, from a backend with no server-side copy, one whose SERVER lacks the extension, or one that doesn't
  recognize the source (another account, another backend, a bucket-bound provider asked to cross buckets).
- ⚠️ **Any other failure.** The streaming loop below carries the retry policy, the stall watchdog, and the pause
  checkpoints, so a fast path that failed for a real reason fails there too with better handling and a better report.
  The cost is one doomed extra attempt on a genuinely broken destination, which is the cheaper side of the trade.
- ❌ **A cancel is never one of them.** The intent is consulted as well as the error variant, so a backend that labels
  its own stop something other than `Cancelled` can't turn a Cancel click into a second, full-speed attempt.
- ❌ **Nor is `AlreadyExists`**: the streamed write would refuse the same name.

**Staging follows the destination.** A whole-publishing destination (§ "Whole-publish destinations") publishes a
server-side copy whole as well, so `resolve_staging(staging, publishes_writes_whole)` sends it to the final name, as
`CreateNew` when the name was expected free; a temp there would only cost a landing rename, a second full copy.
Everywhere else the destination genuinely holds a byte-incomplete file while the copy runs, so it stages exactly like a
streamed write, however small the file is. The quit deadline (`state.backend_abort`) rides the same `select!` it rides
for a streamed write, and cleans up nothing for the same reason.

**A pause lands at the backend's checkpoints.** The engine's `ServerCopyProgress` answers `checkpoint` with the
operation's own `stop_or_park_async`, and S3 asks it before each part, so a paused multipart copy parks between parts
while the parts already in flight finish. SMB asks it before each 16 MiB copychunk slice. A backend that copies in one
call (SFTP's `copy-data`) has no checkpoint, so its pause lands at the next file, bounded by the walk above:
`Walk::advance` parks per entry (§ "Pause in the volume walks"), at most the operation's `FileWindow` width of leaves
still finishing.

Cells: `strategy_server_side_copy_tests.rs` (who's asked, a pair that's never asked staging nothing, the probe phase,
the fallback, staging, the final-name copy on a whole-publish destination, a sibling place of one account, cancel, and
the checkpoint parking a paused copy) with counting doubles; `crates/cmdr-sftp/src/volume/copy_test.rs`,
`crates/cmdr-s3/src/volume/copy_test.rs`, and `crates/cmdr-smb/src/volume/copy_test.rs` for what real servers do;
`crates/cmdr-operations/tests/backend_suites/s3_rename_integration_test.rs` for a cross-bucket copy through the engine,
on the server or streamed.

## A same-volume move whose renames copy

**Decision**: a same-volume move asks `Volume::rename_work` for each top-level source, and if ANY answers
`CopyThenDelete` (an S3 folder, or an object past the part floor), the whole move runs through the copy-then-delete
engine (`move_cross.rs`'s `move_volumes_with_progress`) with the one volume on both sides (`move_same.rs`). **Why**:
`rename_merge` assumes a rename is one cheap call that carries a subtree; on an object store it's a copy per object, and
only the transfer engine gives that a scan, byte progress, pause, cancel, conflicts, and journaling. A volume that
renames everything in one call answers with no I/O, so nothing changes for local disks, SMB, MTP, SFTP, or WebDAV.

- **Copy everything, then delete.** Per top-level source, the copy lands every file (server-side, § "Server-side copy")
  before the source sweep removes anything, so the worst a crash or a cancel leaves is duplicates, ❌ never loss. The
  sweep removes what the copy's LEDGER carried, as every cross-volume move does (`source_sweep.rs`).
- **Batched deletes.** The sweep collects each folder level's files and hands them to `Volume::delete_files` in one call
  (S3: `DeleteObjects`, 1,000 keys a request, per-key failures reported against their own paths), then deletes the
  folder. ❗ A folder that existed only through what was in it (an object store's prefix with no marker) is gone once
  its last file is, so the folder's own `NotFound` counts as removed.
- **The dest-inside-source guard and the already-in-place filter run first**, the same as for a rename-merge; only the
  remaining sources take the copy route.
- **An agent's move leaves a folder that meets a same-named folder where it is, whole**, like every move inside one
  volume (`StartAnswers::skips_folder_merges`): the transfer closure asks before the copy, and only when both ends are
  the one volume. The question it was approved on says so (`Operations::move_merges_folders`). A batch rename does the
  same. `folders_that_stay.rs` asks once BEFORE the scan too, so a folder that stays is never listed (on an object store
  a big one is many billed requests, #2249): a stat per source, and one of the landing for a folder. Such a folder is
  skipped up front, keeping its verdict, its rows, and its one skipped item, and it counts nothing in the totals. ❗
  That check only saves the scan, ❌ it's never the guard: a folder that appears since, a landing whose name another
  source is leaving (a chain), and a stat with no answer are all left to the closure's.
- **Not rollbackable while running**, like every same-volume move (`rollback_support: SameVolumeMove`); what it journals
  (per-leaf rows under the one volume id) is what the operation log offers to undo afterwards.

**Renames that run as moves name their target.** A move's destination is a FOLDER, so a rename (`/a/foo` → `/a/bar`)
carries the new NAME per source on `WriteOperationState::target_names` (`../../target_names.rs`), which the async driver
reads where every volume engine builds a top-level destination path. Both engines honor it: the rename-merge renames
straight to the new name, and the copy engine copies to it. A name is one plain component, refused otherwise, so a
source can't land outside the folder it was given; ❌ the local and cross-volume engines take none
(`move_between_volumes` refuses a map there). Who starts these: `../../../DETAILS.md` § "Renames that run as moves".

❗ **Named sources keep the order they were given**, ❌ never tree order (`move_hints.rs::move_sources_in_order`): a
batch's order is its dependency order. In a chain (`a → b, b → c`) `b` goes first, and since the copy engine holds a
landed source for the next barrier, `b` still stands when `a` asks for its name. So the pre-check sweeps the held
sources first when one of them has the name (`HeldSweeps::holds`). Without both, `a` met `b` still there: a file was
skipped, and a folder merged into it and moved on with it. Pinned by
`rename/tests.rs::a_chain_of_folders_and_files_in_a_batch_as_a_move_lands_every_link`.

Cells: `move_by_copy_tests.rs` (routing, batched sweep, an agent's folder clash, a rename to a new name on both kinds of
volume, a stop keeping every source) with `InMemoryVolume::with_renames_by_copy`, which refuses `rename` outright so a
move that forgot to route fails loudly; `crates/cmdr-operations/tests/backend_suites/s3_rename_integration_test.rs`
against both S3 fixtures (a 1,005-object folder rename paging its deletes, a multipart-copy rename keeping the date,
pause and cancel).

## Small uploads

**Decision**: a small upload to a share stages like any other write, and the DESTINATION renames it, in the write's own
last frame (`Volume::write_and_land`). **Why**: one request isn't all or nothing. A server that dies, loses the client,
or runs out of space between the CREATE and the WRITE leaves an empty or short file, so at the final name it would be a
broken file wearing the user's filename. And staging with a rename of its own costs a round trip per file, which on a
10k-tiny-file copy to a NAS is most of the wait. SMB's way costs the two round trips an unstaged write takes
(`crates/cmdr-smb/DETAILS.md` § "Small writes").

**Who gets it.** `StagedWrite::write` (`../staged_write_arrival.rs`) asks for it when the destination says the write
goes out in one request (`Volume::write_is_single_shot`) and the name is expected free. An Overwrite keeps the original
until the new bytes are whole, and a claimed name holds a placeholder to clear, so both take the plain staged write and
a landing of their own. A backend with no faster way inherits a default that writes the temp and leaves the landing
here.

**Every answer ends in the landing's rules** (`LandedWrite`, then `StagedWrite::arrive`):

- **Landed**: the temp is retired, nothing else is asked.
- **On the temp**: `commit`, as for any staged write.
- **The rename was refused**: as if the landing's own first rename had been, so a taken name is the late clash, their
  file stays, and our temp goes.
- **Nobody answered the rename**: a cut-off landing (`CutOffLanding::resume`, `../DETAILS.md` § "A landing the drop cut
  off"). An answer that came and made no sense is settled at once, with no wait (`CutOffLanding::can_be_settled_now`),
  ❌ never a wrong signature. The write's date and xattrs go on by path after the rename, so the settled file gets them
  again (`Arrived::restamp`).
- **Unstaged**: a share that lets people add files, not rename or delete them, refuses the staging. The backend then
  writes at the final name, which has to be free, and a lost answer is settled by comparing bytes (`../DETAILS.md` § "An
  unstaged write the drop cut off"). ❗ Only there can a cut leave a short file at a real name. A retry meets it as a
  clash, since nothing proves it's ours.

**`write_is_single_shot` is about the request, ❌ never about safety.** `stream_pipe_file` probes it once and hands it
to three readers: the write above, the destination-side foreground yield (such a write holds nothing open on the server
while its source drains, so the min-progress floor has nothing to protect: `../DETAILS.md` § "Foreground auto-yield"),
and the stall watchdog, which leaves the one request alone unless it's an Overwrite's. The staging decision reads
`publishes_writes_whole` alone. The backend answers with the function its own write branches on
(`crates/cmdr-smb/src/volume/write_stream.rs::fits_one_compound_write`); ❌ never copy that threshold to the caller.

**The hard-abort tier IS armed for it**, unlike the stall watchdog: it only fires with the process seconds from exiting,
and dropping the request then does what the process dying does. What's left is a temp, on record for the next launch.
`../DETAILS.md` § "Two tiers of cancel".

Pinned by `staged_write_arrival_tests.rs` (every answer, and who asks), `strategy_single_shot_tests.rs` (what stages),
and `crates/cmdr-operations/tests/backend_suites/smb_small_upload_test.rs` (whole copies to an in-memory server: a cut
on either side of each frame, a name taken in between, a short write, a share without delete rights, a one-pass
extract). Against real Samba: `crates/cmdr-smb/src/volume/small_write_integration_test.rs` and
`crates/cmdr-operations/tests/backend_suites/smb_transfer_safety_test.rs::smb_integration_a_single_shot_upload_never_replaces_a_name_taken_mid_upload`.

## Whole-publish destinations

**Decision**: a destination answering `Volume::publishes_writes_whole` (an object store: S3's PUT and multipart
completion) is written at the FINAL name, a fresh file and a file→file Overwrite alike. **Why**: the protocol already
gives both properties staging buys (no partial at a real name even after a force-quit, and a replace that keeps the
original readable until the new bytes are complete), while a staged landing there is a `rename`, which on S3 is a
server-side copy plus a delete: twice the requests, a copy that fails outright past 5 GB, and no more atomic than the
write. A failed landing would also have left committed data under a `.cmdr-tmp-*` name the hourly reap matches.

- **A fresh file**: `resolve_staging` takes `publishes_writes_whole`, so a `Stage` becomes `SingleShot(ExpectedFree)`
  and goes out as `WriteMode::CreateNew`. The backend owns that refusal, by the provider's conditional header where it's
  trusted, else by a check just before the write plus a check after it that reports a clash it notices
  (`crates/cmdr-s3/DETAILS.md` § "No-overwrite writes").
- **A file→file Overwrite**: `apply_volume_conflict_resolution` answers `Replaces::InPlace` (write path = the original)
  instead of a temp sibling. `staging_for` maps it straight to `SingleShot(ClaimedByTheCaller)`, so it goes out as
  `CreateOrReplace` with nothing to finalize. ❗ It must never fall back to a staged landing, and ❗ a failed write's
  cleanup must never touch the name: what's there is the user's original (nothing cleans a final name). Every write site
  still records the overwrite (`Replaces::overwrites`), so the op stays not-rollbackable. A same-volume move treats
  `InPlace` like a safe-replace (`one_step_replace.rs`).
- **Only staging reads it.** The destination-side yield floor reads `write_is_single_shot`: an upload holds a request
  open while the source drains, so that exemption doesn't apply.

Pinned by `strategy_single_shot_tests.rs::a_whole_publishing_destination_*`,
`conflict_tests.rs:: file_overwrite_on_a_whole_publishing_destination_writes_in_place`, and
`copy_tests/conflicts.rs::{ test_overwrite_on_a_whole_publishing_destination_replaces_in_place, test_a_failed_in_place_overwrite_leaves_the_original}`
(the last fails if `InPlace` is ever staged onto a claimed name: the cleanup deletes the original). The double is
`InMemoryVolume::with_whole_publish`.

## What mode a landed file wears

**The rule: the source REPORTS a mode on its read stream, the destination folds and applies it** (local disk, and an
SFTP server in the `SETSTAT` its date already costs). Every backend that knows a file's permissions reports them from
what its open already holds (`VolumeReadStream::metadata`, the `MODE` class): the git portal off the tree entry's kind
(`cmdr-git`'s `tree::lookup_blob`), the archive backend off the index entry (zip external attributes, the tar header,
7z's unix extension; the one-pass `MemberStream` too), `LocalPosixVolume` off the open's `stat`, ADB off the `stat` its
open sends, SFTP off the `fstat` its open sends. `LocalPosixVolume::write_from_stream` folds it and puts it on the
staged temp. Without this, a `run.sh` copied out of a branch snapshot or a release zip lands `0o644` and the user has to
`chmod` it.

**`0` is the "no permission concept" answer.** `FileEntry::permissions` documents it, and SMB, WebDAV, and MTP report
`0` (their streams report no mode at all). ❗ MTP used to report a fabricated `0o755`/`0o644`; PTP has no mode, and a
plausible-looking guess would widen a landed file under a strict umask on nobody's authority. It is
`NO_PERMISSION_CONCEPT` in `cmdr-mtp`'s `directory_ops.rs` now, named so the next person doesn't re-add one.

**The fold, and why it can't widen anything** (`cmdr_fs::metadata::routed_mode`): the source's low nine bits,
intersected with what a fresh item gets under the user's umask, with execute allowed wherever the matching read
survived. It is what `git checkout` and every unzip do: `0o755` lands `0o755` under `022` and `0o700` under `077`; a
`0o600` source stays `0o600`; a Windows zip's `0o666` stand-in lands the `0o644` a plain new file would have had.
setuid, setgid, and sticky never travel on a routed copy (untrusted metadata); the local-to-local copy keeps them, and
that asymmetry is deliberate: there both sides ARE the filesystem. ❗ So an undo of a move between two of this
computer's drives takes the local engine's copy step (`move_file_native.rs`), ❌ never this one: a `0o664` came home as
`0o644` (#2423).

**Decision/Why the umask is probed once, ❌ not read off the temp.** A temp is created owner-only (`0600`) when its
source has a mode, so a private file is never readable by others while it streams, which makes the temp's mode useless
as a umask proxy. `umask(2)` can't be read without setting it, and setting it for an instant widens every file another
thread creates meanwhile. So `cmdr_fs::metadata::default_file_mode` makes one throwaway folder per process and reads
back what the umask left. A source with no mode keeps today's create (no `0600`, no `chmod`), or every SMB → local file
would land `0600`.

**It happens on the staged temp, before the rename**, in the host helper's order (xattrs, mode, then dates). ❌ It never
fails a copy: a destination that ignores `chmod` (FAT, exFAT, some network mounts) is one debug line.

**No round trip.** The mode rides the stream the copy opened anyway, so a TOP-LEVEL file costs nothing extra. (The
engine used to `get_metadata` the source per top-level file; that probe is gone.) `MetadataCaps::reports` holding `MODE`
still tells the archive compress planner whether a listed mode is real.

**Folders keep their default mode on a cross-volume copy.** Decision/Why: a routed folder's mode is rarely meaningful
(git trees are all `0o755`, `/sdcard` modes are `0771`), and a folder without owner write would refuse every reversal
that removes its contents. The native engine carries folder modes (`../copy/`).

Pinned by `crates/cmdr-fs/src/metadata/mode_tests.rs` (the fold, per umask and source shape),
`copy_metadata_tests.rs:: a_routed_mode_lands_folded_with_no_source_stat`, `operations_host/copy_snapshot_out_tests.rs`
and `copy_extract_out_tests.rs` (both routed volumes, alone and inside a folder),
`operations_host/backend_suites/adb_transfer_test.rs::a_file_copied_off_a_phone_keeps_its_mode`,
`move_tests.rs::a_cross_volume_move_carries_the_executable_bit`, and
`strategy_sequential_tests.rs::a_sequential_extract_carries_the_executable_bit`.

## An extract carries the archive's quarantine

**The rule: everything an extract CREATES out of a quarantined local archive wears the archive's `com.apple.quarantine`,
byte for byte**, like `ditto -x` and bsdtar (verified, `docs/notes/transfer-metadata-experiments-2026-10-11.md` § "The
quirks"). It's a Gatekeeper fix: without it an app extracted from a downloaded zip launched unchecked.
`cmdr_fs::volume::DownloadMark` reads and puts on the mark, for EVERY way out of an archive (its header lists them: this
engine, Compress, a drag out, the viewer's and "Open with"'s temp copies); `extract_quarantine.rs` is this engine's use
of it.

**Windows' twin is the Mark of the Web**, the archive's `Zone.Identifier` stream, which Explorer's "Extract all" copies
onto every extracted FILE and no folder. The per-OS name, read, and folder rule are
`crates/cmdr-fs/src/volume/download_mark/platform/`; the rest below holds for both. The mark is no xattr on a Windows
disk (`crates/cmdr-fs/DETAILS.md` § "Extended attributes on Windows"); an extract alone hands it over as one, and
`cmdr_fs::metadata`'s Windows `write_xattrs` writes it as the staged file's own `Zone.Identifier` stream, before the
dates. An oversized mark (past 64 KiB) travels as the plain Internet-zone mark. `cmdr_fs::metadata::is_download_mark`
keeps either mark out of the metadata-loss count. Pinned by `extract_mark_of_the_web_tests.rs` and `cmdr-fs`'
`metadata/platform/windows_tests.rs` (Windows lane).

- **Read once per operation**, cached on `WriteOperationState::extract_quarantine` and keyed by the archive's path (an
  operation reads from one source volume, so the key only guards a future second one). The engine finds the archive file
  through `Volume::local_backing_file`, which only `ArchiveVolume` answers: the archive on this computer, the OUTER one
  for an archive inside an archive (a disk image in a downloaded zip), and `None` for a remote parent (direct SMB, MTP).
  `cmdr-archive` never reads its parent's xattrs itself. Every non-archive source answers `None` with no syscall. A
  trait method, ❌ not a downcast plus a `pub` accessor: the engine stays backend-blind, and `cmdr-archive`'s public
  surface stays at its `index-crate-isolation` ceiling.
- **Files: in the source's xattrs.** `quarantine_stream` wraps the source stream at both hooks (`stream_pipe_file` and
  `sequential_extract.rs`'s data pass) in a decorator that adds the value to `metadata(XATTRS)`, so the destination puts
  it on the staged temp with any other xattr, before the mode (the host helper's order; a path xattr write on a `0444`
  file is `EACCES`). A destination that stores no xattrs never asks for it.
- **Folders: the moment `merge.rs`'s level creates one** (the `Ok(())` arms beside `created.record_dir`), through
  `Volume::apply_metadata` with an xattrs-only set, so a folder the walk merged into keeps its own metadata, and a
  cancelled walk's folders and the one-pass extractor's plan-mode folders (made before any byte) are covered too. ❌ Not
  in `folder_metadata.rs`, which skips every folder of a cancelled or failed subtree.
- **A sidecar's quarantine never wins.** An AppleDouble sidecar is the archive AUTHOR's word, and a forged value could
  claim the user already approved the app. A file's decorator replaces any quarantine the stream carries; a folder's set
  from `Volume::folder_metadata` goes through `keep_archive_quarantine` before `folder_metadata.rs` applies it.
- **The user's destination folder isn't the extract's**: `copy.rs`'s Phase 0.5 `create_directory_all` makes the folder
  the user extracts INTO, not something out of the archive, so it gets nothing.
- A move out of a zip (`archive_edit/move_out.rs`) extracts through this same engine, so it's covered with no hook of
  its own.

- **Compress out of a marked archive marks the new one** (`quarantine_packed_archive`, on the stage, before it has its
  name): a zip entry holds no quarantine of its own, so whatever came out of the new archive later would have none. ❌
  Not covered: copying from a marked archive INTO a zip that's there already, which would mark a file the person made.

Pinned by the `quarantine` cells in `copy_extract_out_tests.rs` (zip with an implicit folder, a merged-into folder, an
unquarantined zip, the sequential `.tar.gz`, a cancelled extract, and a move-out), and the forged sidecar quarantine by
`copy_extract_apple_double_tests.rs`.

## An extract says what the archive still holds

A copy or move out of an archive completes with `WriteCompleteEvent::unlisted_in_archive`: how many files the archive
holds that no listing shows (`Volume::unlisted_files`), so a person about to delete it keeps it (#2240). ❌ Not a skip:
nobody picked them, so `files_skipped` and a move's source deletion never hear of them. It's the whole archive's count
whichever items were picked, since a refused name says nothing true about its folder. Read when the operation completes,
off the index its own reads used. The two archive-edit routes carry it too: `move_out.rs` from its extract, and
`copy_into.rs` for a source that is another archive (a copy inside one archive leaves nothing behind). Tests:
`archive_edit/unlisted_files_tests.rs`.

## A disk image is checked before a copy

A `.dmg` can hold a wrong byte that unpacks without a word, so a copy or move out of one asks
`Volume::check_before_copying_out` first (`source_check.rs`): phase `CheckingSource` with bytes done and total, stopped
by the operation's cancel, and a mismatch ends it as `WriteOperationError::DiskImage { fault: Damaged }` with nothing
written. Every other source answers at once and shows no phase. It runs once per opened image, so the next copy starts
right away. Compress asks the same way. A drag out and the viewer have no phase for it: the image's own reads hold them
to the check (`crates/cmdr-archive/src/read/DETAILS.md` § "Disk images").

Where no check ran (`Volume::copies_go_unchecked`: a server, a phone, an image without checksums),
`WriteCompleteEvent::source_unchecked` says so, and the toast tells the person. Pinned by `copy_disk_image_tests.rs`.

## Copies keep the source's metadata

**The rule: the source REPORTS what its file carries on the read stream, the destination WRITES the classes it can
store.** This is the canonical home of the contract, for every engine: the trait docs, the conformance assertions, the
backend docs, and the code comments that cite an invariant by number point here. Local → local copies keep everything on
their own path (`chunked_copy.rs`, copyfile/clonefile, `cmdr_fs::metadata`), which streams a resource fork too large to
hold (`crates/cmdr-fs/DETAILS.md` § "`metadata`: what a copy keeps, and when it goes on"); their folders are below. The
invariants, what each pair keeps, and the decisions behind both close this section. Measured evidence:
`docs/notes/transfer-metadata-experiments-2026-10-11.md`. Moving a Locked item asks first and unlocks only with consent:
`crates/cmdr-operations/DETAILS.md` § "Moving Locked items".

- **Source half**: `VolumeReadStream::modified_at` (REQUIRED, so a new backend can't skip mtime by omission) and
  `VolumeReadStream::metadata(wanted)` (default empty: creation date, mode, user flags, xattrs, as a
  `cmdr_fs::metadata::CarriedMetadata`). A stream answers from what its open already learned (the stat, the listing
  entry, the CREATE response), ❌ never an extra round trip, and reads a costly class (a local file's xattrs) only when
  `wanted` asks. The engine opens the source with `Volume::open_read_stream_for_copy`, handing it the
  `MetadataAsk::for_copy` of the pair (the values the destination keeps, an outline of what it can't), so a backend that
  learns a class in its open's own frame asks only for a copy that will look: SMB's stream listing. A wrapper
  (`CheckpointStream`, `fresh_compress.rs`'s pause wrapper, the quarantine decorator) forwards both. `ChannelReadStream`
  takes them through `with_modified_at` and `with_metadata`.
- **Destination half**: every destination that can store a class writes it inside `write_from_stream`, asking `metadata`
  once, before the first chunk, for the classes it stores. So every engine path (staged, small, whole-publish) gets it
  with no engine code. A staged write sets it on the temp and the engine's final rename carries it; an in-place writer
  sets it after the last byte.
- **Locked goes on only once a file has its final name** (`landed_flags.rs`): it refuses the landing rename on local
  disk, and SMB's Read-only makes a staged temp unremovable by a cancel. The engine snapshots the source stream's flags
  before the write consumes them (`landed_flags::after_landing`), and spends one `Volume::apply_metadata` on the landed
  name only when the file has a flag its destination's write can't put on (`MetadataCaps::staged_flags`: SMB's write
  keeps Hidden itself, local disk keeps none). Then the WHOLE set goes, so a destination that replaces its flags as one
  word (SMB's attributes) keeps Hidden too. A plain file, or a Hidden one onto SMB, costs nothing.
  - **One landing**: `stream_pipe_file` lands every staged file, a safe-replace's swap over the original included, and
    puts the set on right after `staged.commit`, at the file's final name (the original's, for a swap).
  - A refused flags write counts as a loss (`LockedAndHidden`). A crash between the landing and this step leaves a file
    without its Locked; accepted, like the native landing's same gap (`../DETAILS.md` § "Local copies stage").
  - Not on the one-pass sequential extract: no archive reports flags.
- **Best effort**: every apply returns a `MetadataReport` and has no error path; a refused class is a `log::warn!` and a
  line on the loss note, and the copy stands.
- **`None` leaves the destination's own value**, ❌ never an invented one. atime is never carried across volumes (where
  a protocol forces it alongside, SFTP's `ATTR_ACMODTIME`, it gets the mtime).
- **Each backend states what it keeps and reports in `Volume::metadata_caps`** (`cmdr_fs::metadata::MetadataCaps`:
  `stores` for a file, `reports` for its streams, `folder_stores` and `folder_dates` for `apply_metadata`). A backend's
  conformance run is held to it (below), and the loss note trusts it. `stores` holding `FLAGS` means the write plus the
  post-landing step keep them; `staged_flags` says which the write keeps alone.

**What couldn't be kept is reported, once per operation.** The completion event's `metadata_left_behind`
(`MetadataLeftBehind`: a count per person-facing class) feeds one calm sentence on the copy or move toast, plus one
`info!` line with the counts.

- **Decision/Why one calm note, with no setting and no prompt**: silence would hide a permanent loss (a person who moves
  photos to a NAS deserves to know the creation dates didn't make it before the originals are gone); a setting could
  only switch off an honest sentence, since nobody wants less metadata kept and there's nothing to choose when a
  destination can't hold a class; a prompt would interrupt every copy to a phone or a bucket with a question that has
  one answer.
- **Only classes a person can see**: creation dates, permissions, Locked and Hidden, Finder tags and other xattrs, and
  folder dates. atime, ACLs, `com.apple.provenance`, and the quarantine never appear.

The mechanics:

- **Counted, never listed**: `../../metadata_losses.rs`, a fixed array of counters on `WriteOperationState`. A file
  counts at its landing (`staged.commit`, in `stream_pipe_file` and `sequential_extract.rs`), a folder in
  `folder_metadata.rs`'s stamp pass, so only what landed counts.
- **Only what a person would miss**: the classes the source REPORTS and the destination can't STORE
  (`MetadataCaps::file_classes_at_risk_from`), narrowed to the ones the item had something in
  (`CarriedMetadata::worth_keeping`: a birth before the last edit, a mode a fresh file wouldn't get, any flag, any xattr
  but the quarantine). A class the source can't report is unknown, ❌ never counted. A folder counts its creation date
  (when its listing had one), its xattrs (from `Volume::folder_metadata`, asked only of a source whose caps report
  xattrs: the archive's sidecars, a local folder's tags), and its modification date, by the destination's
  `folder_stores` / `folder_dates`, plus anything the destination refused.
- **Free to know, and asked only where it can be lost** (invariant 10): `metadata_losses::file_losses` asks the stream
  nothing for a pair whose caps lose nothing, and otherwise reads `VolumeReadStream::metadata_outline`, which for a
  local file lists xattr NAMES only. Asked before `write_from_stream` consumes the stream; wrappers forward it.
- **A runtime refusal counts too**: a destination whose caps claim a class can still refuse it (a NAS rejecting a
  creation date, a `setstat` the server refuses). `write_from_stream` returns a `cmdr_fs::volume::StreamWritten`, bytes
  plus the classes it refused, built from the apply's `MetadataReport` through `StreamWritten::with_report`, which
  narrows to what the source had worth keeping, so a backend can't count a refusal of nothing. The engine adds them to
  the caps-based loss at landing. Local disk (`apply_staged`), SMB (the dates' frame), SFTP (the `setstat`), and WebDAV
  (`X-OC-CTime`) report refusals; S3, ADB, and MTP carry metadata on the write itself or not at all
  (`StreamWritten::nothing_refused`). Pinned by `metadata_loss_tests.rs`, through `InMemoryVolume::with_write_refusing`.
- **The native engine counts one class**: local to local keeps everything local disk can hold, but a FAT or exFAT drive
  can't hold Windows' extra data streams (§ "Extra data streams" in `../DETAILS.md`). A server-side copy counts nothing
  (the store keeps its own metadata).
- **Another program's data streams are said, never carried** (Windows, #2321): a stream's outline and `folder_metadata`
  answer `CarriedMetadata::other_streams` for `MetadataClasses::OTHER_STREAMS`, which no destination stores. The rule
  for a move's originals, and the texts: `../DETAILS.md` § "Extra data streams".

**Folders keep their source's dates too, set AFTER their contents land.** Writing a child bumps its folder's date on
every real store, so a folder dated when it's created lists "now" by the end of the copy.

- **Cross-volume** (`folder_metadata.rs`): `Level::finish` answers whether IT created a level (`DirectoryCreation`), and
  its parent level (`Walk::settle`) notes each created child folder with the dates the parent's listing carried
  (`SourceFolderDates`: modification AND creation), as the walk leaves it (post-order). `copy_directory_streaming`
  stamps the list through `Volume::apply_metadata` only once the subtree's leaves have drained with no error, then the
  top-level folder last. Its dates are the ones no walk listing carries, so they ride in from the preflight scan's stat
  of the top-level path (`CopyScanResult::top_level_{modified,created}_at` → `SourceHint` →
  `SourceFileFacts::folder_dates`) at no round trip of their own. A source whose scan carried none (an S3 prefix, MTP's
  single-path scan, a top-level dispatch with no hint) leaves them the destination's. The one-pass sequential extract
  hands the list to its `ExtractPlan` and stamps after the data pass.
- **A share that drops under a folder's stamp is waited for, and the folder stamped again**
  (`folder_metadata.rs::stamp_through_outages`). Neither call has an error to classify: a backend reports a drop under
  `apply_metadata` as a refused class and under `folder_metadata` as nothing carried. So a stamp that came up short, or
  a source that was asked for something, asks the volumes themselves (`volume_outage.rs::wait_after_shortfall`): one
  that reads `Disconnected`, or live on a newer session than the stamp started on, is waited for; a share that stayed up
  made a real refusal, a counted loss. Restamping sets the same values, so it's safe to run twice. A wait that gives up
  ends the waiting for the rest of that pass (each later folder fails fast and counts its loss), and a stop ends the
  pass. Pinned by `folder_metadata_tests.rs` (a drop at the inner folder's stamp, and a live share's refusal).
- **What a source folder carries beyond its listing entry** comes from `Volume::folder_metadata`, asked once per created
  folder at stamp time (a folder has no stream to ask). It defaults to empty with no I/O; the archive answers with the
  folder's AppleDouble xattrs (`crates/cmdr-archive/src/read/DETAILS.md` § "AppleDouble sidecars"), local disk with its
  tags and flags off one `lstat`. A folder whose source carried nothing at all costs the destination no call.
- **A folder's flags (Hidden, Locked) are asked only when the destination keeps them** (`folder_stores` holds `FLAGS`):
  a share answers them with one `stat` per folder, which a loss count alone doesn't earn. So only a refusal counts as a
  folder's flags lost. They go on with the folder's dates, in the same `apply_metadata`, after its contents land, so a
  Locked folder never refuses its own children.
- **Decision/Why the scan carries the root's dates, ❌ not a `get_metadata` at stamp time**: that stat was one more
  request per top-level folder, which `s3_engine_integration_test.rs::the_engine_sends_what_the_estimate_counts` caught
  as a HEAD and a LIST over the cost estimate, and a whole parent listing on MTP.
- **Local → local and the cross-FS local move** keep every class a folder has, not only its date
  (`../copy/folder_metadata.rs`, `../DETAILS.md` § "Folders keep their metadata"): after the file loop and the
  empty-folder pass, every folder in the transaction's `created_dirs` takes its scanned source folder's xattrs, dates,
  mode, ACL, and flags. The move puts what can't refuse Phase 3 on its STAGED folders, and Phase 3's rename carries it.
- **Only folders the copy CREATED.** A merge into a folder the user already had leaves it to the store.
- **Never on a failed or stopped copy**: one failure fails the whole subtree, so nothing in it is stamped. Every stamp
  also checks the intent first.
- **Cheap where it can't happen**: `apply_metadata` defaults to `NotApplicable` for every class (S3's prefixes, MTP,
  WebDAV on a server that keeps no dates, ADB's sync protocol has no setstat, read-only backends), and the first answer
  that holds nothing (`MetadataReport::holds_none`) ends the pass.
- **Decision/Why a defaulted trait method, ❌ not a required one**: every mutation on the trait defaults and opts in,
  and over 20 test doubles and wrappers would each need a refusal body. The omission a required method would catch is
  caught instead by `conformance::assert_apply_metadata_dates_a_folder`, which every backend that implements it runs. ❗
  A wrapper volume forwards it explicitly (`forward_volume_methods!`'s `apply_metadata`), or it silently takes the
  default.

**Where each backend stands.**

- **Local** (`crates/cmdr-local/src/streams.rs`): reports the open's `stat` (mtime, birth, mode, flags) and its xattrs
  off the fd when asked. Writes through `cmdr_fs::metadata::apply_staged` on the open handle after the last byte AND the
  flush (`cmdr_fs::durable::sync_to_drive`): xattrs, the folded mode, then birth and mtime in one call. ❗ Flush first:
  on a macOS SMB mount, writes still buffered when the dates go on reach the server at the handle's real close, which
  stamps its own mtime (verified against the Docker Samba share, macOS 27.0, 2026-10-11). `apply_metadata` does a folder
  (or a landed file's flags) by path, the same helper, flags last. Birth and flags are macOS-only: Linux can't set
  either (`NotApplicable`).
- **S3**: reports and writes the date as `x-amz-meta-mtime`, and a file's creation date and mode as rclone's
  `x-amz-meta-btime` and `x-amz-meta-mode`, on the PUT and GET a copy already makes. The mode is stored as the source
  reported it (a bucket runs nothing), and folded where it lands on a filesystem (`crates/cmdr-s3/DETAILS.md` §
  "Creation date and mode").
- **`InMemoryVolume`**: the reference. Stores and reports every class (`carried_metadata`, `set_carried_metadata`), or
  only what `with_metadata_caps` says, so it stands in for any backend's caps; keeps whole seconds, and moves a folder's
  date to now when an entry lands in or leaves it, which is what lets an engine test tell a folder dated after its
  contents from one dated before.
- **ADB**: reports the open's `STAT`/`STA2` date and mode; writes the date as the push's `DONE` mtime (a u32: whole
  seconds, clamped at 2106), falling back to now only for a dateless source, and the folded mode as `SEND`'s mode word
  (`0660` for a modeless source), which `/sdcard` ignores, so the caps don't claim it (`crates/cmdr-adb/DETAILS.md`).
- **MTP**: reports the `DateModified` from the `ObjectInfo` the read's open already fetched; writes it as the upload's
  `DateModified`, in UTC with a `Z`. No creation date: Android drops a sent `DateCreated` and lists the modification
  date in its place (`crates/cmdr-mtp/DETAILS.md` § "Dates on copies").
- **SMB**: reports the server's `LastWriteTime` and `CreationTime` on both foreground read paths (streamed and one-frame
  compound), both off the read's own CREATE response; writes both in the one `FILE_BASIC_INFORMATION` it already sent
  for the date (zero new frames): on the streaming writer's own handle before it closes, or by path right after a
  one-frame write (which has its final name by then). Folders by path, both times in one compound. The landing rename
  keeps `CreationTime` (`crates/cmdr-smb/DETAILS.md` § "Dates on copies"). Hidden and Locked map to `HIDDEN` and
  `READONLY`: Hidden rides the write's dates frame, Read-only the post-landing `apply_metadata`, one frame for a Locked
  file alone; a dotfile's Hidden is its name's, never a flag (`crates/cmdr-smb/DETAILS.md` § "Hidden and Locked on
  copies"). On a share with named streams (per share, from the connect probe) the xattrs too, both ways and on folders,
  as the streams macOS's own client writes; the listing rides the read's frame and the values go on the staged temp
  before the dates (`crates/cmdr-smb/DETAILS.md` § "Xattrs on copies").
- **Archive (source only)**: reports each entry's date and mode from the parsed index, and its xattrs from its
  AppleDouble sidecar (a Finder-made zip's `__MACOSX`, a macOS tar's `._name`) or pax records, on random-access reads
  and the one-pass sequential extract alike (whole seconds; zip's DOS time keeps even seconds); a folder's xattrs
  through `folder_metadata`. No creation date in a zip.
- **Git portal (source only)**: the tree entry's mode; no date (a blob sits in many commits).
- **SFTP**: reports the mtime and mode from the `fstat` its open already sends; writes both with one path `SETSTAT` on
  the staging temp after the awaited close, before the final rename (the mode folded, and a private file narrowed while
  it streams). Whole seconds, atime set alongside. No creation date in SFTP v3 (`crates/cmdr-sftp/DETAILS.md` § "Dates
  on copies", "Mode on copies").
- **WebDAV**: reports the GET's `Last-Modified`; writes it as an `X-OC-Mtime` header on the PUT, which Nextcloud,
  ownCloud, and rclone honor. On a server whose connect probe found Nextcloud's `nc:creation_time`, a file's creation
  date rides `X-OC-CTime` on the same PUT and a folder's dates take one PROPPATCH; the caps say so per volume. ❗ Plain
  Apache `mod_dav` can't store a date at all (`crates/cmdr-webdav/DETAILS.md` § "Dates").

**How it's pinned.** Two layers, so a gap shows where it lives:

- **Per backend**, in its own crate: `cmdr_fs::volume::conformance`'s `assert_write_from_stream_keeps_the_source_date`
  and `assert_read_stream_reports_the_listed_date` (mtime, both halves), and `assert_write_from_stream_keeps_metadata`,
  `assert_apply_metadata_keeps`, and `assert_read_stream_reports_the_listed_metadata` (the classes a listing shows, each
  backend held to its own `metadata_caps()`: local, `InMemoryVolume`, SMB, SFTP, S3, ADB, and WebDAV (Nextcloud and
  Apache, whose caps differ); `in_memory_test.rs::a_backend_claiming_a_class_it_drops_fails_the_contract` proves a
  drifted claim fails).
- **The loss note**: `metadata_loss_tests.rs`, the caps-derived matrix (every real backend's caps as a source against
  every writable one's, through the engine on configured `InMemoryVolume` doubles: each class kept, reported, or never
  had; expectations computed from the caps), a plain file reporting nothing anywhere, and a real local source onto
  SFTP's caps;
  `crates/cmdr-operations/tests/backend_suites/sftp_transfer_integration_test.rs::sftp_integration_a_tagged_upload_reports_its_tags_and_an_untagged_one_nothing`
  against the real server; `metadata_losses_tests.rs` (a lossless pair never asks the stream).
- **Through the engine**: `crates/cmdr-operations/tests/backend_suites/network_dates_test_support.rs`'s mtime scenarios
  (ADB, MTP, SMB, SFTP; WebDAV copy-off only) and creation-date scenarios
  (`a_copy_onto_the_server_keeps_the_creation_dates`, `a_copy_off_the_server_keeps_the_creation_dates`,
  `a_copy_within_the_server_keeps_the_creation_dates`: a one-frame file, a streamed file, and a folder each, on the SMB
  cells); `in_memory_dates_test.rs`; `copy_metadata_tests.rs` (onto local disk: file and folder birth, the folded mode);
  `copy_flags_tests.rs` (Hidden and Locked on files, a folder, and an Overwrite; onto SMB's caps only a Locked file
  costs a call after its landing); `crates/cmdr-operations/tests/backend_suites/smb_flags_test.rs` (onto and off a real
  share, and a rollback of Locked copies there); `copy_extract_apple_double_tests.rs` (a Finder-made zip and a macOS
  tar: tags on files and folders, no `__MACOSX`); and S3's
  `s3_transfer_integration_test.rs::copying_onto_a_bucket_lands_every_byte_and_the_mtime`.
- **Folder dates**: `conformance::assert_apply_metadata_dates_a_folder` per backend (local, in-memory, SFTP, SMB);
  `copied_folders_onto_the_server_keep_their_dates` and `copied_folders_off_the_server_keep_their_dates` through the
  engine (in-memory, SFTP, SMB cells); `folder_metadata_tests.rs` (both drivers, a merge, a failure partway, creation
  dates); `strategy_sequential_tests.rs::sequential_extract_keeps_the_folders_dates`; and for the local engine
  `../copy/folder_dates_tests.rs` plus `move_op_tests.rs::cross_fs_move_keeps_folder_dates`.

**Why it took a test layer of its own.** Every copy suite checksums both ends, and a destination stamping its own date
passes all of them. On 2026-10-07 a 562-photo copy from a Pixel (ADB) onto a QNAP (SFTP) landed every file dated to the
copy, with both gaps at once: ADB's stream reported no date, and SFTP never set one.

### The invariants every copy path holds

Both engines, every backend. Code comments cite them by number.

1. **A metadata failure never fails a copy, and is never silent.** The bytes are the copy. `apply_staged`,
   `apply_landed`, and `Volume::apply_metadata` return a `MetadataReport` with no error path, and each class is its own
   step, so a refused one never skips the next (❌ never chain classes with `?`). Only the landing rename itself can
   fail an item. Known gap: a refusal inside a destination's `write_from_stream` stays a `log::warn!`, uncounted, since
   its report doesn't leave the trait call.
2. **Dates go last, in one call.** Birth and mtime (and atime where it's carried) in ONE `fsetattrlist` / `setattrlist`,
   after every xattr: a resource-fork write bumps mtime, and APFS/HFS+ drag birth down to an earlier mtime. xattrs go
   before the mode (a path xattr write on a `0444` item is `EACCES`). On a network mount the data flush goes before the
   dates too, since the server stamps the real close. ACLs and flags may follow the dates: neither bumps mtime.
3. **Nothing that will still be renamed wears a rename-blocker**: neither a staged `.cmdr-tmp-*` temp nor any item of a
   cross-FS move's staging tree before Phase 3. The blockers (all verified): `uchg`/`uappnd` on the item, an ACL with
   `deny delete` on it or `deny delete_child` on its folder, `uchg` on the folder it leaves, and, for a folder moving to
   another parent, a mode without owner write. They go on the LANDED item, ACL first, then flags (`uchg` refuses a later
   ACL write and a later time-set). The one window this can't close: `clonefile` copies the flags onto the temp in the
   same call, so the clone arm's landing rename is the probe (`../DETAILS.md` § "Local copies stage"), and a crash
   between the clone and the clearing leaves a `uchg` temp, which the sweep clears (invariant 9).
4. **Only what the copy CREATED takes metadata.** A folder it merged into keeps its own. An Overwrite replaces the file,
   so the landed file wears the SOURCE's metadata, the way Finder's Replace does.
5. **Mode never widens or escalates, not even mid-copy.** A routed copy folds the source's bits through the umask
   default (`routed_mode`); setuid, setgid, and sticky travel only local to local; `SF_*` system flags and ownership
   never travel. A temp is created `0600` and takes its mode after its bytes, and a native copy's folder is born with
   its source's bits plus owner `rwx` (`../DETAILS.md` § "Folders keep their metadata"). A refused `chmod` leaves an
   item narrower, never wider.
6. **No new per-file round trip on a remote source.** Metadata rides what the open or the listing already returned, and
   a class that would cost a request is gated on the caps. Two accepted exceptions: an SMB source's folder flags cost
   one `stat` per created folder, paid only when the destination keeps them; a zip's sidecar is read at stream open for
   each entry that has one, even when the destination keeps no xattrs (`VolumeReadStream::metadata` is sync).
7. **Every (source, destination, class) is kept, reported, or not applicable by the caps**, never a silent drop.
   `metadata_loss_tests.rs` computes the expectations from the caps, so a hand-written "kept" can't sneak in.
8. **Metadata never decides a temp's name or whether a write stages**: it changes only what goes on the temp, and when.
9. **Every reversal can remove what a copy made**, Locked and ACL'd items included, and a Locked, `0500`, or
   `deny delete_child` folder's children: the in-flight reversal, the ledger's `Drop` net, a cross-FS move's staging
   cleanup, the in-flight sweep (temps only), the journal rollback, and this engine's in-flight rollback
   (`../../unblocked_removal.rs`, SMB's Read-only too). Each clears only after its own first removal was refused, and
   after the check that path already makes (`../DETAILS.md` § "What a reversal does with that identity"). A
   `deny delete` ACL refuses even the owner's `unlink`, so clearing the flags alone isn't enough.
10. **A plain file costs what it did before.** No flags, no ACL, and no xattrs worth keeping means no extra syscall or
    frame on either engine, and a lossless pair never asks the stream for the loss note. Pinned by
    `metadata_losses_tests.rs` and the clone arm's
    `metadata_matrix_tests.rs::a_plain_file_through_the_clone_arm_never_calls_the_metadata_helper`.
11. **The ordering lives in one host helper, `cmdr_fs::metadata`**; no engine path or local writer reimplements it (the
    network backends write their own wire formats in the same order). Every macOS-only call is `cfg`-gated, and the
    Linux lanes cover the helper: Linux sets no birth and no flags and carries `user.*` xattrs only, so a `com.apple.*`
    xattr reaching Linux is not applicable (❌ never mapped to an invented `user.com.apple.*`).

### What each pair keeps

Everything a pair can't hold is reported by the note. "Lost" means the destination could hold it and Cmdr doesn't carry
it yet.

- **Local, same APFS volume (the clone)**: everything, files and folders, a symlink's own dates too; Locked and
  `deny delete` files land.
- **Local, another APFS or HFS+ volume (chunked)**: everything but ownership: birth, mtime, atime, mode, xattrs, ACL,
  and flags, on files and folders.
- **Local, exFAT or FAT**: file birth (2 s on FAT) and Hidden and Locked as FAT attributes; xattrs as `._` sidecars; a
  resource fork refused by the FSKit drivers; mode and ACL not applicable (notes file § "Results"). ❗ No automated cell
  can pin this, since tests never use a FAT or exFAT image (`crates/cmdr-fs/CLAUDE.md`), so a regression in the FAT
  attribute mapping shows only in a hand check. David's check on a real exFAT stick is still to do.
- **Local, a Finder-mounted SMB share (chunked through `smbfs`)**: birth, mtime, Hidden, Locked, tags, comments,
  quarantine, and `user.*` xattrs (as `._` sidecars on a share without `vfs_fruit`); a resource fork is lost; mode not
  applicable (`noowners`).
- **Local, on Windows**: `CopyFileExW` carries a file's every stream, its attributes, and its dates; a folder and a link
  get their streams, and a folder its dates and Hidden. Onto FAT, exFAT, and a share without streams, the xattrs and
  every other stream are lost, and noted.
- **Same-filesystem move**: one `rename`, which keeps everything; a Locked item moves on the person's Move anyway,
  unlocked for the rename and locked again where it lands. **Cross-filesystem local move**: the chunked row, made
  permanent; a Locked or `deny delete` original is unlocked right before Phase 4 deletes it, on the same consent
  (`crates/cmdr-operations/DETAILS.md` § "Moving Locked items").
- **Local ↔ direct SMB, and SMB → SMB**: mtime, birth, Hidden, and Locked, on files and folders, and the xattrs on a
  share with named streams (lost, and noted, on one without); mode and ACL not applicable.
- **Local ↔ SFTP**: mtime and the file mode (folded); birth not applicable (SFTP v3); a folder's mode not carried (§
  "What mode a landed file wears").
- **Local → WebDAV**: mtime where the server stores one (Nextcloud, not `mod_dav`), plus on Nextcloud file and folder
  birth and folder dates. **WebDAV → local**: mtime, and a folder's birth off the listing.
- **Local ↔ S3**: mtime, birth, and mode in rclone's keys; folders not applicable; a server-side copy keeps every
  `x-amz-meta-*`.
- **Local ↔ MTP**: mtime; birth not applicable on Android.
- **Local → ADB**: mtime; the mode is sent, but `/sdcard` ignores it, so it's reported. **ADB → local**: mtime and mode.
- **Archive → local** (a copy or a move out): mtime, mode, the xattrs of a zip's `__MACOSX` and a tar's `._name` and pax
  records (files and folders), the archive's quarantine, and folder dates. 7z carries no sidecars.
- **Local → zip** (fresh or into an existing one): mtime, mode, and xattrs as `__MACOSX` sidecars when worth keeping;
  birth not applicable.

### Decisions behind the contract

- **The bar is `rsync -aNHAX --crtimes`** (birth on files AND folders) plus BSD flags, folders, and Finder's quarantine
  discipline on extract. `ditto` and `cp -p` drop birth across volumes and never date a folder's birth (measured, notes
  file § "Results"), so `ditto` parity is the floor.
- **atime is never reported or extended**: kept only where it's free (local, SFTP's forced pair). Nobody reads it, and
  `noatime` and `relatime` make it meaningless on most destinations.
- **`CarriedMetadata` holds no mtime**: `VolumeReadStream::modified_at` stays the one source of it, so its 20-odd
  implementers didn't migrate and two getters can't disagree.
- **One trait method applies a set by path** (`apply_metadata`), for a folder's full set and a landed file's flags
  alike: two near-identical methods would be the same body twice on every backend.
- **Undo removes a Locked copy** (David, 2026-10-11): a reversal unlocks its OWN identity-verified copy and strips its
  `deny delete` ACL, then removes it. An item that fails verification is left alone and reported as a typed skip.
- **Compress writes `__MACOSX` only when a source has xattrs worth keeping** (David, 2026-10-11), so an ordinary zip
  stays clean for Windows users (`crates/cmdr-archive/src/mutation/DETAILS.md`); browsing a zip hides `__MACOSX` like an
  extract does (`crates/cmdr-archive/src/read/DETAILS.md` § "AppleDouble sidecars: paired, hidden, and carried as
  xattrs").
- **The loss-note wording is David's placeholder** until he rewrites it, marked so in its `@key` descriptions.
- **Finder isn't verified as a reference**: driving it needs a TCC prompt. It's reported to keep "Date Created", tags,
  comments, and Locked on Mac-format destinations; Cmdr keeps birth either way.

## A volume that goes away mid-transfer

The engine waits for a share that dropped rather than failing on it (`../volume_outage.rs`). Every call site, and why
only there: `../DETAILS.md` § "Waiting out a volume that went away", its "Where it's asked" list. The per-site detail
lives with each site here: the swap's settle and the rename aside (the safe-replace and cross-type Overwrite bullets),
the source sweep ("Cross-volume move source-delete" right after them), and folder dates (§ "Copies keep the source's
metadata"). Pinned end to end by `copy_outage_tests.rs`, `move_outage_tests.rs`, `swap_outage_tests.rs`,
`displaced_destination_tests.rs`, and `folder_metadata_tests.rs`, over `../outage_volume_test_support.rs`'s
`OutageVolume`.

## Pause in the volume walks

Three loops in this directory are a WALK rather than a byte pump, and each parks at its own per-entry boundary by asking
`state.stop_or_park_async()` exactly where it already observed cancel (`../../../DETAILS.md` § "Pause / resume" owns the
primitive and the ordering):

- **`merge.rs`'s `Walk::advance`**, per entry. None of what a walk does — a listing per level, destination creation, a
  conflict decision per child — passes through the between-chunks checkpoint the byte path parks at, and file children
  go to the `FileWindow` rather than blocking the walk. So a merge whose children mostly clash, mostly skip, or land
  through `copy_within` moves down the whole tree with the byte path barely involved, which is what a paused merge used
  to do. Pinned by `merge_pause_tests.rs`, which makes every child a `Stop`-mode clash so no bytes stream at all and the
  prompt count is exact evidence about the walk.
- **`rename_merge.rs`'s `rename_merge_directory`**, per child, and the one that matters most: a child with no
  destination counterpart rides ONE server-side rename that carries its entire subtree, so a single iteration is
  unbounded and this boundary is the only place a paused same-volume move-merge can stop. Pinned by
  `rename_merge_pause_tests.rs`.
- **`sequential_extract.rs`'s member loop**, between members. A decode pass over a solid archive can't be re-entered, so
  the member boundary is the only place it can stop, and one iteration covers the remainder of the subtree whenever
  skipped members drain through it. Pinned by
  `strategy_sequential_tests.rs::sequential_extract_pauses_between_members_and_resumes`.

Each test wires its pause to the operation's own progress (the first rename landing, the first prompt answered, the
first member written) rather than a wall clock, then holds a window open to prove the walk stopped advancing, then
resumes and asserts the outcome is byte-for-byte what an unpaused run produces.

## Pause and the concurrent copy path

The serial drivers (`drive_transfer_serial_{sync,async}`) ask `stop_or_park_{sync,async}` at each per-source loop top,
so local copy/move, the cross-volume _serial_ path, and delete all honor pause between files; the cross-volume serial
path additionally parks between chunks (see above).

**The concurrent copy path parks between chunks, not between files.** Its window has no single between-files boundary,
and its per-file `on_progress` callback stays stop-only (`LeafProgress::on_chunk` breaks on `work_stopped`, ignores
`paused`). Each in-flight file streams through `stream_pipe_file`, so it parks at its next chunk via `CheckpointStream`,
and the spawn loop starts nothing new while every in-flight file is parked. The contract: `../../../DETAILS.md` § "Pause
/ resume". Pinned by `transfer_driver::concurrent_tests::concurrent_per_file_callback_is_cancel_only_not_pause_aware`
and `copy_failure_drain_tests.rs::a_failure_while_paused_wakes_the_parked_siblings_to_stop`.

## A transfer holds its source for its whole run

Every managed body that reads a source volume (cross-volume copy and move, copy into a zip, fresh compress) takes
`source_volume.hold_for_transfer()` once it starts running and keeps it as a local until the body ends, so it's released
when the op settles however it settles, and with the task if the task is dropped. A paused transfer holds no read stream
between files, so this is the one signal that it still needs the source warm: a restic repo keeps its index loaded on it
(#629; `crates/cmdr-restic/DETAILS.md` § "The index lifecycle"). A queued op holds nothing; most volumes answer `None`.
Taking and dropping a hold does no I/O, so it's MTP- and outage-safe. Pinned by `copy_hold_tests.rs`.

## Overwrite isn't reversible

**Decision**: Overwrite does NOT keep a backup of the replaced original. Rollback removes the files the operation
created, but it can't restore an original that an Overwrite (or Overwrite-with-rename) replaced.

**Why**: The obvious "make it reversible" fix is to retain a `.cmdr-backup-<uuid>` of every overwritten file for the
operation's duration and delete the backups on commit. But that backup consumes drive space the user doesn't expect: a
large multi-file Overwrite would briefly hold a full second copy of everything it overwrites, and on a near-full disk
that can fail the operation — or fill the drive — exactly when the user is trying to free space. We judge "rollback
can't undo an overwrite" to be the lesser surprise than "Overwrite filled my disk," so we accept the current behavior
until users actually ask for reversible overwrites. The mechanics today: `safe_overwrite_file` renames the temp over the
original, or sets it aside, renames, and **deletes** the aside rather than retaining it; the original is intact until
the new content is fully in place either way. `reversal::reverse_copy_transaction` and `MoveTransaction::rollback`
therefore only un-create new files / reverse new renames.

**If you revisit this**: the three sites that would need backups are `overwrite::stage_and_land_file` (the one-step
replace, and step 4's aside deletion), `reversal::reverse_copy_transaction` (over `ledger::CopyTransaction`), and
`transfer/move_op/mod.rs::MoveTransaction::rollback`. Each carries a pointer comment back here. Any future "retain
backup" design must bound the extra disk footprint (for example, a size cap that falls back to no-backup, or an explicit
pre-flight space check that reserves 2× the overwrite footprint) — don't reintroduce the unbounded-backup footgun this
decision exists to avoid.

## Naming the item that failed

**Decision**: a transfer failure travels as `PathedVolumeError { path, role, error }` (`transfer_error.rs`), not a bare
`VolumeError`, from `copy_single_path` / `copy_directory_streaming` / `extract_sequential_subtree` / `remove_tree` out
to the three drivers. The frame that knows the item attaches it, through `AtPath::at_source` or
`AtPath::at_destination`. Both phases of a cross-volume move are covered: the copy AND the source delete.

**The path it names is an app path** (`FailedAt`, for `AppPath` and `AppPathBuf`): every body that fails, the volume
delete included, holds its paths typed, so `PathedVolumeError.path` takes them as they are. Its text leaves through ONE
named exit, `failed_path_text`: the wire spelling, escapes and all, as every text exit spells a path (the frontend shows
an escape as U+FFFD through `withoutEscapes` / `pathHtml`; the technical details keep it raw). A log reads the app path
itself (`LogPrivate`), and `refused_item.rs` compares the app paths. ❌ Never `as_str()` or `shown()` for those.

**Why**: one `copy_single_path` call can walk an entire subtree, so the error a driver receives may come from a file
thousands of entries below the top-level item the user selected. With a bare `VolumeError` the driver's only available
path was that top-level item, and it used it: a folder move that tripped on one unwritable file reported nothing but the
folder's own name. That is undiagnosable — the folder is fine, one leaf is not, and the leaf's name is the entire
content of the report. The originating path exists only inside the walker; once the error leaves without it, it cannot
be reconstructed.

**Which SIDE the path came from travels with it too** (`PathRole`, same module). A `VolumeError::NotFound` says nothing
about which volume answered, and the two readings are opposites for the user: `SourceNotFound` means "your file is
gone", `DestinationNotFound` means "there was nowhere to put it". `map_volume_error` takes the role as an argument, so
every call site has to decide; inferring it downstream is impossible anyway, since the only signal available is the
path's shape and a volume-relative destination (`/photos`) looks exactly like a source path.

**Why it matters**: with one shared `SourceNotFound`, a share that couldn't address the destination reported the user's
intact source file as missing. A NAS user hit exactly that (`v0.38.1`): the dialog claimed the destination folder didn't
exist, then the transfer claimed the source file didn't either, naming a file they had never touched. Two opposite
diagnoses for one destination fault, and the alarming one was the wrong one.

**The side is the failing CALL's, and the path is that side's**: a walker frame holds both `child_source` and
`child_dest`, so the call site picks `at_source(child_source)` or `at_destination(child_dest)` by which volume it just
asked, and `From<PathedVolumeError> for WriteFailure` maps with the carried `role`. There is no single `at()`: a side
that can be skipped gets skipped, and both directions have cost a user a wrong diagnosis. cmdr-reports#17 was a source
delete's `EPERM` read as the destination's. cmdr-reports#62 (`ERR-UK5NH`) was the reverse: a local folder moved onto an
SMB share whose `create_directory` refused a NESTED folder (`STATUS_ACCESS_DENIED`), labelled with the source item the
walker was on, so the dialog told the user to unlock their intact local folder in Finder. Destination calls are the dest
root's `create_directory_all`, the space query and `is_directory` probes, the walk's nested `create_directory` and level
listing, every name probe (`landing.rs`), a deep clash's resolution, the file write, the staged landing (a
safe-replace's swap included), and `remove_tree` of a set-aside dest (`TreeRemoval::side`). Source calls are opening,
listing, and reading the source, and the move's source sweep. Pinned by `failure_side_tests.rs` (a refused nested mkdir,
file write, and landing on the serial copy, concurrent copy, and cross-volume move, plus source open and read failures)
and `move_failure_tests.rs::cross_volume_move_that_cannot_remove_the_original_says_the_copy_landed`.

**A failed read reaches the engine as the WRITE's error.** The destination's `write_from_stream` pulls the source's
chunks itself, so a source that drops mid-file returns from a destination call with nothing saying which volume broke.
`source_reads.rs::watch` wraps the source stream before it's handed over and remembers whether a read failed;
`SourceReads::label` names the source at its path when one did, else the destination at its path. Both
`stream_pipe_file` and the one-pass extract (`sequential_extract.rs`) watch their streams.

### A source is held to its declared length

**Decision**: the same `watch` holds the source to the length the engine declares to the destination
(`StreamLength::Known(n)`, "exactly `n` bytes"). A stream that runs past `n` fails on the chunk that crosses it, and one
that ends short fails IN PLACE of its EOF, both as `VolumeError::SourceChanged` labelled as the source's. The
destination's write fails, the engine drops the staged temp, and nothing lands; on a move the file never reaches the
ledger, so the source sweep keeps the original. ❌ Not retried (`retry.rs`): a log still being written fails the same
way each time, and the dialog's "changed during the copy" plus Retry is the honest answer.

**Why in the stream, not a `written.bytes != n` check after the write**: a small upload (§ "Small uploads") has its
final name by the time the write returns, so an after-the-fact check would find the wrong-sized file already there. SMB
drains such a source before it sends anything, so a stream that fails on its last pull stops the write before any name
is touched. #538: before this, an S3 body cut short behind a proxy, an SFTP upload of a file that shrank mid-read, and a
WebDAV `200` with no `Content-Length` (then declared `Known(0)`) each landed as done, and a move then deleted the
original.

**The backends own the honest length**: a GET answer that names no length declares the caller's size hint (S3 and WebDAV
override `open_read_stream_with_hint`), ❌ never `Known(0)`; a source with no length at all declares `Unknown` (§ "A
source of unknown length"), whose measured length the copy is then held to; a body that ends before the length the
server DID name fails as a transport cut in the backend itself, before this check sees it. Pinned by
`source_length_tests.rs` (short and long copies, a short move).

**A destination failure names the file the user chose, ❌ never a temp.** Every write labels its destination failures
with `write_path`, which under a safe-replace IS the original (the swap is the write's own landing), so the
`.cmdr-tmp-*` name, which means nothing to the user, never reaches them.

**The conflict resolver fails pathed, ❌ never pre-mapped.** `conflict.rs::resolve_volume_conflict` (and
`displaced_destination.rs::displace_destination`) answer a `PathedVolumeError`: the probe it failed on, its side, and
what an outage wait learned. A deep clash's failure leaves the merge walk whole that way, so a share that stays gone
under a deep clash still reads as `ServerConnectionLost`, the same as one at the top; flattening it into an `IoError` at
the walker lost the type (pinned by
`copy_outage_tests.rs::a_deep_clash_that_outlasts_its_outage_says_it_lost_the_connection` and
`conflict_tests.rs::a_share_that_stays_gone_as_the_destination_is_probed_says_it_lost_the_connection`). A caller that
speaks `WriteOperationError` (a driver's resolve closure, the rename merge) maps it through
`PathedVolumeError::into_write_error`, the same one mapping `WriteFailure` does. A method, ❌ not a `From` impl: a
`From<PathedVolumeError> for WriteOperationError` prints as `types::errors → volume::transfer_error` and welds the
`types` floor to most of the crate (`scripts/check/checks/DETAILS.md` § "Rust module cycles", trap 3).

**A `FinalizeFailure` becomes a pathed one through `PathedVolumeError::from_landing`, which is inherent to
`PathedVolumeError` rather than a method on `FinalizeFailure`.** It is always the destination's, and it keeps the
landing's `aftermath` (`recovered_name.rs::LandingAftermath`), which turns the mapping into `NewDataKeptAt` (the way was
cleared, and the new bytes are at that name) or `LandingNotRecorded` (Cmdr refused before clearing anything, because the
landing record couldn't reach the disk; ❌ never an `IoError` carrying prose). `cargo-modules` attributes an `impl` to
the module defining the type, so `impl FinalizeFailure` written in `transfer_error.rs` prints as
`recovered_name → volume::transfer_error` and welds the two modules into a cycle that reads backwards from the code
(`scripts/check/checks/DETAILS.md` § "Rust module cycles", trap 4). Hanging it off the type it PRODUCES leaves one
honest edge, `transfer_error → recovered_name`. The call syntax is the wordier
`PathedVolumeError::from_landing(f, path)`; that's the whole cost.

**A walk's outage retry keeps the side**: `Walk::open_level` runs its two listings (and the nested mkdir) through
`volume_outage.rs::through_outages`, which is generic over `OutageFailure`, so each leg's failure leaves the wait still
labelled with its own volume.

**Where each driver attaches it**:

- Cross-volume move (`move_cross.rs`) and serial copy (`copy_serial.rs`) map the walker's `PathedVolumeError` through
  `WriteFailure::from`, never the loop's `source_path`, so the side and a landing's `aftermath` both survive.
- The concurrent driver carries TWO paths on `CopyTaskFailure` (`copy_concurrent_task.rs`) and they are not
  interchangeable: `failed_path` is the DESTINATION entry (a directory source's dest root, which its finished children
  journal under), while `failure` is the `PathedVolumeError` the user is told about. Merging them would report the dest
  dir root.
- `pull_path_to_local` deliberately drops back to a bare `VolumeError`: it materializes into a scratch dir that is
  discarded wholesale on failure, so no consumer reads a per-item path.

**The source-delete phase, and what a directory sweep reports**: `remove_tree` (`cleanup.rs`) and the move's
`source_sweep.rs` both keep sweeping after a child fails, so it clears everything it can, and it remembers the FIRST
child failure with that child's own path. When the directory's own `delete` then fails, that remembered child comes out
instead of the directory's `ENOTEMPTY` — the surviving child is the diagnosis and the parent's refusal is only its
symptom, named after the folder the user selected. When the directory DOES go, the sweep returns `Ok`: nothing survived
to report, and promoting a child failure there (a race with another deleter, say) would turn a finished move into a
reported failure. The `remove_tree` caller (discarding a cross-type Overwrite's aside in `displaced_destination.rs`)
only logs, and it logs `e.path` alongside the root it asked for, so the log names the leaf too; the into-zip move's
source sweep reports `e.path` as a `SourceNotRemoved`, as the move below does. Rollback and partial cleanup don't reach
this walker at all — they delete one node each, so their failure already names the only path they asked about.

**A refused source delete is `SourceNotRemoved`, never a plain failure.** By the time `move_cross.rs` deletes the
source, the copy has LANDED, so the item is in both places and nothing is lost. Reporting the refusal flat (a
Finder-locked original's `EPERM` read "you don't have permission to move files here", cmdr-reports#17) tells the user
nothing happened, and their retry then collides with the copy that did. So the refusal becomes
`WriteOperationError::SourceNotRemoved { path, landed_at, cause }` (built by `transfer_error.rs::source_not_removed`):
`path` is the leaf that refused (the sweep's rule above), `landed_at` the destination root, and `cause` the mapped
refusal, whose own advice the dialog keeps. No Retry (`errorDisplayMetaMap`), for the same collision reason.
`transfer_sides.rs::name_the_vanished_drive` names a departed source drive INSIDE `cause` and never replaces the
outcome. Pinned by `move_failure_tests.rs::cross_volume_move_that_cannot_remove_the_original_says_the_copy_landed`.

**That `Ok` rests entirely on `Volume::delete` REFUSING a non-empty directory**, which is the trait's contract but was
not what SMB did until smb2 0.18.0: `delete_directory` used `FILE_DELETE_ON_CLOSE`, and Samba answers that with
`STATUS_SUCCESS` on a non-empty directory and then deletes nothing. Under the old behavior this sweep would have
returned `Ok` with the whole subtree still on disk, and a cross-volume move would have reported success on a source it
never touched. ❌ A backend whose `delete` can silently succeed on a non-empty directory must not use this walker until
it can't. Verify the contract holds when adding a backend (`volume/DETAILS.md` § "Trait capability model"), and treat an
smb2 downgrade below 0.18.0 as breaking this specific carve-out.

**Don't** re-collapse this to `VolumeError` for tidiness, and don't `.at()` one frame up from the failure — a path
attached by the parent names the parent, which is exactly the bug.

Pinned by `move_failure_tests.rs::cross_volume_move_error_names_the_child_that_failed_not_the_selected_folder` (copy
phase), `move_failure_tests.rs::cross_volume_move_delete_error_names_the_child_that_failed_not_the_selected_folder`
(delete phase), and `cleanup_tests.rs::remove_tree_reports_the_leaf_that_refused` (the walker itself). The
`UndeletableSource` double (`cleanup_test_support.rs`) stages it: `InMemoryVolume` alone can't, because its `delete`
drops a directory entry whether or not the directory still holds children.

## A source of unknown length

**Decision (David, 2026-11-28): a source whose length shows only at its end (a single `.gz`, `.bz2`, `.br`, `.Z`, or a
zstd / LZ4 frame without a recorded size) decodes ONCE, with honest progress from the compressed side, and is measured
first only for a destination that truly needs the length before it starts.** Why: measuring every such copy with a
counting decode costs twice the CPU and twice a NAS's reads, and an archive-side measure ran with the bar at zero for
the whole first pass and no pause during it.

The pieces, in the order a copy meets them:

- **The scan** counts such a file as nothing in `total_bytes` (no format gives a size worth reserving), and
  `preflight.rs::unsize_unknown_lengths` asks `Volume::unknown_length_files` of each source (answered off what the
  volume holds, no I/O): a top-level FILE among them gets `SourceHint::size` `None`, so a conflict's source size reads
  unknown and "overwrite smaller" skips (`reduce_volume_conditional_resolution`), ❌ never a `0`. The count goes to the
  ledger (`LeafProgressLedger::expect_unknown_length_files`).
- **The free-space check** asks only for `total_bytes`, the part it can know. Such a file that outgrows the room fails
  as a full disk mid-write, its temp dropped with it; nothing lands at the real name.
- **The open** (`stream_pipe_steps.rs::open_source`) sees `StreamLength::Unknown`. A destination that answers
  `supports_unknown_length_writes` (local, SMB, SFTP, ADB, S3, NFS, WebDAV) is handed the stream as it is, declared
  `Unknown`; it runs to the stream's end, and a decode that fails on the way fails the write, the staged temp with it.
  Any other (MTP, whose object info carries the size; a WebDAV server that has shown it needs one) gets a **measuring
  pass** first (`stream_pipe_measure.rs::FileRun::measure`): the stream read to its end and counted, through the same
  `CheckpointStream` a write reads through (a pause parks it, a foreground yield yields), raced against tier 2, with
  Cancel answered within a chunk. Then the source opens again and the copy declares `Known(counted)`, which
  `source_reads.rs` holds it to: a file that changed between the two passes fails as `SourceChanged`, ❌ never lands
  short or long. The count is kept on the `FileRun`, so a retry or an outage's rerun measures nothing twice. A read
  failure during the measure is the open's failure (`Fault::OpenSource`), so the outage wait and the retries treat it
  the same.
- **A destination that finds out it needs the length** (a WebDAV server that refuses such an upload or can't show that
  it stored all of it, `crates/cmdr-webdav/DETAILS.md` § "An upload of unknown length") answers
  `VolumeError::LengthRequired`. `write_failed` drops the attempt's temp and runs the file again, measured first, with
  its budget untouched and no backoff (`retry::resends_measured`). ❗ **Once per file, by the file's own memory**
  (`FileRun::measures_first`), ❌ never by asking the volume again: a WebDAV volume forgets what its server showed on a
  reconnect, so a volume's answer alone could send the file round forever. A second `LengthRequired`, to a write that
  named its length, ends the file.
- **Progress** (`stream_pipe_measure.rs::Basis`, `../transfer_driver/estimate.rs`): the bar, the rate, and the ETA run
  on how far the decode is through the compressed bytes (`VolumeReadStream::stored_progress`, read after each chunk by
  `source_reads.rs`), whose size IS known; the bytes written ride beside them and are shown as they are. The work is the
  stored size once per pass (twice when measured); it joins the bar's total at the open, before the first byte. A file
  sent again measured makes three passes, the refused one counted as behind it (`Basis::behind_a_refused_pass`), and the
  total grows by the two new ones (`../transfer_driver/estimate.rs::Estimates::report`): the refusal can come with the
  whole file sent, and a bar that never steps back would stand still through the measure otherwise. The file's own size
  is extrapolated (written times stored over read), exact once measured or read to the end. Every event from the first
  carries `WriteProgressEvent::size_estimate` (bytes written, the extrapolated total, and whether it's exact yet); the
  UI shows the written bytes, says it's an estimate until `exact`, and drops the byte rate, which is the work's. ❌
  Never a guessed ratio up front: no total at all before the first byte.
- **What doesn't change.** The write stages and lands as any file does; the ledger rows, the journal's landed row, and
  the completion's `bytes_processed` are the bytes written. An unknown length is never single-shot (the trait's
  contract), never carried on after an outage (the rest of it has no length to declare: the file runs again), and never
  settles an unanswered create. A file of known length takes none of this: its declared length, its total, and its
  events are exactly what they were (`unknown_length_tests.rs`' first two cells pin that).
- **A skipped file of unknown length** credits nothing (it never registered work), and stops keeping the transfer an
  estimate: the ledger counts such files per top-level source (`LeafProgressLedger::expect_unknown_length_files`), a
  leaf's first report takes one off its source's count, and a source that ENDS (its `SourceProgress` dropping, or a
  driver skipping it whole: `source_ended`) takes the rest. With none left to start and none started, events carry no
  `size_estimate` at all, so the note goes. A file that failed keeps its work in the total, as a failed file of known
  length keeps its size. The status cache carries the ledger's `size_estimate` too (`OperationStatus::size_estimate`),
  so the MCP state reads the bytes written as the readout does (`crates/cmdr-tools/src/resources/DETAILS.md`).
- **A listed size no read promises counts as nothing too**: a `zstd -k` file records its first frame's size, which the
  archive lists but can't promise (a second frame may follow). The archive's scan counts only what
  `ArchiveIndex::copy_size` promises, so the bar doesn't hold that header size on top of the file's work and stop short
  of full (pinned by `unknown_length_tests.rs::a_zst_with_a_header_size_ends_its_bar_full_and_its_size_exact`).

The stall watchdog doesn't act on a task in `TaskPhase::Measuring` (`is_abortable_on_stall` is the wire phases only);
the source's own deadlines bound a wedged read there. Pinned by `unknown_length_tests.rs` (one decode into a destination
that takes it, the measure before one that doesn't, both against a real `.gz`; one that finds out it needs the length,
which spends no attempt, can't loop, and yields to a cancel; "overwrite smaller"; a multi-chunk double for the
converging estimate, a file that changed between the passes, a late decode failure, a pause and a cancel inside the
measure), `../transfer_driver/progress_tests.rs` (the work beside the written bytes, a serial reseed), and
`strategy_compressed_file_tests.rs` (F5 through `copy_single_path`, every codec).

## A child with no bytes is one skipped item

**Decision**: an item whose source answers `VolumeError::NoContent` (a symlink on a destination that can't hold it, a
device, fifo, or socket; a restic snapshot's read stream) is one counted skip: `CreatedPaths::record_skip` and
`SourceProgress::skip_leaves` for a merge leaf, `TransferOutcome::Skipped` / `CopyTaskEnd::Skipped` for a selected
source (`refused_item.rs::no_content_reason`, asked by all three drivers). A move's sweep spares it like any skipped
item. It reaches the person as a sentence of its own (`WriteCompleteEvent::skip_reasons`, counted by
`../../endings.rs`), and its source's `source_item_done` says `NoContent` (`../../../DETAILS.md` § "Per-source
outcomes").

**A link whose target is gone is that same skip (#2287), under its own reason (`BrokenLink`)**, wherever the transfer
follows links: a destination whose backend can't hold them, a source that can't read them out, any cross-volume move.
`stream_pipe.rs::FileRun::leads_nowhere` settles it at the one step that knows, the failed open: the source answered
`NotFound`, and `Volume::entry_kind` still finds the link.

- **Only "gone" counts.** No permission, a dropped connection, or a link loop never answers `NotFound`, and a source
  that vanished has no entry left to be a link, so each still stops the operation. On an SFTP server a loop reads as
  gone: OpenSSH answers both with `SSH_FX_NO_SUCH_FILE` (verified on 9.6p1, a raw `STAT` of each, 2026-12-23). On
  Windows a link onto a server that's out would read as gone too, since Rust files `ERROR_BAD_NETPATH` under `NotFound`:
  `crates/cmdr-local/src/streams/platform/mod.rs::server_is_out` keeps it a lost connection.
- **A SELECTED one has to survive the scan first.** A following stat finds nothing there, which used to fail the scan of
  everything picked with it. Every backend whose listings show links answers for the link itself instead, as one entry:
  `crates/cmdr-local/src/copy_scan.rs::one_broken_link`, and SFTP's `metadata_or_the_link_impl`.
- **It never costs what's on the other side.** A file→file Overwrite opens the source before it touches the original. A
  cross-type one has already set the entry aside when the open fails, so a completed operation puts back every aside
  nothing replaced (`DisplacedLedger::discard_replaced`, ❌ never discards on "the operation completed" alone; the same
  held for a `NoContent` link of any source). Where the broken link LANDED as itself, a stat that follows links (SFTP's)
  finds nothing at the name, so "absent" is asked again of `Volume::entry_kind` before anything is put back.
- **A moved link to a folder stays when something behind it was left out** (`source_sweep.rs::left_out_behind`),
  selected or nested: the destination hasn't got that item, and the link is the person's way to it. An item no path
  reaches (`../../../DETAILS.md` § "Two files under one listed name") counts, though it's on no list of skipped paths.
- **Someone about to clear the place FOR the copy asks first**: `link_carry.rs::copy_would_land_nothing`, which a
  synchronize run's replacement does (`../../../DETAILS.md` § "Synchronize"). Its answer is stricter than the copy's: a
  link that would land and lead nowhere counts as nothing (#2388).
- **Not covered**: an ADB phone, whose open answers for the link itself, so the gone target shows only mid-read, with no
  errno. `/sdcard` holds no links.

**Why**: a backup of a Mac is full of symlinks, so failing a folder on the first link made every real folder impossible
to restore onto a share with no links, and a link selected alone failed as an I/O error nobody could act on. Pinned by
`no_content_skip_tests.rs` (serial and concurrent copies, a move), `link_carry_tests.rs` (selected, both drivers, and
the file bar finishing), and `broken_link_tests.rs` (picked and two levels down, every driver, the refusals that still
stop, and what stands at the link's name).

## A copy carries a link as the link

**Decision**: a COPY, between two volumes or inside one, lands a symlink as a symlink when the source can read its
target (`Volume::read_link_target`) and the destination can hold it (`Volume::can_hold_links`, then one proof). Selected
or nested, whatever it points at. `link_carry.rs` decides; `stream_pipe.rs::land_link` lands.

- **The target is recreated VERBATIM, never followed, resolved, or checked.** A target pointing out of the destination
  (`../../../etc/passwd`, `/absolute`) lands as those bytes, because that's what the backup or source holds and
  rewriting it would make a restore lie. The engine never reads or writes through a link it landed. What this means for
  the person: a restored link can point somewhere outside the folder they restored into, exactly as the original did,
  and opening it reaches whatever is there on THAT machine. A later item can't write through one: a name already at the
  destination is a clash (a repeated name in a hostile listing included, § "A source listing one name twice"), and the
  walk treats a link as a leaf (`../DETAILS.md` § "Symlinks are opaque to a move").
- **What happens where, per pair**:
  - Source reads + destination holds: the link lands. Today's sources: local, restic, SFTP, NFS. Destinations: local,
    SFTP.
  - Destination can't hold, source has bytes (local or SFTP onto SMB, MTP, WebDAV, S3): the older route, what it points
    at (`../DETAILS.md`, deliberate: a NAS copy of a linked cloud folder should hold the files). When that's gone, a
    counted skip (§ above).
  - Destination can't hold, source has no bytes (restic onto SMB): a counted skip (§ above).
  - Destination's backend holds links, its file system doesn't (a FAT or exFAT stick, from any source whose links can be
    read): each link is left out and counted (`LinkNotHeld`), ❌ never followed, as the local engine leaves it out
    (`../DETAILS.md` § "Links a drive can't hold"). A selected one is one leaf with no bytes, like a carried one.
  - A source with no seam yet (ADB, archives, git, SMB): the older route. NFS is only a source: its protocol layer has
    no `SYMLINK`.
- **Inside one volume too** (#2338): F5 between two folders of one server, and a synchronize between two folders of one
  drive (this engine runs it, a local disk included). **Why**: followed, each link landed everything behind it once
  more, a link to a folder around the copy copied that folder into itself, and one that leads nowhere arrived as
  nothing. ❗ A relative link reads differently from its new place, so an Overwrite by one is asked from both places
  (`../DETAILS.md` § "A link never replaces what it leads to").
- **A move carries one kind**, a link to a folder that the source lists as only a link (`link_carry_in_moves.rs`), and
  follows the rest (#570: `../DETAILS.md` § "Symlinks are opaque to a move").
- **An agent's transfer takes none of the older routes**: in the merge walk, a link it can't land as a link (no seam, no
  holding destination, a failed proof, one volume, any move) stays at the source, counted `link`, decided per entry
  (`../../../DETAILS.md` § "An agent's write: answers at start"). The routes above are a person's.
- **A landing like a file's, because it can replace what a file can.** `land_link` is `FileRun` with its open and write
  swapped for `create_symlink`: same `.cmdr-tmp-*` stage, same `LandingName` rules (a link never clears a name nobody
  resolved), same swap for an answered Overwrite, same retries and outage waits. A cut-off landing can't prove itself by
  size, since a link has none worth comparing, so it runs again, and a run that finds its own target at the name counts
  as landed.
- **The conflict decision comes before any write, so the proof does too.** A link meets a clash as a leaf, a folder as a
  merge, so "can this destination hold it?" has to be settled before the resolver runs. `can_hold_links` is the
  backend's word, and the filesystem under it has the last one (exFAT on a local volume), so the first link that turns
  up makes one on a tracked temp and removes it. One write and one delete per operation, none if no link appears. Only
  the typed `NotSupported` says "holds none"; a refusal about the folder (no permission) says nothing about links, so
  the older route runs and meets it by name. A refusal after a good proof (a target the protocol can't carry) is
  `NoContent`: a counted skip. A proof Windows refuses for want of the privilege (`PermissionDenied` carrying
  `ERROR_PRIVILEGE_NOT_HELD`, `error_classification::volume_link_needs_privilege`) still counts as holding links: the
  drive does, so each link then fails as `LinksNeedDeveloperMode`, which says what to turn on, ❌ never a silent copy of
  what it points at (#1376; `link_carry_windows_tests.rs`).
- **A carried link has no bytes**: a selected one is left out of the scan (walking what it points at would count, and
  reserve room for, a tree this copy never writes) and counted as one file; a nested one credits what the scan counted.
  `LocalPosixVolume`'s scan now counts a nested link as one entry, as the shared `scan_walk` and the preview always did.
- **Its ledger identity is its target** (`WrittenIdentity::VolumeLink`), because a size proves nothing about a link
  (`LocalPosixVolume` lists none). A rollback removes it only while it still holds that target; `HeldFile::recheck`
  reads it back. A selected link joins the per-leaf ledger for the same reason, which is the `by_leaves` both drivers
  branch on. The journal row carries no size, so an undo from history rests on the landed modified time. A backend whose
  `get_metadata` follows a link (SFTP) answers with the target's date or nothing, so that undo leaves the link behind
  and reports it (fail safe); an in-flight rollback still removes it.
- **Not carried**: the link's own date and mode. Nothing here can set them through the `Volume` trait without following
  the link, and an `apply_metadata` that followed would stamp the target.

A stranger's archive is the exception to WHEN a link lands (§ "An archive's links land last").

Pinned by `link_carry_tests.rs`, `../../synchronize/one_drive_link_tests.rs`,
`conformance::assert_a_link_lands_verbatim` (local, in-memory, and the SFTP Docker cell),
`operations_host/restic_copy_out_tests.rs` (a real repo, both destination shapes), and
`crates/cmdr-operations/tests/backend_suites/sftp_transfer_semantics_test.rs::sftp_integration_a_copy_onto_the_server_lands_links_as_links`
(and `sftp_integration_a_same_server_copy_keeps_links_links`).

## An archive's links land last

**Decision (#2314)**: a copy or move out of an archive lands its links as links, holding exactly the target the archive
stores, wherever it points. An archive can come from a stranger, and a link plus a file behind it is how one writes
outside the folder it's extracted to (CVE-2025-55188). A link does no harm by existing, only by being gone through. So a
source that says `Volume::links_land_last` (the archive volume alone) has its links made by one pass, `links_last.rs`,
after the operation's last file and folder, and nothing the operation does afterwards goes through one.

**Who makes the link, and when**, for every format (zip, tar, 7z, RAR, LZH; a cabinet and a single compressed file hold
none):

| Route                                                | The walk                                         | The link                                                    |
| ---------------------------------------------------- | ------------------------------------------------ | ----------------------------------------------------------- |
| One selected link                                    | set aside before the driver runs                 | the pass, last of all                                       |
| A folder, zip, plain tar, LZH                        | `merge.rs` notes it (`CreatedPaths::wait_with`)  | the pass                                                    |
| A folder, one-pass extract (compressed tar, 7z, RAR) | the plan pass notes it, the decode never sees it | the pass                                                    |
| Several selected files of a sequential archive       | a link is never batched                          | the pass                                                    |
| Move out of a zip                                    | the same copy                                    | the pass; the zip loses a source only once its links landed |
| Synchronize from an archive                          | one copy per destination folder                  | each copy's own pass                                        |
| Drag out to another app, macOS                       | `native_drag/fulfillment.rs` walks by itself     | its own last step, for each dragged item                    |
| Drag out to another app, Windows                     | left out of the offer, named in the toast        | none: a file descriptor carries files and folders only      |
| Copy from an archive into another zip                | a counted skip: our zips hold no links           | none                                                        |
| Top level of an archive extracted whole              | as a folder's, or as several selected sources    | the pass (`../../extract/plan.rs`)                          |
| An agent's copy, or its move out of a zip            | left out, counted `link`; a move keeps it        | none (`WriteOperationState::is_an_agents`)                  |

**What keeps anything from being written, dated, marked, or deleted through one:**

1. **Order.** The driver (always the serial one: an archive serves one read at a time) is done, every leaf drained,
   before the pass makes its first link. So no byte of this operation can follow a link of this operation.
2. **A link never takes a folder's place.** Not under "Overwrite all", not on an answer: a folder at the name is a
   counted skip, and nobody is asked. So a path the operation wrote through can't turn into a link later, neither for
   this operation's own late steps (dates, undo) nor for another one extracting beside it.
3. **A link lands like a file**: made on a `.cmdr-tmp-*` name, then renamed. One that would lead to itself keeps the
   file it would replace (`../DETAILS.md` § "A link never replaces what it leads to"). A free name is taken without
   replacing, so a disk that calls `X` and `x` (or two spellings of `é`) one name refuses; an entry this operation
   placed is never replaced (`placed_entries.rs`).
4. **A folder on the way is asked again.** Before a link is made in a folder, once more when a person was asked about
   its name, and before a folder gets its dates, every folder below the destination is a real one (`Volume::entry_kind`,
   which never follows).
5. **A folder that "already exists" is entered only as a real folder**, asked right before the walk goes in, listed as
   one or not. An operation of several copies (a synchronize run, several dragged items) asks before each one, since the
   order in rule 1 holds inside one copy alone.
6. **A link carries nothing.** No date, mode, flag, xattr, or quarantine is ever set on it.
7. **What stood there from an earlier extract** is a leaf to the walk, whatever it points at (`../DETAILS.md` §
   "Symlinks are opaque to a move"): a folder meeting it is a type clash, a file replaces the link itself.
8. **Undo and a stop take links first** (they landed last), each as the link, checked by its target. Files and folders
   go only from the folders the extract made.

**Each rule's test**, which fails without it (`links_last_attack_tests.rs` unless named):

1. `every_link_is_made_after_the_last_file_and_folder`, and the `no_*_reaches_outside*` matrix: every crafted archive,
   in every format, on a plain disk and one that folds case and accents, under four answers to a clash.
2. `a_link_never_takes_a_folders_place`.
3. `a_link_never_replaces_what_this_extract_just_wrote`.
4. `a_folder_that_became_a_link_gets_no_link_and_no_date`, `what_changed_while_a_person_was_asked_is_looked_at_again`.
5. `a_link_that_turns_up_where_a_folder_goes_is_not_entered`,
   `two_extracts_at_once_never_write_through_each_others_links` (`links_last_undo_tests.rs`),
   `links_last_routes_tests.rs`, and for a drag `native_drag/fulfillment_links_test.rs`.
6. `nothing_is_ever_set_on_a_link`.
7. `a_folder_never_goes_through_a_link_that_was_there`, `nothing_picked_by_itself_goes_through_a_link_that_was_there`.
8. `a_stop_or_an_undo_at_any_point_touches_nothing_outside`, `a_stop_or_an_undo_between_two_links_ends_there`,
   `an_undo_takes_only_what_the_copy_made_where_it_made_it`, and from the history `links_last_undo_tests.rs`:
   `undoing_an_extract_takes_its_links_and_nothing_behind_them`,
   `an_undo_spares_what_took_a_links_place_and_never_goes_through_a_newer_link`,
   `an_undo_takes_only_the_folders_the_extract_made`.

Agents: `an_agents_copy_makes_no_links`. A move, a person's and an agent's:
`../../archive_edit/move_out_links_tests.rs`. Windows, on a disk that folds case by itself:
`links_last_windows_tests.rs`.

**When it can't be made** the link is left out, counted, and named by its reason at the end, and a move keeps the whole
source in the zip: the destination holds no links, the target can't be read (`cmdr-archive` `read/DETAILS.md` §
"Links"), or something has its name. ❌ Never a stand-in file: an archive's link has no bytes to read
(`VolumeError::NoContent`). A stopped or failed operation makes none of the links still waiting.

## A followed link never leads back up its own path

**Decision**: before the merge walk descends into ANY folder, `cmdr_fs::volume::link_walk::descend_into` (the policy
drag-out to Finder shares) asks whether the folder it reaches is one the walk is already inside, by node
(`Volume::reached_node`, one call), against the shared `cmdr_fs::volume::descent::Descent` each level carries on the
walk's stack (`LevelAt::path`). If so, the folder is a link back up its own path (the destination can't hold links, so
the copy follows them, § above): one counted skip under `SkipReason::LinkLoop` (#2339), credited as the scan counted it,
and a move's sweep leaves it in the source.

- **Every folder, ❌ not only the ones the listing marks**: Samba lists a Unix symlink as the folder it points to, so a
  copy off a share followed `loop -> ..` until the kernel's link limit (pinned red, then green, by
  `hidden_link_backend_tests.rs::a_copy_off_the_share_skips_a_hidden_link_back_up_its_own_path`). SMB names nodes by the
  share's volume serial and the index number (`stat_with_identity`), resolved through the link on the server.
- **A node match on a folder the listing didn't mark is confirmed** by `entry_kind` before it's left out: a share
  spanning filesystems can repeat a node number, and a real folder is never dropped on a guess (pinned by
  `a_real_folder_that_repeats_an_ancestors_node_is_still_copied`).

- **Why**: such a link holds itself, so every pass through it copies the same folder one level deeper, and the walk only
  ends at the kernel's limit on links per path, a full disk, or Cancel (ERR-BGEKC: a Final Cut library copied onto a NAS
  reached three times the scan's totals in 46 s, `337%` on the dialog, before the person cancelled; the totals were
  right, the walk wasn't).
- **Each folder's node is read through its own path** as the walk descends into it, so links on the way are followed
  too: two links leading to each other's folders are caught at the second, after the first was followed once (a NAS copy
  should hold the files). The root's ancestors are read once per walk (`cmdr_fs::volume::link_walk::walk_root`), so a
  link to a folder above the selection is caught too; they stop at the volume's root.
- **Who names nodes**: the local backends (a following `stat`), NFS (`fsid` + `fileid` off a following LOOKUP), and SMB.
  SFTP can't (protocol v3 has no inode), nor can the trait default.
- **A source that names no nodes is asked where a marked link leads, by path** (`Volume::resolved_path`, SFTP's
  `REALPATH`): a link to the folder it really sits in, or to one above, is left out on the first lap. A pair of links
  into each other's folders isn't told this way, so the backstop below stops it.
- **The backstop for a loop nobody can name**: each level carries the count of links the walk followed below its root to
  reach it, plus the links at the root and above (`entry_kind`, which every backend answers, asked once at the first
  marked link), and past `MAX_LINKS_FOLLOWED_DOWN_ONE_PATH` (8) the copy stops with the link-loop error: an `IoError`
  carrying `OsErrorClass::LinkLoop`'s code, which `transfer_error.rs::map_volume_error` reports as `SymlinkLoop` (a
  kernel `ELOOP` lands there too). **Why 8, ❌ not a path limit**: each pass through a loop copies the same folder once
  more, so the count bounds what such a loop writes before it stops, and no real tree follows eight links down one path.
  Depth itself costs the walk nothing (§ "The walk keeps its depth on the heap"), so a path limit (macOS's 1,024-byte
  `PATH_MAX` allows ~512 levels) would let a loop copy hundreds of passes first. A link to its own parent adds two
  levels a pass, so 8 stops the shortest loop near 16 levels. On a source whose listings hide links and that names no
  node (an SMB server that won't report index numbers), where no link is ever marked, `Descent`'s shared depth backstop
  stops it instead, with the same error.
- **The cost**: one `reached_node` per folder descended (a `stat` on a local disk; on a source that names no nodes,
  nothing for a folder and two `resolved_path` calls per link followed), plus one per ancestor of the root, once. On SMB
  and NFS a folder the listing doesn't mark as a link costs nothing: its row names the same node (`FileEntry::node_id`,
  passed to `descend_into`), so only a marked link or a row with no node pays the round trip. Pinned by `cmdr-fs`
  `link_walk_test.rs`. A link check reads the ids already on the walk's stack, ❌ never the ancestors again: that was
  two calls per ancestor per link, ~800 round trips for one link 400 levels down an SFTP tree.

Pinned by `endings_tests.rs` (its reason) and `link_cycle_tests.rs` (a link to `..` and to `.`, a pair, a move, a link
elsewhere still followed, and the backstop on a source with no node ids),
`crates/cmdr-local/src/local_volume_test.rs::reached_node_follows_a_link_to_the_folder_it_reaches`, and
`crates/cmdr-nfs/src/volume/fake_volume_test.rs::reached_node_follows_a_link_to_the_folder_it_reaches`.
