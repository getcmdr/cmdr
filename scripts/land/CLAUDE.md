# Land

`pnpm land` takes a worktree branch onto `main` through CI. With `.github/rulesets/`, it's the only way onto `main`:
nobody, admin included, lands a SHA without a green `CI OK`.

## Module map

- `main.go`: the flow (push, PR, wait, land, sync). `record.go`: `-record N`. `finish.go`: the tidy-up.
- `state.go`: the pure decisions. `ask.go`: the `land` label. `push.go`: the branch push. `adopt.go`: landing the open
  PR that carries HEAD's commits. `exec.go`: git and gh plumbing. `yield.go`: the Claude Code yield. `ghbudget.go`:
  rate-limit waits and the ETag cache. `merge.go`: GitHub merges. `joblog.go`: why a red job failed. `relaunch.go`: red
  reports and relaunching. `lock.go`: one land per branch. `rulesets.go`: `pnpm land rulesets [-apply]`. `eta.go`,
  `etagh.go`: the CI ETA.

## Usage

- `pnpm land`: rebase if needed, push, open or reuse the PR, label it `land`, wait for `CI OK` (with an ETA), land, sync
  `main`, tidy up.
- `pnpm land eta`: read-only CI load and HEAD's live ETA.
- `pnpm land -no-wait`: push, open the PR, return. A light run: no macOS, no E2E.
- `pnpm land -squash [-m MESSAGE]`: squash first.
- `pnpm land -record N`: land, then record contributor PR N as merged (`docs/guides/handling-prs.md`).
- `pnpm land -merge`: never rebase, and stop on a conflict (the release merge-back).
- `pnpm land rulesets [-apply]`: show or apply GitHub's rulesets.

## Must-knows

- **Before telling David how long landing takes, run `pnpm land eta`**; while landing, quote `land`'s ETA (`DETAILS.md`
  § Decision: the ETA comes from recent runs).
- **A green head lands one of two ways, both signed.** On top of `origin/main`: `git push origin <sha>:main`. `main`
  moved: GitHub's REST merge, no second suite (`DETAILS.md` § Decision: merge a green PR onto a moved `main`).
- **HTTP status, never wording, tells GitHub failing from a refusal** (`DETAILS.md` § Gotcha: GitHub's own failures).
- ❌ **Never a GitHub rebase merge**: it rewrites commits unsigned (`DETAILS.md` § Decision: every commit on `main` is
  signed).
- **Re-run it at any stage.** A red job prints why and `gh run rerun <id> --failed`. After a fix, it first reports later
  failures, then waits or relaunches (`DETAILS.md` § Decision: collect every failure before relaunching). ❌ Never
  toggle `land` by hand: each extra land run cancels the last (`DETAILS.md` § Gotcha: GitHub lists a land run late).
- **It never rebases a merge or a tagged commit**: a merge stops on conflict; a release needs `-merge`.
- **It never overwrites commits only origin's branch has**: keep the bare lease plus `--force-if-includes` (`DETAILS.md`
  § Gotcha: the branch push).
- **No duplicate PRs**: an open PR with HEAD's commits gets the push (`DETAILS.md` § Decision: adopt the open PR that
  carries the same commits).
- ❌ **No PR-page merge button**: `land` syncs `main` and tidies up.
- **The NEWEST CI run on the commit must be the land run; its current attempt's `CI OK` decides** (`DETAILS.md` §
  Gotcha: GitHub reads only the newest run on a commit).
- **Both pushes use `--no-verify`**: the branch push runs the hook beforehand (`DETAILS.md` § Gotcha: the pre-push hook
  runs before the connection).
- **A subagent runs `-no-wait`**, and lands its own PR when the lead says so.
- **One land per branch**: a second names the first's pid; restart with `kill <pid>`, never `pkill` (`DETAILS.md` §
  Decision: one land per branch).
- **Exit 75 ("Still waiting") means run it again**: inside Claude Code it yields after 50 min (`DETAILS.md` § Decision:
  yield before the prompt cache expires).
- ❌ **Never commit on local `main`**: `land` fast-forwards it wherever it's checked out (clean trees only).

Rulesets, the probe, and decisions: `DETAILS.md`.
