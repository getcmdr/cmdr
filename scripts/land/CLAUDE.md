# Land

`pnpm land` takes a worktree branch onto `main` through CI. With `.github/rulesets/`, it's the only way onto `main`:
nobody, admin included, lands a SHA without a green `CI OK`.

## Module map

- `main.go`: the flow. `state.go`, `verdict.go`: the pure decisions. `wait.go`: the CI wait. `push.go`, `merge.go`: the
  pushes and GitHub merges. `finish.go`: the tidy-up. `record.go`: `-record N`.
- `docs.go`: docs-only lands. `i18n.go`: the translation check. `checkout.go`: re-running lost checkouts. `ask.go`: the
  `land` label. `adopt.go`: the open PR to use. `relaunch.go`, `joblog.go`: red reports. `eta.go`, `etagh.go`: the ETA.
- `exec.go`, `ghbudget.go`: git, gh, rate limits. `yield.go`, `lock.go`, `rulesets.go`: as named.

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
- **Strings without translations stop it before the push**: run a translator agent.
- **A docs-only PR gets no label**: a label's run could hide its `CI OK` (`docs/guides/docs-fix.md`, `DETAILS.md` §
  Decision: a docs-only land skips the waits).
- **It never overwrites commits only origin's branch has**: keep the bare lease plus `--force-if-includes`.
- **No duplicate PRs**: an open PR with HEAD's commits gets the push (`DETAILS.md` § Decision: adopt the open PR that
  carries the same commits).
- ❌ **No PR-page merge button**.
- **The NEWEST CI run on the commit must be the land run; its current attempt's `CI OK` decides** (`DETAILS.md` §
  Gotcha: GitHub reads only the newest run on a commit).
- **Both pushes use `--no-verify`**: the hook runs beforehand (`DETAILS.md` § Gotcha: the pre-push hook runs before the
  connection).
- **A subagent runs `-no-wait`**, and lands its own PR when the lead says so.
- **One land per branch**: a second names the first's pid; restart with `kill <pid>`, never `pkill` (`DETAILS.md` §
  Decision: one land per branch).
- **Exit 75 ("Still waiting") means run it again**: inside Claude Code it yields after 50 min.
- ❌ **Never commit on local `main`**: `land` fast-forwards it wherever it's checked out (clean trees only).

Rulesets, the probe, and decisions: `DETAILS.md`.
