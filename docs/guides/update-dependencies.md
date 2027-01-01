---
description: How to update project dependencies
---

# Update dependencies

## Who updates what

Renovate (`renovate.json`) opens a PR for every lane and automerges it on green CI: desktop (Rust and JS together),
website, Cloudflare apps (`api-server` + `analytics-dashboard`), linters and formatters, Docker images, the weekly lock
file refresh, security advisories, David's own crates (`smb2`, `mtp-rs`, no age gate), and majors (monthly, one PR
each). The finisher (below) regenerates what a bump leaves stale, so a clean bump lands with nobody involved.

What's left for a human:

- **A red Renovate PR**: a bump that needs code changes (a semver-minor Rust crate can break compilation for real:
  `russh` 0.62.7 → 0.63.0 changed `check_server_key` and broke `cmdr-sftp`, 2026-09-19). The M1 fixer tries it first, up
  to two times per PR (never the `tauri` group or the specta pin): it pushes a fix labeled `sensitive-path` with
  auto-merge on, so David's approval of the new head is the one click that merges it, or it labels the PR `needs-human`
  with its notes in a comment. A `needs-human` PR, or one the fixer hasn't reached, is yours: take it in the weekly
  pass, or now. Commenting keeps the fixer off it. `scripts/slow-checks-fixer/DETAILS.md` § Red Renovate PRs.
- ❌ **An interactive session never pushes to a `renovate/*` branch.** It pushes as David, so `main`'s "PR with
  approval" ruleset (`require_last_push_approval`) can't count his approval of his own push, and Renovate never
  automerges a branch someone else committed to: the PR sits green and unmergeable (#1727, 2026-12-07). Instead, start a
  worktree from the Renovate branch (`new-worktree.sh <slug> origin/renovate/<lane>`), fix it there, and `pnpm land` it
  like any change, then close Renovate's PR with a one-line "landed on `main`" note. Renovate doesn't reliably close it
  itself: #1599 and #1727 stayed open through its later runs (2026-12-08). Closing it doesn't make Renovate re-propose
  the update, since `main` already holds it.
- **The self-update path** waits on the Dependency Dashboard (issue #11) for a ticked box, because a broken self-update
  can't be fixed by a later release: every Tauri-family update (the `tauri*` crates, `@tauri-apps/*`, and `muda`, in
  their own `tauri` group, patches included), and majors of the updater's signature check and of
  `crates/cmdr-update-trust`'s dependencies. `renovate.json`'s two rules list them and say why. Read the release notes
  before ticking; a Tauri minor can need real work (2.12 → 2.13 needed a vendored plugin and a `muda` pin).
- **Pinned shut on purpose**: the specta trio, `typescript` 7, `zbus` 6, listmonk's Postgres 19, the vendored `memmap2`,
  and the rest of the `enabled: false` rules, each with its reason.
- **What Renovate can't see**: the weekly `/weekly-upgrades` pass (a user-level command in `~/.claude/commands/`, since
  it also covers the sibling repos, infra, and the Mac itself) sweeps the rest, below.

### How a Renovate PR merges

- **New PRs open on Monday mornings** (`schedule`, `Europe/Stockholm`); majors on the first of the month, security fixes
  and David's crates any time.
- **Renovate merges a green PR itself, at any time** (`platformAutomerge: false`, `automergeSchedule: ["at any time"]`,
  `updateNotScheduled: true`). Each run of the Mend-hosted app (roughly hourly) merges every open automerge PR whose
  checks are green, through the API, as the `renovate` app (2740), which is a bypass actor on `main`'s "PR with
  approval" ruleset (`scripts/land/DETAILS.md` § The rulesets). `CI OK` is still required: that ruleset has no bypass.
