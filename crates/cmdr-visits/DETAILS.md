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

`VisitStore` is the whole surface, and the surface is capped (`index-crate-isolation`). `visits` answers counts and
times; the scorer's `VisitCounts` seam passes on the counts alone.

## The file

`visits-{volume_id}.db`, in the data dir so backups keep it. Tables: `visits` (folded path, verbatim path, count, last
visit), `meta` (`schema_version` = 1), and `split_from` and `split_rows`, the ledger of older files moved in.

- **The key** is `cmdr_fs::name_fold::normalize_for_comparison` of the path, the same fold the index keys on.
- **Paths are in the drive's index path space**, since the scorer looks a folder up by it
  (`apps/desktop/src-tauri/src/visits_host/which_folders.rs` translates, and decides which drives count at all).
- **0.59.0 to 0.66.0 use this very file.** They ATTACH it to their weights connection and read it with
  `SELECT path, visit_count FROM visits`. Checked both ways with 0.66.0's own code: this build reads and adds to a file
  it wrote, and it reads and adds to a file this build wrote (verified on macOS, 2026-12-26).

**One connection per call.** A save comes when a person opens a folder, so an open, a transaction, and a close is off
the UI thread and rare. In return nothing has to let go before a delete, Windows can move the data dir during "Delete
all Cmdr data", and the log is folded in after every save.

**Every save goes through the drive's own cache** (`synchronous = FULL`, plus `fullfsync` and `checkpoint_fullfsync`,
which only macOS acts on: a plain `fsync` there stops at the cache). That folding in is why: it ends in deleting the
log, and a power cut that kept the delete but lost the pages would cost the whole file. A save takes about 14 ms
(median; 59 ms with four programs writing to the same disk), against 0.5 ms with a plain `fsync` (release build, M3 Max,
2026-12-26).

**A visit waits in memory until it's saved.** `note` answers whether the caller has to `save`, so a burst makes one save
and never holds a thread per visit: 300 visits at once take 58 ms, or 350 ms on that busy disk. Waiting is also what
makes two more promises possible:

- **A refused save loses nothing**: a full disk, a read-only folder, or a file another program holds (on Windows, a
  virus scanner) leaves its visits waiting, and the next visit's save or quitting tries again.
- **Quitting saves them** (`save_before_quitting`, two seconds in the app, `visits_host.rs`): the save runs on a thread
  the process wouldn't wait for. It took 45 ms at worst over 50 quits.

What can still be lost: the last moment's visits when Cmdr is force-quit, and those of a disk that refuses until Cmdr
quits.

**A damaged file is set aside**, never deleted: `{name}.unsound-{n}`, its log beside it. The log moves first, because a
log left behind would be replayed onto the fresh database. No build opens such a name. Damage inside the table shows
only when a visit is written, so a save does this too, or it would refuse every later visit. Nothing reads a set-aside
file back.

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

## Forgetting one folder

`forget_folder` is the × on a visited row in "Go to folder" (#2098). It deletes the row, never the table's shape, so
every build that opens the file still can. What keeps the folder from coming back:

- **Visits still waiting** are dropped, or the next save would write them.
- **An older combined file that hasn't moved** loses the row FIRST: were it to refuse after the row went, the next
  launch's move would add it again. A damaged one is left alone, since the move sets it aside unread.
- **The ledger's rows** (`split_rows`) for the folder go too, since they name it. A combined file restored from a backup
  later counts as new then, and brings its history back, as a restored visits file does.

`secure_delete` overwrites the row in the file, so the path isn't left in its free space. A copy set aside as
`.unsound-{n}` may still name the folder; nothing reads one, and forgetting the drive deletes it.

## The switch

`set_counting(false)` is Settings' "Remember which folders you open" (#2679), or an organization's
`DisableFolderVisits`. It drops what's waiting, then waits for the turn, since whoever holds it may be writing visits
taken before: a save rechecks for each drive, so it stops at the next one. `save` never puts refused visits back while
off. What's on disk stays and still reads, so the scorer keeps its counts; deleting is a separate request.

At launch the app sets it before anything can be noted, and doesn't start the move of older visits while off, since that
writes visits too. They stay in the older file until a launch with counting on, or until a forget takes them.

`follow_moved_drive` works while off: it counts no visit, and visits left under the old id would be out of a later
forget's reach. The file is renamed, or merged when the new id has one (counts added, the later last visit kept).

## Forgetting everything

`forget_everything` is `forget_drive` for every drive that has a visit file, a set-aside copy, or an older combined file
(`file::drives_in`, `older_builds::drives_to_forget`), known to Cmdr or not. It goes by file names, so a drive nobody
remembers is covered. Every file is attempted; the first refusal comes back, and asking again deletes the rest.

A drive's folder scores keep a copy of each count until the drive is next scored. The app doesn't show or send that copy
once the visits are gone (`visits_host::still_keeps`).

## Forgetting a drive

`forget_drive` takes the file, damaged copies set aside, and an older combined file that hasn't moved, or the next move
would bring the history back. It refuses (`StillMoving`) while a move outlasts the wait.

The person's "Forget this drive's index" calls it (`drive_indexing::forget_drive`), and so does "Forget this server"
(`visits_host::forget_servers`), after the server's session went, or a pane leaving it would count once more. The
agents' `indexing` tool's `forget` doesn't: the question Cmdr asks for it names the index alone.
