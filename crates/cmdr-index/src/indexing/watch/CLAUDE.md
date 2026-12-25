# Local FS watch

Keep the index live between full scans on the boot disk and `LocalExternal` drives: the drive-level watcher plus the
event loop that turns its stream into index writes.

## Module map

- **watcher.rs** — `DriveWatcher` over a per-OS backend (`watcher/platform/`): FSEvents on macOS, `notify` elsewhere.
  `supports_event_replay()` gates replay.
- **branches.rs** — `WatchScope` + `BranchWatch`: how much of a volume its loop answers for.
- **event_loop.rs + event_loop/** — `live.rs`, `rename_detect.rs`, `replay*.rs` (cold start: chunks, cost, pace,
  handover), `verification.rs` + `verify_guard.rs` (post-replay diff), `storm.rs`, `tests/`.
- **churn_monitor.rs** — off-by-default churn rollup (`CMDR_CHURN_SPIKE`). **activity_monitor.rs** — the per-folder
  activity tap, plus `BatchObservers`.

## Must-knows

- **A loop needing a rescan SAYS so** (`LiveLoopEnd`, `fallback_tx`); its lifecycle spawner runs it. ❌ No
  `lifecycle::manager` / `state` import here: it welds `watch` into the lifecycle's cycle.
- **A watch the OS ENDED is `WatchLost`, not a stop** (`ended_flag`, up before the channel closes). ❌ Never forward a
  watched ROOT's removal there, nor inotify's UNMOUNT (`RemoveKind::Other`): an unplugged drive keeps its rows.
- **The watcher→loop channel is UNBOUNDED.** ❌ Don't re-bound it (backpressure forced full scans); the LOOP bounds
  memory (`INGESTION_HARD_CAP`).
- **A replay commits in CHUNKS, ❌ never one transaction** (that filled a nearly full disk with WAL). The position moves
  only at a WHOLE-window drain, with the deferred rescans. `DETAILS.md` § "A replay commits in chunks".
- **Replay progress is EVENT-ID progress, ❌ never events vs the id gap** (machine-wide ids). `DETAILS.md` § "Replay
  pace".
- **`process_live_batch` is three-phase, flushing between phases** so later phases see committed state: (1) dir
  creations depth-sorted and flushed per level, (2) the `detect_renames_by_inode` pre-pass, (3) the rest, with
  removal-storm coalescing.
- **Renames are detected by INODE, not intent** (`detect_renames_by_inode` → `MoveEntryV2`, preserving `entry_id` and
  `dir_stats`). ❌ Never revert to `DeleteSubtreeById` + `UpsertEntryV2`: that wipes the renamed dir's `dir_stats` and
  drops its subtree until a full scan heals it. (Inode is null on FAT/exFAT — `../paths/DETAILS.md`.)
- **A removal storm coalesces to subtree rescans** (`storm.rs`), anchored at each storm CLUSTER's deepest common
  ancestor, ❌ never the capped grouping prefix, and never widened by a few stray deletes (that walked whole worktrees).
  Only STRICT descendants drop, re-queueing the anchor; topmost deleted folders pass.
- **Both observers hook BOTH live loops, by construction** (`process_live_batch` takes `BatchObservers` by `&mut`).
- **The activity tap reads the CORRECTED stream** (renames, storm removals, dir creations gone), so each is wired in
  explicitly. `DETAILS.md` § "The activity tap".
- **Every live loop carries a `WatchScope`, and an event in ground a cover walk is covering RIGHT NOW is BUFFERED, not
  written** — on a scanned volume too. Writing it orphans a subtree (`INSERT OR IGNORE` drops the walker's fresh ids);
  discarding it drifts the branch's sizes silently. ❌ Never let the whole-volume arm skip the branch set.
- **A search-built index (`WriterOnly`) has NO watcher until `ensure_branch_watch` starts one**, scoped to its covered
  branches; a volume is branch-watched or whole-watched, never both. A coalesced `MustScanSubDirs` above them is
  RE-ANCHORED, never dropped. Gate: `master::branch_watch_allowed`.
- **`AfterWalk::Forget` means "the loop already answers for this ground", ❌ never "no watcher is up"**: a failed or
  vetoed watcher still leaves ground covered. Collapse only via `collapse_to` — ❌ `branches::clear` + begin/finish
  mints a set the loop isn't reading, and fails silently.
- **inotify watches the BRANCHES (on ONE draining task), FSEvents and Windows the volume root.** ❌ Don't unify them.
  `/` skips what scans skip (`ground.rs`). `DETAILS.md` § "Platform split".
- **Background verification is post-replay and boot-disk only.** Cost-bounding (`verify_guard.rs`) is canonical in
  `../reconcile/DETAILS.md`.

Depth on all of it: `DETAILS.md`. Read it before any non-trivial work here.
