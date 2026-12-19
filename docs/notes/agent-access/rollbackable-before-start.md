# Is "fully rollbackable" known before an operation starts?

Question 4 of the agent-access spike (#1990). The grant rule it serves: `docs/specs/agent-access-plan.md` § Grants, "an
action inside the grant's places that Cmdr can say, before it starts, is fully rollbackable" runs with nobody there.

## What I checked

- Code read at `4d76603476` (main, 2026-12-19), macOS 27.2: `crates/cmdr-operation-log/` (types, capture, interrupted
  ops) and `crates/cmdr-operations/` (conflict, conflict pre-flight, move engines, rename, compress, routing), plus
  `apps/desktop/src-tauri/src/agent/suggested_ops/`.
- One throwaway test, run and reverted (not committed): a forced rename over an existing file, through
  `TestOperations::journaling_into` and the real store. Result: `rollback_state=Rollbackable reason=None` with the
  replaced file's bytes gone (`cargo nextest run -p cmdr-operations`, 2026-12-19). See "Bugs found".

## Short answer

Mostly yes, but not from anything that exists as one call today. Rollbackability is a function of four things that are
all knowable before the first byte moves: the operation kind, the conflict policy, the TOP-LEVEL collision shape at the
destination, and the volumes' capabilities (trash, routing into an archive, same-FS vs cross-FS). Every reason but two
is decided by those. Pick the policy right (Skip or Rename, never an Overwrite family) and the only remaining
verdict-changers are races (something appears at the destination after the check), a journal write failure, and Linux's
unreported trash location.

There's no single preflight that answers it. Three separate "reversibility" answers exist, none of them this one:

- `RollbackSupport` (`crates/cmdr-operations/src/types.rs:103`): whether a CANCEL can undo in flight. Fixed per strategy
  at descriptor construction. Says nothing about history undo (a cross-volume move is `CrossVolumeMove` here, yet
  history-undoable).
- `compute_eligibility` + driver notes (`crates/cmdr-operation-log/src/capture.rs:136-186`): the history-undo verdict,
  computed at FINALIZE from what happened.
- `GroupIntent::reversibility` (`apps/desktop/src-tauri/src/agent/store/proposals/mod.rs:213-231`) and `runs_as`
  (`apps/desktop/src-tauri/src/agent/suggested_ops/facts.rs:186-215`): per-verb disclosure on the proposal spine. Knows
  compress-over-existing and trash-on-no-trash-volume, but not conflicts or merges, so it calls every move `RestoreMove`
  even when it'll merge.

## Per reason

The enum has EIGHT variants, not seven: `TrashLocationUnknown` was added after the card was written
(`crates/cmdr-operation-log/src/types.rs:132-158`).

- **`Overwrote`**: predictable. It only happens when a policy in the Overwrite family resolves a clash (copy/move:
  `copy_single_item`'s `needs_safe_overwrite`, same-FS `item_overwrote`, volume `overwrote_files`; the staged-landing
  swap notes it at `crates/cmdr-operations/src/transfer/staged_write_landing.rs:213-220`; a cross-FS phase-3 Overwrite
  at `transfer/move_op/cross_fs.rs:495-506`). With `Skip` or `Rename` it can't fire: cross-type clashes reduce Overwrite
  to Skip anyway (`conflict.rs:305-315`), and a clash with this op's own landing always skips (`conflict.rs:331-348`).
  The pre-flight conflict check can't see DEEP overwrites inside a merged folder (it's strictly top-level, by design:
  `crates/cmdr-operations/DETAILS.md` § "The pre-flight conflict check"), so the honest preflight answer under an
  Overwrite policy is "not rollbackable if any top-level collision exists", and the rule for unattended runs is simpler:
  never an Overwrite policy.
- **`PermanentDelete`**: predictable, trivially: the kind is `delete` (`capture.rs:153-156`). Also never grantable per
  the spec. The one disguised path is the proposal spine's trash-on-a-volume-with-no-Trash, which runs as a delete only
  after a person approved it as one (`facts.rs:211`).
