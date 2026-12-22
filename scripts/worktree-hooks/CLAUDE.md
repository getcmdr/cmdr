# Worktree hooks

Per-repo hooks that David's shared worktree scripts (`~/.claude/scripts/new-worktree.sh`, `remove-worktree.sh`) call, so
a project can warm or hand back its own caches without the scripts knowing anything project-specific.

## Module map

- `pre-create`: refuses a new worktree while the disk has under 70 GiB free (5 for a light one; `--force` warns and
  allows).
- `post-create`: copies the translator screenshots in from the main clone (`apps/desktop/scripts/screenshot-store.ts`).
  ❌ No Linux volume seed here: a worktree's first Linux lane run seeds its own, so idle worktrees cost no volume.
- `pre-remove`: promotes a merged worktree's Linux target volume to the main clone's, sweeping the copy on the way
  (`scripts/check/targetsweep/`); a thin wrapper over `go run ./linux-cache` in `scripts/check/`, whose logic is
  `scripts/check/linux-cache/handoff.go`.

## The contract

- **Found at** `<main clone>/scripts/worktree-hooks/<name>`, run only if executable. Missing means nothing to do.
- **Arguments**: `$1` the worktree's absolute path, `$2` the main clone's. `pre-remove` may get `--dry-run` as `$3`, and
  then changes nothing. stdin is `/dev/null`.
- **When**: `pre-create` runs before anything exists, with `NEW_WORKTREE_FORCE=yes|no` and `NEW_WORKTREE_LIGHT=yes|no`.
  A light worktree (`new-worktree.sh --light`) gets no `post-create`, and no `pre-remove` unless something was built or
  installed in it since. `post-create` runs in the background warming stage, while `.warming-worktree` still blocks
  builds. `pre-remove` runs before anything is deleted, and may run even when the teardown then refuses (uncommitted
  work), so it must copy, never move or delete what the worktree still owns.
- **Exit**: 0 for done, nothing to do, AND skipped (no Docker, a build holding the cache). Non-zero means it broke; the
  caller prints one line and carries on. ❌ A hook never fails worktree creation or teardown, except `pre-create`, whose
  non-zero exit IS the refusal (and which must allow under `NEW_WORKTREE_FORCE=yes`).
- **Output**: at most a line or two, human-readable. The caller routes it (the warming log, or its own stdout).
- **Fast**: seconds. Anything slow belongs in a check lane, not a hook.

## Must-knows

- **"Merged" is git ancestry plus a clean worktree**, never the teardown's `--force`: an rlib built from an uncommitted
  edit would pass as fresh next to the main clone's older copy of that file.
- **Copies are btrfs reflinks** (15 GB in ~1 s, ~0 new disk). ❌ Don't fall back to a plain copy: it'd put minutes of
  I/O in a hook.
- **The sweep trusts the Linux lanes' records.** A new Linux-container cargo lane records through `recordedCargoScript`
  and joins `targetsweep.Lanes`, or a handoff deletes its units as dead. Rules and guards:
  `scripts/check/checks/DETAILS.md` § "The target volume sweeps itself".

Why the design, races, and measurements: `DETAILS.md`.
