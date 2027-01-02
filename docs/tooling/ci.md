# CI

How the GitHub workflows fit together, and the invariants that keep them honest. The workflows live in
`.github/workflows/`; the checks they run live in `scripts/check/` (see `scripts/check/CLAUDE.md`).

## Workflow inventory

| Workflow                      | Trigger                                  | What it does                                                                                         |
| ----------------------------- | ---------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| `ci.yml`                      | PRs, pushes to main, nightly, manual     | Main suite: change detection, one `uses:` job per lane (§ Lane files), the deploy, and `CI OK`       |
| `<lane>-lane.yml`             | Called by `ci.yml`                       | One lane's steps each: `rust`, `rust-fixtures`, `macos`, `windows`, `svelte`, `e2e-linux`, and so on |
| `windows-lane.yml`            | Called by `ci.yml`, manual               | Required on PR runs that touch Rust: Windows clippy and the Rust suites (native MSVC). § Windows     |
| `e2e-windows-lane.yml`        | Called by `ci.yml`, manual               | Non-blocking Playwright smoke of the real app on `windows-latest`. § Windows E2E smoke               |
| `ci-upkeep.yml`               | CI finished on a `main` push             | Warms `main`'s build caches, then drops superseded ones. § CI upkeep                                 |
| `slow-checks.yml`             | Nightly (3 AM UTC), manual               | osv-scanner, cargo-deny/udeps, govulncheck, website Docker build, 30-min SMB soak                    |
| `advisories.yml`              | Daily (4:17 AM UTC), manual              | osv-scanner (every lockfile) and cargo-deny (no compile): new advisories surface in a day            |
| `deploy-api-server.yml`       | Push to main touching `apps/api-server`  | Deploys the Cloudflare Worker.                                                                       |
| `deploy-dashboard.yml`        | Push to main touching the dashboard      | Builds and deploys the analytics dashboard to Cloudflare Workers.                                    |
| `release.yml`                 | `v*` tags                                | Only calls `release-pipeline.yml` (so attestations name the reusable workflow as signer).            |
| `release-pipeline.yml`        | Called by `release.yml`                  | Builds, signs, and publishes the app, and the site's browser demo. `docs/guides/releasing.md`        |
| `windows-store-package.yml`   | MSIX packaging PRs, weekly, manual       | Builds the Store's MSIX as an artifact, publishes nothing. `docs/guides/releasing.md`                |
| `scorecard.yml`               | Push to main, weekly, rule edits         | OpenSSF Scorecard: publishes the score (README badge) and SARIF to code scanning. § below            |
| `codeql.yml`                  | PRs, push to main, weekly, manual        | CodeQL (Actions, JS/TS, Rust); a high or critical finding fails it and blocks releases. § below      |
| `gradle-wrapper.yml`          | Push to main, wrapper PRs, weekly        | Checks the IntelliJ plugin's `gradle-wrapper.jar` against Gradle's published checksums. § Scorecard  |
| `sensitive-path-approval.yml` | David approves a PR                      | Reruns `CI OK` where the sensitive-path gate waited for that approval. § Branch protection           |
| `cla.yml`                     | Fork PRs, PR comments, every 10 min      | Checks and records `CLA.md` signatures. `docs/guides/handling-prs.md` § The CLA                      |
| `renovate-finisher.yml`       | Renovate's push to `renovate/**`         | Finishes the head Renovate just pushed (push only, so the run stays in that branch's cache).         |
| `renovate-finisher-sweep.yml` | Daily (6:41 AM UTC), manual              | Ticks rebase/retry on red Renovate PRs, so the fresh push gets finished. Runs no repo code.          |
| `renovate-finisher-run.yml`   | Called by `renovate-finisher.yml`        | Regenerates the notices, fuzz lock, and formatting; commits them signed. `update-dependencies.md`    |
| `renovate-merge.yml`          | A check or status lands on a Renovate PR | Merges a green Renovate PR at once, as the finisher App. Runs no repo code. `update-dependencies.md` |

`deny.toml`'s `[graph] targets` includes `x86_64-pc-windows-msvc` (since the Store channel's prep, task 53a of the
Windows port), so `cargo deny` in `advisories.yml`, the nightly `slow-checks.yml`, and a local `pnpm check cargo-deny`
also vets crates only the Windows build links. A Windows-only advisory can therefore fail the nightly and block
landings, like any other; answer it as a real finding (upgrade, or an `ignore` with a reason) and keep the triple.

`slow-checks.yml` also runs the long fuzz job (18 minutes per target, findings uploaded as `fuzz-artifacts`;
`fuzz/DETAILS.md` § "Running and reproducing"), the write engine's generated-sequences target in two jobs of its own (§
Slow checks cadence), Miri, property mutants, the pre-release gates, and the Mac app's size budget
(`scripts/mac-app-size/CLAUDE.md`). Kani and Shuttle run on the landing path instead, as jobs of the Rust lane (§ Slow
checks cadence). `ci.yml`'s `Full run (run_all)` job runs only on a `run_all` dispatch: the release's CI gate matches it
by name to prove a run was full, so renaming it breaks releases (`docs/guides/releasing.md` § The CI gate).

The website deploy is a job inside `ci.yml` (gated on the website checks passing), NOT a standalone workflow. There used
to be a standalone `deploy-website.yml` on the same path filters; it deployed a second time per push and didn't wait for
checks, so it could deploy a broken site. Don't reintroduce it.

## Change detection (`ci.yml`'s `changes` job)

`dorny/paths-filter` computes one output per lane (`rust`, `rust-fixtures`, `rust-macos`, `svelte`, `desktop`,
`website`) and per light-lane section (`scripts`, `api-server`, `dashboard`, `termbase`, `changelog`, `scorecard`); each
lane gates on its output, and `workflow_dispatch` with `run_all` bypasses all gates. The three Rust lanes share their
inputs through the `rust-inputs` YAML anchor, which dorny expands.

Rules the filter block follows (comments in `ci.yml` restate these next to the filters):

- **A filter covers every path its job's checks read**, not just the app dir. The `rust` filter includes
  `apps/desktop/test/smb-servers/` because the SMB integration tests run against those containers; the `svelte` filter
  includes `apps/desktop/eslint-plugins/` and `test/e2e-shared/` because ESLint and Vitest cover them; the `desktop`
  filter (gating the Linux E2E job, which builds the whole app) includes the Rust workspace inputs. The root
  `eslint-plugins/` (custom rules every app's ESLint config imports) is in the `svelte`, `website`, `api-server`, and
  `dashboard` filters for the same reason.
- **Each lane's filter lists its own lane file and the composite actions it uses**, and no other lane's file, so an edit
  to one lane's steps reruns that lane alone (§ Lane files).
- **`.mise.toml` and `.github/workflows/ci.yml` are in every filter**: a toolchain bump or an edit to the orchestration
  can change any job's behavior, so everything reruns.
- **The check runner (`scripts/check/**`, `scripts/check.sh`) is in every filter whose lane runs checks through it**
  (the Rust lanes, `svelte`, `website`, `api-server`, `dashboard`, and `scripts`), minus its `_test.go` files, which
  change no lane's behavior and run in the light lane's Go section. So a runner edit reruns those lanes; lane markers
  hash the runner too.
- **`pnpm-lock.yaml` is in every Node-based filter** so lockfile-only bumps (`pnpm dedupe`, transitive updates) still
  run the affected apps' checks.
- **A filter that gates one light-lane check carries that check's whole fingerprint** (`termbase`, `changelog`,
  `scorecard`): its `Inputs`, `GlobalInputs`, and the runner files its `Run` reaches. `scorecard` is the one deliberate
  narrowing (§ The light lane).
- **`rust`, `svelte`, `desktop`, and `scripts` skip `CLAUDE.md` and `DETAILS.md`**
  (`predicate-quantifier: some-with-excludes` plus `!` patterns), so an agent-docs edit no longer runs the half-hour
  macOS lane. Their jobs never read those files; every docs check, and `analytics-event-catalog` (the one check that
  reads a `DETAILS.md`), runs in the light lane on every change. Other `.md` files stay in: the agent prompts and
  `CHANGELOG.md` compile into the app.

The `ci-coverage` check (below) validates that every concrete path in the filter block exists, so a renamed config file
can't silently rot a filter again (this happened: the filter watched `vite.config.ts` long after the file became
`vite.config.js`), and enforces the lane-file and gated-check rules.

### Lane markers (skip a lane whose exact inputs already passed)

A filter compares the PR's whole delta against `main`, so a docs fix pushed onto a green Rust branch reruns every Rust
lane. `scripts/lane-markers/` hashes each lane's exact inputs (its filters' matches at the commit, its workflow and
local actions, the toolchain pins, the check runner); a lane that passes saves a `lane-green-<lane>-<hash>` Actions
cache entry, a later PR run that finds it in a trusted scope (`main`'s, any same-repo, human-authored PR's, or a tagged
release branch's that only David's dispatches ran on; never a fork's or a bot's) skips the lane, and `CI OK` re-proves
every such skip. Pushes, dispatches, and `run_all` ignore markers; a verified land push copies the landed PR's markers
for its own lane hashes into `main`'s scope. A light run saves markers for the lanes it runs (the hosted Rust lanes and
the light lane included), so a land run on the same inputs skips them; it doesn't run macOS or E2E, so the first land
run pays those two (§ Light runs and land runs). Trust argument, store choice, the one risk (a filter missing an input)
and its guards, and the per-lane wiring: `scripts/lane-markers/DETAILS.md`.

All eight lanes are wired (`desktop-rust`, `desktop-rust-fixtures`, `desktop-rust-macos`, `desktop-rust-windows`,
`desktop-svelte`, `desktop-e2e-linux`, `website`, `light`). In `ci.yml`: `changes` plans (`lanes` output), touches each
marker it trusted in `main`'s or its own scope (`.github/actions/touch-lane-markers`, so LRU eviction doesn't take it
before `CI OK` looks again, #1368), and copies the rest into its own scope (`.github/actions/attest-lane-markers`), each
lane's `if:` adds `!fromJSON(needs.changes.outputs.lanes)['<id>'].verified` and passes its `.key` as `marker-key`,
`e2e-base-image` follows the E2E lane's verdict, and `CI OK` runs `lane-markers verify` after its jq gate. In each lane
file, the `lane-marker` action saves the key in a `marker` job that `needs` every other job of the lane, so one green
job can't vouch for another. macOS's `finder-extension` and the website lane's `demo-suite` run only on demand, so their
`marker` takes a skip only when the job wasn't asked for. The Rust lane's `wasm` always runs and skips only its own
build steps (§ Browser engines for wasm).

A PR run hashes `refs/pull/N/merge`, the PR merged with the current `main`. So a follow-up push skips a lane only while
`main` hasn't moved any of that lane's inputs since the run that passed; a land that touched them makes a new tree and
the lane runs again, as it should (PR #968, 2026-11-05: a docs push that also caught the branch up with `main` reran
every lane, since `main` had moved crates, the app, and `trust-mdm.ts`).

### Rust test scope in the Rust lanes