- **`ArchiveOverwrite`**: predictable. The compress start already probes whether the archive exists, before the seed
  overwrites it (`crates/cmdr-operations/src/archive_edit/compress.rs:16-40`, `117-136`), and that's the `net_new` that
  decides it. Not verified: whether a `Skip` policy refuses a compress onto an existing archive or overwrites it anyway.
- **`ZipEditUnsupported`**: predictable from routing: any `.zip`-crossing destination (copy/move INTO an archive, an
  in-archive mkdir/rename/delete) goes to the archive-edit driver, which notes it first
  (`crates/cmdr-operations/src/archive_edit/remote.rs:284`). `resolve_destination`'s `RoutedKind::Archive`
  (`crates/cmdr-operations/src/routing.rs`) answers it without I/O beyond the route probe. Note: EXTRACT is not this.
  Extract runs as a plain volume copy with an `ArchiveVolume` source (`routing.rs:358-363`) and journals as
  `OpKind::Copy` (`transfer/volume/copy.rs:361-369`); `ArchiveSubkind::Extract` is a label nothing constructs. So
  extract is rollbackable on exactly a copy's terms.
- **`DirectoryMerge`**: predictable from the top-level collision shape, and NOT controlled by the conflict policy. A
  move whose top-level source folder meets a folder of the same name ALWAYS merges, whatever the policy, then notes it
  (same-FS `transfer/move_op/same_fs.rs:227-256`, cross-FS `cross_fs.rs:433-470`, same-volume
  `transfer/volume/move_same.rs:791`). The conflict pre-flight already classifies dir-vs-dir collisions as silent merges
  (`merge_source_sides_from_stats`), so it answers this exactly, modulo a race. Copies don't hit it (per-leaf rows; a
  merged copy stays rollbackable).
- **`StagedConflictResolved`**: predictable, surprisingly. It only arises in a LOCAL cross-FS move's phase 3, and ANY
  top-level collision there voids rollback: Rename-aside notes it (`cross_fs.rs:495-506`), and so does Skip
  (`cross_fs.rs:509-531`), because phase 2 already journaled the source's rows against the destination name. So for a
  cross-FS move the preflight rule is "any top-level collision = not rollbackable", Skip included. The top-level
  conflict check answers that; what it can't answer is a collision born after it (a race), which then lands mid-run.
- **`JournalIncomplete`**: mid-run only, discovered at finalize. A `rollback_unit` row the writer dropped (DB error)
  downgrades the op (`capture.rs:214-217`); a crash ends every interrupted move or archive edit with it
  (`crates/cmdr-operation-log/src/interrupted.rs:66-76`). Unpredictable, rare, and environmental (disk full, DB
  corruption, crash).
- **`TrashLocationUnknown`**: mid-run only, Linux only: the OS didn't report where the item landed in the XDG trash
  (`crates/cmdr-operations/src/journal.rs:213-215`). macOS and Windows report it.

One more thing a preflight must carry: "rollbackable" is an ELIGIBILITY, not a guarantee of full restoration. A reversal
FAILS SAFE per item (drift, an occupied target, an unverifiable snapshot ⇒ skip; `crates/cmdr-operation-log/CLAUDE.md`),
so an op can end `partially_rolled_back` when things changed since, or when a backend reports no mtime/identity
(size-only fallback, or `UnverifiablePrecondition`). The honest grant promise is "nothing it does is beyond undo, and
undo never destroys"; it can't be "undo restores everything".

## Per operation and volume kind

Assumes the conflict policy is Skip (or Rename where it says so).

- **Copy** (any volume pair, incl. local, SMB, MTP, SFTP, S3): rollbackable. Skipped clashes journal no row
  (`crates/cmdr-operation-log/DETAILS.md` § "Per-kind record points and granularity"), Rename journals where it landed.
  Preflight needed: just "not into an archive". Reversal quality depends on the destination backend's snapshot fields;
  not measured per backend.
