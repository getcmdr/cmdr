# Live-run reporting details

The event family a live run reports through, and the fold that hands a one-shot caller an answer. Read this before any
non-trivial work here: editing, planning, reorganizing, or advising. How a run is routed, executed, and superseded is
`../CLAUDE.md` and `../DETAILS.md`.

## Decision 10: an agent's search over a one-shot transport

`run_live_collected` is the live run for a caller that can't subscribe to events. Same routing, same coverage question,
same arena, same walk, same matcher; the only difference is `CollectingSink` (`collect.rs`), which folds the event
stream into one `LiveAnswer` (`cmdr_search::run`). ❌ There is no walk-versus-don't parameter and no agent-specific policy — MCP takes the
same path a person's search does.

What survives the flattening, and why each half matters:

- **The rows are whatever had arrived** when the wait ran out, with the walk's own progress attached, rather than an
  empty list. The fold is bounded by the query's row cap (`ResultStream` emits at most `limit` rows for a whole run),
  so a fold that outlives its reader can't grow.
- **Returning is not cancelling.** `AnswerEnding::StillWalking` says the walk is still going; its rows stay in memory
  while it runs and for 30 s after (`../DETAILS.md` § What a read finds), so the same search run again continues from
  where it left off.

The wait comes from the tool's `maxWaitSeconds` (default 20 s, max 120 s, the `search` tool's own constants in `cmdr-agent-tools`). It's a transport
knob: it says how much of the walk to wait for, never whether to walk. The MCP reply carries the typed coverage signal
as its own `coverage` block, with an authored sentence per cause beside it in `notes`
(`crates/cmdr-agent-tools/src/read/search/result.rs`), including the two unreadable lists.


## What a run says it's doing

`SearchPhase` is the run's own statement of what it's spending time on, and every value it sends is checkable
against something the run actually did. A person watching a search that finds nothing for a minute has only this
sentence to tell "slow" from "stuck", so a phase that's inferred rather than known is worse than no phase at all.

- **`ResolvingCoverage`** — asking the index what it can't answer for, and building the arena that answer is honored
  against (`../DETAILS.md` § Decision 12). Announced first by every run, which is also why it's the fallback everywhere
  else.
- **`WaitingForAnotherWalk`** — on the wire, and no run says it: a search whose folders a read is already on joins that
  read (`../DETAILS.md` § The shape). The frontend still has words for it, and so does `still_covering`, which is always
  empty.
- **`ReadingIndex`** — scanning the arena, and what memory holds. Fast, and the only phase whose wait nobody notices.
- **`Walking`** — reading folders the index doesn't cover, by a read this run started or joined. Unbounded, and the only phase
  that may put "N folders scanned" on screen.

**The terminal event repeats the run's LAST phase**, ❌ never a phase derived from `WalkEnding` (only `NothingToWalk`
forces `ReadingIndex`, which is what that ending means). Deriving it read "anything but `NothingToWalk` ⇒ walking", so a
run the drive refused and a run stopped before its walk began both signed off as walking. `ResultStream` keeps `last_phase` for exactly this.

The frontend renders the phase and ❌ never derives one (`query-ui/query-stream.ts`): `livePhaseLabel` has a branch per
value, `liveWalkProgress` shows the folder count for `walking` alone, and a count-only run holds its "0 so far" back
through both of the phases where it has counted nothing yet.


## Terminal states

`WalkEnding` is typed because three of the four leave the list incomplete and the copy differs:

- **`NothingToWalk`** — the index and memory covered the scope; no walk ran.
- **`Completed`** — every frontier root this run took was covered.
- **`Interrupted`** — the walk stopped without being asked (an ejected drive, a share that dropped: `GroundOutcome::finished`
  is false and we know we didn't ask), or the volume couldn't be walked at all.
- **`Cancelled`** — Escape, the dialog closing, or the app quitting (`RunEvent::Exit` cancels every run). For an
  agent's run only the last of those applies: handing an MCP caller its answer never cancels the walk behind it.

None of them can leave memory claiming completeness: a folder counts as listed only once its listing has arrived
(`../ground/rows.rs`), so a walk cut off anywhere answers for what it read and the next search reads the rest.

**The fourth way short has no ending of its own**: `abandoned_ground` is true alongside any of the four, and
`abandoned_locations` says how much of the drive it is — the given-up-on folders grouped by their parent
(`cmdr_fs::path_locations::location_count`), ❌ never the folder count, since a mount that went to sleep marks every directory a walk
had reached inside it. `0` with the flag true is real (this run's own walk gave up on ground it recorded no path for)
and the note has words for it. Why it stays a count rather than a fourth list of paths: `../DETAILS.md` § The shape.

**A root the walk couldn't open is answered, not unreached** (`failed_roots`, off `GroundOutcome::failed_roots`): the
volume was there and said no about that one folder (a name the server doesn't have, a folder gone since the coverage
answer, a listing that failed outright). It doesn't keep a read from finishing, so the run can still end
`Completed`; counted as unreached, the dialog said the drive had gone away over a NAS that was fine. The folder goes out
as its own list with its own sentence ("Cmdr couldn't open this folder"), and a scope in it leaves
`unresolved_scopes`, whose "press Enter" line would offer the walk that just ran. MCP's `complete` reads it too.


## What a live result carries, and what it can't

- **The volume every row lives on**, on each `search-progress` batch (`target_volume_id`). Rows and their volume travel
  together, so the frontend never waits on the start reply or the terminal event to act on a row, and never re-derives
  a volume from a path: a promoted snapshot takes it from the batch (`src/lib/search/DETAILS.md` § Snapshot store).
- **No `entry_id`** (`0`): a walked entry has no row in the index, and one from memory gives none away.
- **No directory size** while the folder is being read (Accepted difference 5), and a file's
  size is its own, pre-hardlink-dedup, which is what a listing shows.
- **Arrival order, not rank.** Ranking is a whole-result-set operation; the frontend appends and re-ranks once on
  completion (Decision 8).
- **The cap stops rows, never the walk.** The next letter typed answers from everything it reads, and a stopped walk would freeze "N so far" at a
  number that never becomes true. `capped` says the rows stopped; the count keeps rising. The cap is the query's
  `effective_limit()`, which the index answer shares: `../DETAILS.md` § The result slice.
