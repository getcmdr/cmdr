# Landing a small docs fix

For an edit that touches only docs CI calls inert (which ones: `docs/tooling/ci.md` § The docs-only fast path). About a
minute of tool time from start to finish, the edit aside.

1. **Make a light worktree**: `~/.claude/scripts/new-worktree.sh --light <slug>`. It's the checkout and a branch, with
   no `node_modules` or `target/`. Work inside the path it prints.
2. **Edit**, then run `./scripts/check-docs.sh`. It formats what you changed and runs every check a docs edit can break.
3. **Commit.**
4. **Land**: `./scripts/land.sh`. It sees the change is docs-only, opens the PR, waits for one short CI run, and puts it
   on `main`.
5. **Clean up**, from outside the worktree: `~/.claude/scripts/remove-worktree.sh <slug>`.

- ❌ No `pnpm` in a light worktree: it installs `node_modules` before it runs anything. The scripts above are what
  `pnpm check` and `pnpm land` would call.
- The job grew past docs? `~/.claude/scripts/new-worktree.sh --warm <slug>` clones what a full worktree has. The first
  Rust build is cold once your branch has left the main clone's commit.
- Deleting or renaming a doc, `docs/i18n/`, `CHANGELOG.md`, or website content isn't on the fast path. The same steps
  work, except that you need `pnpm check --fast` in a warm worktree, and CI takes its usual time.
