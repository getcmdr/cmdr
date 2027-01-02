# Testing tools

Inventory of testing tools available in Cmdr. One paragraph per tool: what it is, where it lives, how to invoke it, when
to reach for it.

Decision rules for which tool to use are in `../testing.md`. This file answers "is there a tool for X?". To create large
fixture trees, see `../guides/generating-test-files.md`.

## Rust unit + integration

### `cargo nextest` (test runner)

Standard. Faster than `cargo test`. **While you work, build and test only the crate you edit**:
`cargo nextest run -p <crate> <name>` from the repo root (the app's crate is `cmdr`). **Why**: from the app's folder it
builds the whole app and finds only the app's tests. From an edit in `cmdr-network` to its finished test that took about
24 s in the app, and takes 4 s in the crate (2026-12-26). The full checks run once, at the milestone, because a change
in a crate can break whoever uses it.

Run all: through the checker: `pnpm check rust-tests`. Don't run raw `cargo test` (see AGENTS.md).

### `scripts/windows-test-baseline` (Windows runs against a list)

Reads a nextest JUnit report from a Windows run. `ratchet` is CI's: it holds the Windows lane's run against
`ci-known-failures.tsv` and rewrites the list from a run (`ratchet -run <run-id> -write`); `render`, `diff`, `explain`,
and `tsv` are the builder's, for `docs/notes/windows-port/windows-test-failures.md`. A Rust PR that turns a Windows cell
green, or renames or deletes a listed test, gets a warning on its light run that prints that exact command with the
run's ID: run it, commit the list, land. It doesn't block, but the nightly goes red on a list that can shrink. The lane
and the list's rules: `docs/tooling/ci.md` § Windows lane.

### Windows tests from Linux, under Wine

A cross-built test binary runs under Wine in seconds, a first read on path spelling before CI's Windows lane, ❌ never
instead of it (all of this on Ubuntu 24.04, Wine 9.0, `x86_64-pc-windows-gnu`, 2026-12-23):

- **Setup**: `apt-get install mingw-w64 wine64 nasm`, `rustup target add x86_64-pc-windows-gnu`, and the `Windows.h`
  link from `scripts/check/checks/desktop-rust-linux-container.go`. Build with
  `cargo test --no-run --lib -p <crate> --target x86_64-pc-windows-gnu` into a target dir of its own, then run the
  `.exe` with `wine64`, a test filter, and the crate's folder as the working directory.
- **Start Wine with a small environment and a UTF-8 locale** (`env -i … LC_ALL=C.UTF-8`): a long environment aborts it
  (`free(): invalid pointer`), and without the locale every non-ASCII filename is "File not found".
- **The app crate needs a linker wrapper** first on `PATH` as `x86_64-w64-mingw32-gcc`: it skips
  `tauri-plugin-mcp-bridge`'s DLL (past mingw's export cap, and unused), and adds a stub for `_set_abort_behavior` plus
  a trailing `-lmingw32`. Put `WebView2Loader.dll` and mingw's `libstdc++-6.dll` beside the exe.
- **What fails there and passes on Windows**: symlinks and junctions, the Recycle Bin, local zip edits, and deleting a
  read-only file. Compare with a run of the same cells before your change.

### `pnpm check disk-images` (real APFS and HFS+ disk images)

The opt-in macOS lane for tests that need a real removable volume: the `cmdr_fs::testing::disk_images` harness's own
tests, the eject pins, copies out of fresh `.dmg` and `.iso` files, and the index's vanish pin, all `#[ignore]`d in the
`disk-image` nextest group. It runs by name or under `--include-slow`, never in CI (the ubuntu runners have no
`hdiutil`), and answers OK untouched off macOS. The FAT/exFAT tests (`external_drive_fixture`,
`fat_attributes_hand_run`, `fat_merge_hand_run`, `fat_delete_hand_run`) stay hand-run. Writing a test that needs a real
volume: `crates/cmdr-fs/DETAILS.md` § "`testing::disk_images`"; adding its module to the lane:
`scripts/check/checks/DETAILS.md` § "The disk-image lane".

### `crate::test_support::TestDir` (scratch directory)

In `crates/cmdr-fs/src/testing/mod.rs` beside the wait helpers, behind the `testing` feature, re-exported as
`crate::test_support` in the app. `TestDir::new("label")` gives a process-unique directory that removes itself when the
handle drops (unwind included); it derefs to `Path` and implements `AsRef<Path>`, so a converted test body reads like
the `PathBuf` it replaced. It's the only sanctioned way to get a directory to write in — a fixed
`std::env::temp_dir().join("cmdr_foo")` is shared by every process on the machine. Rules and the three failure modes:
`../testing.md` § "Scratch directories (Rust)".

