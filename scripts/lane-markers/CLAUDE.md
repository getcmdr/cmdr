# Lane markers

Lets a CI lane skip when the exact files it reads already passed in an earlier trusted run, so a docs fix pushed onto a
green Rust branch doesn't rerun the macOS, E2E, and Rust lanes. A pure function of the commit's tree plus one Actions
cache lookup.

## Module map

- `match.go`: dorny/paths-filter's matching (picomatch subset, all three quantifiers). `workflow.go`: finds the filters
  and the lanes in the workflows. `hash.go`: a lane's input set and hash. `workflow-part.go`: a lane's part of `ci.yml`.
  `markers.go`: the trust rules and `decide`; `release.go`: a release branch's scope. `verify.go`: `CI OK`'s lane rule.
  `delta.go`: what a PR changes, and whether it's docs-only. `prune.go`: upkeep's cache prune. `main.go`: the
  subcommands.

## Must-knows

- **A lane is a job that reads its own `fromJSON(needs.changes.outputs.lanes)['<id>'].key`** (the marker save). Its
  inputs: the files its filters match at the commit, its part of `ci.yml` (own job, `changes`, `CI OK`, top-level keys),
  every local `uses:` it reaches (jobs it `needs` included), and `alwaysInputs`. Over-inclusion costs a rerun;
  under-inclusion is the one way to report green for untested code, so in doubt a file stays in.
- **A lane's filter covers the check-runner files it reads**; `ci-coverage` rule 8 and
  `TestLaneMarkersHashEverythingTheirLanesRead` hold it to them.
- **A filter naming `ci.yml` outright gets the lane's part; one covering it with a glob gets the whole file.**
- **Only `pull_request` runs skip on markers**, from `main`'s scope, any same-repo human PR's, or a tagged release
  branch whose every run was David's dispatch (`resolveTrust`, `release.go`; ❌ never a fork's, a bot's, or another
  branch's). Pushes, dispatches, and `run_all` ignore them; `full-run_test.go` proves it for the nightly and the release
  gate.
- **Only a lane's last step saves its marker**, on success; `attest-lane-markers` only copies a trusted marker under its
  own key. ❌ Never save a `lane-green-*` key anywhere else, and ❌ never add a `pull_request_target` job that runs PR
  code (it saves into `main`'s scope).
- **`CI OK` runs `verify`**: a lane skipped while its `if:` filter is on is red unless the plan verified it AND this job
  recomputes the same key AND finds the marker in a trusted scope. Every lane must be in `CI OK`'s `needs`, except those
  its `-not-gated` flag names (mirror of the `ci-ok-gate` check's `ciOKGateExempt`; a missing one fails loudly).
- **Docs-only fails closed**: a path counts only when it's allowlisted (`ci.yml`'s `beyond-docs`) AND no lane's filter
  reads it, and `verify` decides it again. ❌ Never add a file to the class that anything embeds, compiles, serves, or
  tests (`docs/tooling/ci.md` § The docs-only fast path).
- **Unsupported glob syntax fails loudly** (braces, extglobs, escapes, class ranges or negation). Extend `match.go`
  against picomatch first: run it (`node`) and pin its verdicts in `match_test.go`.
- **Saved by `.github/actions/lane-marker`**, as a lane's last step or in a multi-job lane's `marker` job.
- **Only a lane's own job reads its `.key`**; any other job reading it is refused as a misplaced marker save. A
  prerequisite job may read a lane's `.verified`. `CI OK` reads `toJSON(needs)` and neither.
- **`changes` touches every marker it trusts** (`touch-lane-markers`, a lookup-only restore), or LRU can evict it before
  `verify` looks again (#1368). Its slot count is `touchSlots`; a test holds the two together.
- `go run . prune -repo getcmdr/cmdr -dry-run` shows what upkeep's prune would delete now.
- `go run . hash -files` (here) prints each lane's key and inputs at `HEAD`.

Trust argument, store choice, the one risk and its guards, and the per-lane wiring: `DETAILS.md`.