On a pull request, `desktop-rust`, `desktop-rust-fixtures`, `desktop-rust-macos`, and `desktop-rust-windows` run the
`rust-test-scope` action after building the check tool: it measures the change against the merge commit's first parent
(the checkout fetches two commits) and exports `CMDR_RUST_TEST_SCOPE`, so the suite runs only the crates the change can
affect plus their dependents (a `cmdr-update-trust` edit ran 5,918 of 13,932 tests, the Linux test step 259 s → 127 s;
the fixtures lane barely moved, since `cmdr` is in nearly every scope and its build dominates; PR #969, 2026-11-05). A
push, a dispatch, and `run_all` never set it and test everything. Every uncertainty widens to `all`, and so do a
manifest, `Cargo.lock`, `.config/nextest.toml`, and the runner's own Go files; a tightened allowlist of a check doesn't.
How the scope is computed and why it's safe: `scripts/check/checks/DETAILS.md` § "The Rust test scope". Its tests keep
the Rust lane filters and the scope's rule table in step (every path the scope says a test reads starts a Rust lane).

### The app's second copy

The Linux jobs that build the workspace's tests run `scripts/check/leave-out-app-targets.sh Cmdr examples` right before
the build. In the job's throwaway checkout it marks the app's executable `test = false` and turns the app's examples
off, so cargo compiles the app crate once, as its test build, and not a second time as a plain library.

- **Both halves are needed**: the executable's test build and an example each depend on the plain library, so leaving
  out one alone saves its link and keeps the second compile (cargo's unit graph, 2026-12-24).
- **So is `doctest = false` on the app's `[lib]`**, in the committed manifest: with doctests on, `cargo test --no-run`
  (which nextest builds through) compiles the plain library too, whatever the script leaves out, and nextest never runs
  one. `leave_out_app_targets_test.go` holds the line in place. It also spares the Windows `crates` shard the app
  (cargo's unit graph, 1.100.1, 2026-12-25).
- **Why it matters beyond time: memory.** A `ubuntu-latest` runner has 16 GB plus ~3 GB of swap, and one that runs out
  ends with "The runner has received a shutdown signal" and no other trace. The build's processes peaked at 15.9 GiB
  with the second copy (`cmdr_lib`'s test build, `cmdr-operations`' test build, and the plain `cmdr_lib` side by side)
  and at 12.5 to 12.8 without it, in 120 to 126 s against 145 (arm64 Linux container, four cores, lld, no incremental
  files, dependencies warm, rustc 1.100.1, 2026-12-25). What's left is two compilers, up to ~8.4 and ~5.5 GiB, whose
  peaks can still meet at ~14.
- **The safety net is swap**: `.github/actions/free-disk-if-small` adds 8 GB on every runner it runs on. With 14 GiB of
  memory and 3 GB of swap, the old build passed in 160 s against 145, where it ran out without any (same setup).
- **The build still takes a runner down now and then**: the job hangs in its compile, its time limit ends it, and no log
  is left. Three of about 30 runs on 2026-12-31, one of them with nothing but the compile running, so memory is the
  likely cause, not a proven one. The fixture jobs therefore build before their servers start ("Build the test binaries"
  in `rust-fixtures-lane.yml`), and the Nextcloud one leaves the app out whole.
- **No gain for memory**: `debug = 0` (12.8 GiB), two or three cargo jobs (13.4 and 14.0 GiB, in 195 and 140 s), and 64
  codegen units (13.8 GiB, 174 s). The linker isn't in the peak: lld takes 1.6 GiB, after it (same runs).
- **What it saves**: 9.7 CPU minutes against 12.1 to rebuild after an edit in the app crate, 5.2 minutes against 6.6
  (four cores, two compilers at a time, no incremental files, one try each, 2026-12-24).
- **What's lost**: no test. The executable holds none, and the script fails once its `main.rs` has a test or a module of
  its own. Cargo never runs an example's tests unless the manifest asks, and such an `[[example]]` stays in. clippy
  (`--all-targets`) still checks both targets.
- **A renamed target is red**: the script fails when it can't find the name (`leave_out_app_targets_test.go` beside it).
- **The committed `Cargo.toml` keeps the executable's test build**: the macOS lane reads it for the framework floor
  (`DesktopTestBinary` in `scripts/check/checks/rust-test-build.go`), and so does that flag on a Mac.
- **The Windows shards call the same script** (§ Windows lane), with other targets.
- ❗ **The step comes after the cache restore and the Rust test scope**: rust-cache hashes the app's manifest into its
  key, so an earlier edit would miss the exact entry, and the scope would read it as a manifest change and run every
  crate. `ci-upkeep.yml`'s warm job needs no such step, since an entry holds dependencies only.

### Browser engines for wasm

`rust-lane.yml`'s `wasm` job builds the browser demo's engines for `wasm32` (`desktop-rust-demo-wasm`, with its Node
smoke run and golden traces, and `desktop-rust-viewer-wasm`) whenever the change can reach them. On a pull request it
runs the same `rust-test-scope` action and builds each engine whose package (`cmdr-demo`, `cmdr-viewer`) is in the
scope, or both on `all`; a push, a dispatch, and the nightly (`build-wasm`) build both. The scope is the changed crates
plus every member depending on them over every edge kind and target, read from `cargo metadata`, so it's a superset of
the engine's real wasm closure with no path list to drift. The job always runs (about a minute of setup) and skips its
build steps when neither engine is reached, so the lane's `marker` requires it green.

- **Why**: the `rust` filter starts this lane on any `crates/**` change, but the job used to run on the nightly only,
  and the website lane's `website-demo` filter watches only the demo's own sources. PR #1329 (`2e5a98eee3`) made
  `cmdr-operations` call the native-only trash seam from `rollback.rs`, its land run was green, and the wasm break first
  showed in another branch's demo build (run 44947772760, 2026-11-21).

## The registry ↔ CI contract (`ci-coverage`)

CI runs checks by explicit name (`--check <id>`), which means two failure modes are silent: a check added to the
registry but never wired into a workflow simply never runs in CI, and a check renamed in the registry breaks the
workflow that still invokes the old name — but only when that workflow next runs (for `slow-checks.yml`, up to a day
later). Both happened before this guard existed: a dozen checks ran nowhere, and the `eslint-typecheck` split left
`slow-checks.yml` invoking a name the tool rejects.

Some checks legitimately can't run in CI; they carry a `NotInCI` reason instead of a workflow step. A check that needs
macOS goes in the macOS lane rather than out of CI: `bindings-fresh` once sat out as a macOS-only check after that lane
existed, and stale bindings landed unseen (§ macOS lane). The Playwright E2E suite needs a macOS window server.

`ci-coverage` (in the light lane and the `--fast` lane) enforces:

1. Every `--check <name>` in any workflow resolves to a registry ID or nickname. Only lines that mention `scripts/check`
   count, so a multi-check step keeps its comma list on the invoking line.
2. Every registry check is referenced by some workflow, or carries a `NotInCI` reason on its `CheckDefinition` (see
   `scripts/check/checks/DETAILS.md` § Field semantics). A reason on a check that IS referenced fails too, so excuses
   can't go stale.
3. Every concrete path in `ci.yml`'s filter block exists (glob entries are checked via their static directory prefix).
4. Every static path prefix in a registry check's `Inputs` (and in `GlobalInputs`, which now names the runner core file
   by file) exists. A dead `Inputs` glob would silently make the input-fingerprint cache skip a check whose real
   (renamed) sources changed. Same robust file-existence shape as rule 3; it deliberately does NOT reconcile `Inputs`
   against the per-app filter sets (the filter ↔ app ↔ check mapping isn't 1:1, so a strict reconciliation would be
   flaky). The cache's real correctness backstop is that `--ci` always runs fresh. See the input-fingerprint cache
   section in `scripts/check/CLAUDE.md`.
5. The `CI OK` gate sees every job and always reports (§ Branch protection).
6. Every filter a lane's caller reads (in its `if:` or `with:`) matches the lane file, every local composite action it
   uses (followed into nested actions), `ci.yml`, and `.mise.toml`; no filter names another lane's file outright; and
   every `*-lane.yml` has a caller, or triggers itself and declares no `workflow_call`
   (`scripts/check/checks/ci-lane-files.go`). A lane that declares `workflow_call` needs its caller whatever else it
   lists: a `workflow_dispatch` beside it runs the lane by hand, never on a PR. Before it, `macos-lane.yml` sat only in
   the `finder-extension` filter (which gates one step), and no filter watched `.github/actions/`, so an edit to the
   macOS lane's steps or to a composite action ran nothing that tested it.
7. Each filter in `ciFilterGatedChecks` covers its check's whole fingerprint, so gating a check that used to run on
   every change never skips a change it reads. That's the light lane's sections (`scripts`, `api-server`, `dashboard`)
   and its three slow hygiene checks. Deliberate narrowings sit in `ciFilterNarrowedInputs` (one pattern) and
   `ciFilterNarrowedChecks` (`scripts-go-tests`, whose tests read the whole tree) with a reason.
8. Every path-filtered lane's filters (all that its caller reads, which is exactly what its lane marker hashes) cover
   the fingerprint of every `--check` its lane file runs, plus what the lane runs outside the runner (`pnpm install`,
   `e2e-linux.sh`: `laneExtraInputs`), in `scripts/check/checks/ci-lane-check-inputs.go`. Without it a lane skipped on a
   change to a file only its checks read, and a lane marker vouched for a tree whose `clippy.toml`, `deny.toml`, or
   `knip.json` it never saw (the CI gate review of 2026-11-05, F1). Narrowings would go in `laneCheckNarrowedInputs`,
   which is empty: each one is a place a marker vouches for a tree it didn't see.

9. A lane file that triggers itself instead of being called (none today; `windows-lane.yml` was one until it joined the
   gate) holds its `push.paths` to rule 6 and 8's contract: the lane file, its local actions, `.mise.toml`, and every
   input of every check it runs (`scripts/check/checks/ci-standalone-lanes.go`). Its paths are its only filter.
10. Every check the light lane runs on every change and that reads a file of the docs-only class is in
    `scripts/check-docs.sh`, or in `docsOnlySkippedChecks` with a reason (`scripts/check/checks/ci-docs-only.go`): on a
    docs-only PR nothing else runs (§ The docs-only fast path).

Practical consequence: **when you add a check, CI fails until you either add a workflow step for it or set `NotInCI`
with a reason.** When you rename one, CI fails until every workflow catches up. That's the point.

## Lane files

Each lane's steps live in a reusable workflow of its own (`rust-lane.yml`, `rust-fixtures-lane.yml`, `macos-lane.yml`,
`windows-lane.yml`, `svelte-lane.yml`, `e2e-linux-lane.yml`, `website-lane.yml`, `light-lane.yml`), and `ci.yml` keeps
the triggers, `changes`, one `uses:` job per lane, the base-image, publish, and deploy jobs, and `CI OK`. About a third
of PR runs touched `ci.yml` (40 runs to 2026-11-04), and with every lane's steps in it, each such edit ran every lane:
~2 runner-hours, the macOS lane's 34 min among them. Now an edit to one lane file reruns that lane, and editing `ci.yml`
itself still reruns all.

- **The calling job keeps the lane's ID and `name:`**, so `CI OK`'s `needs`, the release gate, and `pnpm land`'s
  early-red matching (which reads a reusable workflow's jobs as `<caller name> / <job name>`) see the same lanes. A
  lane's result is its whole file's: one red job inside makes the caller `failure`.
- **What a caller can't do**: set `timeout-minutes` or `runs-on` (the lane's own jobs carry them), or pass its `env`
  down, so `rust-lane.yml`, whose `wasm` job saves a cache, sets `SAVE_RUST_CACHE` itself. Permissions only narrow: the
  caller grants what the lane's jobs may ask for (`pull-requests: read` for the light lane, `packages: read` for E2E).
- **`e2e-base-image` stays in `ci.yml`**: OpenSSF Scorecard waives a job's `packages: write` only in a workflow it
  recognizes as packaging, which `ci.yml` is (its `docker push`); in `e2e-linux-lane.yml` it was a new Token-Permissions
  finding (scorecard v5.5.0, `pnpm check scorecard`, 2026-11-05).
- **A lane file splits a long job across runners by handing artifacts between its own jobs** (artifacts are per run):
  the Svelte lane's four Vitest slices pass blob reports to `coverage`, the E2E lane's `build` passes the binary to four
  Playwright slices, and the website lane's `demo` passes the released demo bundle to `site`. § Critical path says what
  each split buys.
- **The website's Lighthouse run serves on a fixed port, 4322** (`apps/website/lighthouserc.cjs`), against the house
  rule of a random high port per dev service. Accepted: it runs alone inside the lane's container, where nothing else
  binds that port; a local `lhci` run collides only with another preview on 4322.

## The light lane

`light-lane.yml`, one job on `ubuntu-latest`: everything that needs no Rust and no browser, so a narrow PR (docs, Go,
API server, dashboard, CI config) pays setup once and takes one runner. It runs on every unverified PR and push (§
Landing doesn't re-run the suite), except a PR that changes no file. Every check step runs once setup is done, even
after another failed, so a red run lists every failure, like the four separate jobs it replaced did.

**No self-hosted runner.** A capped one on David's Hetzner box ran this lane briefly and was removed (2026-11-05): a
docs-only light job took 61 s there against 63 s hosted (throwaway PRs #971–#974), and the box ran one job at a time, so
three PRs pushed together queued behind each other. Hosted runners run them in parallel.

- **Repo hygiene, on every change**: the checks whose inputs no per-app filter can cover. `oxfmt` formats the whole
  monorepo (before hygiene ran on every change, a docs-only commit ran zero CI, so unformatted markdown could land on
  `main` and fail the next unrelated PR; locally the git hooks apply all three formatters: `docs/tooling/git-hooks.md`).
  Then `changelog-security`, the docs checks, the translator-guide and unused-key scans, the cross-app guards, and the
  workflow guards (`workflows-hardening`, `workflows-rustup`, `ci-coverage`: the files they scan are no app's
  territory). Grouped a few per step: one invocation runs its checks in parallel.
- **Per filter**: the Go checks (`scripts`, one invocation, so they overlap), the API server (`api-server`), and the
  dashboard (`dashboard`).
- **nilaway and Scorecard run in `go-tools`, a second job**, gated on `scripts` (nilaway), `scorecard` (Scorecard), or a
  full run, which takes the two slowest Go tools off the light job's critical path. It restores the check tool, the Go
  caches (nilaway's binary among them), and the scorecard binary, and saves nothing. nilaway fans out two modules at a
  time (`scripts/check/checks/DETAILS.md`).
- **Two gated hygiene checks, per filter** (each filter carries the check's fingerprint, `ci-coverage` rule 7):
  `desktop-i18n-catalogs` (~8 s, all 12 catalog checks in one Node pass) on `i18n`; `changelog-commit-links` on
  `changelog`, which alone needs history, so the lane fetches it (`git fetch --unshallow`) only then. `scorecard-local`
  on `scorecard` is the third, in `go-tools`.
- **Scorecard's trigger has two halves**, both decided in `changes`. Its file checks read workflows, Dockerfiles, the
  Renovate config, the license, security policy, and fuzz harness: the `scorecard` filter. But Binary-Artifacts and
  Pinned-Dependencies' shell half read EVERY file, by content (read in ossf/scorecard v5.5.0's source, 2026-11-05: its
  raw Binary-Artifacts check matches magic bytes or a binary extension, and its shell-download validator a shell
  extension or shebang), so on a PR the `delta` step (`lane-markers delta`) reads what the merge commit changes and runs
  Scorecard when a file, a deleted one or a rename's old path included, has a binary or shell extension, a Dockerfile or
  `.github/` path, a shebang, or a NUL in its first 1,024 bytes. A change it can't read runs it. A push or dispatch
  always runs it.

**It's gated like the other lanes, on a filter matching every path** (`light: ['**']`), so it runs on any change and
skips when nothing changed. That's a `pnpm land -record N` record (`docs/guides/handling-prs.md`): an `ours` merge that
changes no file, only ancestry, so the PR lists no files, every lane skips, `CI OK` passes on all-skipped lanes, and the
record lands in about a minute instead of waiting out a busy queue.

**It has a lane marker**, which hashes every tracked file (§ Lane markers): a land run on the tree a light run already
passed skips it.

**Its caches** (`.github/actions/light-cache`, shared with `warm-light-cache` so keys and paths match): `node_modules`
(every workspace's, keyed on the lockfile, `pnpm-workspace.yaml`, and `.mise.toml`; a hit skips `pnpm install`), the
built check tool (keyed on its non-test Go sources and the Go version; `light-docs-tools` holds it again, beside oxfmt,
for the docs-only fast path), the Go caches (module and build caches plus the Go checks' `go install`ed tools; restored
only when the Go checks run), and the scorecard binary (its ~2 min `go install`, an entry of its own: in a shared one, a
Go-only run's save, which held no scorecard, hit exactly on every later run, so scorecard was never cached; seen on the
probe PR #964, 2026-11-05). The lane only restores them; `warm-light-cache` is their one writer, on every `main` push.
`GOFLAGS=-count=1` keeps test results out of the Go build cache, so `go test` always runs for real. Two things keep
`light-go` small (it reached 1.6 GB, 4.5 GB unpacked, on 2026-11-05, measured by restoring it in a throwaway run):

- **The writer restores it without `fallback`**, so a new key's entry holds only what that commit's Go checks used. A
  prefix restore carried every older entry's modules and build cache forward into each new save.
- **Scorecard installs into Go caches of its own**, thrown away after: its `go install` pulled ~3 GB of modules and ~1.3
  GB of build cache into `light-go`, of which only the binary (in `light-scorecard`) is worth keeping.

A fresh `light-go` weighs ~0.23 GB (the Go checks run cold with empty caches, then tar+zstd like actions/cache: build
cache 92 MB, modules 106 MB, tools 35 MB; measured locally, 2026-11-05).

**The pnpm store** (`.github/actions/pnpm-store`): the Svelte lane, the website lane, the release's demo build, the
deploys, and `slow-checks` restore pnpm's store before `pnpm install`, at the path `pnpm store path` reports (pnpm 12
keeps it under `$XDG_DATA_HOME`; every job used to cache `~/.pnpm-store`, which didn't exist, so they cached nothing).
Exact keys only, saved from `main` only, and only by a whole-workspace install (the Svelte lane's `checks`, the
website's `site`, and `warm-light-cache`, which fills the host entry with `pnpm fetch`); the website's `site` job runs
in a container with another `HOME`, so it has an entry of its own (`-container-` in the key). Upkeep's cache prune keeps
one generation per family.

## The docs-only fast path

A PR that changes only inert docs gets `CI OK` in about 40 s: `changes` checks the docs itself, every lane skips, and
`CI OK` confirms the claim. Median 42 s from run creation (37–51 s, seven warm runs of throwaway PR #2159, 2026-12-22)
against 167 s through the light lane (19 runs, 2026-12-09 to 12-21). The recipe for making such an edit:
`docs/guides/docs-fix.md`.

- **The class** is an allowlist read from the outside: `ci.yml`'s `beyond-docs` filter matches every path but the listed
  docs, so a path nobody listed is never a doc. A PR is docs-only when each change is a new or edited plain file that
  neither `beyond-docs` nor any lane's filter (the light lane's catch-all aside) matches, and that Scorecard's content
  checks don't read (a shebang, a NUL). Decided in `docsOnly` (`scripts/lane-markers/delta.go`), pinned in
  `TestRealDocsOnlyClass`. In: `CLAUDE.md` and `DETAILS.md` files, the root `AGENTS.md`, `README.md`, and
  `CONTRIBUTING.md`, and the Markdown in `docs/` and its `business`, `guides`, `notes`, `specs`, and `tooling` folders.
- **Out, on purpose**: `docs/i18n/**` (the i18n checks read it), `CHANGELOG.md` (compiled into the app and shown on the
  site), website content, agent prompts, `docs/security.md` and `SECURITY.md` (Scorecard), docs in `apps/api-server` and
  `apps/analytics-dashboard` (their filters have no docs exception), and the two in `docs-with-readers`:
  `analytics/DETAILS.md` (`analytics-event-catalog` compares it with the Rust code) and `docs/cli-reference.md`
  (`cmdr-cli`'s tests compare it with the command). A deletion, a rename, or an odd file mode takes a PR out too: the
  website's trust source map names docs by path.
- **What runs**: `scripts/check-docs.sh --ci`, which formats and link-checks the docs. `ci-coverage` rule 10 fails when
  a check the light lane runs on every change reads a doc of the class and isn't in that script (or in
  `docsOnlySkippedChecks`, with why a doc edit can't break it).
- **Why it's safe to call it `CI OK` on a light run**: a light run holds back only the macOS and E2E lanes, and no file
  of the class turns those on, so a land run would check exactly the same. `CI OK` runs `lane-markers verify`, which
  reads the commit against its base again, re-decides the class, and wants `changes`' docs step to have passed
  (`verifyDocsOnly`); a claim it can't confirm is red.
- **Who gets it**: a person's PR from a branch of this repo. A fork's or a bot's takes the ordinary lanes. The class and
  the scripts behind it are outside the class, so a PR that touches them runs everything.
- **Why it's fast**: two jobs instead of four, and almost no setup. On a PR, `changes` checks out only `.github/`, the
  lane-markers tool, and the root files, with no other file's contents (~1 s against ~11 s, five runners, 2026-12-21),
  and so does `CI OK` on every event. A docs-only run then adds the Markdown (~2 s), and
  `.github/actions/docs-check-tools` restores the built check runner and oxfmt from one ~25 MB cache entry. Links to
  files the sparse checkout left out resolve through git's index (`ExistsInTree`).
- **What's left** is GitHub's: about 7 s to give each of the two jobs a runner. When the account's 20 jobs are taken,
  the run queues like any other.
- **No label**: `pnpm land` opens such a PR without `claude-created` and asks for no land run (`scripts/land/DETAILS.md`
  § Decision: a docs-only land skips the waits).

## When GitHub loses a checkout

`actions/checkout` tries its fetch three times within a minute. When GitHub's git side is down for longer, the job fails
having checked nothing: all 25 lost checkouts among the last 200 red runs fell between 19:56 and 20:07 UTC on
2026-12-18, most with `RPC failed` mid-pack (read 2026-12-22). So a retry has to wait minutes, and no step can share
one: a local composite action needs a checkout first, and the self-repository form (`uses: $/.github/actions/x`)
downloads the whole repo as an action, 11–13 s per job (three runs, 2026-12-21).

- **While landing**, `pnpm land` re-runs the lost jobs itself after 2, then 8 minutes (`scripts/land/checkout.go`). It
  finds them by the step name `Checkout code`, so every `actions/checkout` step in `ci.yml` and the lane files keeps it.
- **Any other run** (`main`, the nightly, a milestone push) needs a `gh run rerun <id> --failed` by hand. Automating it
  takes a `workflow_run` job with `actions: write`.

## Build caching

The Rust compile dominates CI time (a cold ~1000-crate Tauri tree is ~10-16 min). Four caches keep it down. Each has a
load-bearing companion step — **don't remove these without re-checking the cache; several of the failure modes are
silent** (a warning, not a red job):

- **`desktop-rust`** (per push): `Swatinem/rust-cache` (SHA-pinned; `workflows-hardening` requires the pin) caches
  `target/` + cargo registry/index/git deps, keyed on Cargo.lock + rustc. An unchanged-deps push recompiles only the
  `cmdr` crate (~16 → ~7 min). The entry is named by `shared-key: desktop-rust`, so every job of the Rust and fixtures
  lanes restores the one Linux Rust entry (clippy's check metadata, rustdoc's, and the test build's dependencies all sit
  in it), and only `warm-rust-cache` writes it. The big jobs reclaim disk only on a small runner, through the
  `free-disk-if-small` action (`.github/actions/`): it removes the unused preinstalled SDKs when `/` starts under 60 GB
  free, and logs the free space before and after. Most runners have a 145 GB root disk with 86 GB free at the start,
  where a cold run of each peaked at ~80 GB used (sampled every 5 s, PR #593, 2026-10-20) and an unconditional reclaim
  cost ~1.5 min for nothing. But the `ubuntu-latest` fleet isn't uniform: a runner with a 72 GB disk (`/dev/nvme0n1p1`,
  image 20261101.64.1) ran `cargo test --no-run` out of space mid-link (run 41839837176, 2026-11-04). Both jobs end on
  `df -h /`.
- **The `desktop-rust` entry stays lean two ways**, measured with cold builds of the cached set (clippy, rustdoc, test
  binaries) in a throwaway run, tar+zstd after dropping workspace artifacts as rust-cache does (runs 42024754473 and
  42028774426, 2026-11-05). The live entry was 2.7 GB (12 GB unpacked); a fresh one is ~1.7 GB, and ~1.1 GB without
  dependency debuginfo:
  - **Dependencies build without debuginfo**, for everyone: `[profile.dev.package."*"] debug = false` in the root
    `Cargo.toml`, so every lane and local build use the same profile. Dependency `.debug_*` sections were ~0.9 GB
    unpacked, mostly in proc-macro and cdylib `.so`s. Workspace crates keep their line tables, so a test's backtrace
    still names our files and lines. Locally, a cold `cargo build -p cmdr` went 12 GB -> 9.9 GB of `target/` and 440 s
    -> 366 s, and a warm rebuild after touching `cmdr-listing` 43 s -> 31 s (median of three; macOS arm64, a busy
    laptop, so the times are rough; 2026-11-05).
  - **`warm-rust-cache` builds a new key from a clean `target/`.** On a miss rust-cache restores the newest older entry,
    and its pre-save cleanup keeps every artifact of a dependency it still lists, whatever version or feature set built
    it, so stale builds rode along into each new save (three copies of `tauri-plugin-mcp-bridge`'s 338 MB staticlib, for
    one).
- **Each big entry has one writer, a `warm-*` job on `main`** (`ci-upkeep.yml`, § CI upkeep); the lanes restore and save
  nothing. When every PR saved its own ~1.7 GB entry, the repo sat at ~12 GB, LRU evicted entries within minutes, and
  nearly every PR run built cold (PR #593, 2026-10-20). One job per entry restores it with the lane's exact rust-cache
  inputs; on an exact hit it skips every build step (~1 min), on a miss it runs the lane's compiling checks from a clean
  `target/` and saves. Their rust-cache inputs and the steps before them must match the lane's: rust-cache hashes the
  rustc version and `CARGO*` / `RUST*` env into the key. The exception is `website-demo`, which the Rust lane's `wasm`
  job saves when it runs on `main` (`SAVE_RUST_CACHE`, a name rust-cache doesn't hash), also from a clean `target/`.
- **What a `Cargo.lock`, manifest, or profile change restores.** rust-cache's key is
  `<name>-<os>-<env hash>-<lock hash>`. The last part covers `Cargo.lock`, the member manifests, and every
  `rust-toolchain*` file. When no entry has the exact key, it falls back to the newest one with the same
  `<name>-<os>-<env hash>`, so such a change starts from the older entry: the registry, the tools in `~/.cargo/bin`, and
  every dependency the change didn't touch, since cargo's fingerprints decide what to rebuild. Stale artifacts ride
  along in that run's `target/` only, as nothing but a warm job saves, and those start clean (rust-cache's own pruning
  wouldn't do: it keeps every version of a dependency it still lists, and its week-old rule on a partial restore stops
  after one entry per folder, its `cleanup.ts` at v2.9.2). Only a compiler or `CARGO*` / `RUST*` env change moves the
  env hash, and then nothing restores: the artifacts would be useless anyway.
- **Every rust-cache step follows the `pinned-rust-toolchain` action** (`.github/actions/`). rust-cache hashes the rustc
  version of EVERY installed toolchain, and the runner image preinstalls its own `stable`. While GitHub rolls out a new
  image (days, after each Rust release), runners differ, so one job wrote two keys run by run: `e3a6d410` with the old
  stable next to the pin, `770ca156` without it (2026-10-22). Each flip restored a partial match, recompiled ~20 min,
  and saved another ~1.8 GB entry. The action installs the pin and uninstalls every other toolchain, so the key depends
  on `rust-toolchain.toml` alone. A new rust-cache step needs it too. ❗ The action also writes the root `Cargo.toml`'s
  `[profile*]` tables to `.git/rust-cache-key/rust-toolchain`: rust-cache never hashes the virtual root manifest, so
  without it a profile edit keeps every key, each hit rebuilds every dependency, and an exact hit never saves the fix. A
  file, ❌ never a `CARGO*` env var: that lands in the env hash, and when it did, an edit to a profile only the Windows
  smoke uses gave every Rust job "No cache found" (run 50973566967, 2026-12-22).
- **`desktop-e2e-linux`** (its `build` job; the test slices only take the binary): caches the Docker-side cargo +
  `target/` via host bind mounts (`/tmp/cmdr-docker-cache/*`), keyed on `Cargo.lock`, the root `Cargo.toml` (its
  profiles), and `rust-toolchain.toml`, with a restore-keys fallback. Separate from `desktop-rust` because the e2e
  binary builds a different feature set (`playwright-e2e,virtual-mtp,smb-e2e`) on another profile. The lane only
  restores it; `warm-e2e-linux-cache` writes it post-land, whenever the current key has no entry. Its cache `path`s and
  key must stay identical to the lane's. Without it no main-scoped entry existed and every new PR's first run built cold
  (4 of 9 PR runs on 2026-10-19, #557). It has no `restore-keys`, so a new key's entry starts empty: nothing prunes
  `target/` or the registry, so building on the older entry carried every stale artifact forward. Before the save it
  does two things:
  - **Reclaims the dirs' ownership.** The Docker build writes them as root and `tar` runs as the runner user, so without
    the `chown` the save fails as a warning, which is why this cache never persisted for months. If E2E ever builds cold
    again, check the save for "Permission denied".
  - **Drops our own crates' artifacts** (1.29 GB -> 0.92, run 51027457750, 2026-12-22). A checkout's sources are always
    newer than the entry, so cargo compiles them again whatever it holds.
- **`module-graphs`** (the Rust lane's `module-cycles` job): the crates' module graphs, so the job measures only the
  crates a change reaches. Each file is named by a hash of all its crate depends on, so an older entry can miss and
  never mislead. This one is saved by every green run, PRs included, under a key of its own: a whole set of graphs is
  ~0.1 MB compressed (1.7 MB unpacked, measured on a Mac's graphs, 2026-12-27), so the one-writer rule for big entries
  has nothing to protect here. A PR's first run starts from `main`'s newest entry, which mostly comes from the nightly,
  since a verified push skips the lane. How the graphs are keyed: `scripts/check/checks/DETAILS.md` § "The per-crate
  graph cache".
- **The E2E base image is not an Actions cache.** It lives in GitHub's container registry, tagged by the hash of
  `Dockerfile.base`. `changes` looks the tag up, the `e2e-base-image` job runs only when that didn't find it, and builds
  and pushes it if it's really missing, and `desktop-e2e-linux` pulls it. As a cache entry it was the LRU victim
  whenever the repo went over budget, and the test job then rebuilt it inside its own 40-min cap, which slow apt mirrors
  ran out (2026-10-22). `apps/desktop/test/e2e-linux/DETAILS.md` § "CI base image". (The E2E job has no "Free disk
  space" step: the runner's root disk is 145 GB with 107+ GB free, measured on 109 runs in October 2026, and the reclaim
  cost ~1.6 min a run, #557.)
- **The Linux apt install goes through the `tauri-linux-deps` action** (`.github/actions/`). On 2026-10-22 the plain
  install took up to 38.9 min (usually ~0.5) and ran `desktop-rust-fixtures` out of its 40-min cap. The Azure mirror
  crawled rather than stalled (~15 MB in 8 min), so a timeout plus a plain retry against it still failed. On 2026-11-11
  the runners reached neither mirror for about an hour, and every Linux Rust lane failed with the packages sitting in
  the cache, because `apt-get update` ran first (#1098). Every job that apt-installs a build dependency uses the action,
  including the ones that need only `libacl1-dev` (Kani, Shuttle, fuzz): one warm cache covers them all. The action, in
  order:
  - A cache of the ~64 MB of downloaded `.deb`s (`tauri-apt-<ImageOS>-<ImageVersion>-<hash of the action>`). A new exact
    miss falls back (`restore-keys`) to the newest entry for the same image, then the newest for the same OS, and the
    step re-saves what it used under the exact key. The OS-level fallback matters: GitHub runs several image versions at
    once (four `ubuntu26` ones on 2026-11-18), so a PR often lands on a version `main` never saved for, and on
    2026-11-18 three landings went cold to a mirror crawling at ~100 KB/s and failed. `warm-rust-cache` runs the action
    on every `main` push, even on a Rust cache hit, because a PR reads only its own and `main`'s caches.
  - Invalidation, so a cache never serves stale packages silently: the key changes with the runner image version and
    with any edit to the action (the package list lives there). A fallback entry from another image is only a candidate:
    the offline install below takes it only if apt resolves a complete, consistent set from those files against what the
    image has installed; a downgrade or a missing dependency fails resolution before `dpkg` runs, and the mirror path
    takes over. After a mirror install, `apt-get autoclean` drops the leftover versions the mirrors no longer list, so
    the re-saved entry holds this image's set.
  - With cached packages, `apt-get install` of the files by path with apt's sources hidden for that call: no
    `apt-get update`, no mirror, no network. Naming the files pins their versions, so it doesn't matter that the
    runner's package lists disagree with the cached packages (they did on `libsoup-3.0`, 2026-11-11). `--no-download`
    can't do this: apt counts a local file as a fetch and refuses (verified on the ubuntu26 runner image, apt 3,
    2026-11-11, run 43052969593). A `dpkg-query` check then confirms every listed package is installed, which catches a
    fallback entry from before a package joined the list.
  - With no cache, or if the cached set doesn't cover the list (a warning annotation says so): `apt-get update` plus a
    time-boxed download (4 min, then 8), with the second attempt cutting `/etc/apt/apt-mirrors.txt` down to Canonical's
    `archive.ubuntu.com` and `security.ubuntu.com`, under a 20-min step cap. The regional mirror it drops is whatever
    the image lists first: Azure's earlier, `us-east-2.ec2.archive.ubuntu.com` on the `20261116` images (2026-11-18, run
    44403488859, where an Azure-only match left the second attempt on the same crawling mirror).
  - apt's own 30-s connection timeout and retries.
- **`slow-checks` saves no Rust build cache.** Its four rust-cache entries (cargo-udeps 1.4 GB, the pre-release gates
  0.6, the long fuzz 0.5, and hosted Miri) were written in the night and mostly evicted before the next one: the udeps
  job found none on 2026-12-19, 12-20, and 12-21, and the other two hit one night in three. Meanwhile they pushed the
  landing lanes' entries out, and a branch dispatch left its copies behind (589 MB on `worktree-mutants-speed`).
- **Every mise install goes through the `install-mise` action** (`.github/actions/`): `jdx/mise-action` pinned once,
  retried once 30 s after a failure, since its single `curl` of the mise binary is a whole job's single point of failure
  (all six slow-checks jobs, 2026-11-08, run 42469156732).
- **Pinned tools come prebuilt**, so a cold cache doesn't compile them: `cargo-nextest` (`EnsureCargoNextest`; a step
  that runs nextest itself calls `check --install-nextest` first), `cargo-machete`, and `cargo-about`, each a release
  tarball verified against a sha256 beside its version. `cargo-modules` publishes no binaries, so it compiles (~4 min)
  and rides in the Rust entries' `~/.cargo/bin`, which a fallback restore brings along; only a compiler bump rebuilds
  it.
- **mise's tool cache saves from `main` only** (`cache_save` on every mise-action a PR reaches). Its key holds the
  runner image (`ImageOS`) and the config hash, plus an `install_args` hash for the Go-only install in
  `lane-markers-tool`, so one run touches up to four entries of ~0.1–0.3 GB each; a container job (the website lane's)
  has no `ImageOS`, so mise files it under `self-hosted`. When PRs saved their own, PR #982 alone held 0.4 GB of mise
  (2026-11-05). Upkeep's cache prune keeps one `main` generation per variant.

The shared risk is GitHub's **10 GB per-repo ceiling**, and LRU eviction takes the least recently used entry first
(#981). A lane marker a run trusts is touched (a lookup-only restore) as the plan verifies it, so it isn't that entry
mid-run (#1368). On 2026-12-22 the repo sat at 10.8 GB (`gh api repos/getcmdr/cmdr/actions/caches`): Linux E2E 1.3,
`desktop-rust` 1.2, the Windows tests, the macOS lane, and the Windows smoke 1.1 each, six mise variants 1.3, `light-*`
and the two pnpm stores 1.3, `website-demo` 0.7, `wasm-toolchain` 0.5, and the nightly's leftovers 1.1. Without the
leftovers and with the slimmer E2E entry that's ~9.3 GB (estimated), so one new generation of a big entry still passes
the ceiling until its prune runs. Every PR saves only its markers, the lane-markers tool, and its module graphs (~2 MB).
Before the Rust caches went main-only, every PR also saved ~1.7 GB of Rust and ~1.2 GB of E2E target, the repo sat at
~12 GB, and LRU evicted entries within minutes.

**Load-bearing companion: upkeep's cache prune** (`lane-markers prune`, the `prune-after-*` jobs). A new `Cargo.lock`
gives each big entry a new key, and the old one lingers until 7 unused days pass, so two generations put the repo past
10 GB (~11.5 GB on 2026-10-22; 9.71 GB and an evicted lane marker on 2026-11-22, #1368), from a resting ~8 GB then.
Post-land on `main` (`ci-upkeep.yml`), a prune job follows EACH warm job, so a family's old generation goes minutes
after its new one is saved. In `main`'s scope it keeps each family's most recently used and newest entries and deletes
the rest (`v0-rust-*`, `*-docker-e2e-*`, `light-*`, `pnpm-store-*`, and `wasm-toolchain-*`, the key minus its trailing
hash parts; for `mise-v1-*`, minus only the last one, since an `install_args` hash before it names a variant); it also
deletes every closed PR's caches. Lane markers on `main` stay. Rules and their why: `planPrune` in
`scripts/lane-markers/prune.go`. Protect `desktop-rust` first; `desktop-e2e-windows` is the one to drop under pressure
(a lane that doesn't gate).

**Critical path.** A land run's wall clock is its longest chain of jobs, since every lane gates only on `changes` and
joins the runner queue when that ends (don't re-add a `needs: desktop-svelte` to the E2E lane: it added ~4 min of
latency for a compute-saving skip that isn't worth it; see the comment in its lane file). As of land run 42116859486
(2026-11-05, 19 min wall), four single jobs were 15–18 min each: Vitest (15.2 of the Svelte job's 17.7), Linux E2E
(16.6: a ~5.5 min `e2e`-profile build plus 8.4 min for 465 tests on one worker), the Rust lane (15.3), and the fixtures
lane (14.6). So each was split across runners, aiming at ~12 min:

- **Svelte**: Vitest in four slices plus a coverage merge (`scripts/check/checks/DETAILS.md` § "Sharded Vitest in CI"),
  expected ~6 min a slice plus ~2.5 for the merge.
- **Linux E2E**: one build job (~7–8 min warm, the Cargo + target cache) hands the binary to four Playwright slices (~2
  min of setup each, plus ~4 of tests; `apps/desktop/test/e2e-linux/DETAILS.md` § CI: build once, test in four slices).
  The build needs the base image, and as long as it always waited for `e2e-base-image` it joined the queue behind every
  other lane: 3.8 min of extra wait at the median, up to 6.7, over 15 green land runs with every lane (2026-12-27 to
  2026-12-28, #2655). So `changes` looks for the image itself, and that job runs only when it isn't there for sure.
- **Rust**: the suite itself (`tests`) runs beside the scanners, clippy, and rustdoc (`lane`), and the wasm builds (~3.8
  min) moved to a sibling job that builds only when the change reaches an engine (§ Browser engines for wasm). `tests`
  took 10.6 min and `lane` 8.8 on a warm entry with every crate in scope (run 51027457750, 2026-12-22), where the one
  job they were took 17.5–22 (runs 50942835958, 50942037134, and 50950696152, the same day). `tests` also checks the
  nextest filters, ~3 s off the build it already has; as a job of its own that took 7.2 min.
- **`Rust tests` stays one job, tried in two slices from one build** (2026-12-24, on one tree, both green). One job took
  11.3 min (4.6 of building, 4.7 of running, run 51473509302). A build job with two slices behind it took 16.2 from the
  build's start to the last slice's end (same run). Part of that was a slow CPU, but with the one job's build speed it
  still comes to 12 to 13.5: a slice pays ~2 min of setup and ~0.7 for fetching and unpacking the 1 GB archive to save 1
  to 1.7 of running, and it queues for a runner of its own.
- **No single lane is the floor, so one more split buys little** (ten green first-try land runs with every Rust lane,
  2026-12-25 to 2026-12-26, median 20.4 min). Linux E2E ended last in four, the Windows smoke and `Rust tests` in two
  each, macOS and the Windows verdict in one each. With `Rust tests` (14.5 min at the median) taking no time at all, one
  of the ten would've been 1.7 min shorter and the other nine no shorter. A fifth E2E slice would take ~0.7 min off the
  longest one, for the four runs where that lane ends last, and one more runner from the budget below.
- **Fixtures**: the Nextcloud cells (3.2 min) became a sibling job, which compiles its own test build on the shared
  entry; expected ~11 min for the Docker fixtures job. On a full run (the nightly and the release gate) that job then
  runs the whole transfer table on the same build (`desktop-rust-transfer-table`, ~5 min on four cores;
  `crates/cmdr-operations/DETAILS.md` § "The transfer table").
- **macOS**: ~7 min on a warm M1 slot, 32–46 min hosted (as of 2026-11-05, § The M1 runner). It stays one job on
  purpose: the account runs at most five macOS jobs at once, and a second macOS job per run cost more queue time than
  the ~5 min it saved (2026-10-20).

Numbers marked "expected" are estimates from the old jobs' step times.

**The concurrent-job budget.** GitHub's free plan runs at most 20 jobs at once per account (five of them macOS), and a
job over the cap queues. The splits made a land run wider: at its peak (the first few minutes) one runs about 18 Linux
jobs (the light lane and `go-tools`; Rust `lane`, `tests`, `module-cycles`, `kani`, `shuttle`; fixtures `lane` and
`nextcloud`; Svelte `checks`, `eslint-typecheck`, and four Vitest slices; the E2E build; the website's `demo`; plus
`changes` and the gate), four Windows jobs (which count toward the 20: clippy, two test shards, and the smoke), and one
macOS job, and the four E2E slices start as the Vitest slices finish. Two land runs at once, or a land run beside a
light run, queue some jobs; a Rust-touching light run is nearly as wide (no macOS or E2E), so several agents pushing
Rust milestones at once queue too. If queueing eats the gain, shard Vitest three ways before anything else, since its
slices are the shortest.

What bounds that queue: a PR's runs share the `ci-pr-<n>` group with `cancel-in-progress`, so a newer push, and the
`land` label's run, cancel that PR's older run (seen on PR #1328, 2026-11-21: each push cancelled the run before it). A
cancelled job still runs its `if: always()` steps before the run ends, and the newer run waits `pending` until it does,
so keep those steps short. Nothing ranks a land run above another PR's light run: GitHub starts queued jobs with no
priority, so a land run beside several Rust light runs can wait on their slots. If that bites, the fix is a cap on Rust
light runs (say, through a job-level `concurrency` group) that leaves land runs alone.

## CI upkeep

`ci-upkeep.yml` holds the post-land cache jobs: `warm-e2e-linux-cache`, `warm-rust-cache`, `warm-rust-macos-cache`,
`warm-rust-windows-tests-cache`, `warm-light-cache`, and a `prune-after-*` job after each warm job (§ Build caching and
§ The light lane say what each keeps). They used to be `ci.yml` jobs outside `CI OK`'s `needs`, but a job's result still
sets the run's conclusion: on 2026-11-05 GitHub had no macOS runner for `warm-rust-macos-cache`, cancelled it after 15
min ("The job was not acquired by Runner of type hosted"), and `main` runs 42071578000 and 42072334820 read failed
though every check passed. `continue-on-error: true` doesn't help: a job cancelled by its timeout still concluded the
run `cancelled` (probed 2026-11-05). In a workflow of its own, an upkeep failure is its own red run, and `main`'s CI
verdict is about the code alone.

- **Trigger**: `workflow_run` on `CI`, `completed`, branch `main`, and each cache job's `if:` keeps only a `push` from
  this repo. Dispatches and PR runs start no job, and a nightly only `retry-lost-nightly-macos` (§ Nightly full run).
  The cache jobs run whatever CI concluded, as they did inside CI: a red lane doesn't say the caches are fresh.
- **Ordering**: it starts after CI's whole run, so every lane that restores or saves an entry is done before a prune
  looks. Each `prune-after-*` job `needs` one warm job (`always()`), since rust-cache and actions/cache save in a post
  step that only a later job sees; prunes are idempotent, so their overlap is harmless.
- **No `needs.changes`**: they run on every push, and on an exact hit they stop (~1 min).
- **Same caches**: Actions caches are shared across workflows by branch, and a `workflow_run` run's ref is `main`. The
  keys, paths, and rust-cache inputs are the lanes', with `pinned-rust-toolchain` (and its profile tables file) before
  each rust-cache step.
- **Cache writes need an opt-in**: GitHub gives `workflow_run` a read-only cache token in the default branch's scope
  (changelog 2026-06-26, against cache poisoning from fork-triggered runs; the save then only warns). The warm jobs set
  `cache-mode: write`; the prunes write no entry, only delete through the API (`actions: write`, plus
  `pull-requests: read` to tell closed PRs from open ones).
- **Trust**: the file runs from `main` with the repo's secrets, and CI also completes for fork PRs. Two independent
  guards keep it to `main`'s code: every job's `if:` requires `workflow_run.event == 'push'`, `head_branch == 'main'`,
  and the head repo being this one (`workflows-hardening` fails a `workflow_run` job without them), and the
  `checkout-main-commit` action checks out the run's SHA only after `compare/{sha}...main` proves `main` contains it. It
  never saves a `lane-green-*` marker (`scripts/lane-markers/CLAUDE.md`).
- **Only the default branch's copy runs**, so an edit to `ci-upkeep.yml` takes effect once landed; a PR can't run it.
  Check the first `main` run after landing such an edit.

## Nightly full run

`ci.yml`'s `schedule` (15:17 UTC daily, § When it starts) runs it in full on `main`: `changes`' `full` output is on for
a schedule as for a `run_all` dispatch, so every lane runs, lane markers and the Rust test scope are ignored, the paths
filter doesn't run, and `CI OK` reds any skipped lane. The nightly keeps three jobs the release gate's `run_all` drops
(the hosted Finder extension job, the hosted macOS lane's module cycles, and the Windows lanes while no release ships
Windows; `docs/guides/releasing.md` § The CI gate), so it still catches what they catch. A `main` tree no single run
tested (two PRs that each passed alone, then landed as `verified` pushes; a scoped PR run that never reached a crate a
landed PR broke; a scope rule that missed a read) is caught within a day instead of at the next release's gate. Its
lanes save fresh markers and Rust caches into `main`'s scope, which seeds every PR. It builds the browser demo's engines
for wasm unconditionally (`rust-lane.yml`'s `wasm` job, `build-wasm`; a PR builds them only when its scope reaches them,
§ Browser engines for wasm), and saves the `website-demo` Rust cache and the wasm toolchain cache that job and the
release's `demo` job restore. Likewise the website lane's `demo-suite` job (`demo-suite` input) builds the demo from
`main` and runs the full demo suite (`website-demo-e2e`), which other runs do only when their change touches the demo's
own sources (`ci.yml`'s `website-demo` filter: `lib/demo/`, `crates/cmdr-demo`, the demo specs and build scripts). The
rest smoke-test the released demo image only, since its tests can't know features `main` added after that release. It
doesn't deploy: the deploy jobs run on pushes and dispatches only. A red one reaches David the way a red `main` push
does: through the digest (§ How a red `main` reaches David). A schedule rather than a dispatch from another workflow:
dispatching needs `actions: write`, which Scorecard's Token-Permissions flags.

### When it starts

The cron is `17 15 * * *` (15:17 UTC), because GitHub starts this repo's schedules hours late, and by about the same lag
for every scheduled workflow on a given day, whatever its slot: over the 41 nightlies of 2026-11-06 to 12-17
(`gh run list --workflow CI --event schedule`, slot `17 2`), the median start was 8.1 h late (p25 7.5, p75 10.9, p90
15.1; 0.9–22.2 h), and `slow-checks`, `advisories`, and `renovate-finisher-sweep` lagged within ~1 h of it each day.
November was steady (6.5–10.2 h); December drifted from 8 h up to 22 and back to 6. The 02:17 slot started 3 of those 41
runs in the Stockholm night (22:00–05:45 CET); 15:17 would have started 33 (all 25 in November, 8 of 16 in December). A
short lag starts it in the Stockholm afternoon instead, which costs nothing but a tree a few lands older. Caveat: the
lag was measured on 02:00–07:00 UTC slots only, so re-measure after a couple of weeks on this one. GitHub throttles this
repo's schedules hard (the `*/10` CLA sweep fired about four times a day), so no slot makes it punctual.

### A macOS job GitHub never gave a runner

GitHub sometimes never hands a hosted `macos-26` job a runner: it cancels the job ("The job was not acquired by Runner
of type hosted even after multiple attempts") after about 19 min on the nightlies, and after exactly 15 min on CI
upkeep's "Warm Rust build cache (macOS)" (runs 50279177394 and 50309382453, 2026-12-18, `started_at` to `completed_at`),
and the nightly reads red with nothing wrong in the code (runs 49347054743, 50009894893, and the nightlies of
2026-12-01, 12-09, and 12-10). `ci-upkeep.yml`'s `retry-lost-nightly-macos` re-runs such a nightly:

- **Only that cause.** It acts when attempt 1 is red and EVERY red job but `CI OK` is a lost one: `cancelled`, no runner
  (`runner_id` 0), no steps, on a `macos-*` label. These typed fields tell it from a timeout (a runner, steps run) or a
  failed test; never the annotation's words. Verified against the real jobs of five nightlies (2026-12-17): it re-runs
  50009894893 and 49347054743 and leaves 49653943359 (a real 90-min timeout beside the lost job), 48328650696 (a website
  failure beside it), and 44891348774 alone.
- **Hosted once more, then the M1 if it's online.** On a nightly, `ci.yml`'s `macos-nightly-runner` job picks the macOS
  lane's runner per attempt (a job of its own, since a re-run keeps every passed job's outputs). Attempt 2 re-runs the
  failed jobs, so that job's attempt-1 answer (hosted) stands. If attempt 2 again lost only macOS runners, attempt 3
  re-runs `macos-nightly-runner` by job id, which re-runs the macOS lane and `CI OK` after it with a fresh answer: the
  M1 while any `cmdr-m1` slot is online (busy is fine, it queues for a free one; `RUNNER_STATUS_TOKEN`, as `changes`
  reads it), else hosted for a third try, because a job queued for an offline M1 waits 24 h with the run "in progress"
  and ci-health silent. A missing token or a failed lookup goes hosted too. The answer is a `::notice::` on that job,
  and each macOS job's first step logs the attempt, `$RUNNER_NAME`, and its inputs, so a lost-runner night shows where
  each attempt ran. A third attempt David starts by hand asks the same. On the M1, `macos-lane.yml`'s `m1-fallback`
  input compiles the Finder extension in its own job (10-min timeout there, 5 hosted), whether or not GitHub's re-run
  repeats `lane` beside it.
- **The M1 is fine for a full run.** Its 60-min timeout covers an unscoped suite (every `main` push already runs one
  there), it queues for a free slot behind land runs (the timeout starts when a slot picks it up), and it skips only
  module cycles (the Linux lane measures them). The price is one night without macOS 26 coverage, only when GitHub had
  no runner twice.
- **One job drives every attempt.** It waits for attempt 2 itself (180-min timeout): a re-run its `GITHUB_TOKEN` starts
  may not fire another `workflow_run`, so its `if:` takes attempt 1 only. A re-run is the same run, so `CI OK` and the
  runs API carry the final attempt's verdict, and ci-health holds a red nightly for its first 15 min while a retry may
  still start (`apps/api-server/DETAILS.md` § CI health).
- **The nightly only.** The release gate's `run_all` gates a release on the shipping image, so an M1 fallback would
  defeat it, and `release-finish.sh` is watched; re-run its lost job by hand.

### How a red `main` reaches David

GitHub's own Actions failure emails are OFF on David's account, so nothing from GitHub says `main` went red. The API
server's three-hour cron asks GitHub instead (`apps/api-server/src/ci-health.ts`) and puts a `ci-health` line in the
digest when something CHANGES: `main`'s push CI, the nightly, `ci-upkeep.yml`, `slow-checks.yml`, or `advisories.yml`
going red or back to green, no nightly starting within 24 hours of its cron slot, or `main`'s head commit sitting an
hour with no CI run. The 06:30 morning brief carries one CI line with the last day's numbers (lands, their median CI
time, the macOS lane's M1 share, the Actions cache size), and its tripwires name every signal still red and since when,
so a red that stays red never goes quiet. A run whose only failures are lost hosted macOS runners isn't red. Definitions
and API budget: `apps/api-server/DETAILS.md` § CI health.

## Slow checks cadence

Nightly (`0 3 * * *`). The repo is public, so runner minutes are free, and a red run then points at one day's commits.
On the every-six-days cadence it ran before, a new break landed before the last one's fix, and the workflow stayed red
from 2026-10-13 to 2026-11-05 with a different job failing almost every run (fuzz smoke, osv, the OpenAI smoke, a fuzz
crash, then a Kani proof that a new `OpKind` arm made stale). Two things keep it green now:

- **The quick Linux slow-tier checks run before landing**, with the Rust lane: `desktop-rust-kani` (~4 min) and
  `desktop-rust-shuttle` (~10 min) as parallel jobs in `rust-lane.yml`. Each is shorter than the lane's main job, so
  they add no wall-clock time, and the lane's `marker` job waits on every job. They carry no build cache (the 10 GB
  ceiling below). What stays nightly takes too long for the landing path (the long fuzz, ~4.5 h; property mutants, ~20
  min; cargo-udeps; the real-API smokes; the macOS pre-release gates) or would cost a second macOS job per land run,
  which queues (§ macOS lane): Miri, ~4 min, whose pure-Rust `unsafe` modules rarely change.
- **The `write_sequences` fuzz target has its own job**, so the full one keeps its budget: `fuzz` skips it
  (`CMDR_FUZZ_SKIP_TARGETS`; 264 of its 300 minutes on 2026-12-04, run 47262890154). The long fuzz is the one to watch:
  13 targets at 20 min each took 272 of its 300 minutes on 2026-12-18, so the 14th brought it to 18 min each, about 264
  in all; the next one shortens it again or splits the job. `fuzz-write-sequences` fuzzes it for 30 minutes a night and
  five hours when the scheduled run falls on a Sunday (UTC; a `workflow_dispatch` takes `write_sequences_seconds`),
  under one 350-minute timeout (GitHub's hosted cap is 360), after checking every seed runs twice with equal trace
  digests; it uploads the grown corpus and libFuzzer's log as `fuzz-seq-corpus` for 14 days, since an Actions cache
  can't be downloaded. Its corpus cache prefix is `fuzz-seq-corpus-`: anything starting `fuzz-corpus-` would be restored
  into the `fuzz` job and replace every other target's corpus. It carries no build cache (the 10 GB ceiling below). Why:
  `crates/cmdr-operations/src/fuzzing/DETAILS.md` § "The fuzz target and its jobs".
- **Property mutants are one job**, every record in it, with one build per kind rather than per mutant
  (`scripts/check/checks/DETAILS.md` § "One build for many mutants", with the times). Its per-run lines say where the
  time goes.
- **A red run files an issue.** The `report` job opens one `slow-checks` issue (labels `bug`, `claude-created`) on a red
  run on `main` (a `failure` or a `cancelled` job: GitHub reports a timeout and a job it never gave a runner as
  `cancelled`), comments on it while it stays open, and closes it on the next fully green run, with the green run's link
  added to the body rather than as a comment (one email per incident, not three). The board's "Auto-add to project"
  workflow puts it on the backlog board; set its fields when you pick it up. A cancelled run and a branch dispatch leave
  it alone. `codeql.yml`'s `report` job does the same with a `codeql` issue (the shared
  `.github/actions/red-run-issue`), with two differences: it runs on every push, so a repeat comments only when the open
  high or critical alerts change, and it closes only when a green run finds none open on `main` (a push that skipped
  Rust is green either way).
- **An agent picks the issue up.** The slow-checks fixer on the M1 (the restricted `agents` user, landing as a GitHub
  App) reruns an outside blip, lands a clear fix, opens a PR for David when the fix touches a sensitive path, or writes
  up what needs David, all in the issue body: `scripts/slow-checks-fixer/CLAUDE.md`.
- **Outside blips are designed out where we can.** Miri runs on the M1 while a `cmdr-m1` slot is online (the
  `miri-runner` job, hosted `macos-26` otherwise), since GitHub gave the hosted job no runner on 2026-12-08, 12-16, and
  12-18; it interprets the code, so the macOS version doesn't matter. Every mise install goes through
  `.github/actions/install-mise`, which retries once (the 2026-11-08 download outage failed all six jobs), and the Groq
  smoke has room for its model to reason before it answers.

Gotchas:

- **A manual disable in GitHub's UI survives file edits.** If scheduled runs stop appearing, check
  `gh workflow list --all` for `disabled_manually` and re-enable with `gh workflow enable "Slow checks"`. The workflow
  was disabled this way for ~3 months once, which silently paused all security scanning.
- GitHub also auto-disables schedules after 60 days without repo activity (not a risk while development is active).

## The shipped app's own build

`desktop-rust-clippy` lints the workspace with the features the tests build with (`cmdr/virtual-mtp`,
`scripts/check/checks/DETAILS.md` § "One feature set across the cargo lanes"), and then runs a second pass:
`cargo clippy --locked --package cmdr -- -D warnings` (`shippedAppClippyArgs` in
`scripts/check/checks/desktop-rust-clippy.go`), the app alone with its default features, its lib and bins only, and our
own crates without debug assertions. It runs wherever the check runs: the Linux lane, the macOS lane, the Windows lane,
and every local `pnpm check clippy`. `pnpm check clippy-windows` asks it too, cross-targeted.

- **Why the workspace pass can't ask it**: cargo unifies features across the selection, and `--all-targets` builds test
  targets, whose dev-dependencies turn `testing` on in every crate below them. Code only a `testing` build uses reads as
  used there and as dead in the app a release compiles. So `main` stopped building the Windows app on `unused = "deny"`
  (`cmdr-local`'s `read_dir_entries`, #1382) while every lane stayed green, and the real-Windows check found it.
- **Why without debug assertions**: every other everyday build has them, so an import that only
  `cfg(any(debug_assertions, feature = "playwright-e2e"))` code used was fine everywhere and stopped the release build
  on every OS (`licensing/update_slot.rs`, #2647). The weekly Store package build found it.
- **How it still shares the workspace pass's build**: two `--config` flags turn debug assertions off in the dev profile
  and back on for `package."*"`, which is every crate that's no workspace member. So the third-party crates are the ones
  already there. ❌ Not `--release`: a profile and a directory of its own, so every dependency builds again.
- **What it costs**: warm, 1 s, and the two passes don't evict each other. Cold, 79 s after a 340 s workspace pass, the
  same as with debug assertions on: it re-checks all 48 members under the app instead of 39. After an edit in the app
  crate, 33 s. It only checks, so it peaks at 2.7 GiB for its biggest process, far below what the test build needs (§
  The app's second copy). Four-core Linux container, no incremental files, rustc 1.100.1, one run each, 2026-12-31.
- **Never `--fix`**: what it finds is code the tests use and the app doesn't, which wants a gate
  (`#[cfg(any(..., test, feature = "testing"))]`), a removal, or a real use. ❌ Never an `allow`.
- **Proof it bites** (2026-11-22): on `main`'s `01407cb5d7`, `pnpm check clippy-windows` went red on this pass alone
  (`unused import: read_dir_entries`, `function read_dir_entries is never used`), its workspace pass green. And with the
  old import back in `update_slot.rs`, this pass is red on `unused import: UpdateWindow`, green without it, and green on
  both with debug assertions on (2026-12-31).

## macOS lane (`desktop-rust-macos`)

Every other `ci.yml` job runs on ubuntu, so code under `cfg(target_os = "macos")` used to be compiled only on whichever
Mac last ran `pnpm check`. This job runs on an idle slot of David's M1 when it can (§ The M1 runner), else on hosted
`macos-26` (the release builder's image, so it lints against the shipping SDK; free for a public repo), and asks the
three questions Linux can't answer for that code: `desktop-rust-clippy`, `desktop-rust-rustdoc`, and
`desktop-rust-tests`, in that order. Then it runs `desktop-macos-framework-floor` on the test build of the app's
`[[bin]] Cmdr`, which carries the same load commands as the shipped binary, so a framework newer than the macOS floor
fails the land instead of the Catalina smoke test (`scripts/check/checks/DETAILS.md` § macOS framework floor). Last, it
runs `desktop-bindings-fresh` (a day of app-path work landed without its regen while the check was local-only,
2026-12-08). The Linux lane's `tests` job runs it too, but there the macOS-only commands are stand-ins, so only this
lane compares their real signatures (`apps/desktop/src/lib/ipc/DETAILS.md` § "The same file on every OS"). The other
platform-blind scanners stay in `desktop-rust` alone. Gated on the `rust-macos` filter (the Rust lanes' shared inputs
plus its own lane file), so it runs in parallel with `desktop-rust`.

Its steps live in the reusable `macos-lane.yml`, called by `ci.yml`'s `desktop-rust-macos` (§ Lane files).

It also runs `desktop-finder-extension-compile`: both slices of the Swift Finder extension, cross-compiled by `swiftc`.
Nothing else compiles it before a release build, which is where `Logger` (macOS 11) broke the 10.15 x86_64 slice
(`v0.58.1-pipelinetest.1`, 2026-11-03). It took 65 s on a cold runner (mostly `swiftc` loading the macOS frameworks; 4 s
on a warm Mac, 2026-11-03), so it runs only when the `finder-extension` filter matches (the extension, its check, the
lane file, `ci.yml`, or `.mise.toml`) or on the nightly. On the M1 it's a step of the main job, first, so it never waits
for a second free slot; hosted, it's a parallel job of its own (`finder-extension`, 5 min timeout against its usual
1–2), so its cold minute doesn't lengthen the lane. The release gate skips that job (the `release-gate` input): the
release pipeline's compile jobs build the extension on the same `macos-26` image, and the job hung waiting for a runner
until its old 15-min timeout three times in about 30 runs (2026-12-01; 2026-12-10, nightly run 48597850360 and release
CI run 48629847554), stopping `release-finish.sh`. A release gate that skipped it saves no lane marker. The x86_64 slice
links only against full Xcode's Swift runtime (the Command Line Tools lack the x86_64 `swiftCompatibility*` libs), which
the M1 has (§ The M1 runner). The lane file's `marker` job saves the lane marker once the main job passed and
`finder-extension` passed or wasn't asked for, so neither can vouch for the other. The `rust` filter carries
`apps/desktop/finder-extension/**` too, so a Swift-only change starts the lane at all.

Gotcha for any second run of `ci.yml` on a commit (a dispatched run, a light run, a merge queue): GitHub's ruleset reads
only the newest run of a workflow on a commit, so a newer run without a green `CI OK` hides an older green one. Separate
workflows don't shadow each other, as `codeql.yml` and `ci.yml` show. Evidence and what `pnpm land` does about it:
`scripts/land/DETAILS.md` § Gotcha: GitHub reads only the newest run on a commit.

`desktop-rust-module-cycles` measures a macOS module graph (`scripts/check/checks/DETAILS.md` § "Rust module cycles"),
and the check analyzes for `aarch64-apple-darwin` on every host, so the Linux Rust lane's `module-cycles` job owns it on
every PR run, light or land. Verified equivalent: the DOT cargo-modules printed on ubuntu was byte-identical to an M1's
for all 33 library crates, the app crate included (run 44935394792 against a local run, cargo-modules 0.27.0,
2026-11-21); against a Linux target the app crate has 784 modules instead of 884. Decision: the M1 skips it, saving ~3
min of its time per landing; a hosted macOS run (the nightly, a land while the M1 is busy) still runs it last, so a host
drift shows there. The release gate skips it too (~5 min of its critical path; David's call, 2026-12-10): a drift
detector isn't a release check, and its Linux `module-cycles` job still runs. The one way the two could part: a build
script that can't run on Linux for the macOS target, whose `rustc-cfg` (like `cmdr_host`) would then gate modules out of
the Linux graph. It first installs the cargo-modules version the check pins; rust-cache carries `~/.cargo/bin`, so that
multi-minute build runs only on a cold entry or a bump.

Why one job: a split-out tests job saved ~5 min of wall time, but the account runs at most five macOS jobs at once, and
with several PRs in flight the second macOS job per run queued for longer than that (§ Build caching, Critical path).

On `main` pushes the job joins one job-level concurrency group shared across runs (`macos-lane-main`,
`cancel-in-progress: false`): one runs, the newest waits, and a newer push replaces the waiting one. Each `main` commit
checks a superset of the one before it, and a burst of unverified lands used to queue a ~40 min macOS run each against
the account's five-job cap. PRs and dispatches (the release gate's `run_all`) get a group of their own (the run ID), so
nothing replaces them. The replaced job reads `cancelled`, which `ci-ok` counts as covered (§ Branch protection). The
group is job-level because the workflow-level one must stay per-run (§ Triggers and concurrency), and GitHub allows
`concurrency` on a job that calls a reusable workflow (docs: "Supported keywords for jobs that call a reusable
workflow", checked 2026-10-21). `warm-rust-macos-cache` (`ci-upkeep.yml`) stays out of the group: it mostly hits the
cache and exits.

- **Required.** It's in `ci-ok`'s `needs`, so a red macOS job fails the run, `ci-ok`, and the release's CI gate. Its
  first run (2026-10-06) failed on two tests that assumed David's Mac (a malloc zone macOS 26 doesn't register, a tight
  watchdog margin); the second was green, and it was promoted then.
- **Left out on purpose**: `macos-availability` (the committed selector list records the newest SDK it was built on, and
  an older runner SDK that knows a different selector set fails by design), `disk-images` (a candidate once the job has
  a track record), and the Docker fixture lanes (no Docker on GitHub's macOS runners).
- **Cache**: on the M1, none (each slot's `target/` persists). Hosted, one slim rust-cache entry the lane only restores:
  the cargo registry, `~/.cargo/bin` (cargo-nextest, cargo-modules), and the dependencies' build. Its one writer is
  `warm-rust-macos-cache`, on every `main` push. Why and what it costs: § The M1 runner.

### The M1 runner

**The lane runs on David's M1 when a slot is free, and on hosted `macos-26` otherwise.** The M1 (M1 Max, 10 cores, 64
GB, the box his agent loops run on) carries four self-hosted runner slots, `m1-cmdr-1` to `-4`, labels
`self-hosted, macOS, ARM64, cmdr-m1`. Each slot keeps its own warm `CARGO_TARGET_DIR` outside the job workspace (one
shared dir would serialize them on cargo's build-directory lock), so a run there compiles only what changed. The lane's
checks took 6.4 min there after an edit to the `cmdr` crate (clippy 41 s, rustdoc 27 s, tests 147 s, module cycles 165
s) and 11 min cold, at nice 10 (2026-11-05, timed step by step on the box). The first real job on a warm slot took 9 min
end to end, 70 s of it a one-off cargo-modules install (run 42046885435, slot `m1-cmdr-1`: clippy 59 s, rustdoc 28 s,
tests 154 s, module cycles 174 s). Hosted, the same lane took 29–50 min, median ~38, over the 24 green runs of
2026-11-04 and 11-05 (tests alone 17–32 min). The first job on a fresh slot builds cold, so a slot pays ~11 min once.

- **Routing** (`changes`' `macos-runner` step, the last one, output `macos-runs-on` as JSON for `runs-on`): a trusted
  run gets the M1 when the repo's runners API lists a `cmdr-m1` runner that's online and not busy; else hosted. Trusted
  is an allowlist like the light lane's: a push (only `main`), a dispatch, or a PR whose head is in this repo and whose
  author isn't a bot. Listing runners needs Administration: read, which `GITHUB_TOKEN` can't get, so it reads the
  `RUNNER_STATUS_TOKEN` secret (a fine-grained PAT on `getcmdr/cmdr` only, Administration read-only). No secret (a
  fork's run gets none) or a failed lookup routes hosted, so the worst case is the old behavior.
- **Always hosted, on purpose**: a full run (the release gate's `run_all`, the nightly). The M1 runs macOS 27, so these
  runs are our only macOS 26 coverage, and a release is gated on the release builder's own image and SDK. A test that
  depends on the OS version can pass on one and fail on the other; the nightly and the release gate catch the hosted
  side. One exception: a nightly whose hosted macOS job GitHub twice gave no runner falls back to the M1 while it's
  online (§ Nightly full run).
- **Never a release's signing**: the slots keep state between jobs, so the release `sign` jobs' M1 fallback uses a
  dedicated `cmdr-m1-sign` runner instead (`docs/guides/releasing.md` § The M1 fallback for `sign`).
- **Xcode**: the box has full Xcode (selected, license accepted, first launch done), which the Finder extension's x86_64
  slice needs (§ macOS lane). The `ci_runner` role fails its play if `ci-runner` can't use it (verified as `ci-runner`,
  Xcode 27.2, both slices built, 2026-11-05).
- **What the M1 path changes** (`self-hosted` input): no rust-cache and no mise Actions cache (the box keeps both); the
  pinned toolchain installs under a `shlock` (four slots share one rustup home, and rustup has no lock of its own);
  `timeout-minutes` is 60 instead of hosted's 120, so a box dying mid-job fails the run instead of hanging it (30
  cancelled healthy runs when all four slots were busy; `macos-lane.yml` has the numbers).
- **The race**: two runs can see the same idle slot; the loser queues for the next free one. A box that goes offline
  between `changes` and the lane's start leaves the job queued until it's back (GitHub doesn't time out a queued job for
  24 h); cancel and re-run, and it routes hosted.
- **Trust**: the slots keep state between jobs (the target dirs, `~/.cargo`, mise's tools), so one job's build script
  could change what a later job builds against, `main`'s included, in a way no tree hash or marker sees. That's why only
  trusted runs reach them, and the same caveat as the light lane's applies: an outside contributor's commit
  cherry-picked onto David's branch (`docs/guides/handling-prs.md`) rides a trusted run. The box itself is protected
  regardless: the jobs run as a separate non-admin user that can't read David's home, and pf blocks that user from the
  LAN and the tailnet.
- **A stuck `fseventsd` fails the lane as a runner problem**, before any test: the `fseventsd-health` action
  (`.github/actions/`, M1 only) measures the daemon's CPU time over 10 s and fails with "Runner unhealthy" at 90%+ of a
  core. Why: on 2026-12-10 a stuck `fseventsd` (100% CPU, 71 days up) timed out the FSEvents tests in three land runs in
  a row, which read as flakes (#1887). A healthy one stays near 0% even with the box at load 70 (2026-12-15). Heal it as
  root with `killall fseventsd` (launchd respawns it, settled within ~50 s), then re-run the failed jobs.
- **The box side** (the user, the slots, pf, the job hooks, the runner-down email, how to pause it) lives in David's
  private infra repo: the `ci_runner` Ansible role of its M1 host, and that host's CLAUDE.md § CI runner.

**The hosted fallback's slim `target/` entry** (#981): with the M1 taking trusted runs, the hosted lane runs only on
full runs (the release gate, the nightly), bot and fork PRs, overflow, and an M1 outage. Without a `target/` entry it
measured 73.7 min fully cold (run 42029203873, 2026-11-05: clippy 13 min, rustdoc 4, tests 43, cargo-modules install 6,
module cycles 6), against ~38 warm with the old entry, and the release gate waits on it, so David chose to keep one
(2026-11-05), estimated to bring a hosted run to ~47 min. It stays slim three ways, like `desktop-rust`'s (§ Build
caching): dependency debuginfo is off, rust-cache drops workspace crates, and `warm-rust-macos-cache` is the only
writer, building from a clean `target/` on a miss, so stale builds never ride along (the old entry, saved by the lane on
top of older ones, reached 3.8 GB, `gh cache list`, 2026-11-05). Expected size ~1.3 GB (estimated from Linux's ~1.1 GB;
not yet measured). The price: that ~1.3 GB of budget, plus a ~60-min hosted rebuild post-land on each `Cargo.lock`,
profile, or toolchain change.

The CI failure history that motivated it: `docs/notes/ci-health-2026-10.md`.

## Windows lane

`windows-lane.yml`, three jobs on `windows-latest` (`lane`: clippy and the break report; `tests`: the Rust suites in two
shards), plus `verdict` (the shards' reports against the known-failures list) and a marker job on Ubuntu, called by
`ci.yml`'s `desktop-rust-windows` and in `CI OK`'s `needs`: no land that touches Rust merges unless the workspace
compiles, passes clippy, and fails no test beyond its known-failures list on Windows. Cmdr doesn't ship for Windows yet
(`docs/specs/windows-port-plan.md`), but the port lands on `main` daily, and every other lane builds for Linux or macOS,
so `cfg(windows)` code is compiled nowhere else. Native (MSVC, the target Cmdr will ship), since a cross-check from
Linux stalls on any build script that needs MSVC's `cl.exe`.

Why it gates (2026-11-19): while the lane ran only after a land, PR #1270 landed a Windows-only `unused_mut` in a
`cmdr-operations` test (an error under `-D warnings` on Windows alone), and `main`'s Windows lane stayed red until a
later PR happened to fix it.

- **Must compile (the lane's red)**: `desktop-rust-clippy`, which on a Windows host selects every member whose
  `platforms` allows Windows. That's every member except the `windowsPending` ones in
  `scripts/check/checks/member-coverage-allowlist.json`, each declaring `platforms = ["linux", "macos"]`. Seeded
  2026-11-11 with the seven members that passed `cargo clippy --all-targets -D warnings` for `x86_64-pc-windows-gnu`
  from Linux: `cmdr-collation`, `cmdr-http`, `cmdr-menu`, `cmdr-platform-cfg`, `cmdr-recents`, `cmdr-sort`,
  `cmdr-update-trust`. The list only grows: a member joins by dropping its restriction, and leaving needs an allowlist
  entry, which `workspace-member-coverage` enforces (`scripts/check/checks/DETAILS.md` § "The Windows ratchet").
  `cmdr-fs` and 16 members above it joined on 2026-11-18 after `cargo clippy --all-targets -D warnings` passed for them
  on the Windows 10 22H2 builder (MSVC), and `cmdr-index`, `index-query`, `cmdr-local`, `cmdr-operations`,
  `cmdr-multi-rename`, `cmdr-restic`, and `cmdr-demo` the same day, and the app (`cmdr`) last, after
  `cargo clippy -p cmdr --all-targets -D warnings` passed on the builder: `windowsPending` is empty, so every member
  must compile. Milestones and the builder's test runs: `docs/notes/windows-port/build-progress.md`. The same step also
  lints the app as it ships, alone, without `testing` and debug assertions (§ The shipped app's own build).
- **The break report (never red)**: `desktop-rust-windows-breaks` runs one `cargo check --keep-going --all-targets` over
  every other member that builds on Linux, and classifies each: compiles (ready to join), fails (its error count and
  first errors), or blocked (the failing crates in its dependency closure, ours or third-party, a failed build script
  included). It lands in the job summary and in the `windows-break-report` artifact (`summary.md`, plus `errors.md` with
  every error rendered). It runs even when clippy went red. A Phase-6 agent reads the artifact, not the log. On another
  host, `CMDR_WINDOWS_BREAKS_TARGET=x86_64-pc-windows-gnu pnpm check windows-breaks` gives the same report from a mingw
  cross-check (`apt-get install mingw-w64`, `rustup target add x86_64-pc-windows-gnu`). On a Mac, zig stands in for
  mingw's C compiler and `AWS_LC_SYS_PREBUILT_NASM=1` for NASM; that recipe's in the progress log above.
- **The tests (`tests`, then `verdict`, the lane's other red)**: two shards on two runners, each a
  `cargo nextest run --profile windows-baseline` over the binaries it built. `app` runs the app crate (`cmdr`), whose
  test binary is most of the build; `crates` runs every other member, defined as "not `cmdr`" so a new crate can't fall
  between them (`shard` in `scripts/windows-test-baseline/scope.go`). `verdict` then holds both JUnit reports against
  `scripts/windows-test-baseline/ci-known-failures.tsv` with `ratchet` and writes its verdict to the job summary. Red on
  a failure the list doesn't name (a regression), and on a cell that passed by skipping itself (CI doesn't cover it).
  Each entry has a status and a reason: `fails`, `flaky` (either outcome is fine; the reason says why it flips), or
  `builder` (left out of the hosted run through `ratchet -filter`, so the Windows builder covers it; the reason names
  what the runner lacks).
- **A list that can shrink warns on a PR and reds the nightly.** A `fails` entry that passes now, or an entry whose test
  no longer exists, is a `::warning` with the command that drops it, since an improvement shouldn't cost another CI
  cycle. The nightly runs `ratchet -strict`, where it's red, so the list can't rot for more than a day. The price: until
  someone tightens the list, a test that was fixed can break again unseen, so run the command in the same PR when you
  can. New failures and self-skips are red everywhere.
- **What a PR runs**: the crates the change can affect (§ Rust test scope in the Rust lanes), split over the shards; a
  shard the scope leaves empty skips its build. Each shard records the scope in its artifact (`scope.txt` beside
  `junit.xml`), so the ratchet never reads an out-of-scope entry as "didn't run", in CI or later through `-run`. Pushes,
  dispatches, and the nightly test everything.
- **What each shard builds**: `scripts/windows-test-baseline/shard-cargo-args.sh` prints its cargo arguments. Both leave
  the app's executable out through `leave-out-app-targets.sh` (§ The app's second copy). `crates` keeps the whole
  workspace selected and marks the app's library `test = false` in the throwaway checkout, because `--exclude cmdr`
  would resolve other features for 200 dependencies; `app` is `--package cmdr`, which differs from the whole workspace
  in 24 dependency units, so the warm cache holds both. The build goes through `nextest list --list-type binaries-only`
  and the run through `--binaries-metadata`, like the other lanes, so cargo is asked once: a second cargo call
  recompiled the app crate, ~4 min a run.
- **Why two shards by crate, and not one build with a partitioned run**: the app's test binary took ~5 min on its own
  after everything below it, while the run was ~5 min on four cores, so handing binaries to run-only shards would have
  saved about what the hand-off costs. Split by crate, neither runner compiles the other's tests.
- **Retries and flakes**: nextest runs with `--retries 2`. A test that fails a try and then passes is green, and the
  ratchet names it loudly with why its first try failed (a `::warning` per test and a "Passed on a retry" section in the
  summary) so someone fixes it or lists it `flaky`; it never blocks a landing. A `fails` entry that failed any try still
  counts as failing. Retries cost little: the 238 known failures took 67 s of test time in all (run 44941795618), and
  the slowest passing cells (7–8 s against the 8 s cap: the `cmdr-index` disconnect storms) are the ones a busy runner
  tips over.
- **The tests write on D:**: `Run the tests` sets `TMP`/`TEMP` to `runner.temp` (D:), so every `TestDir` and `tempfile`
  lands on the runner's local disk. C: is network-attached and its flushes cost 12x or more: a `sync_all` 4 ms against
  0.33 ms, a fresh operation-log database 70–190 ms against 6 ms (verified on `windows-latest`, timing cells in
  diagnostic runs 45557993954 and 45562348139, 2026-11-25), and the move cut the `cmdr-operations` and `cmdr-index`
  suites from 226 s to 135 s (run 45564041810). Defender's real-time scan is off, so it isn't the cost. A cell that
  flushes per iteration (a fresh SQLite database, a durable copy, a safe-overwrite save) still sits near the 8 s cap on
  a busy runner (#1427); the fix is a cheaper fixture (`docs/testing.md` § "Waiting for background work (Rust)"), or a
  sweep split into one cell per case so nextest runs them side by side (`named_leaves_volume_tests.rs`'s `route_cells!`,
  a sweep sharing one journal: `journal_root_shape_tests.rs`), ❌ never a longer cap.
- **A cell that needs the boot volume asks for it**: `TestDir::on_system_drive`
  (`cmdr_fs::testing::system_drive_scratch_root`, `%LOCALAPPDATA%\Temp` when `TEMP` is elsewhere) with
  `test_support::ensure_system_drive_root_volume`, for a cell expecting `root` from the resolver (`commands::volumes`),
  registering `root` over its folder (`commands::rename`), or reaching it through `\\localhost\C$` (the recycle-bin
  refusal cells). Every other cell takes `TestDir::new` and whatever drive that is (#1503).
- **The run must be whole**: nextest exiting with anything but 0 or 100 (some tests failed) turns the step red before
  the ratchet reads anything, since a binary nextest couldn't list or a bad filterset leaves a partial report. A red
  shard skips `verdict`, so the lane is red and saves no marker. The ratchet refuses a missing shard, a shard with
  crates in scope and no test in its report, shards that ran different scopes, a test in the wrong shard, a truncated
  report, and one naming a test twice in a crate (a lib and an integration binary sharing a name; rename one). A crashed
  test is its own failure, as nextest runs each in its own process. Doc tests don't run (nextest doesn't run them), and
  an `#[ignore]`d test reads as not run, never as a self-skip.
- **The loop, one round (an agent with a Rust PR)**: push (`pnpm land -no-wait`); the light run carries this lane. When
  `verdict` is red (or warns), its message (on the run page, and in what `pnpm land` prints for a red job) names the
  counts and the exact command, `go -C scripts/windows-test-baseline run . ratchet -run <that run's id> -write`: run it,
  commit the rewritten `ci-known-failures.tsv`, then land. It downloads the run's `windows-test-report-*` artifacts,
  drops every `fails` entry that passes now and every entry that no longer runs (a test you turned green, renamed, or
  deleted on purpose), sorts the file, and warns when the run tested another commit than HEAD (after merging `main`, a
  test the run didn't have would lose its entry). Tightening is free, like every allowlist here. Adding takes a reason:
  `-write -add "<reason>"` lists the run's new failures as `fails` and its self-skips as `builder`; that's loosening, so
  it needs David's OK like any allowlist (`scripts/check/checks/DETAILS.md` § "Allowlist consent"). A `flaky` entry is a
  hand edit with its reason.
- **Two PRs editing the list merge cleanly**: one sorted line per test, and
  `scripts/windows-test-baseline/.gitattributes` merges it with `union`, so neighboring edits keep both sides' lines. A
  line one side dropped can come back; the ratchet then names it (a passing `fails` entry, or a duplicate) and the same
  one command fixes it. The one silent case is a resurrected `builder` entry, which leaves its test out of the run:
  check the list's diff after a merge that touched one.
- **What the list holds** (run 44938012136, 2026-11-21, `main` at `cca9cbea44`): 14,303 tests, 239 failures, 238 `fails`
  and one `flaky`. By crate: `cmdr-operations` 101, `cmdr` 81, `cmdr-index` 32, `cmdr-demo` 7, `cmdr-fs` 5, `cmdr-nfs`
  4, `cmdr-adb` 3, one each in `cmdr-archive`, `cmdr-http`, `cmdr-listing`, `cmdr-local`, `cmdr-operation-log`, and
  `cmdr-s3`. By cause, read the way the builder's are (`windows-test-failures.md`): the app path clusters S 87, P 54,
  and H 23 (#1225), #1226 32, task 35 12, Windows-only expectations eight, task 34 five, Linux errnos five, timeouts
  five, unread five, and three product gaps. Of four runs over two trees, one cell differed: a `cmdr-index` subtree
  delete that times out at the 8 s cap three times in four, now `flaky`; the other four timeouts held every time. No
  `builder` entries yet: the hosted runner holds the symlink privilege (no cell skipped itself), and no cell needed a
  second drive or a folder mount to pass where the builder passes it. The builder's own record stays
  `windows-test-failures.tsv`: its two cores time out where a hosted runner doesn't, so the two lists differ on purpose.
  Since then (run 44944915665, 2026-11-21, after merging `main` at `ff908871f7`): 14,324 tests, 237 `fails` and one
  `flaky`, as task 36 turned `delete::trash::tests::test_move_to_trash_sync_nonexistent` green. The same day's runs saw
  `cmdr-operations` `scan_pause_tests::an_operations_own_scan_parks_too` pass on a retry (run 44944918371).
- **Gotcha, the runner's own TEMP is an 8.3 short path** (`C:\Users\RUNNER~1\AppData\Local\Temp`, which the tests now
  meet only through `on_system_drive`, since the lane moves `TEMP` to `D:\a\_temp`; the builder's `Admin` has no short
  form). The builder, or any user past eight characters, still has one: a cell that types a path it built from `TEMP`
  and compares the answer with `AppTestDir::app_path` (long names) can fail there alone. So test scratch space is
  spelled long (`cmdr_fs::testing::scratch_root`, which `TestDir` and a bare `tempfile::tempdir()` use);
  `std::env::temp_dir()` keeps the short form. Typed text holding a short name is spelled long by Go to path's resolver
  (`crates/cmdr-fs/src/typed_path_host/long_names.rs`, #1337).
- **What stays the builder's**: anything a hosted runner can't hold (a real second drive, folder mounts, a desktop
  session for the GUI, `run-on-desktop.sh`), a `builder` entry once one exists, and every run on Windows 10 22H2 (hosted
  is Windows Server 2025).
- **When it runs**: any PR run, light or land (§ Light runs and land runs), whose change matches the `rust-windows`
  filter (the Rust lanes' shared `rust-inputs`, the lane file, its setup action, and the ratchet tool with its list),
  and every full run (the nightly, the release gate's `run_all`). The release gate skips it while the version being
  released ships no Windows: `changes` asks `ShippedOSes` (`release-assets ships`) and sets `windows-lanes=skip`, the
  lane's `if:` reads it, and `CI OK`'s `lane-markers verify -full-run-skips` accepts that one skip. A lane marker skips
  it when its exact inputs already passed, so a land after a green light run on the same tree skips it. By hand on any
  branch: `gh workflow run windows-lane.yml --ref <branch>` (no marker saved).
- **Cost**: see § Windows lane timings below. Windows minutes are free on a public repo, and each job takes one of the
  account's 20 slots (§ Critical path): three here plus the smoke, on light runs too. The first runs after a toolchain
  change on `main` build cold, ~30 min, until `warm-rust-windows-tests-cache` finishes; after a `Cargo.lock` or profile
  change they build what it touched.
- **Why native over a Linux cross-compile**: a `cargo clippy --target x86_64-pc-windows-gnu` job on ubuntu would lint
  mingw instead of the MSVC target we ship, and need a cache entry of its own.
- **Before pushing: `pnpm check clippy-windows`** (`desktop-rust-clippy-windows`), the same clippy question for
  `x86_64-pc-windows-gnu` from a Mac, in the Linux lanes' Docker container (its image carries mingw-w64; ~2 min warm on
  the laptop). Run it when a change touches Rust that a `cfg(windows)`, `cfg(not(unix))`, or `target_os` gate hides from
  the host; it caught the PR #1270 shape locally (2026-11-19). What only differs between mingw and MSVC
  (`cfg(target_env = "msvc")` code, `build.rs`'s MSVC manifest path) stays this lane's.
- **Setup, and what differs from the other lanes**:
  - Git Bash for every step (`defaults.run.shell: bash`), and the check runner called directly as `check.exe`, since
    there's no Node: `pnpm check` and `scripts/check.sh` aren't used. The runner builds for Windows, which
    `scripts-go-vet`'s `GOOS=windows` pass keeps true.
  - Mise installs Go alone (`install-mise` with `install_args: go`). Both checks carry `NoNodeModules`, so the runner
    skips the `pnpm install` a desktop check would otherwise trigger.
  - Rust: the `windows-rust-setup` action (`.github/actions/`), shared by both Windows lanes and the `ci-upkeep.yml`
    jobs that warm their caches, so all of them compute one cache key. It installs the pinned channel with the minimal
    profile (plus clippy here) and exports `RUSTUP_TOOLCHAIN`, so the file's Apple and wasm targets, rustfmt, and
    rust-analyzer are never downloaded; puts `CARGO_HOME` beside the checkout on `D:` (unpacking the registry took ~60 s
    on the network-attached `C:`, ~30 s there); and writes the profile tables where rust-cache hashes them, like
    `pinned-rust-toolchain`.
  - `core.autocrlf false` and `core.longpaths true` before the checkout, so the tree's bytes match every other OS's.
  - `tests` restores one Rust cache entry for both shards, `desktop-rust-windows-tests` (~1.1 GB: the registry, cargo's
    `bin` with cargo-nextest, and the dependencies' build), and never saves it: `ci-upkeep.yml`'s
    `warm-rust-windows-tests-cache` is its one writer, from a clean `target/` on `main`, like the macOS entry. It builds
    both shards' argument sets into it.
  - `lane` restores the same entry, though clippy only checks the dependencies: their build scripts, C code, and proc
    macros come built, which took clippy from 9.5 min to 6.3 on one machine at no cache budget. An entry holding the
    dependencies' check metadata too would reach 3.8, for more of a budget that's already spent (all three on one
    runner, run 50940406549, 2026-12-22).
  - Defender isn't touched: the image ships with its real-time scan off (`Get-MpComputerStatus`, same run).
  - The console prints one line per failing test and no output (`--failure-output never`): the known failures' panics
    filled GitHub's log limit on the first run, and the JUnit report (the `windows-test-report-*` artifacts) holds each
    one whole.
- **What's next**: retire the break report (`windowsPending` is empty, so it has nothing left to report), and read the
  causes still open on the known-failures list.
- **A Windows test run from Linux**: `docs/tooling/testing.md` § "Windows tests from Linux, under Wine".
- **Windows 10 on real hardware: `ssh mami`**, a 2-core laptop on Windows 10 22H2 with MSVC. Read
  `~/projects-git/vdavid/infra/mami-laptop/CLAUDE.md` first: the `D:` build drive needs unlocking, and the toolchain and
  the checkout (`D:\src\cmdr`) live on it. To run Cmdr's GUI on its desktop from the Mac, use
  `~/projects-git/vdavid/infra/mami-laptop/run-on-desktop.sh --unlock-d -- 'D:\src\cmdr\target\debug\cmdr.exe'`: it
  returns the program's logs and a screenshot (`--help` lists the options, like `--wait`, `--keys`, and `--close`).
  Before building there, follow the builder hygiene below. The builder's own milestone log:
  `docs/notes/windows-port/build-progress.md`.
- **Builder hygiene** (why: mami got too slow for David to use after about 24 hours of agent builds, 2026-11-19: 11
  leftover checkouts and five target dirs, about 170 GB on `D:`, plus idle `cmd` windows on the desktop):
  - **One agent at a time, and ask David before heavy use** (a cold workspace build, a whole-workspace nextest, a
    bundle). Check first: `Get-Process cargo,rustc,link,node,cargo-nextest,cmdr -EA SilentlyContinue` must come back
    empty.
  - **`CARGO_BUILD_JOBS=2`** for every build: 2 cores, 8 GB of RAM, and more jobs run out of page file
    (`os error 1455`).
  - **`CARGO_BUILD_JOBS=1` for anything that compiles the app crate's tests** (`cargo nextest run -p cmdr`, even
    `--no-run`): at `-j2`, `cmdr_lib` (lib) and `cmdr_lib --test` compile side by side, and together they pass the
    commit limit, so one `rustc` dies with `0xc0000409 STATUS_STACK_BUFFER_OVERRUN` (Rust's abort on a failed
    allocation, so it's memory, not the stack: `RUST_MIN_STACK` doesn't help) and the other with `os error 1453`. Peaks
    (private bytes): `cmdr_lib --test` 9.3 GB, `cmdr_lib` 6.6 GB, the bin's test 3 GB, on top of about 7 GB the idle box
    already commits. `-j1` builds it in 24 min with the dependencies warm; `CARGO_INCREMENTAL=0` and
    `CARGO_PROFILE_{DEV,TEST}_DEBUG=0` (over the default `line-tables-only`) each save under 5%, too little for `-j2`.
    (Verified on rustc 1.100.1, `D:\targets\memdiag\` logs, 2026-12-10.) Machine-side causes and the RAM math:
    `~/projects-git/vdavid/infra/mami-laptop/CLAUDE.md` § "Memory".
  - **Keep one warm pair, delete the rest**: one checkout `D:\src\cmdr-<slug>` with one `D:\targets\<slug>`, the most
    recent. When you're done, delete your checkout and target dir unless you're the newest pair, and check first that
    the checkout has nothing unlanded (`git status`, and its `HEAD` is on `origin/main` from the Mac, since the box
    can't push). `D:\src\cmdr` (the main checkout), `D:\src\mtp-rs`, `D:\src\menu-spike`, and `D:\tools\winapp-0.8.0`
    stay.
  - **Clean up after a desktop run**: a `start ... cmd /K` job leaves its window open, holding its folder; close it.
  - **Defender skips the build drive**: real-time scanning excludes `D:\` (set by the infra repo's
    `mami-laptop/setup-builder.ps1`), so `D:\src` and `D:\targets` are covered; on Windows, scanning every fresh `rlib`
    and object is the biggest cost in a Rust build. Real-time protection stays on for everything else (verified
    2026-11-19, `Get-MpPreference`, `Get-MpComputerStatus`). No process exclusions.

### Windows lane timings

What the 2026-12-22 speedup measured, and the ideas it ruled out, so nobody tries them twice. "Before" is the median of
green PR runs, 2026-12-09 to 12-21. "After" adds up the steps of one or two hand-run jobs each, on a warm cache imitated
on the runner (built, then the workspace's own artifacts deleted) plus the ~40 s its restore takes, so check it against
the first week of real runs.

- **Tests**: 21.9 min (17 runs) before. After, ~11 for a full run (`crates`, the slower shard, on a 9V74, run
  50952369214) and ~9.5 for an app change, which scopes to five crates (run 50956894789; 105 of the 237 narrowed `main`
  commits in that fortnight, of 401 that ran a Rust test). ~40 s of each is `verdict`.
- **Smoke**: 23.8 min (19 runs) before; after, 15.5 on a 7763, the slowest CPU (run 50952374299), so ~12.5 on a 9V74.
- **Clippy**: 13.6 min (17 runs) before; after, ~9 on a 9V74 (run 50940406549).

- **Compare runs on one CPU only.** `windows-latest` hands out several, and the slowest (EPYC 7763) takes ~1.3x the
  common one's (EPYC 9V74) time and ~1.7x the fastest's (EPYC 9V45). `windows-rust-setup` prints it (`CPU:`).
- **The app crate sets the floor**: one rustc process, ~5 min for its test build and ~6 for the smoke's. More runners
  don't split it; only a smaller `cmdr` crate does.
- **No gain**: `rust-lld` instead of `link.exe` (328 s against 332 for the app's test binary, both on a 7763), more
  codegen units for the smoke (349 s at 256 against 345 at 16), and dropping the app library's `staticlib` and `cdylib`
  crate types (338 s against 344).

## Windows E2E smoke

`e2e-windows-lane.yml`, one `smoke` job on `windows-latest` plus a marker job, called by `ci.yml`'s
`desktop-e2e-windows` on light and land runs whose change reaches the app (the `desktop-windows` filter: the E2E lanes'
shared `desktop-inputs` plus its lane file and setup action). It builds the E2E app for `x86_64-pc-windows-msvc` and
runs `apps/desktop/test/e2e-playwright/smoke.spec.ts` against it through `apps/desktop/scripts/e2e-windows.sh`: list a
folder, enter and leave it, copy, rename, delete to the Recycle Bin (read back through the shell's namespace 10), open
the in-page menu bar, and Quit from it, after which the script requires the process gone with exit code 0. Task 54 of
`docs/specs/windows-port-plan.md`. Like the Windows lane, the release gate skips it while the release ships no Windows
(`changes`' `windows-lanes`, § Windows lane).

- **Runtime**: ~12.5–15.5 min warm, 30+ cold (§ Windows lane timings). The `cmdr` crate itself is over half of the
  build, and no dependency cache saves it.
- **The build is cut down, the app isn't**: profile `e2e-light` (root `Cargo.toml`), `e2e` with our crates at
  `opt-level = 1` and no LTO, so it's still optimized, without debug assertions, with the frontend embedded. ❌ Not
  `opt-level = 0`: the stack bullet below measures frames shaped like a release's. The script also compiles the crates
  below the app while vite builds the frontend (`build_below_the_app`).
- **It holds the main thread's stack to half of Windows' 1 MB** (macOS and Linux give 8, which hides a deep one). The
  app logs each new depth (`ipc_dispatch.rs`), and the script prints them and fails past 512 KB. An unoptimized app once
  overflowed on the smoke's rename (runs 50929697662 and 50941896839); why, and how to reproduce one on Linux:
  `apps/desktop/src-tauri/src/commands/DETAILS.md` § "What a dispatch costs the main thread".
- **Non-blocking**: outside `CI OK`'s `needs` (`ciOKGateExempt` in `scripts/check/checks/ci-ok-gate.go`), so a red smoke
  shows on the PR without holding a land. Promote it into the gate once it has a green track record: drop the exemption
  and add `desktop-e2e-windows` to `ci-ok`'s `needs`.
- **Over TCP**: Windows has no Unix socket, so the app's Playwright plugin listens on loopback `CMDR_PLAYWRIGHT_PORT`,
  and the suite dials it (`apps/desktop/test/e2e-playwright/DETAILS.md` § "The Windows arm").
- **Caching**: restore-only rust-cache entry `desktop-e2e-windows` (the `e2e-light` profile's dependencies), written by
  `ci-upkeep.yml`'s `warm-e2e-windows-cache` on `main` and pruned by `prune-after-e2e-windows`. It's one more multi-GB
  family against the 10 GB ceiling (§ Build caching); drop it first if the repo runs tight, at the cost of cold builds.
- **By hand**: `gh workflow run e2e-windows-lane.yml --ref <branch>` once the lane file is on `main`; on a Windows
  desktop session, `./scripts/e2e-windows.sh` from `apps/desktop` (Git Bash).
- **Evidence on failure**: the `e2e-windows-smoke` artifact (the app's output, its data dir with logs, and Playwright's
  `test-results/`).

## OpenSSF Scorecard

`scorecard.yml` runs `ossf/scorecard-action` and publishes to the public API that backs the README badge and
`https://scorecard.dev/viewer/?uri=github.com/getcmdr/cmdr`; the SARIF lands in the repo's code-scanning tab. The API
verifies the workflow before accepting a result, so keep it minimal (the header comment lists the rules). Run it locally
with the `scorecard` release binary:
`GITHUB_AUTH_TOKEN=$(gh auth token) scorecard --repo=github.com/getcmdr/cmdr --show-details` (the `gcr.io` image needs a
billed GCP project).

Where the score stands (public API, 2026-10-13: 7.6, with Vulnerabilities at 5 and SAST at 7; the fixes for both landed
2026-10-14 and should take it to ~8.1 once pushed). Two `pnpm check` lanes keep it from sliding back, and
`workflows-hardening` holds the rest:

- **`scorecard-local`** runs Scorecard's own file-based checks (Binary-Artifacts, Dangerous-Workflow,
  Dependency-Update-Tool, Fuzzing, License, Pinned-Dependencies, SAST, Security-Policy, Token-Permissions) on the
  tracked tree, and fails on any new `Warn:` finding. Accepted findings and floors, each with its reason:
  `scripts/check/checks/scorecard-local-baseline.json`. How it works: `scripts/check/checks/DETAILS.md`.
- **`osv-scanner`** is Scorecard's Vulnerabilities check, run the same way, with a fix-age grace (below).
- **Held by `workflows-hardening`**: Pinned-Dependencies' GitHub Actions half, Token-Permissions (every workflow has a
  read-only top-level `permissions:`, jobs ask for write themselves), part of Dangerous-Workflow (no
  `pull_request_target`), and SAST's PR half (CodeQL must trigger on `pull_request`).
- **SAST** scores the merged PRs in its window by whether CodeQL checked their head commit. Renovate's PRs count as
  merged, so `codeql.yml` runs on PRs; push-only CodeQL scored 7. With no merged PRs, it scores on whether a CodeQL
  workflow exists.
- **Binary-Artifacts**: the one binary is `tools/intellij-plugin/gradle/wrapper/gradle-wrapper.jar`. Scorecard stops
  counting it only when a `gradle/actions/wrapper-validation` workflow has a successful run on `main`'s latest commit,
  so `gradle-wrapper.yml` runs on every push with no path filter (10 s). A push's Scorecard run could in theory finish
  first and still see 9; the next run corrects it. `scorecard-local` can't see that run, so its floor is 9.
- **Signed-Releases** looks at the last five releases and gives 10 only when each carries a `*.intoto.jsonl` provenance
  asset (`docs/guides/releasing.md`). Releases before v0.51.0 have none, so it climbs back to 10 on its own as new
  releases replace them.
- **Structurally low for a solo, no-PR project**: Branch-Protection and Code-Review (#380 weighs an automated reviewer,
  which wouldn't move Code-Review). CI-Tests scores Renovate's PRs, which CI checks.
- **Structurally capped**: License (BSL isn't OSI, 9), CII-Best-Practices (the "passing" badge needs an OSI license;
  registering as "in progress" would score 2), Contributors.
- **Vulnerabilities is 10 minus a raw OSV count** over every lockfile, not cargo-deny's macOS-scoped view. The
  `osv-scanner` lane runs the same sweep: a new advisory warns while its fix is under six days old, then fails, and its
  pass is trusted for a day only, so the daily `advisories.yml` run surfaces a new one. Per-lockfile `osv-scanner.toml`
  files (root, `convert-clip-model/`, `fuzz/`, `benchmarks/smb/`, `scripts/release-finish/`) ignore what can't put the
  shipped app at risk, each with its reason: the frozen CLIP-conversion pins, Linux-only GTK/Wayland crates, build- and
  test-only crates, dev-only npm tooling with no fix, "unmaintained" notices with no known vulnerability (`ttf-parser`,
  five `unic-*` crates, each naming the upgrade that drops it), and `block-buffer` 0.10's corrupt-cursor panic, which no
  input in the app can trigger. ❌ Never ignore a vulnerability that applies to the shipped app. Preview with
  `pnpm check osv`; ❌ not a bare `osv-scanner scan source -r .` in a worktree, whose walk silently finds nothing (the
  main clone ignores `.claude/worktrees/`).
- **Pinned-Dependencies' container half**: every pulled image is digest-pinned, and Renovate's `docker images` group
  keeps the digests fresh (`renovate.json`). Two accepted gaps hold it at 9: `FROM ${BASE_IMAGE}` in the E2E
  `Dockerfile` (our own locally built base, with no registry digest) and the website `Dockerfile`'s
  `npm install --global pnpm@<exact>`. Fixing only the second leaves 9 (simulated with scorecard v5.5.0, 2026-10-13),
  and the first means folding the E2E image into `Dockerfile.base` as a stage, at the risk of its ~1 s rebuild.

## CodeQL

`codeql.yml` runs CodeQL (`build-mode: none`, the default `code-scanning` suite) on GitHub Actions workflows, JS/TS, and
Rust. Rust takes ~6x the other two together (12–20 min on a runner), so a PR never runs it and a push to `main` runs it
only when Rust sources changed; the weekly run and a dispatch always run all three. A Rust finding surfaces after
landing, and the release gate's open-alert check holds the next release on it. SAST only needs CodeQL to have run on a
PR, not on every language. The Rust extractor analyzes the shipped target (`aarch64-apple-darwin`) with `cfg(test)` off,
through `CODEQL_EXTRACTOR_RUST_OPTION_*` env vars.

- **What it scans**: `.github/codeql/codeql-config.yml`. Test code, fixtures, the E2E harness, and generated files stay
  out (their hard-coded passwords and `http://` URLs are the point of a test), and `rust/cleartext-logging` is excluded:
  it judges by identifier name and flagged 38 log lines, none logging a secret.
- **Blocking**: `.github/codeql/filter-sarif.sh` drops the findings `accepted-findings.json` lists (rule + file, each
  with a reason), uploads the rest, and fails the run on anything at security-severity 7.0+ or level `error`. A false
  positive in shipped code goes in that list; ❌ don't dismiss it in GitHub's UI, which the run can't see.
- **Name heuristic**: `rust/hard-coded-cryptographic-value` flags any literal passed to a parameter named exactly
  `password`, `iv`, `nonce`, or `salt` (`HeuristicSinks` in `github/codeql`'s
  `HardcodedCryptographicValueExtensions.qll`, read 2026-12-24), so give such a parameter in non-crypto code another
  name, like the fuzz generator's `stream` in `cmdr-operations`' `fuzzing/local/world.rs`.
- **Release gate**: `scripts/release-codeql-gate.sh` needs a green CodeQL run on the released commit AND no open high or
  critical CodeQL alert on `main` (which catches a Rust finding from an older run). `release.sh` dispatches that run on
  the release branch; the release's CI gate (`scripts/release-finish/ci.go`) calls the script on the commit whose full
  CI run counted, with `--wait` on the laptop and without in `release-pipeline.yml`'s `ci-gate` job, behind the same
  bypass (`docs/guides/releasing.md` § The CI gate).
- **Run it locally** (the action's own bundle, `codeql-bundle-v<cli>` from `github/codeql-action` releases, with the CLI
  version in that action tag's `src/defaults.json`):
  `codeql database create db --language=rust --build-mode=none --codescanning-config=.github/codeql/codeql-config.yml`
  (with the two Rust env vars set), then `codeql database analyze db --format=sarif-latest --output=rust.sarif`, then
  `filter-sarif.sh rust.sarif out.sarif`. Timing on an M-series Mac (CLI 2.27.1, 2026-10-08): Rust 8.5 min, JS/TS 1.3
  min, Actions 10 s.

## Light runs and land runs

An agent pushes each milestone with `pnpm land -no-wait`, and most of those pushes are never landed as they are. So a PR
run is **light** until someone asks to land its head: `desktop-rust-macos`, `desktop-e2e-linux`, and `e2e-base-image`
skip, and every other lane runs as usual, the hosted Rust lanes (`desktop-rust` with its `module-cycles` job,
`desktop-rust-fixtures`, `desktop-rust-windows`) included. macOS stays land-only because its runner is David's M1, which
he works next to; E2E because it builds the whole app and is usually the critical path. `pnpm land` asks by adding the
PR's `land` label; that `labeled` run, any re-run of it, and every later push while the label stays are **land runs**,
where every lane the change needs runs or skips as a verified marker (§ Lane markers), the same gate as before.

- **The gate's name is the line `main` holds.** `ci-ok`'s `name:` is `CI OK` on a land run and `CI light` on a light
  one, so a light run's green gate is a check the ruleset doesn't accept. GitHub creates a job's check run only when the
  job is queued, after its `needs` finished, with the name already evaluated. Verified on throwaway PR #976 (2026-11-05)
  against a temporary ruleset requiring `PROBE OK` on `refs/heads/probe-ruleset/**`: no gate check run existed while its
  `needs` job ran; a push of a SHA carrying only a green `PROBE light` was refused with
  `GH013 ... Required status check "PROBE OK" is expected`; a SHA whose newest run carried a green `PROBE OK` was
  accepted after an OLDER light run's re-run finished later. A NEWER light run does hide a green `CI OK`
  (`scripts/land/DETAILS.md` § Gotcha: GitHub reads only the newest run on a commit). The real gate on PRs #977/#978:
  `docs/notes/ci-light-runs-2026-11-05.md`.
- **Never a skipped `CI OK`**: GitHub counts a skipped required check as passing, and a skipped job does get a check run
  (`Full run (run_all)` reads `skipped` on every PR). The gate runs on `always()`, so its name is always the evaluated
  one. A failed `changes` on a pull request names it `CI light`, red.
- **The mode is the event payload** (`changes`' `mode` step): non-PR events (pushes to `main`, dispatches, the schedule)
  are always land runs, so `main`, `run_all`, and releases are untouched; a PR is a land run when its payload carries
  the `land` label or its author is a bot (Renovate automerges on green `CI OK`). Labelling a PR needs triage access,
  which a fork's author lacks, and a re-run keeps its payload, so it keeps its mode. Asking only ever adds lanes, so no
  fork-controlled input can turn a light run into a passing one. A fork PR's run executes the fork's own workflow, which
  the approval rule for outside contributors guards (§ The light lane).
- **Any other label** also starts a `labeled` run. It checks nothing (`verified` is set), sits in a concurrency group of
  its own, so it can't cancel the PR's real run, and is titled `Light: checks nothing (the <label> label): <PR title>`
  with its gate named `CI label only` (`changes`' `ignored` output). Why: a PR opened with `claude-created` starts one,
  and when its gate was `CI light` too, it went green in a minute beside the real light run's red one and read as the
  verdict (PR #1326, 2026-11-21). The title keeps the `Light: ` prefix, so `pnpm land` never waits on it, and the ETA
  skips it (`isLabelRun`).
- **A docs-only PR is the exception**: its light run's gate is `CI OK`, since no lane was held back (§ The docs-only
  fast path).
- **`run-name` titles a light run `Light: <PR title>`** (other runs keep GitHub's default, which an empty `run-name`
  falls back to), so `pnpm land` waits only on land runs (`scripts/land/DETAILS.md` § Decision: ask for a land run). It
  mirrors the `mode` step; drift there can only make `land` wait on the wrong run, never land on one.
- `ci-coverage` rule 5 pins the gate's name expression and the `land` output to `mode`
  (`scripts/check/checks/ci-ok-gate.go`).
- **Cost of the trade**: a light run runs no macOS build or E2E, so a macOS-only slip or an E2E failure shows at land
  time instead of at the milestone. Linux clippy and tests, module cycles, and the Windows compile run light since
  2026-11-21 (David: "CI is free"), after PR #1313 met a module cycle 20+ min into a landing. A Rust-touching push adds
  about 70 hosted job-minutes (PR #1328's light run 44932475102, 2026-11-21: Rust lane 43 across its six jobs, fixtures
  18, Windows 7.5) and finished in 16.5 min wall, set by `module-cycles` (13 min cold: 4 of them the cargo-modules
  install that `warm-rust-cache` removes, 7.5 the analysis). Free on this public repo, but each takes slots from the
  account's 20-job concurrency budget (§ Build caching, Critical path). Docs-only pushes stay cheap: the Rust filters
  exclude `CLAUDE.md` and `DETAILS.md`.

## Branch protection

`ci-ok` is the single required status check, and `main`'s ruleset names it by its check-run name, **`CI OK`**, which the
job reports on land runs only (§ Light runs and land runs; ❌ don't change the job's `name:` expression). It needs every
job in `ci.yml` except the post-land deploy (`deploy-website`), `changes` included, and passes only when each result is
`success` or `skipped` and `changes` is `success`. A lane skipped by change detection passes; a failed `changes`, which
skips every lane, is red. A lane that calls a lane file reports its whole file's result, so a red job inside it fails
the gate.

One more condition, for the headless fixer's GitHub App only: a change it authored or dispatched that touches a path in
`.github/workflows/sensitive-paths.txt` keeps `CI OK` red until David approves the PR's head, and his approval reruns
the job by itself (`sensitive-path-approval.yml`). Everyone else's runs pass that step untouched.
`scripts/slow-checks-fixer/DETAILS.md` § The sensitive-path gate.

One exception: on a `main` push, a `cancelled` `desktop-rust-macos` passes when `main` has moved past the commit (the
current head differs from it and `compare/{sha}...{head}` reads `ahead`), because a newer push replaced it in the lane's
shared group (§ macOS lane). The gate logs the head that covers it. Any other event, any other cancelled job, or a
failed lookup stays red.

It must report on EVERY run, because GitHub counts a skipped required check as passing and a missing one waits forever:

- `if: always()`, never `!cancelled()`, so a cancelled run reports red instead of skipped.
- The `pull_request` trigger takes no `paths` / `paths-ignore`: a docs-only PR still runs `changes`, the light lane, and
  the gate. Lanes gate on the `changes` filter instead.

`ci-coverage` rule 5 (`scripts/check/checks/ci-ok-gate.go`) enforces all three, plus the verified-push skip (§ Landing
doesn't re-run the suite); a job that genuinely shouldn't gate goes in its `ciOKGateExempt` map with a reason.

## Triggers and concurrency

Feature branches run CI through their PR (the land script opens it on the first push), as `pull_request`; `push` covers
only `main`, for the post-land deploy; the release's full run is a dispatch on its release branch. So a branch push runs
CI once. On a PR, `dorny/paths-filter` lists the PR's files through the API (the whole branch delta against the base, no
history needed; verified in run 38431502003, 2026-10-13: "Fetching list of changed files for PR#402 from GitHub API").

`ci.yml` and `codeql.yml` share one `concurrency` shape: a PR's new push cancels its older run, while `main` pushes and
dispatches each get their own group (the run ID). A shared group with `cancel-in-progress: false` still isn't safe for
`main`: GitHub cancels a QUEUED run when a newer one joins the group, which would drop a deploy or leave a release
commit without its run. That cancel is exactly what the macOS lane wants on `main`, so it has a job-level group of its
own there (§ macOS lane). `gradle-wrapper.yml` runs on PRs only when they touch the wrapper.

### Landing doesn't re-run the suite

CI never re-tests a tree it already passed. The `changes` job's `verified` step recognizes three cases, two on a `push`
and one on a PR. A landed commit already went green on its PR, and on a `push` it's recognized two ways:

1. **Fast-forward** (`pnpm land` when `main` didn't move): the pushed SHA is the PR's head, so its own check runs
   (`checks: read`) carry a completed, successful `CI OK` from GitHub Actions.
2. **GitHub merge commit** (`pnpm land` when `main` moved, `scripts/land/DETAILS.md`; also a rebase or squash merge made
   on GitHub): the pushed SHA is new, so the step asks `repos/{repo}/commits/{sha}/pulls` (`pull-requests: read`) for a
   merged PR into `main` whose `merge_commit_sha` is exactly the pushed SHA, then requires that same green `CI OK` on
   the PR's `head.sha`. It logs the PR and head it trusted. A merge commit is its PR's `merge_commit_sha` and the push's
   `github.sha` (verified on cli/cli PR #14858's merge commit 8553724d1, `gh api .../commits/{sha}/pulls`, 2026-10-30);
   for a rebase merge it's the last replayed commit, the push's `github.sha` too (PRs #642 and #644, 2026-10-21).

Either way `verified` is set, every lane output reads `false`, and the light lane skips too. `CI OK` then reports green
on the push in about a minute, and `deploy-website` runs off the raw `website-changed` filter. Anything else (an admin
push, a PR whose head never went green, an earlier commit of a replayed series) runs in full; so does any failed lookup.
(Verified on the first real land, run 39137865939, 2026-10-18: every lane skipped.)

3. **A PR whose tested tree already passed**: a `pull_request` run tests `refs/pull/N/merge`, checked out in `changes`.
   When that merge's tree is byte-identical to the PR head's tree (the base hasn't moved past the head's parent) and the
   head already carries a green `CI OK` from GitHub Actions, the lanes skip. Since `main` only moves forward, the run
   that went green tested that same tree. The case it's for is a release's merge-back (`pnpm land -merge`, whose head is
   the release commit the release gate's `run_all` run passed): its version bump lights up every filter, and it used to
   re-run the whole suite (31 min for v0.56.0's PR #712). A new push to the PR has no `CI OK` yet, so it runs as before;
   a moved `main` makes a new tree, so it runs too. Not yet seen live: the next release's merge-back is its first real
   test.

- **Dispatches always run in full**, so the release's `run_all` run (`docs/guides/releasing.md` § The CI gate) is
  unaffected: the lookup runs on pushes and PRs only.
- **Trust**: it trusts a `CI OK` from GitHub Actions on the SHA or on the merged PR's head, which is exactly what
  ruleset B trusts when it lets the push or the merge land. Fork PRs need no special case: their head still needs our
  own green `CI OK`.
- **The accepted gap**: a merge commit onto a moved `main` makes a tree the PR's run never saw, so a semantic clash
  between two PRs that each passed alone (no textual conflict) isn't caught on `main`. The next PR's run catches it,
  because a `pull_request` run tests `refs/pull/N/merge` (the PR merged with the current `main`), and so does the
  release gate's full run. David chose this (2026-10-21): re-running the suite after every such land cost 255 macOS
  minutes for six lands in one night, more than all PR runs together, and the macOS runners are the bottleneck.
- `ci-coverage` rule 5 keeps it whole: every lane's `if:` reads `needs.changes.outputs`, and every filter-derived
  `changes` output is gated on `steps.verified` (outputs named `*-changed` are the raw filter, for deploys).