### `cmdr_fs::testing::watch_answers` (what a live file watch says)

`Heard` reads a real watch's reports up to a marker file it writes, so a cell can assert that something was NOT heard
without a sleep; `Folders` is a folder to watch plus a neighbor to move things to and from. Every `notify` watcher has a
`watch_answers_test` module on it (create, change, delete, renames in and out, both at once, the watched folder going),
which is what a `notify` bump has to keep green. They run on Linux and Windows. On macOS they're `#[ignore]`d, since a
loaded `fseventsd` starves them; by hand:
`cargo nextest run --workspace --features cmdr/virtual-mtp --run-ignored all -E 'test(watch_answers_test::)'`.

### `crate::test_support::wait_until` / `wait_until_async` (waiting for background work)

In `crates/cmdr-fs/src/testing/mod.rs`, behind the `testing` feature, re-exported as `crate::test_support` in the app.
`wait_until` for sync `#[test]`s, `wait_until_async` for `#[tokio::test]`s; both take a timeout, a description, and a
condition closure, and panic on timeout. The only sanctioned sleep in Rust test code lives inside them. Rules and
examples: `../testing.md` § "Waiting for background work (Rust)".

### `cmdr_fs::testing::tcp_proxy::TcpProxy` (a real connection drop)

In `crates/cmdr-fs/src/testing/tcp_proxy.rs`, behind the `testing` feature. A loopback proxy a test starts in front of a
Docker fixture and points its client at (`TcpProxy::start(fixture_addr)`, then `proxy.port()`). `refuse()` is the server
gone (live connections close, new dials get `ECONNREFUSED`), `black_hole()` is the path gone silent (nothing closes,
nothing answers), `restore()` brings it back on the same port, and `connections_accepted()` counts dials, which is how a
cell proves nothing redialed. ❌ Never pause or stop a shared fixture container to simulate an outage: other lease
holders are using it. Pair `black_hole()` with `tokio::time::pause()` (and inject `Handle::current()` as the volume
host's runtime) so a production deadline elapses in virtual time. Worked examples: the two backends'
`volume/connection_drop_test.rs` (`crates/cmdr-sftp`, `crates/cmdr-webdav`).

### `indexing::test_support::count_allocations` / `heap_bytes_held` (memory shape)

Under `cfg(test)` this module installs a pass-through global allocator. `count_allocations(|| …)` reports how many
allocations a closure made on the calling THREAD (parallel tests can't pollute it); `heap_bytes_held(|| …)` reports the
requested bytes its result still holds, counted PROCESS-wide while the measurement is open, so a result built on worker
threads counts (nextest's one process per test keeps other tests out). The app (`test_support.rs`) and `cmdr-search`
(`src/test_alloc.rs`) carry the same harness, one per test binary. Use them to pin a hot path's SHAPE against a generous
bound ("this walk doesn't allocate per row"), never an exact number: the numbers move with buffer growth and allocator
internals, the shape is the invariant. Worked examples: `media_index/scheduler/enrich_memory_tests.rs`.

For PARALLEL code the per-thread allocation count sees nothing (rayon's workers do the work), so the app crate's (and
`cmdr-search`'s) `allocations_on_pool(threads, || …)` runs the closure on a fresh rayon pool and counts every allocation
that pool's threads make, into a counter of its own. Worked example:
`crates/cmdr-search/src/engine/tests/allocations.rs`.

It lives in the indexing tree, not next to `wait_until`, because a `#[global_allocator]` is per BINARY: it has to sit in
the crate whose test binary is measuring, and a shared crate would give the shipped app a second one. Rust memory
numbers taken in tests are therefore measured under THIS allocator, not the release build's global one — don't compare
them with production figures.

### `proptest` (property-based testing)

A dependency of `cmdr-lib` and `cmdr-index`. Use for pure functions where the input space is large enough that example
tests miss edge cases: comparators, parsers, transforms, generators. State a property (round-trip, idempotence, "output
is valid for the consumer"), let proptest fuzz inputs. Patterns to copy: `indexing/aggregator/tests.rs` (topological
sort), `crates/cmdr-scope/src/glob.rs` (glob_to_regex), `crates/cmdr-search/src/query.rs` (scope parsing),
`indexing/store/tests/path_resolution.rs` (platform_case_compare comparator laws). Keep properties **tight**: "function
doesn't panic" is too weak.

### `cargo-fuzz` (fuzzing the parsers that read untrusted bytes)

libFuzzer targets for the ADB, WebDAV, S3, NFS, archive, PDF, and image parsers live in `fuzz/` (repo root, outside the
workspace, pinned nightly). `pnpm check fuzz` runs every target for `CMDR_FUZZ_SECONDS` (default 60); CI runs it for 18
minutes per target in `slow-checks.yml`. Targets, adding one, and the reproduce-and-fix loop: `fuzz/DETAILS.md`.

### Generated write sequences (`write_sequences`)

One fuzz target isn't a parser: it turns its bytes into a short program of copies, moves, deletes, and zip steps over
two `InMemoryVolume`s, each playing a real backend, with one interrupt per step at an exact volume call, and judges
every step with the write engine's safety oracle. It also stops the app at a volume call, runs the next launch's sweep,
and judges what's left (`crates/cmdr-operations/src/fuzzing/crash/DETAILS.md`). Its committed seeds replay on every land
(`replay_shard_*`, and with the app dying at every call `crash_shard_*`, nextest); the fuzzing runs nightly in its own
`slow-checks.yml` jobs (30 minutes, five hours on Sundays). It doesn't touch real backend bytes (those stay on the
Docker suites and hardware). Replaying, shrinking, adding a seed: `crates/cmdr-operations/src/fuzzing/DETAILS.md` § "A
finding, start to end".

The local-disk engines have the same kind of programs, with undo through History as a step, on the real disk in a fenced
scratch folder. Their seeds run in the normal suite, and the hunt only by hand:
`crates/cmdr-operations/src/fuzzing/local/DETAILS.md` § "Hunting".

### Miri (undefined behavior in `unsafe` Rust)

Miri interprets tests and stops at undefined behavior a native run executes silently: an out-of-bounds read, a reference
outliving or overreaching what it borrows, a misaligned access, a data race. It can't cross FFI, and most of Cmdr's
`unsafe` is FFI, so `pnpm check miri` runs only the modules whose `unsafe` is pure Rust, on the pinned nightly (macOS,
slow lane, and its own job in `slow-checks.yml`). The scope, adding a module, and marking a test that reaches FFI:
`scripts/check/checks/DETAILS.md` § "Miri".

### Shuttle (thread interleavings)

`#[test] fn shuttle_*` cells run a crate's real concurrent code under Shuttle's PCT scheduler, which picks who runs next
at every lock and send, so a race the machine rarely produces shows up within a few hundred schedules and replays from
the schedule it prints. The crate's `shuttle` feature swaps its primitives for Shuttle's; `pnpm check shuttle` (slow; in
CI, a job of the Rust lane) builds and runs them in a target dir of their own. Today: the in-flight ledger and the pause
gate (`crates/cmdr-operations/DETAILS.md` § "Thread interleavings (Shuttle)"). How it's wired and adding a crate:
`scripts/check/checks/DETAILS.md` § "Interleaving tests (Shuttle)".

### Kani proofs (every input up to a bound)

[Kani](https://github.com/model-checking/kani) checks a function against every input up to a size bound, so for a small
decision that guards user data or blocks a path escape it proves what proptest and fuzzing only sample. Proofs are
`#[kani::proof]` fns in a `#[cfg(kani)] mod proofs;` beside the code (`crates/cmdr-archive/src/read/name/proofs.rs`,
`crates/cmdr-operation-log/src/rollback/proofs.rs`), so they reach private items and never compile in a normal build
(`cfg(kani)` is registered in the root `Cargo.toml`'s lints). Kani isn't a dependency: `cargo kani` injects its `kani`
crate, so the shipped graph and `cargo deny` never see it. `pnpm check kani` (slow; in CI, a job of the Rust lane, so a
stale proof blocks the land) installs the pinned Kani (`desktop-rust-kani.go`), which brings its own nightly and CBMC,
and runs each crate's proofs into `target/kani/`. One proof by hand:
`cargo kani -p <crate> --lib --harness <path> --exact`.

- **Each proof states its bound and assumptions** in its module docs, and has a failing mutant on record (§ "Property
  mutants" below; its property is `kani:<crate>/<module path>::<fn>`).
- **Heap and std string searchers are out of reach.** A `String`, a `Vec`, or `str::split` made a 4-byte name time out
  (4M SAT variables at 3 bytes); the same decision as an allocation-free byte walk proves 12 bytes in seconds (Kani
  0.68.0 on the M1 Max, 2026-11-03). So prove the decision: extract an allocation-free core when that's also the better
  design, and leave the building to the fuzz target. `name.rs`'s `walk_components` is the model.
- **Pick the alphabet by what the code tells apart**: the sanitizer only asks "is it `/`, `\`, or `.`?", so names over
  `{a, ., /, \}` reach every branch a real name can. Say so in the proof.
- **Reach for a proof** when the input space is small or abstractable (enums, integers, short byte strings) and a wrong
  answer costs data or safety. Integer and enum decisions (`verify_snapshot`, `resolve_final_state`) prove for every
  value in under a second. Unicode tables, I/O, and parsers over big inputs stay with proptest and fuzzing.

### Property mutants (every property can fail)

Each property (a fuzz target's assertion, a Kani proof, a Shuttle interleaving test, or a replayed seed list) carries a
recorded one-line change that must turn it red, in a `*.mutants.json` beside it. `pnpm check mutant-records` (in
`--fast`) checks every record still applies; `pnpm check property-mutants` (minutes, CI nightly) compiles them into a
mirror of the tree and runs each one's catcher. Unlike `cargo-mutants`, which samples mutants for coverage triage, these
are hand-picked and permanent: one per assertion, kept true as the code moves. Format and how-to:
`scripts/check/checks/DETAILS.md` § "Property mutants".

### `cargo-mutants` (mutation testing)

Not in Cargo.toml: install with `cargo install --locked cargo-mutants`. Use ad-hoc on hot-spot modules to find behavior
coverage gaps (tests that pass against the production code AND against deliberately-corrupted variants are not actually
asserting). Run on one file: `cd apps/desktop/src-tauri && cargo mutants --file src/<path> --timeout 60`. Cargo-mutants
copies the workspace and rebuilds per mutant (~10-15 minutes per file on this hardware). Use `--list` first (instant) to
preview the mutant set, then triage manually if a full run is too slow. Aim for ~80-90% mutation score per module; 100%
chases equivalent mutants and isn't worth it.

Traps, each of which makes a run say less than it seems to (seen on `cmdr-index` and `cmdr-viewer`, Linux, 2026-12-28,
cargo-mutants 27.1.0):

- ❗ **Always pass `--cap-lints=true`.** The workspace denies unused arguments and imports, so without it most "the
  whole function answers a constant" mutants don't build and count as `unviable`: never tested, and nothing says so. In
  `cmdr-viewer` that hid 227 of 1,466, the most telling ones.
- ❗ **With `--test-tool nextest`, a test killed at its own cap makes the mutant read as `caught`, not `timeout`**, and
  a slow property test passes that cap on load alone. Search the run's `log/` for `TIMEOUT`, check that the test waits
  for what the mutant took away, and leave slow property tests out
  (`--cargo-test-arg=-E --cargo-test-arg='not test(compare::layout_test::)'` for `cmdr-viewer`): 36 of its mutants
  looked caught that way.
- **On Linux the copy lands in `/tmp`, which the index excludes**, so `cmdr-index`'s baseline fails. Use `--in-place` in
  a git worktree outside `/tmp`; it also keeps the build warm across runs.
- **Run it without root's permission bypass** (`setpriv --bounding-set -dac_override,-dac_read_search …`), or the
  unreadable-folder tests fail the baseline.
- **Code behind another `cfg` (Windows, wasm) isn't compiled**, so its mutants always survive. Leave them out of the
  score.

For a workspace crate, `-p <crate> --test-tool nextest --cargo-arg=--lib --cargo-test-arg=--fail-fast --timeout 90 -o
<dir outside the repo>` brings a mutant to 5–20 s (four cores, `-j 2`).

### `criterion` (benchmarks)

Three bench targets: `apps/desktop/src-tauri/benches/icon_benchmarks.rs` (icon fetching),
`crates/cmdr-index/benches/index_benchmarks.rs` (index enrichment, the IPC dir-stats read, and the dir-stats roll-up,
over a synthetic index DB built through the public `store` API), and
`crates/cmdr-operations/benches/transfer_benchmarks.rs` (the write engine's local copy, journaled copy, cross-volume
stream, delete walk, and scan preview; the case list is its module doc). Run one with
`cargo bench -p <package> --bench <name>`; add `-- --save-baseline <name>` to record a run and `-- --baseline <name>` to
diff the next one against it. Reports land in `target/criterion/`. No check runs them: they're for answering "did this
get slower", not for gating. Recorded index numbers, before and after the crate extraction, plus the method:
`docs/notes/index-extraction-baseline.md`.

A bench compiles against its crate as an EXTERNAL one, so it sees neither `#[cfg(test)]` items nor `pub(crate)` ones.
The `testing` Cargo feature widens the few scaffolding items a bench needs (in `cmdr-index`: the root-read-pool
installers in `indexing/read/enrichment.rs`, and `FileEntry` at the crate root; in `cmdr-operations`: the transfer
bench's door, `testing::bench`). ❌ Don't reach for `required-features` to enable it: `cargo clippy --all-targets`
silently SKIPS targets whose required features are off, and an unlinted, never-compiled benchmark rots. Instead the
package dev-depends on itself (`cmdr-index = { path = ".", features = ["testing", ...] }`), which turns the feature on
for every dev target and leaves it off for the lib and every shipped consumer. The workspace crates all do this. ❌ The
app doesn't: a self dev-dependency links a second copy of it into its test binary, where the two copies' Objective-C
classes collide (global, unmangled names; `ld` warns `duplicate symbol` and keeps one). The app has no `testing` feature
of its own and turns on each crate's `testing` through a direct dev-dependency instead
(`apps/desktop/src-tauri/Cargo.toml`).

## Frontend + Svelte

### `vitest` (test runner)

For TS, Svelte, and IPC contract tests. Run all: `pnpm check svelte-tests`. Run by name:
`cd apps/desktop && pnpm vitest run -t "<name>"`. Existing patterns: component tests in `*.test.ts` next to the source,
tier-3 a11y tests in `*.a11y.test.ts` (often one per directory covering several components, since the lane's cost is per
FILE: `docs/testing.md` § "What a test actually costs").

On a shared, busy host, `CMDR_TEST_WORKERS=4 pnpm check svelte-tests` caps desktop Vitest concurrency without changing
the suite or its deadlines. Unset, Vitest uses its normal worker count. Supply a positive integer.

Every component a test mounts is unmounted after that test (`src/test-setup.ts` wraps svelte's `mount` / `unmount`), so
a spec needn't clean up its own mounts, and one that does still works: unmounting what the cleanup already took down is
a no-op. Left mounted, a component's timers outlived the file and asked for a frame after happy-dom had removed its
globals (`ReferenceError: requestAnimationFrame is not defined`, an unhandled error that failed CI at random). The
cleanup can't reach work a component schedules from an `await` it never checks: after any `await` in a lifecycle hook,
bail out if the component is gone (`DeleteDialog.svelte`'s `destroyed` flag).

### `installIpcMock()`: IPC contract test harness

In `apps/desktop/src/lib/ipc/test-helpers.ts`. Thin wrapper around Tauri's `@tauri-apps/api/mocks::mockIPC`. Returns a
recorder with `calls: ReadonlyArray<{command, payload}>`, `mock(command, responder)`, `lastCall(command)`, and
`callCount(command)`. Use to pin the wire shape of `#[tauri::command]` boundaries: payload keys, positional-arg order,
typed-error variant discrimination. **Doesn't** simulate the Tauri permission gate (it patches
`__TAURI_INTERNALS__.invoke` upstream of the gate), so it can't catch permission-config drift. Use for destructive /
cross-window / multi-positional-arg commands; skip for thin getters.

### `installLayoutMock()`: a viewport for components that measure themselves

In `apps/desktop/src/lib/test-layout.ts`. happy-dom has no layout engine, so every `clientHeight` / `clientWidth` /
`offsetWidth` / `offsetHeight` reads back `0`. `installLayoutMock({ '<selector>': { clientHeight: 400 } })` hands those
four metrics a number for the elements a test names, leaves every other element reading the environment's own `0`, and
restores itself when the test finishes. The returned handle also drives change: `resize(selector, box)` updates the box
AND notifies the `ResizeObserver`s watching matching elements (which is how Svelte's `bind:clientHeight` family
re-reads), and `scroll(selector, top)` sets `scrollTop` before dispatching the `scroll` event the component listens for.

Reach for it whenever a component sizes itself from its container: both file-list views and the tab bar. Without it a
virtualized list computes a zero-row window and renders NOTHING, with no error — so a spec asserting "no Ext cell" or
"no hourglass" passes against an empty DOM. See `../testing.md` § "A component that measures itself, rendering nothing".

It supplies measurements, it doesn't compute them: `getBoundingClientRect`, `scrollHeight`, and everything else stay at
the environment's zeros, so pixel geometry (drag auto-scroll, hit-testing) still belongs in Playwright. What it does
give is faithful for the window math, because that math is unchanged — a 100 px surface over 20 px rows renders the same
five rows the app renders, and scrolling to 200 px lands on the same row through the same gutter correction.

The global `ResizeObserver` stub (`src/test-setup.ts`) is the same class, and stays silent for every spec that doesn't
call `resize()`: nothing measures anything here, so a resize can only come from a test.

### `mountFullList()` + the file-list mocks

In `apps/desktop/src/lib/file-explorer/views/test-full-list.ts` (mounting, entry fixtures) and `test-file-list-mocks.ts`
(the module stand-ins). `mountFullList({ entries })` gives a real `FullList` a measured surface, a `getFileRange` that
serves the `(start, count)` range it's asked for, and the twelve required props, then hands back `rowNames()` /
`hourglassRowNames()` / `layout` / `settle()`. The mock factories are spread into the spec's own `vi.mock` calls (the
only form Vitest hoists) and cover every export the listing path touches.

Both halves exist because `FullList`'s data path fails silently: `fetchVisibleRange` swallows every throw, so one
missing mock export or one absent numeric setting (`NaN` fetch range) empties the list with no complaint. ⚠️ The mocks
file must not import a component — a `vi.mock` factory reaching back into a module the component imports deadlocks the
run.

### `assertFocusModel()`: the screen-reader focus contract

In `apps/desktop/src/lib/test-focus-model.ts`. For a composite widget that owns a cursor (a file list, a menu): focus is
inside the root, the focused element's `aria-activedescendant` resolves to exactly ONE element in the document, inside
it or `aria-owns`ed by it, with an `option` / `menuitem*` role and a non-empty accessible name (from
`dom-accessibility-api`), and every live region the caller names already exists. `focusMayBeContainer` accepts the
explorer's fallback, the container holding focus when the focused pane shows no list. The E2E twin,
`expectFocusModel(page, selector, options)` in `apps/desktop/test/e2e-playwright/helpers/focus-model.ts`, bundles the
same module with Vite and runs it in the real webview, so happy-dom and WKWebView are held to one contract.

### `eventually()` and `pastPendingFrames()`: waiting for what lands a frame late

In `apps/desktop/src/lib/test-frames.ts`, with the reader's flavors (`untilSpoken`, `pressAndHear`) in `test-vsr.ts`.
The deferred active descendant and `LiveAnnouncer` land through `afterNextFrame`: a frame, or a 100 ms fallback.
`eventually` retries an assertion on the real thing, for anything that should appear. `pastPendingFrames` is for
checking something did NOT land: it asks `afterNextFrame` itself, so its turn comes after every landing already
scheduled, however late. ❌ Don't sleep past the fallback instead: a stall eats the margin, and an absence assertion
then passes without checking.

### `stryker-mutator` (mutation testing for TS)

Not in package.json: install ad-hoc: `pnpm add -D -w @stryker-mutator/core @stryker-mutator/typescript-checker`. Fast on
a single file (~12 s on a 600-line module) but choppy on the full Svelte/Tauri project. Sharp config edges. Use for
numeric / pure-TS modules only; **don't** attempt on `.svelte` files. Pattern to copy: how it ran on
`apps/desktop/src/lib/.../scan-throughput.ts` during the Step 7 push.

## End-to-end

### Playwright (E2E suite)

`apps/desktop/test/e2e-playwright/`. Runs against the real Tauri binary built with the `playwright-e2e` feature. Three
sharded workers on macOS (one MTP-only + two non-MTP). Run: `pnpm check desktop-e2e-playwright`. See
`apps/desktop/test/e2e-playwright/CLAUDE.md` for the full docs.

### `pollUntil`: condition-based wait

In `apps/desktop/test/e2e-playwright/helpers.ts`. The condition-based wait for the E2E suite. Polls a condition every
50ms (default) until it returns true or times out. The rules for how to wait (never `await sleep(N)`, never a bare
`await pollUntil(...)` whose timeout is silently discarded) live in `../testing.md` § Anti-patterns; the
`cmdr/no-arbitrary-sleep-in-e2e` and `bare-poll` checks enforce them.

```ts
await pollUntil(tauriPage, async () => tauriPage.isVisible('.error-pane'), 5000)
```

### `emitBackendEvent`: drive UI that reacts to a backend event

In `apps/desktop/test/e2e-playwright/helpers/core.ts`. Emits a Tauri event into the running app in the shape the Rust
side emits it: `emitBackendEvent(tauriPage, 'index-phase-changed', { volumeId, phase: 'scanning' })`. Tauri's event
plugin broadcasts an emit to every listener including the webview it came from, so the frontend's `listen()` receives it
exactly as it receives the backend's own. `dispatchMenuCommand` is one line on top of it.

Reach for it whenever the UI under test reacts to something the backend announces (indexing phases, walked branches,
freshness, aggregation progress) and reproducing that for real would mean racing the work. The event name and payload
come from `src/lib/ipc/bindings.ts`, both generated from Rust, so a renamed event or a changed field surfaces as the
spec going red instead of silent drift — which is most of what such a spec is for, since the state machine behind the UI
is already unit-tested.

Two rules, both in the helper's doc comment: only for events **nothing in Rust listens to** (these are one-way
announcements; emitting one the backend consumes would drive real work from a test), and **undo it before the test
ends** — the app is shared by every spec in the shard, so emit the terminal event and prefer a synthetic id nothing real
can claim. Worked example: `indexing-status-corner.spec.ts`.

### `dispatchMenuCommand`: bypass keyboard simulation

In `apps/desktop/test/e2e-playwright/helpers.ts`. Triggers a registry command directly via the `execute-command` Tauri
event, mimicking what the OS native menu accelerator does in production. Use for menu-bound shortcuts (F2/F5/F6/F7/F8,
⌘C/X/V) when the test cares about the resulting dialog, not the keyboard pathway. Synthetic `keyboard.press('F5')` races
against handler attachment under parallel-shard load; this path doesn't.

### Virtual MTP device

Feature flag `virtual-mtp`. Pure-Rust MTP device backed by `/tmp/cmdr-mtp-e2e-fixtures-<pid>/` under the checker (the
bare path is the manual-dev default; see `virtual-mtp.md` § "Custom backing dir"). Lets MTP tests run without real
hardware. Helpers in `apps/desktop/test/e2e-shared/mtp-fixtures.ts` and `mcp-client.ts`. In `beforeEach`, pause the
watcher (`pause_virtual_mtp_watcher`), recreate fixtures, then sync the object tree with `rescan_virtual_mtp`. The
watcher stays PAUSED for the test body so late FSEvents from the wipe+recreate can't remove freshly rescanned handles;
only the one test that verifies the live-watch pipeline resumes it. See `src-tauri/src/mtp/DETAILS.md` § "Virtual device
watcher in E2E".

The same device is available in a normal dev session via `CMDR_VIRTUAL_MTP=1 pnpm dev` — see `virtual-mtp.md` for the
dev workflow.

### Docker SMB containers

14 Samba containers for SMB integration tests. Start with `apps/desktop/test/smb-servers/start.sh`. macOS skips SMB E2E
entirely (mount requires permissions a headless run can't grant); Linux uses GVFS mounts. The 50-share and unicode share
tests have a known GVFS race in Docker (the `UDisks2VolumeMonitor` warning, see `gio mount` failures); they flake
~10-20% of the time. Treated as a pre-existing environmental issue, not the test's fault.

**The stack is shared machine-wide.** Concurrent SMB-touching runs across git worktrees (two `check.sh` invocations, or
a `check.sh` plus a manual `start.sh`) now coexist: every bring-up and teardown routes through a Go lease helper
(`scripts/check/stacklease`) that refcounts holders and downs the stack only when the last one leaves. So a sibling
worktree's teardown no longer kills your live suite. If a leaked lease keeps the stack up after everything's idle, check
state with `(cd scripts/check && go run ./stack-lease status)` and force it down with
`rm -rf /tmp/cmdr-smb-leases && apps/desktop/test/smb-servers/stop.sh`. See `apps/desktop/test/smb-servers/README.md` §
"Shared stack across worktrees" for the full model. The SFTP (`apps/desktop/test/sftp-servers/`, ports 12480+) and
WebDAV (`apps/desktop/test/webdav-servers/`, ports 13480+, Apache `mod_dav` with one Basic and one Digest-only service,
plus a real Nextcloud outside the default lane) stacks lease the same way under their own `/tmp/cmdr-<stack>.lock` +
`/tmp/cmdr-<stack>-leases` namespaces. `CMDR_WEBDAV_TEST_URL` points the whole WebDAV suite at a server of your own
instead; the fixture README has the variables and which cells opt out. The S3 stack (`apps/desktop/test/s3-servers/`,
ports 14480+, VersityGW plus Garage, which ignores conditional writes) leases the same way, and its README records what
each server answered for every call the backend makes. The NFS stack (`apps/desktop/test/nfs-servers/`, ports 15480+,
the Linux kernel's own NFS server in a privileged container) leases the same way; its README says why `/secure` is
reachable only from a Linux host.

### MCP servers (for ad-hoc exploration during test writing)

When the dev server is running (`pnpm dev` at repo root):

- **cmdr** MCP server: high-level: navigation, file ops, search, dialogs, state inspection
- **tauri** MCP bridge: low-level: screenshots, DOM inspection, JS execution, IPC calls

Both bind `127.0.0.1` only on ephemeral ports per instance. External clients read the actual port from
`<CMDR_DATA_DIR>/mcp.port` and `<CMDR_DATA_DIR>/tauri-mcp.port`. See `docs/tooling/mcp.md` and
`docs/tooling/instance-isolation.md`. Use this to verify expected behavior empirically before writing a test. Don't
leave the dev server running after; stop it when done.

## Linters / static checks

### `cmdr/no-arbitrary-sleep-in-e2e` (ESLint)

In `apps/desktop/eslint-plugins/no-arbitrary-sleep-in-e2e.js`. Flags `await sleep(N)` in `*.spec.ts` files. Opt out with
`// eslint-disable-next-line cmdr/no-arbitrary-sleep-in-e2e -- <reason>` only when a genuine fixed wait is needed (e.g.,
file-watcher debounce settling). Mirrors the `pollUntil`-first rule from `../testing.md`.

### `cmdr/no-raw-tauri-invoke` (ESLint)

Bans `invoke('command_name', …)` outside `src/lib/ipc/`. Use the typed `commands.commandName(args)` instead.

### `cmdr/no-error-string-match` (ESLint) + `error-string-match` (Rust check)

Ban substring-matching against error/state semantics. Use typed enum variants. See AGENTS.md "No string-matching error
or state classification".

### `custom/no-isolated-tests` (ESLint)

Ensures test files actually exercise the source they sit next to (not just isolated assertions on inlined logic).

### `bindings-fresh` (Rust check)

Verifies the committed `bindings.ts` matches what `pnpm bindings:regen` would produce. Catches forgotten regenerations
after `#[tauri::command]` surface changes. Local runs regenerate in place; CI runs it in the Linux and macOS lanes. Both
write the same file: `apps/desktop/src/lib/ipc/DETAILS.md` § "The same file on every OS".

## Test data

### E2E fixtures

`apps/desktop/test/e2e-shared/fixtures.ts` creates a deterministic directory tree at `/tmp/cmdr-e2e-<timestamp>/` with
small text files, hidden files, a sub-directory, and ~170 MB of bulk `.dat` files for transfer tests. Each shard gets
its own timestamped path (auto-collision-safe). `recreateFixtures()` does a lightweight per-test reset that preserves
the bulk `.dat` files.

### MTP fixtures

`apps/desktop/test/e2e-shared/mtp-fixtures.ts` populates the virtual MTP device's backing dir. Use
`recreateMtpFixtures()` for cleanup, bracketed by `pause_virtual_mtp_watcher` before and `rescan_virtual_mtp` after so
the watcher stays paused and can't race the reset (see the "Virtual MTP device" section above).

## Process tooling

### `pnpm check` (the checker)

The single entry point for all linters, formatters, type checkers, and test runners. It delegates to `scripts/check.sh`;
use `pnpm check --help` for the full option list. Always use it instead of raw `cargo`, `pnpm vitest`, `eslint`, etc.
Its output is concise and CI-aligned: a check whose output runs past ~40 lines prints its first and last lines plus a
path to the full text under `~/.local/share/check-runner/cmdr/output/` (read that file, or rerun with `-v` for
everything). Per-check: `pnpm check <name>`. By group: `pnpm check rust` / `svelte`. Plain `pnpm check` runs what your
branch can affect; `--all` runs everything. Fast pre-commit lane (~9 s, curated): `--fast`. Slow checks (E2E, Docker):
`--include-slow` adds the ones your branch can affect, `--only-slow` runs them all. See `AGENTS.md` § Checker script for
when to run which.
