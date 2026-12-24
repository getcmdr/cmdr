# Lane markers: details

## Why

Path filters gate each lane on the PR's whole delta against `main`. So once a branch touches Rust, every later push to
it reruns the Rust lanes, macOS (~34 min), and E2E (~21 min), even when the push only fixes a doc or a frontend string.
A lane's verdict depends only on the files it reads, so when those files are byte-identical to a set that already
passed, the rerun can't tell us anything new.

## The mechanism

1. **Hash** (`hash.go`): a lane's input set is every tracked file at the commit that matches any of its filters (the
   same matching dorny does, `match.go`), plus its definition: its part of the workflow it sits in (§ A lane's part of
   `ci.yml`), every local `uses:` target it reaches (composite actions as whole directories, reusable workflows as
   files, followed recursively), the same for every job it `needs` (but `changes`), and `alwaysInputs` (the toolchain
   pins, and the check runner's helper packages that lanes run or test by themselves, minus agent docs). The hash is
   SHA-256 over `hashVersion`, the lane id, and each input's mode, object ID, and path. Git object IDs are content
   hashes, so two commits hash a lane alike exactly when its input set and every input's bytes and mode match. It reads
   only the commit's tree (`git ls-tree`, `git cat-file`), never the working tree.
2. **Plan** (`changes` job, `lane-markers plan`): computes every lane's hash, lists every `lane-green-*` cache entry
   (one paginated call, any scope), decides which scopes holding one of this commit's keys are trusted (§ Trust
   argument), and writes `lanes=<json>`: per lane `{hash, key, verified, ref}`, preferring `main`'s scope, then its own.
   A failed listing warns and verifies nothing, so every uncertainty means "run". It also writes `verified-keys` (the
   verified keys in `main`'s or its own scope, which `.github/actions/touch-lane-markers` restores lookup-only, §
   Keeping a trusted marker alive mid-run) and `attest-keys` (the keys `.github/actions/attest-lane-markers` copies into
   this run's scope, § Trust argument), each a JSON array the actions read one fixed slot per key.
3. **Skip**: a lane's `if:` adds `&& !fromJSON(needs.changes.outputs.lanes)['<id>'].verified` to its filter clause.
4. **Save**: a lane's last step saves an Actions cache entry keyed `lane-green-<lane>-<hash>` (the plan's `.key`). It's
   the last step, so it runs only when every step before it passed; a failed, cancelled, or skipped lane saves nothing.