- **Extract** (archive → any): same as copy (see `ZipEditUnsupported` above).
- **Move, same-FS local or same volume (SMB, SFTP, S3 rename-move)**: rollbackable unless a top-level folder collides
  (merge). Preflight: the conflict check's dir-vs-dir classification. Files clashing under Skip/Rename are fine.
- **Move, cross-FS local** (APFS → external disk): rollbackable only with ZERO top-level collisions, Skip included.
  Preflight: the conflict check, any hit ⇒ not rollbackable.
- **Move, cross-volume** (local ↔ SMB, MTP, SFTP, S3): per-leaf copy-then-delete rows, no merge note on this path, so
  rollbackable under Skip like a copy. In-flight cancel can't reverse (`RollbackSupport::CrossVolumeMove`), but history
  undo can.
- **Trash**: rollbackable on a local volume with a Trash (`Volume::has_trash`). On an SMB share, an MTP phone, SFTP, S3,
  or any network mount there's no Trash (`server_volumes.rs:234`, `device_volumes.rs:168`, `MountClass::SmbShare` in
  `crates/cmdr-fs/src/filesystem_kind.rs`): the OS refuses each item and nothing happens
  (`apps/desktop/src-tauri/src/agent/suggested_ops/DETAILS.md`, the `NoTrashForVolume` paragraph). So the agent's trash
  there is a no-op failure, and the only way to remove a file there is a delete, which queues. Preflight: `has_trash()`,
  no I/O. Linux carries the `TrashLocationUnknown` risk mid-run.
- **Rename**: rollbackable when not forced (local renames are atomic-no-overwrite; volume renames refuse a taken name
  with `AlreadyExists`). A FORCED rename is mislabelled rollbackable (bug below), so unattended renames must be
  non-forced.
- **Compress**: rollbackable iff the archive is new. Preflight: the start's own exists probe. Into an existing archive:
  `ArchiveOverwrite` (fresh compress over it) or `ZipEditUnsupported` (add to it).
- **New folder / new file**: rollbackable; a taken name is a typed `AlreadyExists` refusal, never an overwrite.
- **Tag**: rollbackable (exact prior value restored, rechecked).
- **Anything inside an archive** (edit, copy/move into one): never rollbackable, predictable from routing.

## When it stops being rollbackable halfway

What can still flip mid-run once the preflight said yes and the policy is Skip: a race-born folder collision on a move
(merge), a race-born collision on a cross-FS move (staged conflict), a journal write failure, and Linux's trash
location. Every one but the journal failure is noted at a decision point BEFORE or AT the act (`note_not_rollbackable`
calls sit at the merge branch and the phase-3 resolution), so the engine could refuse there instead.

Recommended behavior for an unattended agent: **stop before the act, keep what's done, queue the rest.**

1. The op carries a `requires_rollbackable` flag (set by the grant path, not the agent). Each `note_not_rollbackable`
   site becomes a question asked BEFORE the irreversible act: with the flag, the engine skips that item (a merge: don't
   merge, report it; a cross-FS phase-3 clash: discard the staged copy without voiding, which needs fix 1 below) instead
   of proceeding.
2. If the item can't be skipped cleanly, stop the op there. What already ran stays journaled and rollbackable as its own
   op.
3. The remainder goes on the proposal spine as one group for a person, and the agent gets a typed answer: done N (op id,
   rollbackable), skipped M (each with why), queued K (proposal id).
4. A journal failure is only known at finalize, so it can't stop anything: flag the op, notify the person, and switch
   the grant to queue-only until the operation log is healthy again (the next op would likely fail the same way).

"Finish and flag" breaks the grant's promise on the very case it exists for. "Stop and queue" costs one extra approval
in a rare race and keeps the promise.

## What "skip and report" needs from the engine

