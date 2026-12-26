# cmdr-visits details

## Why its own crate

Decided by David (2026-12-22, #2177): visits are the user's data and don't belong in the drive index. While `cmdr-index`
owned them, `Visits` was one of its per-volume stores, so every reason to drop a cache had to answer whether visits go
too, and "Clear index" and the retention cap both answered yes.

It sits beside `cmdr-index`, on `cmdr-fs` alone, and neither knows the other:

- **The index can't delete visits**: `volume_files::VolumeStore` has no variant for them, and `cmdr-visits` isn't among
  its dependencies (`the_index_does_not_depend_on_the_visit_store`).
- **The scorer is handed counts.** `cmdr_index::importance::VisitCounts` is the seam; the app's `host_wiring/visits.rs`
  answers it from this store. It's a trait there rather than a dependency on this crate, so the delete isn't in reach.
- Not a module of `cmdr-fs`: that's vocabulary, and this is a store with a lifecycle.

`VisitStore` is the whole surface, and the surface is capped (`index-crate-isolation`). A second way to delete visits
(#343's "Folder visits: Clear") belongs beside `forget_drive`, again for a person's own request alone.

## The file

`visits-{volume_id}.db`, in the data dir so backups keep it. Tables: `visits` (folded path, verbatim path, count, last
visit), `meta` (`schema_version` = 1), and `split_from` and `split_rows`, the ledger of older files moved in.

- **The key** is `cmdr_fs::name_fold::normalize_for_comparison` of the path, the same fold the index keys on.
- **Paths are in the drive's index path space**, since the scorer looks a folder up by it
  (`apps/desktop/src-tauri/src/commands/importance.rs` translates).
- **0.59.0 to 0.66.0 use this very file.** They ATTACH it to their weights connection and read it with
  `SELECT path, visit_count FROM visits`. Checked both ways with 0.66.0's own code: this build reads and adds to a file
  it wrote, and it reads and adds to a file this build wrote (verified on macOS, 2026-12-26).

**One connection per call.** A visit comes when a person opens a folder, so an open, one row, and a close (about 0.7 ms
with `synchronous = FULL`, release build, M3 Max, 2026-12-26) is off the UI thread and rare. In return nothing has to
let go before a delete, Windows can move the data dir during "Delete all Cmdr data", and the log is folded in after
every visit. `FULL` rather than `NORMAL`: a recorded visit survives a power loss.

**A damaged file is set aside**, never deleted: `{name}.unsound-{n}`, its log beside it. The log moves first, because a
log left behind would be replayed onto the fresh database. No build opens such a name.

## Moving older visits in (`older_builds.rs`)

Builds before 0.59.0 kept weights and visits in one `importance-{id}.db` in the data dir. The host starts the move at
launch; the module docs carry the per-drive cases and the merge rules. What makes it crash-safe:

1. Stamp a random token into the OLD file's `meta` (kept if it has one).
2. In ONE transaction on the NEW file, merge the old rows in, record the token in `split_from`, and record in
   `split_rows` how much of each row that token contributed.
3. Only once step 2 is on disk (`FULL` + `fullfsync` on both files, the new WAL folded in, the folder entry synced):
   fold the old WAL in, close, delete.

A crash before step 2 commits redoes the copy; after it, the ledger says everything is accounted for and the re-run only
deletes. The merge rules keep the round trips honest:

- **A token in the ledger** adds only what the row has beyond it: a re-run adds nothing, and an older build that kept
  recording into a file whose delete failed has exactly its new visits added.
- **A new token, rows visited after the latest move** (an older build started a fresh combined file): added.
- **A new token, rows visited no later than that and no more than the ledger saw** (Time Machine restored the old file):
  merged by `max`, so restored history adds nothing.

In a host that keeps the index's caches in the data dir too, the old file sits where the weights go. So the index waits
(`VisitCounts::wait_until_settled`) before it opens weights, and refuses to recreate or delete a file that still holds
visit rows (`ImportanceStoreError::HoldsVisits`, `volume_files::holds_visit_rows`).

Every crash point is a test in `older_builds_tests.rs`; `tests.rs` has the schemas that shipped (2 and 3).

## Forgetting a drive

`forget_drive` takes the file, damaged copies set aside, and an older combined file that hasn't moved, or the next move
would bring the history back. It refuses (`StillMoving`) while a move outlasts the wait.

The person's "Forget this drive's index" calls it (`drive_indexing::forget_drive`). The agents' `indexing` tool's
`forget` doesn't: the question Cmdr asks for it names the index alone.