- **The fast path merges within seconds of the head going all-green**: `.github/workflows/renovate-merge.yml` merges a
  `renovate/**` PR as the finisher App (squash, like Renovate, pinned to the checked head with `sha`). Why: an hourly
  look loses the race on a busy day. `main` moves in between, the PR conflicts on `pnpm-lock.yaml`, Renovate rebases, a
  fresh 30–60 min CI starts, and it repeats (#1599 rebased 22 times on 2026-12-07 and never merged). Renovate's own
  automerge stays the fallback for anything it refuses, and every refusal only logs.
- **Its guards**, each read from the API: the PR is open, Renovate's (user 29139614), from this repo, into `main`, and
  not a draft, and the event's SHA is its head; no `needs-human` label; every commit authored by `renovate[bot]` or
  `cmdr-renovate-finisher[bot]` (364988125) AND made and signed by GitHub (`web-flow`, 19864447), so a person's commit
  or a git push under a borrowed email fails it; Renovate's own bar, all green: `renovate/stability-days` is `success`
  on Renovate's newest commit (or on the head), every other commit status on the head is `success`, and every check
  run's newest attempt on the head is done and not red (success, neutral, or skipped); the newest `CI OK` from GitHub
  Actions (15368) is green; GitHub says `mergeable`. Ids, never names.
- ❗ **Why the release-age status is a guard**: `CI OK` alone let it merge before the 3-day window passed (#1731 had
  green CI while `renovate/stability-days` was pending, 2026-12-08).
- ❗ **Renovate gone quiet?** It can stop on something in the repo that's fine for every tool of ours: a `:peer`
  override in `pnpm-workspace.yaml` ended every run here for eight days (2026-12-21 to 2026-12-29). The signs: the
  dashboard's "updated" date is over a day old, or a Monday brings no PRs. To see the error, run it from a worktree,
  read-only, with a copy installed outside the repo: `GITHUB_COM_TOKEN=$(gh auth token) LOG_LEVEL=debug LOG_FORMAT=json
  <dir>/node_modules/.bin/renovate --platform=local --dry-run=lookup`. A healthy run's log also lists every update with
  its age, which makes it the best source for the pass below.
- ❗ **Docker images need a versioned tag** (`nginx:1-alpine`, never `nginx:alpine`): Renovate ages a digest refresh by
  when Docker Hub last pushed the newest version its tag matches, so a tag without a version is held forever, and
  nothing says so. `renovate.json`'s `timestamp-optional` rule for versioned digests keeps the `docker images` PR's
  `renovate/stability-days` from hanging; its description has the mechanism.
- ❗ **Why it's read on Renovate's commit**: Renovate posts it on a finisher head only on its next hourly run (#1599's
  had none yet), which would cost lockfile bumps the fast path. Renovate's commit decides every version; the finisher
  only regenerates notices, the fuzz lock, and formatting, and the author guard leaves only its commits after it. The
  head still counts, since a window that passes after the finisher committed shows only there.
- ❗ **Why these triggers**: anything that can be the last to turn a head green. `workflow_run` on CI (`CI OK` is its
  last job; `sensitive-path-approval.yml`'s `CI OK` rerun fires it again), CodeQL, and the Renovate finisher, plus
  `status` when `renovate/stability-days` turns `success`. `check_suite` never fires for a suite Actions made, and
  `check_run` would start a run per check (~50 a head). It runs from `main` with the repo's secrets, so it checks out no
  code and runs nothing of the PR's; `workflows-hardening` lets a code-free `workflow_run` job through on the same-repo
  guard alone, and demands a push to `main` the moment it gains a checkout, a local action, or a cache. The App's key
  reaches only the token step, after the guards.
- ❗ **Why not GitHub's native auto-merge**: it waits for the one required approval even when the PR's author is a
  bypass actor, so `platformAutomerge: true` never merged anything. And with `updateNotScheduled: false`, Renovate
  skipped every branch outside the Monday window, so a PR could only merge if CI went green inside the job that created
  it. Verified 2026-12-04 in Renovate's own Mend job log and GitHub's data: for #1599, CI went green at 02:01 UTC, and
  the next job (06:37 UTC) logged `Package not scheduled` → `Skipping branch update as not within schedule`. #1599 and
  #1600 sat unmerged from 2026-11-30.
- ❗ **Renovate rebases a PR only on a conflict** (`rebaseWhen: conflicted`). The default rebases an automerge PR on
  every push to `main`, and a red one re-ran the full CI on each landing: #486 burned about 15 runs in two days on a
  fixture change no rebase could fix. `main` doesn't require up-to-date branches, so automerge works without it. The
  accepted cost: two automerged PRs can land without CI ever seeing them together, which the lanes' disjoint files make
  unlikely to matter. A red Renovate PR needs a fix (the M1 fixer's, above, or a human's), or a ticked "rebase" box on
  the PR once `main` holds one.

### The Renovate finisher

`.github/workflows/renovate-finisher.yml` finishes a Renovate branch the way a local `pnpm check` would, so a lockfile
bump can go green unattended. The checks REGENERATE these files on a local run and only VERIFY in CI, and Renovate can't
run the regeneration itself (`postUpgradeTasks` needs `allowedCommands`, self-hosted admin config the Mend-hosted app
doesn't expose).

- **Three files**: `renovate-finisher.yml` takes the push and calls `renovate-finisher-run.yml`, which holds the two
  jobs below; `renovate-finisher-sweep.yml` retries red heads.
- **Trigger**: a push to `renovate/**` by `renovate[bot]` (user 29139614) whose newest commit Renovate authored. ❗ Push
  only: a push runs in the Renovate branch's own cache scope. The run executes code the bump brought in, so from a
  `schedule` or `workflow_dispatch` (which run in `main`'s scope) an install script could plant an Actions cache entry
  that `main`'s CI or a release build later restores. CodeQL flags that (`actions/cache-poisoning/poisonable-step`), and
  its high alerts block a release: they stopped 0.63.0's first `release-finish.sh` on 2026-12-05.
- **Daily sweep** (`renovate-finisher-sweep.yml`, 06:41 UTC, plus `workflow_dispatch`, both from `main` only): every
  open Renovate PR whose head is still Renovate's own commit and whose `CI OK` isn't green gets its "rebase/retry" box
  ticked, unless a push run on that head succeeded (it found nothing stale, so a retry can't help) or is still going.
  Renovate then rebases onto `main` and pushes, and the push run finishes the new head with `main`'s current fixers.
  Why: a finisher fix that lands otherwise helps a red PR only after Renovate pushes again (#1599 sat red on a
  `rustfmt.toml` refusal the fix had since allowed). The sweep checks out and runs no repo code; it reads PRs and checks
  and edits a PR body (`pull-requests: write`). A head still red after its retry gets ticked again the next day.
- **What it regenerates** (the check runner without `--ci`): `third-party-notices` (`THIRD-PARTY-NOTICES.md` and
  `third-party-packages.gen.json`, stale on every lockfile change), `fuzz-lock-in-step` (`fuzz/Cargo.lock`, which a
  local run now brings in step itself, one `cargo update --precise` per drift), and the formatters a formatter or
  toolchain bump moves (`oxfmt`, `rustfmt`, `gofmt`). `pnpm dedupe` needs nothing: Renovate's `pnpmDedupe` runs it.
- **The commit**: sent through GraphQL `createCommitOnBranch`, so GitHub signs it, with `expectedHeadOid` set to the
  pushed SHA (a newer Renovate push wins, and its own run takes over). A fixer that can't finish still lets the others'
  rewrites land, then reds the run.
- ❗ **Two jobs, because the fixers run code the bump brought in** (install and build scripts), and the commit
  automerges once CI is green. `regenerate` runs the fixers with no secrets and hands over the rewritten tracked files
  as data (`{path, base64 contents}`). `commit` never checks out or runs repo code; it's the only job with the App's
  key, and only in its token step. One job wasn't enough: a step can plant env vars for every later step in its job
  (`$GITHUB_ENV`, for example `NODE_OPTIONS` into the token action), so a secret there is reachable by anything an
  earlier step started.
- ❗ **`commit` lands only what a fixer owns**: the two notices files, `fuzz/Cargo.lock`, and formatter-owned extensions
  (`*.rs`, `*.go`, and oxfmt's JS/TS/Svelte/JSON/Markdown/CSS/HTML/YAML/TOML set; oxfmt's 2026-12 bump reformatted
  `rustfmt.toml`, which the first version of the list refused). Never anything under `.github/`, `scripts/check/`,
  `scripts/land/`, or `vendor/`, and never a manifest, lock, toolchain pin, or policy file (`Cargo.toml`,
  `package.json`, `.cargo/config.toml`, the root `Cargo.lock`, pnpm's lock and workspace files, `.mise.toml`,
  `rust-toolchain.toml`, `deny.toml`, `osv-scanner.toml`), whatever the extension. Any other change, or a deletion,
  commits nothing: something besides a fixer touched the tree, and the branch needs a human. The lists live in the run
  file's "Refuse anything a fixer doesn't own" step.
- **Loud when stuck**: the run's `report` job comments on the PR and adds the `needs-human` label (creating it if
  missing) when `commit` refuses (naming each path and why), the change list is malformed, a fixer couldn't finish (even
  with nothing to commit), the regenerate job stopped in setup, or GitHub turned the commit down; then it reds the run.
  One comment per head (a hidden `<!-- renovate-finisher: <sha> -->` marker), so a rerun on the same head doesn't repeat
  it. A later clean finish of the branch takes the label off. A head that moved meanwhile stays quiet: its own run
  reports.
- **Which token labels and comments**: the job's `GITHUB_TOKEN` with `issues: write` and `pull-requests: write`, granted
  to `report` alone (the caller's `finish` job caps the run at that; `regenerate` and `commit` ask for
  `contents: read`). `report` runs no repo code and holds no secret. The App stays Contents-only on purpose: it holds
  the key that can push to automerging branches, so it gets no extra reach.
- **No loop, and Renovate keeps the branch**: the finisher's commit fails the trigger's author test, and
  `gitIgnoredAuthors` in `renovate.json` lists its email, so Renovate still treats the branch as unmodified: it keeps
  rebasing it (dropping the finisher's commit, which the next run makes again) and merges it on green.
- **Why an App token**: a push with the built-in `GITHUB_TOKEN` starts no workflow, so CI would never test the fixed
  head. The App's push does.

The App, **`cmdr-renovate-finisher`** (created 2026-12-04):

- **Ids**: Client ID `Iv23liAvIboS5Em3kllB` in repo variable `RENOVATE_FINISHER_CLIENT_ID`, which the token step reads
  (App ID 6064135 also sits in `RENOVATE_FINISHER_APP_ID`, for reference only); private key in secret
  `RENOVATE_FINISHER_PRIVATE_KEY`. Its bot is `cmdr-renovate-finisher[bot]`, user 364988125, committing as
  `364988125+cmdr-renovate-finisher[bot]@users.noreply.github.com`.
- **Permissions**: Contents read and write, Metadata read, nothing else; installed on `getcmdr/cmdr` only. The workflow
  asks for `contents: write` alone, and it never touches `.github/workflows/` (that would need Workflows).
- **Why its own App, not the "Cmdr M1 agents" one**: the sensitive-path gate holds every change the M1 agents App makes
  to a lockfile or manifest for David's approval (`scripts/slow-checks-fixer/DETAILS.md` § The sensitive-path gate), so
  every finished dependency PR would wait on him.
- **Its one bypass**: "PR with approval", so `renovate-merge.yml` can merge a green Renovate PR (§ How a Renovate PR
  merges). `CI OK required` and `signed commits` hold it like everyone else, so it can't land a red or unsigned head.
  The trade: its key can now merge any PR with a green head, so it stays in jobs that run no repo code.

❗ **History worth keeping**: before the finisher, every desktop-group PR was red by construction on the stale notices
(PR #41 closed unmerged, PR #97 red for five days), so the desktop and major lanes were dashboard-only. If the finisher
stops working, that's the symptom to look for.

### Lock file maintenance

Every Monday Renovate opens one "Lock file maintenance" PR that refreshes `Cargo.lock`, `fuzz/Cargo.lock`, and
`pnpm-lock.yaml` (Go has no lock maintenance, and needs none: MVS never moves a version that `go.mod` doesn't name). It
exists for transitive deps that a manifest range already admits, where no update PR ever comes: `tauri = "2"` let `wry`
sit two weeks behind a crash fix until 2026-12-04.

- **Age gate**: `minimumReleaseAgePackageManagerSync` (experimental in Renovate) passes the 3-day window to the package
  managers, which apply it to every resolved package: cargo through `CARGO_REGISTRY_GLOBAL_MIN_PUBLISH_AGE` (honored
  from Rust 1.100, our pin), pnpm through `pnpm-workspace.yaml`'s `minimumReleaseAge` (pnpm 12.3+). Without the flag,
  the branch has no release timestamp and Renovate holds it forever. Verified against the Renovate docs' "Minimum
  Release Age" page, 2026-12-04.
- **Dedupe**: the top-level `postUpdateOptions: ["pnpmDedupe"]` runs `pnpm dedupe` on every pnpm update Renovate makes,
  this one included. It's a built-in option, so the Mend app runs it; `postUpgradeTasks` it can't.
- **`fuzz/Cargo.lock`**: its own package file, refreshed in the same run against the same registry snapshot, so it lands
  in step with the root lock. If a crate still drifts (a root-only upper bound can hold a line back), the finisher's
  `fuzz-lock-in-step` run moves it, or its message names the `cargo update -p … --precise` it couldn't do.
- **Pins hold**: the lock refresh stays inside each manifest range, so exact pins like the specta trio's `=2.0.0-rc.24`
  don't move. `renovate.json`'s `enabled: false` rules match packages, not lock refreshes; the `benchmarks/smb/**` rule
  matches by file and so skips that lock too.
- **Automerges on green**: the finisher regenerates the third-party notices the refresh leaves stale, so a clean refresh
  lands by itself. One that breaks the build goes red and waits; the weekly pass then takes its lock files (step 1
  below).

## The pass

Work in a worktree. Take npm and Cargo in **separate commits**, so a bisect can tell them apart.

1. **Read the open Renovate PRs** (`gh pr list --author app/renovate`) **and the dashboard** (`gh issue view 11`). Green
   PRs merge by themselves, so whatever is open is red (it needs a fix: on its branch, or taken into this pass) or
   waiting for approval (the self-update path). The dashboard names packages, not target versions; it's the cross-check
   that you didn't miss a lane, not the source of versions.
   - **Take a still-open (so red) "Lock file maintenance" PR first**, as its own commit:
     `git checkout origin/<its branch> -- Cargo.lock fuzz/Cargo.lock pnpm-lock.yaml`, then `pnpm install`. Your own
     bumps then resolve on top of it, and step 5 regenerates the notices for both. Once `main` holds the same locks,
     Renovate closes its PR on its next run (or rebuilds it if the registry moved meanwhile). Skim the diff for a crate
     that jumped a lot; it's still age-gated, not reviewed.
2. **npm**: `ncu -u && pnpm install && pnpm dedupe`. The 3-day safety window is automatic here:
   `minimumReleaseAge: 4320` in `pnpm-workspace.yaml` means pnpm won't resolve anything younger. Without `dedupe`,
   nested transitive deps stay pinned to old versions and cause false-positive failures (stylelint/postcss misparsing
   Svelte inline styles, Playwright version skew between AxeBuilder and the e2e specs).
   - Run `ncu` in `apps/desktop/` (the root `package.json` holds only Renovate-owned tools), with `-x` for Renovate's
     lanes and pins: `typescript`, `@cyclonedx/cyclonedx-library`, and the linters and formatters.
   - pnpm refuses (it doesn't step back) when `ncu` writes a floor younger than three days: `pnpm install` lists each
     one, and you set that package to its newest release older than the cutoff (`npm view <pkg> time`).
3. **Cargo**: `cargo outdated -w` for the list. It can't load the `vendor/` path patches (it copies the workspace to a
   temp dir without them; cargo-outdated on 2026-11-17), so instead compare each direct crates.io dependency from
   `cargo metadata --no-deps` with the crates.io versions API. ❌ Never bare `cargo update`: it drags the whole graph
   forward, which is the lock maintenance PR's job. Per crate, edit `Cargo.toml` to the chosen version, then
   `cargo update -p <crate> --precise <version>` to refresh just that entry.
   - **Cargo enforces the 3-day window**, like pnpm: `.cargo/config.toml` sets `registry.global-min-publish-age`, which
     cargo reads from any directory in the repo (`fuzz/` and CI included). Resolution refuses a younger version ("is too
     new (published 20 hours ago, minimum age 3 days)"); versions already in a lock stay accepted, so builds never
     break. Verified on cargo 1.100.0 with a `--precise` dry run, 2026-12-04.
   - **Override once**, for an advisory fix or David's own crates (`smb2`, `mtp-rs`), with nothing to undo:
     `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow cargo update -p <crate> --precise <version>`.
   - ❗ A full re-resolve (bare `cargo update`, Renovate's lock maintenance) fails outright while any manifest requires
     a version younger than three days, typically right after an `smb2` or `mtp-rs` bump, or when upstream yanks every
     older release (`pin-project-lite` 0.2.11–0.2.18, 2026-12). It clears by itself once the release turns three days
     old; Renovate retries the next Monday.
   - **A fix for a security advisory skips the window** (npm and Cargo alike) when the update looks safe: read its
     changelog and diff, and take it if it's a patch release with a contained fix. Anything bigger, raise it with David.
   - ❗ Any `--precise` call can re-pick duplicate-version edges on crates you never named, a no-op one most of all
     (`windows-sys` 0.61 → 0.52, `getrandom` 0.4 → 0.3, `proc-macro-crate` 3 → 1; cargo 1.99.1, 2026-10-27 and
     2026-11-10). Editing `Cargo.toml` and letting cargo resolve once doesn't; it picks the newest match, so follow it
     with `--precise` only to step a too-young version back. Read the `Cargo.lock` diff
     (`git diff Cargo.lock | grep '^[-+] "'`): only the bumped crates' own dependency lists should change. To repair
     drift, put back `main`'s dependency list on every package whose name and version didn't change (the old target
     still exists in the lock), then confirm with `cargo metadata --locked`. Check `fuzz/Cargo.lock` the same way.
   - **Every vendored crate, every pass** (each dir under `vendor/`): try to drop it first, re-vendor only if you can't.
     Read its `CMDR-PATCH.md` ("Dropping it" names the condition), then check upstream for the fix: merged PRs (David's
     own included: `gh pr list -R <upstream> --author vdavid --state merged`), which release tag contains the merge
     commit (`gh api repos/<upstream>/compare/<tag>...<sha>` answers `behind` or `identical` when the tag has it), and
     that release's age (3-day window). Prove coverage by diffing the release's `.crate` against the vendored copy
     (below), every item under "The change", not just the headline fix. Covered: delete the folder, its
     `[patch.crates-io]` lines (root and `fuzz/`), and its `exclude` entry, keep Cmdr's tests that pinned the patch, and
     update the docs naming it. Not covered yet: re-vendor onto the newest eligible release if it moved, and note in the
     report what's still missing and whether it's merged-but-too-young (it drops next week) or not upstream at all
     (needs a PR). Either way the report gets one line per vendored crate.
   - **Every vendored `Cargo.toml` ends with `[lints.rust] warnings = "allow"`**, and a re-vendor keeps it. Cargo caps a
     crates.io crate's lints but treats a path patch as our own code, so without it every `pnpm dev` rebuild replays the
     upstream crate's warnings (rfd 0.18.0 printed 58 against objc2-app-kit 0.3.2). The `.crate` diff shows this block;
     it's expected.
   - Exact-pinned crates: a crate whose minor must match another's (`muda` follows Tauri's) stays put; its `Cargo.toml`
     comment says so.
   - Verifying a risky bump: download both `.crate` files from `static.crates.io` (the crates.io API refuses
     unauthenticated downloads) and `diff -ru` them, so you review what cargo actually installs rather than a GitHub
     compare.
4. **Fix what breaks.** Expect a couple of trait-signature or renamed-API breaks per pass. That's the job, not a reason
   to drop the crate from the batch. If one crate needs more than a contained fix, leave it at its current version, and
   say so in the commit body and to David.
5. **Regenerate the notices**: `pnpm check third-party-notices`. It rewrites both generated files from the resolved
   graph. Skipping it lands green locally and reds `Desktop (Rust)` on `main` (2026-08-26).
6. **Check**: `pnpm check --fast` and `pnpm check clippy`, then `pnpm check --only-slow` (`pnpm land`'s CI is the full
   run). A dependency pass is exactly the case the slow lane exists for; a Rust bump also means clippy, and the E2E
   suite is what catches a Tauri-plugin regression.

## Majors

Same pass, but one major per commit, and read the release notes first. Some are pinned shut on purpose, and the
`renovate.json` rule says why, like the `specta` trio (rc.25 types non-`Option` float PARAMETERS as `number | null`).
Don't "fix" those by bumping them.

## The TypeScript migration (check it every pass)

David wants the fastest reliable type checker for every lane. The end state is tsrs (`oxc-project/tsrs`, Rust); TS 7
(Microsoft's Go port) is the step in between, adopted lane by lane as each tool supports it. Each weekly pass checks
whether a blocker below has lifted and moves the next lane over, with a parity diff against TS 6 first (identical
diagnostics on a clean tree and on seeded errors), as the svelte-check switch did.

Where it stands (verified 2027-01-01, against the tools' releases and issue trackers). TS 7.1.2 (npm `latest`) is still
the newest stable release; tsrs 7.1.2 is hours old, so the lanes stay on 7.1.0. No lane moved this pass: typed ESLint's
native backends were tried on typescript-eslint 8.79.0 and have neither parity nor speed yet.

- **Next step, once typescript-eslint or tsrs has a newer release than 8.79.0 / 7.1.0**: repeat the `api-server-eslint`
  trial below. Move the lane when the findings match and it's faster than TS 6.
- **Typed ESLint on a native backend, tried in `api-server-eslint` (2027-01-01)**:
  `projectService: { EXPERIMENTAL_backend: 'tsrs' }` in that app's `eslint.config.js`, over all 178 files plus one
  seeded file. Both backends report all 25 seeded findings that TS 6 does, and six false ones: `no-unsafe-argument` on
  every `readCappedBody(c.req.raw.body, …)`, whose `body` they type as `ReadableStream<any>`. Median of three, warm: TS
  6 4.83 s / 1,260 MB; tsrs 7.1.0 7.66 s / 1,005 MB; TS 7.1.2 (`tsgo`, which needs the `@typescript/native` alias
  installed) 8.42 s / 1,013 MB.

- **Benchmarks (2026-12-21)**: `--noEmit -p tsconfig.json` per app on David's laptop, warm cache, one discarded warm-up
  then three runs, median wall time and peak RSS (`/usr/bin/time -l`). TS 6.0.3 is the repo's `typescript`; TS 7.1.2 and
  tsrs 7.1.0 came from a throwaway install outside the repo.
  - api-server: TS 6 1.87 s / 723 MB; TS 7.1 0.19 s / 342 MB; tsrs 0.13 s / 179 MB; tsrs `--fast` 0.12 s / 167 MB.
  - dashboard: TS 6 1.38 s / 600 MB; TS 7.1 0.14 s / 264 MB; tsrs 0.10 s / 150 MB; tsrs `--fast` 0.10 s / 131 MB.
  - desktop (plain TS program, no lane runs it): TS 6 11.33 s / 2,218 MB; TS 7.1 0.95 s / 1,156 MB; tsrs 0.41 s / 420
    MB; tsrs `--fast` 0.25 s / 541 MB.
  - Parity: tsrs and tsrs `--fast` print byte-identical diagnostics to TS 7.1 on all three (desktop's 42 ambient-module
    errors included), and on a seeded api-server file (a type error, an unknown `Env` binding, a possibly-undefined
    access, a missing module) all four checkers agree.
- **On tsrs**: `api-server-typecheck` (and the app's `pnpm typecheck`), in default mode, locally and in CI (adopted
  2026-12-21). Default mode, not `--fast`: both held parity, but `--fast` is documented as allowed to differ from
  TypeScript and saves 0.01 s here. `typescript` 6 stays installed for typescript-eslint.
- **On tsrs through svelte-check**: `desktop-svelte-check` and `dashboard-svelte-check` via `svelte-check --tsgo`, which
  picks each app's `tsrs` devDependency and checks `.svelte` through `@sveltejs/ts-content-mapper` (named in each app's
  `tsconfig.svelte-check.json`), locally and in CI, with TS 6 backstop lanes gating CI (adopted 2026-12-21). How, why,
  and when to drop the backstops and the `paths` mirror: `scripts/check/checks/DETAILS.md` § "svelte-check runs on TS 7
  with a TS 6 backstop".
- **svelte-check benchmarks (2026-12-21)**: each lane's own command (`pnpm typecheck:no-sync --output machine`, plus
  `--tsgo` except for TS 6), svelte-check 4.8.1, same method as above, in the repo. TS 7.0.2 ran the old backend; 7.1.2
  and tsrs the content-mapper one. tsrs beats TS 7.1.2 on both apps and both hold parity with the TS 6 backstop (clean
  tree 0/0; seeded `.ts` error, local `.svelte` error, `#lib` prop error, extensionless `#lib` type import, missing
  `.svelte` import in a `.ts` and a `.svelte` file, a11y warning: identical `--output machine` diagnostics on both
  apps). The dashboard is ~0.9 s slower than on 7.0: the content mapper's fixed start-up cost, which the 7.0 backend
  didn't pay (it also dropped missing `.svelte` imports, sveltejs/language-tools#3187).

  | Lane                     | TS 7.0.2 (before) | TS 7.1.2          | tsrs 7.1.0 (now)  | TS 6 backstop      |
  | ------------------------ | ----------------- | ----------------- | ----------------- | ------------------ |
  | `desktop-svelte-check`   | 8.33 s / 2,175 MB | 7.21 s / 1,454 MB | 6.19 s / 1,437 MB | 28.01 s / 4,103 MB |
  | `dashboard-svelte-check` | 1.98 s / 535 MB   | 2.98 s / 488 MB   | 2.87 s / 491 MB   | 4.40 s / 1,064 MB  |

- **Typed ESLint owns its `.svelte` typing**: on TS 7.1, svelte-check's content-mapper backend REWRITES the installed
  Svelte package's type declarations to blank Svelte's ambient `declare module '*.svelte'` (on purpose, so a missing
  component import is an error in its program). Typed ESLint used to type every `.svelte` import through it, so after
  one `--tsgo` run both `eslint-typecheck-*` lanes reported ~1,640 `no-unsafe-*` errors. Each app's
  `eslint-svelte-imports.d.ts` (`apps/desktop/src/eslint-svelte-imports.d.ts` and its dashboard twin) now declares
  ESLint's own copy, which `tsconfig.svelte-check.json` keeps out of svelte-check's program. Proof (2026-12-21):
  `--tsgo` svelte-check first, then both desktop lanes and `dashboard-eslint` in the same checkout: clean, and a seeded
  `.ts` and `.svelte` file per app gave the same findings as before the change on an unpatched install. The lanes cost
  the same before and after, within noise:

  | Lane                      | Before (TS 7.0 svelte-check) | After               |
  | ------------------------- | ---------------------------- | ------------------- |
  | `eslint-typecheck-ts`     | 112.71 s / 5,745 MB          | 113.83 s / 6,056 MB |
  | `eslint-typecheck-svelte` | 104.56 s / 4,718 MB          | 104.54 s / 4,604 MB |

- **`typescript` itself stays on 6** (the `renovate.json` typescript-major rule): typescript-eslint (`<6.1.0`, even in
  8.79.0) and `@astrojs/check` 0.9.12 (`^5 || ^6`) still cap their peer ranges below 7 (2027-01-01), so TS 7.1 being
  stable lifts nothing here. svelte-check 4.8.2 and SvelteKit 3.7.0 accept `^7.1.0`.
- **Typed linting of desktop's `.ts` files is on oxlint** (tsgolint 7.1, 2026-12-22): `eslint-typecheck-ts` runs the 42
  type-aware rules in oxlint and the rest in ESLint, ~119 s → 40–51 s. Parity, the pinned backend, and the guard test:
  `scripts/check/checks/DETAILS.md` § "oxlint runs the type-aware rules on `.ts` files". Each pass:
  - Try the `tsrs` backend again (drop `OXLINT_TSGOLINT_PATH` from `lint:types` and run the lane): when its
    `no-unnecessary-condition` miss is fixed the lane stays green, and `oxlint-tsgolint` can go. Still missed on
    2027-01-01 (oxlint 1.100.0, tsrs 7.1.0), by `scripts/i18n-check-coverage.ts` alone: `type-aware-rules.test.js` is
    green on tsrs, so run the lane, too.
  - The rest of the lane is ESLint typing `src/` for four custom rules; passing one prebuilt program (the parser's
    deprecated `programs` option) measured ~6 s faster.
- **Typed ESLint still runs on `.svelte` files** (`eslint-typecheck-svelte`, 79–112 s) and in the website, api-server,
  and dashboard lanes. oxlint's type-aware mode is blocked on `.svelte` support (tsgolint#322 still open, 2027-01-01).
  typescript-eslint's own native backends don't help on `.svelte` either: `tsrs` didn't finish the desktop's TS pass
  within a 75 s cap and gave a parse error on every `.svelte` file (2026-12-22, before 8.78 reworked the backends). The
  api-server trial above is the cheap way to see whether that changed.
- **`website-typecheck`** (`astro check`, 7–11 s): no TS 7 mode. `@astrojs/check` 0.9.12 (still `latest`) peers on
  `typescript ^5 || ^6` and has no `tsgo` flag (2027-01-01).
- **`pnpm typecheck` in each app** (what humans run): the api-server's runs tsrs; desktop's and the dashboard's run
  svelte-check without `--tsgo`, so TS 6 (the backstop's mode); can follow the check lanes once they've settled.
- **tsrs**: measured 1.15 s on the desktop's plain TS program vs 2.9 s for TS 7.0 and 38.8 s for TS 6.0 (`tsc --noEmit`,
  2026-11-10). tsrs 7.1.0 is stable on npm (2026-12-18) and runs `api-server-typecheck` and both svelte-check lanes.
  Next step: the oxlint backend (above).
- **The `paths` mirror stays**: on svelte-check 4.8.1 with tsrs 7.1.0 (and with TS 7.1.2) and the content mapper,
  `--tsgo` without the mirror reports 12 false "Cannot find module" errors on desktop, all extensionless `#lib` imports
  (`#lib/ui/key-value-list-types`, `#lib/test-a11y`, `#lib/units`), against 0 with it (`--output machine`, 2026-12-21).
  sveltejs/language-tools#3142, #3187, and #3185 are closed; the missing-`.svelte`-import gap (#3187) is gone on the 7.1
  backend (seeded and reported).

## Version constraints

- Node, pnpm, Go: `.mise.toml`
- Rust: stable channel, `rust-toolchain.toml`
- Frontend deps: `package.json`
- Rust deps: `apps/desktop/src-tauri/Cargo.toml`

We try to use the latest of everything.