1. **A Skip that doesn't void a cross-FS move.** Today a phase-3 Skip notes `StagedConflictResolved`
   (`cross_fs.rs:509-531`) because phase-2 rows for that source can't be retracted. Needs the amend/retract-a-row writer
   message the op-log already names as the "Known limit" (`crates/cmdr-operation-log/DETAILS.md` § "A staged write
   records where the file will LIVE"), or a top-level collision check before staging plus that retraction for races.
2. **A move policy for folder collisions.** Merging isn't a conflict-policy decision today; a dir-vs-dir clash always
   merges. Needs either "skip a top-level folder that already exists" as an option the grant path sets, or per-child
   merge rows (the op-log's own preferred end state, § "Why a directory merge isn't reversible").
3. **A per-item skip list with a reason.** `source_item_done` reports `Skipped` per TOP-LEVEL source, and its
   `skip_reason` only covers binding drift and sync rechecks (`crates/cmdr-operations/DETAILS.md` § "Per-source
   outcomes"). A file skipped inside a folder is only counted (`files_skipped`). The agent needs the skipped paths
   (capped, with a count past the cap) and a typed `Conflict` reason naming the destination's kind and size.
4. **No person-parking policies on the grant path.** `ConflictResolution::Stop`, the default (`types.rs:290-306`), parks
   on a person (`conflict.rs:425`); so does moving Locked items. The grant path must pass Skip (or Rename) and refuse
   Locked sources up front instead of asking.
5. **One preflight verdict.** A
   `plan_reversibility(kind, sources, destination, policy) -> FullyRollbackable | Not(reason) | Unknown(why)` in
   `cmdr-operations`, built from the pieces above: routing (archive, same-FS vs cross-FS), the conflict pre-flight
   (`conflict_preflight.rs:138`, already budgeted, cancellable, top-level only), `has_trash`, and the compress exists
   probe. `Unknown` (a dead mount, the budget ran out) queues.

## Recommendation for #1993 and #1994

- **#1994 (grants)**: the unattended check is `plan_reversibility(...) == FullyRollbackable` AND the op runs with
  `requires_rollbackable`, a Skip policy, and no Locked sources. Everything else queues. Don't reuse `RollbackSupport`
  or `GroupIntent::reversibility` for this: one is about cancel, the other is a per-verb disclosure that misses merges
  and conflicts.
- **#1993 (path-addressed tools)**: each mutating tool returns the typed outcome (done / skipped with reasons / queued
  with proposal id, plus the op id for undo), and never takes an Overwrite policy or `force` from a granted agent. The
  tool can expose `plan_reversibility` read-only so an agent can learn up front whether a call will run or queue.
- **Engine work this unblocks on** (each its own issue): retract staged rows on a cross-FS Skip; a skip-folder-collision
  move policy (or per-child merge rows); a per-file skip list with a `Conflict` reason; the `requires_rollbackable`
  refuse-before-act seam; and the forced-rename fix below.

## Bugs found

- **A forced rename over an existing file journals `rollbackable`** (fixed: no; needs a design call).
  `crates/cmdr-operations/src/rename.rs:389` takes `std::fs::rename` (replacing) when `force`, and the journal row
  passes `overwrote: false` (`rename.rs:445`), so `compute_eligibility` says `Rollbackable` (`capture.rs:161-166`). The
  throwaway test above confirmed it. An undo renames the file back and reports success, but the replaced file is gone
  for good. The undo destroys nothing more, so it's an honesty gap, not a data-loss path. A fix needs to know whether
  the target existed: stat it before the rename (racy but honest enough for a label), or route forced renames through
  the move engine's Overwrite path, which already notes `Overwrote`.
- **The token round-trip test skipped `TrashLocationUnknown`** (fixed in the same branch):
  `crates/cmdr-operation-log/src/types.rs`'s `tokens_round_trip_and_are_unique` lists variants by hand and missed the
  newest.