5. **Verify** (`CI OK`, `lane-markers verify`): recomputes every lane's hash from its own checkout and, for each lane
   that skipped while a filter in its `if:` was on, requires all of: a run that trusts markers, a plan entry with
   `verified`, the plan's key equal to the recomputed one, and that key present in a trusted scope, listed again. Any
   other skip of a changed lane is red: a wiring slip, a skipped `needs` job, or a plan that lied. A `run_all` run with
   any skipped lane is red, except a lane `-full-run-skips` names: the release gate's Windows lanes while the release
   ships no Windows (`ci.yml`'s `windows-lanes`). A name there that isn't a lane is red too.

## A lane's part of `ci.yml`

The lanes share one workflow, so hashing it whole reran every lane on an edit to any job, or to a comment. A lane hashes
only its part (`workflow-part.go`): its own job and every job it `needs`, `changes`, `CI OK` (it judges every lane), and
every top-level key but `jobs`. It shows in `hash -files` as `.github/workflows/ci.yml#<the jobs>`.

- **It hashes the parsed nodes**, each with its kind, tag, style, and value, each collection with its length, and an
  alias as what it points at. So it's exact in the direction that matters: anything of the part that can reach the
  runner moves the hash, and only what the parse drops (comments, layout) doesn't. A comment inside a block scalar is
  text: one in the `filters:` block moves every lane.
- **`changes` counts whole**, so an edit to one lane's filter reruns every lane.
- **The light lane hashes the file whole**: its filter covers it with a glob (`**`), which says the lane reads it as a
  file. The other lanes' filters name it outright, which only asks to run on its edits. A lane whose checks start
  reading `ci.yml` needs a glob there, and `TestLaneMarkersHashEverythingTheirLanesRead` says so.
- **A workflow with a second YAML document, or without `ci-ok`, is refused.**

## The docs-only claim

`changes` runs `lane-markers delta` first: it diffs the PR's merge commit against its first parent and answers whether
the change is docs-only, and whether Scorecard's content checks read a changed file. What the class is and why it's
safe: `docs/tooling/ci.md` § The docs-only fast path. The parts that live here:

- **It reads the commit, never the API's file list**, which describes the PR's current head: a push during the run could
  make a code commit look like the docs one after it.
- **The checkout has no file contents**, so `readDelta` runs one `git diff` first, which fetches the changed blobs in
  one batch; `cat-file` alone would fetch them one by one.
- **On a docs-only change dorny doesn't run**, so every filter output reads `false`, every lane skips, and the plan
  looks up no marker. `verify` proves the claim instead (`verifyDocsOnly`): `changes` succeeded, its docs step's outcome
  is `success`, the run may take the path (`mayRunDocsOnly`), and this job's own `docsOnly` agrees.
- **`docs-only`** answers the same question off CI, for `pnpm land`, which only picks how to wait by it.

## Trust argument

The claim a verified skip makes: "this lane passed, in a run we trust, on exactly these inputs". Each part:

- **Exactly these inputs**: the key is a content hash of the input set, recomputed independently by `CI OK`. Same key
  means same bytes, modes, and file set (a deleted, added, or renamed input changes it).
- **Passed**: only the lane's own last step saves, and only after every earlier step succeeded; the one other writer
  copies a marker it found in a trusted scope under the same key (§ Copies below). Cache keys are immutable (first save
  wins), so nothing overwrites a marker with a different meaning.
- **A run we trust**: the scope (`ref`) of a cache entry is set by GitHub from the run that saved it, never by the run,
  so the question is only who can make a run save into a scope. `resolveTrust` accepts (and compares refs by equality):
  - `refs/heads/main`: only runs on `main` save there: pushes of landed code, the schedule, dispatches on `main`, and
    `ci-upkeep.yml`'s `workflow_run` (which checks out only SHAs `main` contains and saves no `lane-green-*`). ❗ A
    `pull_request_target` job, or a `workflow_run` job fed by a PR's run, also runs in `main`'s scope; one that executed
    a PR's code could plant a marker there. None exists; never add one that runs PR code.
  - Any `refs/pull/<n>/merge` whose PR is same-repo and human-authored (`prAuthor.trustedIn`): its head is a branch of
    this repo, so someone with write access pushed it and its runs execute workflows that person controls. This run's
    own PR is judged from the event payload; another PR by one `pulls/<n>` read in `plan` and again in `verify` (head
    repo and author never change for a PR). Only PR n's own `pull_request` runs save into that scope.
  - Never a fork PR's scope: its run executes the fork's workflow, which could save a marker for any key it computed
    offline (a hash of a tree it'll push later, or of another PR's tree). The repo takes outside contributions, so this
    is the case that matters. A fork PR may still READ trusted scopes: its own `CI OK` gates nothing (a contributor's
    change reaches `main` only cherry-picked onto a same-repo branch, `docs/guides/handling-prs.md`).
  - Never a bot PR's scope (`user.type` `Bot`, or a `[bot]` login: Renovate, Dependabot, the M1 agents App): it brings
    third-party code (an npm install script, a crate's build script) that its own lanes execute, and any process in a
    job can reach the cache token and save a marker for any key. `plan` and `verify` take `-author-type` and `-author`.
  - A release branch's `refs/heads/release/vX.Y.Z`, only while `releaseScopeTrusted` (`release.go`) holds:
    - Its tag `vX.Y.Z` exists (`git/ref/tags/vX.Y.Z`, exact). Only the repository admin creates a `v*` tag
      (`.github/rulesets/release-tags.json`), so the branch is a real release's.
    - Every workflow run on the branch (`actions/runs?branch=release/vX.Y.Z`, any workflow, since any job can save any
      key) that saves into its scope is a `workflow_dispatch` of this repo whose `actor` and `triggering_actor` are the
      owner, by user id (`ownerID`, `vdavid`, 2552265; a login can be renamed and taken), on EVERY attempt (each earlier
      attempt read from `runs/{id}/attempts/{n}`, since the listing shows only the latest). A push, any other event, any
      other actor (the M1 agents App, Renovate, another collaborator), or no such run at all makes it untrusted.
    - `pull_request` runs whose head is the branch (the merge-back PR, or a fork's branch of that name) are skipped:
      GitHub saves their caches under their PR's merge ref, which is judged as any PR's.
    - That matches the release flow (`docs/guides/releasing.md` § The CI gate): `scripts/release.sh` creates the branch,
      tags R, and dispatches `ci.yml` (`run_all`) and `codeql.yml` there as David; nothing else runs on it, and no
      workflow has a `push` trigger outside `main` and `v*` tags (tag runs save under `refs/tags/...`). Read live on
      `release/v0.62.0`, 2026-12-02: two dispatches by `vdavid` plus the merge-back PR's four `pull_request` runs.
    - Why: the merge-back PR (head R, `pnpm land -merge`) tests R merged with a `main` that moved during the release.
      Each lane whose inputs `main` didn't change since R's parent hashes the same as in the release's full run, so it
      skips on that run's marker; only lanes `main` changed rerun (#1645).
    - Every uncertainty (a failed read, an unreadable line, a missing actor) means untrusted, so the lane runs.
  - Never any other branch's scope (`refs/heads/<x>`): a dispatch there or any future branch push trigger could run code
    nobody reviewed, as anyone with write access, the M1 agents App included.
  - A failed listing or PR read trusts nothing more: the lane runs, and `verify` fails closed.
- **Residual**: trust follows the PR's author, not each pusher. Anyone with write access (the M1 agents App too) who
  pushes onto a human's same-repo PR runs as trusted. That was already true of a PR's own scope; sharing scopes across
  PRs widens it from one PR to every PR whose lane hash matches exactly, which a planted marker would have to predict.
- **Who skips on markers**: only `pull_request` runs. A push to `main`, a dispatch (the release gate's `run_all`), and a
  schedule ignore markers and run every lane their filters select, then save fresh markers (into `main`'s scope, which
  seeds every PR).
- **Copies** (`keysToSave`, `.github/actions/attest-lane-markers`): a copy makes the same claim as the marker it copies,
  since the key is the same content hash. A verified land push (`-attest`: `main` push whose `verified` step found the
  landed head green, so every lane skipped) copies each lane's marker for THIS commit's hash from a trusted PR scope
  into `main`'s, so the land seeds later PRs even after upkeep's prune deletes the closed PR's caches. A same-repo human
  PR copies each marker it verified from another PR's scope into its own, since `touch-lane-markers` can't reach a
  sibling's scope (§ Keeping a trusted marker alive mid-run). Nobody else copies.

## Store choice: the Actions cache

- **Actions cache (chosen)**: zero infrastructure, writable from fork PRs with a read-only token (so no secret or write
  permission enters PR runs), scoped by GitHub per ref with `main` readable by every PR, immutable keys, and a built-in
  TTL (entries unused for 7 days go). Listing needs `actions: read`. A marker is one tiny file, so it costs nothing
  against the 10 GB budget. Eviction only ever makes a lane run.
- **Commit statuses or check runs**: attached to a SHA, so a hash can't be looked up across commits, and a fork PR's
  token can't write them anyway.
- **Workflow artifacts**: listable repo-wide by name, including artifacts uploaded by fork PR runs, so trust would rest
  on re-deriving each uploader's event, repo, and job result. More code to get wrong for the same answer.
- **Git refs or notes**: need `contents: write` in PR runs, which Scorecard's Token-Permissions and the fork model both
  rule out.
- **An external store** (KV, D1): needs a secret that fork runs don't get and that every PR run would then hold.

Caveats of the choice: a marker nobody restores reads as least recently used, so under size pressure LRU evicts it
first; that costs reruns (or a red `verify`), never correctness. § Keeping a trusted marker alive mid-run covers the one
place that hurt. Upkeep's prune (`lane-markers prune`, `prune.go`) supersedes only within the families `cacheFamily`
names, so it leaves `main`'s `lane-green-*` alone; keep it that way (every marker key is its own family's only member,
so a family rule would delete live markers). It does delete a closed PR's markers with the rest of its caches; a landed
PR's markers that still match `main` were copied into `main`'s scope by the land's push run before upkeep runs.

## Keeping a trusted marker alive mid-run

A run can't keep what it trusted: the plan lists a marker at t=0 and `verify` looks it up again ~25 min later, and LRU
eviction may take it in between. On PR #1365 (run 44987549442, 2026-11-22) the website lane skipped as verified, the
repo reached 9.71 GB of 10 during the run, the marker went, and `verify` failed the run with every lane green (#1368).
`verify` failing closed there is right; the fix is keeping the marker from being the eviction victim:

- **Touch**: the `changes` job restores each trusted key lookup-only (`.github/actions/touch-lane-markers`). Listing
  (the REST API) doesn't bump `last_accessed_at`; a restore does, and a lookup-only one sends the identical
  `GetCacheEntryDownloadURL` request (actions/toolkit `restoreCacheV2`, read 2026-11-23, skips only the blob download).
  The marker is then newer than every entry not used since the run started. To see it work, compare a trusted marker's
  `last_accessed_at` (`gh api repos/getcmdr/cmdr/actions/caches -f key=<its key>`) with the `Touch marker N` step's time
  in `Detect changes`. A step can't loop, so the action has `touchSlots` fixed slots;
  `TestTouchActionHasOneSlotPerPossibleLane` holds the count, and `plan` refuses more lanes.
- **Less pressure**: upkeep prunes a family's old generation minutes after the new one's save (`docs/tooling/ci.md` §
  Build caching), so a key rotation no longer parks the repo past its budget for the length of the upkeep run.
- **Another PR's marker**: a restore never reaches a sibling PR's scope, so the plan copies such a marker into the run's
  own scope instead (`attest-keys`), which `verify` then finds whatever LRU does to the original. A fork or bot PR's own
  scope is untrusted, so it copies nothing, and its skip on another PR's marker can still go red if that marker is
  evicted mid-run. `TestAttestActionHasOneSlotPerPossibleLane` holds that action's slots to `touchSlots`.
- **Residual**: a bot PR trusts only `main`'s scope, but a restore searches the PR's own scope first, so if its own
  scope held the same key, the touch would land there and leave `main`'s copy untouched. Only a byte-identical tree
  saved under both makes that, and the cost is the old symptom (a red `verify` that a rerun clears).

## The one risk: a filter missing an input

A marker is exactly as good as the lane's input set. If a lane reads a file no filter (and no definition rule) covers,
today's path filter already skips the lane when only that file changes. Markers widen that gap: today a push that
touches any covered input reruns the lane against everything current, so an uncovered input gets tested by accident;
with markers, the lane reruns only when a covered input differs from a passed set. Guards:

- **Full runs ignore markers**: the nightly, the release gate's `run_all`, and every `main` push that isn't a verified
  land. A filter that misses an input still gets caught there, within a day. `full-run_test.go` proves it on the real
  `ci.yml`: it evaluates the workflow's own expressions for both full runs, with a matching marker for every lane, and
  wants every lane to run and `CI OK` to red a skipped one. The one exception is no marker's doing: the release gate
  leaves out the Windows lanes while no release ships Windows (`docs/guides/releasing.md` § The CI gate).
- **Every lane's reads are worked out from the real tree** (`TestLaneMarkersHashEverythingTheirLanesRead` in
  `scripts/check/checks/`): for each check a lane runs, its `Inputs`, the runner's core, and the runner files its `Run`
  reaches, plus what the lane's own steps read, every file must be in what this tool hashes. `ci-coverage` rule 8 asks
  the same of the filters on every change.
- **Over-inclusion by construction**: whole lane files, whole action directories, the jobs a lane `needs`, and
  `alwaysInputs` are always in. A filter edit changes the hashes the way it changes dorny's verdicts.
- **The 7-day TTL** bounds how long one passed set can stand in for a rerun.
- **`ci-coverage`** keeps every concrete filter path existing (rule 3), so a renamed input can't silently drop out.
- **Unsupported glob syntax refuses to hash** (`compileGlob`), so a new pattern can't match differently from dorny.
- What a commit can't capture (runner image updates, network-fetched tools outside the lockfiles, flaky tests) is the
  same exposure as today's path-filter skip, bounded by the same full runs.

## Matching fidelity

`match.go` mirrors the filter source of dorny/paths-filter v4.0.3 (its filter.ts, read 2026-11-05): picomatch with
`{dot: true}`, a leading `!` inverting the matcher, and the three quantifiers (`some`, `every`, `some-with-excludes`,
where an exclusion is final and excludes alone include nothing). The glob subset (`**` segments, `*`, `?`, literals, and
plain character classes like `[Dd]`, which the `scorecard` filter spells case-insensitive names with) is pinned to
picomatch 2.3.2's own verdicts in `TestGlobMatchesPicomatch` and `TestClassGlobsMatchPicomatch` (dorny depends on
`picomatch ^2.3.1`). Two picomatch quirks, found by probing it (`node`, picomatch 2.3.2, 2026-11-05):

- A trailing `/**` matches the bare parent (`crates/**` matches `crates`) except after a segment ending in `*`
  (`*[Ll][Ii][Cc][Ee][Nn][CcSs][Ee]*/**` doesn't match `LICENSE`). `matchSegsAfter` mirrors it.
- A class also matches its own literal text (`[a]b` matches `[a]b`). Not mirrored: no tracked path spells out one of our
  classes. Status-scoped rules (`added|modified: ...`) are refused: a tree has no change status. dorny matches changed
  paths and we match every tracked path, which is the same per-path predicate.

## Wiring (per lane, and in `CI OK`)

All eight lanes in `ci.yml` follow this (`docs/tooling/ci.md` § "Lane markers (skip a lane whose exact inputs already
passed)" lists them). The light lane's gate is the `light` filter (`'**'`): its hygiene reads the whole tree, so its
hash covers every tracked file, and its `marker` accepts a skipped `go-tools` only when none of its sections was asked
for. `changes` and `CI OK` get the built binary from `.github/actions/lane-markers-tool` (the Actions cache, keyed on
its sources and the Go pin; a miss installs Go with mise, builds, and saves), which saves ~20 s in each of those jobs,
both on every run's critical path. The save is the `lane-marker` composite action (`.github/actions/lane-marker`), which
refuses a key without the `lane-green-` prefix. Every lane file is multi-job, so each saves from a `marker` job that
`needs` every other job (a matrix job, like the Vitest and Linux E2E slices, counts as passed only when every slice
did), so one green job can't vouch for another. Three jobs run only when asked, and their lane's `marker` has an
explicit `if:` that accepts the skip only then: the macOS lane's `finder-extension` (`compile-finder-extension`, or it
ran as a step of the main job on the M1), the Rust lane's `wasm` (`build-wasm`, the nightly), and the website lane's
`demo-suite` (`demo-suite`, the nightly).

`changes` job:

- `permissions:` add `actions: read`; `outputs:` add `lanes: ${{ steps.lanes.outputs.lanes }}`.
- After the filter step, with Go available (mise or a SHA-pinned `setup-go` on `scripts/lane-markers/go.mod`), a step
  with `id: lanes`, env `GH_TOKEN`, `EVENT: ${{ github.event_name }}`, `REF: ${{ github.ref }}`,
  `REPO: ${{ github.repository }}`, `HEAD_REPO: ${{ github.event.pull_request.head.repo.full_name }}`, and
  `RUN_ALL: ${{ inputs.run_all == true }}`, running
  `go -C scripts/lane-markers run . plan -event "$EVENT" -ref "$REF" -repo "$REPO" -head-repo "$HEAD_REPO" -run-all="$RUN_ALL"`.
  It must run on every event (a lane's `if:` reads its output; a missing output fails the expression).

Each lane job:

- `if:` becomes
  `needs.changes.outputs.full == 'true' || (<its filter clause> && !fromJSON(needs.changes.outputs.lanes)['<id>'].verified)`.
- Last steps: write any small file (say `echo "$GITHUB_RUN_ID" > "$RUNNER_TEMP/lane-green"`), then `actions/cache/save`
  (the SHA-pinned one `ci.yml` already uses) with that `path` and
  `key: ${{ fromJSON(needs.changes.outputs.lanes)['<id>'].key }}`. No `if:` on them, and nothing after them.
- A lane calling a reusable `<lane>-lane.yml` passes the key as an input (`marker-key:`); the reusable job's last steps
  save it. The calling job then reads `.key`, which is what makes it the lane.
- A prerequisite job in `ci.yml` (`e2e-base-image`) follows its lane's verdict with the same
  `!fromJSON(...)['<lane>'].verified` clause and saves nothing. Left on its own filter, it would build for a lane that
  skips. Made a lane of its own, it could verify while its lane doesn't, and the lane would then cascade-skip on the
  skipped `needs`, which `verify` reports red on every push until the inputs change. The lane's hash already covers the
  jobs it `needs`.

`CI OK`:

- Add a checkout, Go, `actions: read`, and after the existing jq gate a step running
  `go -C scripts/lane-markers run . verify -needs "$NEEDS" <the same context flags>` with `NEEDS: ${{ toJSON(needs) }}`.
  The existing gate still judges every lane that ran.
- `ci-coverage` rule 5 reads a lane's `if:` folded over several lines (`if: >-`), which the longer gate needs.

Off CI, `go run . hash -files` lists each lane's key and input files at `HEAD`, which is how to answer "why did this
lane run (or not)".
