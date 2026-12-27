# Search details

Depth for the search backend. `CLAUDE.md` holds the must-knows; this file holds the design rationale.

## Decisions

- **In-memory `Vec` + rayon instead of SQLite queries**: the index has ~5M entries. SQLite `LIKE '%query%'` takes 1–3s
  (full table scan). Loading entries into a `Vec` and scanning with rayon gives sub-second results. The index loads
  lazily on the dialog opening or its target volume changing, and drops after idle (30 s after the dialog closes or an MCP search answers, + 10 min backstop),
  ~320 MB resident while active on a 5.39 M-row boot index.
- **Structured `SearchQuery` model, not free-text SQL**: safe (no injection), composable (the AI mode fills the same
  struct), and simple to execute (single pass over the in-memory `Vec`). The frontend owns query building; the backend
  is a pure filter engine.
- **Path reconstruction at search time, not stored**: storing full paths would double memory. Reconstructing by walking
  the parent chain is O(depth) per result (for 30 results at average depth 8, ~240 lookups, microseconds). Each one is
  a binary search over the id-sorted arena, not a hash map: see § "Finding a row by id".
- **The load arena is right-sized from the row count, not a fixed worst case**: `load_search_index` reads the scan
  root's `dir_stats` rollup and reserves `Vec::with_capacity(count)` + `String::with_capacity(count * ~20 bytes)`, the arena
  estimate clamped to a 512 MiB ceiling so a bogus count can't request gigabytes (both still grow if the estimate runs
  low, so correctness is unchanged). A small index no longer pays the old fixed ~100 MB / 5M-slot allocation on every
  load.
- **`engine.rs` is pure (no I/O, no DB)**: it takes `&SearchIndex` + `&SearchQuery`, scans in-memory with rayon, returns
  results. Trivially testable without mocks; the hot path is isolated from side effects.
- **`types.rs` (data) separate from `query.rs` (operations)**: `types.rs` is imported by everything, so keeping it
  logic-free prevents circular dependencies and makes the data model easy to find.
- **The AI pipeline is `cmdr_search::translate`, not `commands/`**: the parser, prompt, and query builder are search
  domain logic with no I/O, so they live in the crate (`crates/cmdr-search/src/translate/CLAUDE.md`), and the
  translation DTOs (`TranslatedQuery`, `TranslateDisplay`) with them (specta names a type by its struct
  identity, so `bindings.ts` doesn't care where one lives). `ai.rs` is
  the host's half: `SystemZone` (this machine's calendar, through jiff's `TimeZone::system()`) and the home folder, passed in as
  values. jiff caches the system zone and re-reads it after five minutes, so a zone change reaches dates within that
  (verified in jiff 0.2.43's system-zone source, 2026-11-17). `midnight_in`/`offset_in` take the zone, so tests pin DST with POSIX
  zones. Nothing under `search/` reaches `commands/`.
- **Add history only on "Open in pane"**: David's explicit call. The 1000-entry budget stays signal-rich when it tracks
  results worth acting on, not every keystroke-debounced filename search. The gate is a frontend convention, not
  Rust-enforced.
- **Scope include-paths are canonicalized before the DB walk** (`index_source::scope_pairs` →
  `canonicalize_scope_path`):
  the scanner walks the real filesystem, so the index stores canonical paths (`/private/tmp/…`), while panes and agents
  report the symlinked form (`scope:/tmp/…`). Without resolving symlinks first, `store::resolve_path`'s literal
  component walk finds nothing → silent empty results. Canonicalization happens ONCE per include path (a handful),
  outside the hot per-entry scan, on a detached thread under a 2 s deadline (`realpath` blocks on a dead mount, and
  the callers are sync — the sync analog of `blocking_with_timeout`); a non-existent / timed-out path keeps its
  literal so an offline-index scope still gets a best-effort match. Applies to `search`, `ai_search`, and the FE search
  dialog — all route through the one `scope_pairs`. The pipeline's order is `~` (`query::expand_tilde`, against the
  search context's home), then `realpath` (the host's), then the mount strip (`seam::resolve_scope`), because an
  index-relative path can't be canonicalized. The answer comes back as app text through `app_text::realpath`, ❌ never
  the native answer's `to_string_lossy`: on Windows that's `\\?\C:\…`, which matched no row and made the cover walk
  refuse the scope, so every folder-scoped search came back empty (#1430).
- **Only a volume read through `std::fs` is canonicalized** (`index_source::PathNamespace`, decided once per `Target` from
  the registered volume's `BackendKind`, and the one `Target::canonical_scope` (through
  `index_source::canonicalize_scope_path`) every site calls, since the coverage
  question, the index lookup, and the walk's frontier are matched by string). A backend volume's paths are in the
  backend's namespace, and the OS mount at the same mount point spells names its own way: macOS smbfs returns every
  name decomposed (NFD) while a QNAP stores NFC, so a canonicalized `Testföretag AB` reached both the index and the
  server as `Testfo\u{308}retag AB` and every search of an accented NAS folder came back empty (verified on macOS 27
  smbfs against a QNAP TS-464, `realpath` bytes `61 cc 88`, 2026-11-04). ❌ Don't normalize to NFC instead: a server
  that stores NFD breaks the other way. A backend path came from that backend's own listing, so it's already right.
  Pinned end to end against real Samba by `execute/tests/smb_share.rs` (the NFC scope finds its file; the NFD one lands
  in `failed_roots`, since Samba matches name bytes and folds case only).
- **Count-only mode (`SearchQuery.count_only`) trades rows for an exact total, cheaply**: when set,
  `engine::search_ranked` computes `total_count` from the filtered matches but skips ranking, truncation, and per-row
  path materialization (the expensive parts) and returns no rows. The one wrinkle is directory size filters: directory
  sizes live in `dir_stats` (the volume's DB), not the in-memory index, so the pure engine can't size-filter
  directories by itself. The passing set arrives up front (§ Directory size filters), so the scan applies it like
  any other filter and the count is exact in every case, with no rows built.
  The MCP `search` tool answers a count-only run with an empty `entries`, the number in `matchCount` and
  `matchCountHuman`, and the same typed coverage block every other run carries (`crates/cmdr-agent-tools/src/read/search/result.rs`); the
  dialog shows it as a prominent count instead of the list (`QueryResults` count-only branch).
- **`_schemaVersion` mismatch quarantines instead of migrating in place**: there's only schema v1, so a migrator would
  be speculative. When v2 lands, replace the quarantine branch with a `match` on the version calling a
  `migrate_v1_to_v2` helper.

## The arena row

The row, its `OptU64` encoding, and the builder are the core's: `crates/cmdr-search/DETAILS.md` § The arena row.

## Single-volume search

A search covers at most ONE volume. `execute.rs::run_blocking` owns the orchestration; `engine.rs` stays per-index and
pure.

### Routing, and the ceiling

`execute.rs::resolve_target` returns exactly one `Target` or a typed `ScopeError`:

- **Scoped** (`include_paths` non-empty): each path routes to its owning volume via
  [`volume_id_for_local_path`](crates/cmdr-index/src/indexing/paths/routing.rs) (SMB mount → `smb_volume_id`, `mtp://` →
  `{device}:{storage}`, `adb://<serial>` → that phone's id, `sftp://` / `webdav://` → that server account's id,
  registered external mount → its id, everything else → `root`). Every path must agree on the
  volume; two or more yields `ScopeError::SpansMultipleVolumes`, which `run_blocking` turns into the message the dialog
  toasts and MCP returns. The target is `from_scope`.
- **Unscoped**: the boot volume, whole-volume, not `from_scope`. It's the MCP default (the dialog always sends a scope);
  an agent that wants a different volume names it.
- **Placed by the caller** (`run_live_collected`'s `on_volume`, through `target_on`): the MCP `search` tool resolved
  its `volumeId` through `crate::location` and hands over the index to read, so the paths aren't routed again. It's
  the one way to reach a share that isn't connected: its last root routes to `root` once nothing is mounted there.
  Nothing walks it (`cover` answers `NotIndexed` for an unmounted volume), so the answer is the on-disk arena's rows
  and an `Interrupted` walk, a lower bound. Caller side: `crates/cmdr-agent-tools/DETAILS.md` § The `search` tool.

**The engine's two diagnostic lines carry the query's SHAPE plus its SCOPE, never the pattern text.**
`query.rs::summarize_query_for_diagnostics` reports pattern mode and length (character count, plus byte count when they
differ), filter kinds, count-only mode, the scope (`whole-volume`, or `roots(N)` followed by up to three
`path={:?}` roots and `+N more`), the user's exclusions as `dir={:?}` fields, and the system-exclusion flag.
`engine.rs` adds matched/returned/hidden counts and timing. The local log keeps roots and exclusions whole; a report
tokenizes them through the keyed `path=` / `dir=` fields (`$HOME/Downloads` keeps its role). The pattern text never
logs: a query is the user's own words, and no redactor can tell which of them are private.

Why the scope is there: an empty scope box in the dialog is NOT "everywhere" (it resolves to the focused pane's folder),
so a 0-match search of the wrong folder reads exactly like a search of an empty drive without it. `ERR-FCAXU` was that,
and cost an afternoon.

Keep this separate from `summarize_query`: MCP returns that literal text as `interpreted_query`, where it is functional
user data, so changing it for diagnostic privacy would corrupt the tool response rather than protect a log sink.

**Why one volume** (`docs/specs/unindexed-search-plan.md` Decision 4): a fan-out is the only way a search can quietly
omit a drive, or report a 2%-walked drive as covered. The ceiling has to hold at the API rather than in the dialog,
because MCP and the AI translator both build queries the UI never sees. What it costs: searching the boot disk and a NAS
in one action is no longer possible, and a search of a cold volume waits for that volume's arena instead of deferring
it.

Deleted with the fan-out (❌ don't reintroduce): the k-way merge, `ColdVolumePolicy` / `RunOutcome::deferred_volumes` /
`volumes::warm_in_background` (the "answer now, fold the NAS in on `search-index-ready`" path), and
`volumes::all_indexed_volume_ids` with its `distinct_mount_roots_in` dedupe.

The one per-volume door a caller loops over itself is `run_blocking_on` (index only, no walk, `None` for no searchable
index): `find_copies` asks each connected, indexed volume for files of one exact size and names every volume it skipped
in its answer (`notSearched`), so no drive drops out quietly. It never merges or ranks across volumes.

### Two SMB indexes for one NAS: routing picks, nothing dedupes

An SMB volume id is `smb_volume_id(server, port, share)`, keyed on the ADDRESS the share was mounted from, so one NAS
reached over Tailscale and over the LAN gets two ids and two full index DBs (David's box: 2.6 M entries and ~525 MB
EACH, both stamping `volume_path = /Volumes/testshare`). Under the fan-out both were scanned, hits were merged twice, and
two arenas stayed resident, which is why a read-time dedupe existed.

With one volume per search there's nothing to dedupe: a `/Volumes/testshare` scope routes through the live `VolumeManager`
to the id that IS mounted there, and the other DB is never opened. The stale DB still occupies disk (the `resources/`
retention cap's problem, not search's) and wins straight back the moment it's the one mounted. Fixing the ROOT cause
(keying the index on a stable server identity instead of `host:port`) was deliberately NOT attempted: see "Why the index
isn't keyed on a stable server identity" below.

### Loading in parallel

The arena load is I/O-latency bound, not compute bound. `ERR-S76V3` (2026-09-19, 5.39 M rows, cold 830 MB
`index-root.db`) measured **31.6 s** with the index writer burning 15 ms of CPU and 16 cores idle: one thread issuing
~200,000 serial 4 KiB `pread`s never builds enough queue depth to reach what the drive can do (~14-26 MB/s effective
against a drive that does GB/s).

So `load_search_index` runs up to `MAX_LOAD_WORKERS` (8) workers, each on its own connection, which share out
`CHUNKS_PER_WORKER` rowid chunks of `[MIN(id), MAX(id)]` as they free up, and concatenates the segments in chunk order.
An index under `PARALLEL_LOAD_THRESHOLD` (50,000 rows) stays single-threaded, where splitting costs more than the scan.

**Gotcha: the bounds are two scalar subqueries** (`ID_BOUNDS_SQL`), ❌ never `SELECT MIN(id), MAX(id)`. SQLite's min/max
shortcut takes only a single-aggregate query, so the pair scanned all of `idx_inode`: 5–6 s of every cold 8 M-row load
(`the_id_bounds_never_scan_the_table`).

**Gotcha: chunks, not one range a worker.** Chunks are by id, and a churned index (deletions never reuse rowids) is
lumpy: on David's 8 M-row boot index the first of eight equal id spans held 56% of the rows, so its one worker WAS the
load. Many chunks a worker, handed out from a shared counter, spread a dense stretch over every worker; the merge is
ordered by chunk start either way. The last chunk is deliberately open-ended, so a row written after `MAX(id)` was read
still lands. Numbers: `docs/notes/search-cold-load-2026-12-02.md`.

⚠️ **The merge is the load's memory peak.** The destination is reserved at full size while the segments still hold the
same bytes, so a ~320 MB arena transiently costs ~640 MB, falling as each segment drops. (It also reserves 1/128 of the
rows as spare room, which is what lets a catch-up append in place: § "Decision 12".) After the segments drop, the merge also builds the arena's
child index, four bytes a row, which a scoped search walks instead of scanning: `crates/cmdr-search/DETAILS.md` § The
arena row. Removing it needs the mapped
arena (GitHub #114), not a different loop shape.

**Decision: the row estimate comes from `dir_stats`, not `COUNT(*)`.** `SELECT COUNT(*)` looks like a cheap b-tree count
and is one only with a warm page cache: SQLite serves it by fully traversing the smallest index (`idx_inode` here),
which cold is seconds of I/O spent solely to size a `Vec`. The aggregator has already counted the same rows into
`dir_stats` for the scan root, so `get_dir_stats_by_id(ROOT_ID)` answers in one indexed row read. `COUNT(*)` stays as the
fallback for an index whose root rollup hasn't been written yet (a first scan still running). Either way the estimate
only sizes an allocation, so a wrong one costs a realloc, never a wrong answer.

### One moment, eight readers

The indexer keeps writing while an arena loads, so ranges read a few milliseconds apart would each see a different
moment. A file deleted and created again in that gap (it comes back under a fresh, higher id) then sat in an early range
under its old id and in the last range under its new one: the arena held it twice, or, with the starts the other way
round, not at all. The double is harmless since the engine folds it (ERR-XVTB2); the missing file was a search silently
leaving out a file that exists.

So `start_readers` opens one owned connection per range (`ReadPool::open_connection`, since the thread-local cache can't
hold eight open read transactions across rayon tasks that may share a thread), then starts a read transaction on each
(`BEGIN` plus one read, which is what pins a WAL snapshot), and proves no commit landed in between: a probe
connection's `PRAGMA data_version` moves exactly when another connection commits, so the same value before and after
the starts means all of them read one moment. A commit in the window rolls the starts back and tries again, up to
`MAX_READER_TRIES`; one try is microseconds, so a retry is rare even at the ~5.7 commits/s of an idle boot disk.
Pinned by `a_file_recreated_while_the_readers_start_lands_exactly_once`.

**Decision: a `data_version` proof, not SQLite's snapshot handle or a writer hold.** `sqlite3_snapshot_open` needs
SQLite built with `SQLITE_ENABLE_SNAPSHOT`, which `libsqlite3-sys`'s bundled build leaves off (a repo-wide
`LIBSQLITE3_FLAGS` plus raw FFI to get it). Holding the writer needs a new `Index` call per volume, and a non-root
arena's pool doesn't go through the index at all. The probe needs neither and pauses nothing. The bounds query stays
outside the moment on purpose: ids only climb, so a row created after it lands in the open-ended last range.

### Where a load's time goes

Every load logs its phases on its own `Search index loaded` line (`LoadTimings`): the bounds query, the readers' start
(and how many tries), the chunk count, each worker's rows and wall time, and the merge. On a 1.33 GB, 8 M-row clone of
David's boot index a load is ~2.2 s cold and ~0.5 s warm, nearly all of it the chunk reads (was 8–9 s and 1.7 s). The
measurements, and why `mmap_size`, a bigger page size, and a longer idle drop stayed out:
`docs/notes/search-cold-load-2026-12-02.md`. Re-measure with `bench_load.rs`.

### Finding a row by id

The id-sorted arena and its binary search: `crates/cmdr-search/DETAILS.md` § Finding a row by id.

### Waiting for a cold arena

Loading a volume's arena is a multi-hundred-MB read, split across up to eight rowid ranges (see § "Loading in
parallel"), and every caller pays it: there's one target, and answering "nothing found" for the
one place someone asked about would be a lie, not a fast path. The dialog's phase states voice that wait honestly
instead of hiding it.

Every arena load is SINGLE-FLIGHTED per volume through `LOAD_GATES`: a second caller waits for the first's arena instead
of reading the same DB again, which used to cost both a duplicate multi-second load and a transient second copy of the
arena whenever a search arrived while the dialog's root pre-load was still running. `cancel_active_loads` bumps
`CANCEL_EPOCH` alongside the per-load cancel flags, so cancelling doesn't just hand the load to the next thread queued
on the gate.

Measurements: `docs/notes/search-latency-2026-07-28.md`.

### Why the index isn't keyed on a stable server identity

Keying an SMB index on something stable (so one NAS is one index regardless of the address it's reached at) was
investigated and rejected, not overlooked:

- **The id must exist before any SMB session does.** `volume_id_for_mount` derives it from `statfs`'s `f_mntfromname` at
  mount-detection time, for an OS mount with no smb2 client attached. The SMB2 server GUID Cmdr already parses
  (`smb2::NegotiatedParams::server_guid`, surfaced in the debug SMB diagnostics) exists only for a DIRECT session, so it
  can't be the primary key — at best a later reconciliation step.
- **No share-level serial is available.** The smb2 crate implements `FILE_FS_FULL_SIZE_INFORMATION` only; there's no
  `FileFsVolumeInformation` (volume serial) or object-id query, and `statfs`'s `f_fsid` / DiskArbitration's volume UUID
  aren't populated for smbfs mounts.
- **A server GUID identifies the BOX, not the share**, so it would still need pairing with the share name.
- **Re-keying orphans every existing SMB index**, and there is no rename/merge machinery for index DBs (a schema
  mismatch deletes and rebuilds — see `crates/cmdr-index/src/indexing/CLAUDE.md` § Rebuild, don't migrate). On a real NAS that's a multi-
  hour rescan for a problem the read-time dedupe already removes the symptoms of.

If it's ever worth doing: reconcile AFTER the fact (on a direct SMB session, record the server GUID in the index's
`meta` and alias the address-keyed ids to it), rather than changing the primary derivation.

The read-time half of that reconciliation exists: the server GUID is recorded on each saved share row (`serverGuid`,
`crates/cmdr-network/src/smb_server_guid.rs`), and Ask Cmdr's tools treat address-keyed ids proven one share as one
(`crates/cmdr-agent-tools/src/place/same_share.rs`, `crates/cmdr-tools/DETAILS.md` § The location contract). The indexes stay keyed per address.

### Per-volume load (`volumes.rs`)

`ensure_volume(id)` is cache-aware. Root's pool is the live `get_read_pool()`; a NON-root volume opens a read-only
`ReadPool` straight from `index-{id}.db` on disk — deliberately NOT via `INDEX_REGISTRY`, because the DB file is the
source of truth and an ejected/unmounted drive's index is still searchable. The mount root is the one root function's
answer (`cmdr_agent_tools::place::volume_root`, the rule every agent tool reads): the LIVE volume registry's root while the
volume is mounted, else the DB's `volume_path` meta. Live first, because a remounted share (`/Volumes/testshare-1`) still
carries its last scan's `/Volumes/testshare` in the meta, and stripping that off a live scope matched nothing
(`a_live_volumes_root_beats_the_root_its_last_scan_recorded`). Historically SMB index DBs never wrote `volume_path`
(only the local scan-completion path did); both the SMB scan-completion path and `start_indexing_for_smb` now persist
it (the latter heals an existing DB on the next registration — no rescan).

Decision (#749): the loader keeps its OWN read-only `ReadPool` rather than moving onto the index's read-only opener
(`Index::status`, `cmdr-index`'s `StoredIndex`). The opener hands out one per-call connection; the arena load reads
eight rowid ranges in parallel, and the pool stays with the arena for include-path resolution and dir-size enrichment.
The meta read stays on that pool too: the loader finds its file through its own `SearchDirs` (a test swaps them), so a
second lookup through the index's configured dir could describe a different file than the arena's. Only the root RULE
moved. Lifecycle is dialog-scoped, not per-volume: opening the dialog pre-loads
root and arms the timers; a search lazily loads its scope's volumes; idle/backstop drops ALL arenas at once (RAM
reclaim). Forgetting an index also drops that volume's arena under its load gate: a replacement database restarts its
row ids and cannot safely catch the old arena up. A long root pre-load is cancelable (`cancel_active_loads` on dialog
close). An MCP search has no dialog, so its
call stands in for one (`volumes::AgentSearch`): the 30 s idle drop arms when its answer returns, and holds off while any
agent call is still waiting, so a burst of calls shares one arena and the ~400 MiB goes 30 s after the last rather than at
the 10-minute backstop.

**Staleness: serve warm, refresh behind.** Only the root writer bumps the global `WRITER_GENERATION`, so only root can
fall behind its stamp; a non-root volume stamps `0` and simply reloads next dialog session (a NAS/MTP index is far less
volatile, and every arena drops on idle regardless).

A behind-the-writer root arena still ANSWERS the search, and `get_loaded` kicks a background rebuild that swaps in when
it lands (skipping the swap if the arena was dropped meanwhile — re-inserting would resurrect hundreds of MB nobody
asked for). `claim_load_slot` paces those rebuilds to one per `REFRESH_MIN_INTERVAL` (30 s) and declines while one is in
flight. Why: the arena is a SNAPSHOT by construction, and root's DB moves under it several times a second on a
live-watched boot disk (measured ~5.7 `WRITER_GENERATION` bumps/s idle, 2026-07-28 prod logs). Rebuilding on any
mismatch therefore put a full 2.6 s / 6.3 M-row pass (warm page cache; 6–18 s cold) in front of nearly every dialog open
and every auto-applied keystroke search — paying seconds to shrink staleness from seconds to milliseconds, on data the
indexer itself lags by seconds. Evidence: `docs/notes/search-latency-2026-07-28.md`.

### Mount-relative path spaces (the load-bearing gotcha)

A non-root volume's index `ROOT_ID` is its MOUNT ROOT, so it stores mount-relative paths (`/sub/file`, not
`/Volumes/testshare/sub/file`). Two mirror transforms bridge the spaces:

The root both sides use is `LoadedVolume::mount_root`: a volume's mount root, and for `root` the boot volume root
where that's a drive (`volumes::boot_mount_root`: `C:/` on Windows, none on macOS and Linux, whose `root` index is
`/`-rooted). Windows' `root` index is rooted at `C:/` with rows reading `/Users/…`, so without it a whole-drive search
listed `/Users/…` (#1452), a pane's `C:/Users/…` scope matched nothing (#1430), and a live run's two halves spelled one
file two ways.

- **Read side** — `engine::search_ranked` takes a `path_prefix` (that root, empty for a `/`-rooted `root`) and PREPENDS
  it to every reconstructed path, so a NAS result reports `/Volumes/testshare/sub/file` and opens in a pane. A drive
  root ends in `/`, so the join drops that one slash (`engine::apply_path_prefix`): `D:/x`, ❌ not `D://x` (#1453).
- **Scope side** — `seam::resolve_scope` STRIPS that same root from each include path (`query::to_index_relative`,
  typed through `AppPath::strip_volume_prefix`, in the grammar the root's own shape picks) before the source looks it
  up. A POSIX-shaped `/…` scope on a drive is unresolved (`crates/cmdr-search/DETAILS.md`). The source then looks it up (`IndexSource` through `store::resolve_path`, which walks from `ROOT_ID`), with two
  special cases:
  - **The mount root itself** (`/Volumes/testshare` → stripped to `/`) means the WHOLE VOLUME — routing already scoped to
    this volume, so there's no sub-restriction: `ResolvedScope::Whole`. Without this, the empty strip resolved to
    nothing and every volume-root scope returned 0.
  - **A path not found in the volume's index** (a typo, a since-deleted folder, or one outside the mount root) is
    collected into `unresolved` and surfaces as `SearchResult::unresolved_scopes` (see Honesty below), instead of the
    engine silently matching nothing.

Without the strip, an indexed NAS folder would show bare paths that don't open, or a scope would match zero entries.

### The result slice

`search_ranked` returns entries already ranked best-first (band + importance-boosted recency + id, see
`RankKey` (`crates/cmdr-search/src/ranking.rs`)), so `run_blocking` never sorts: it fills directory sizes from the volume's `dir_stats`, applies
the size post-filter, and truncates the engine's dir over-fetch back to the caller's limit. `total_count` is the
engine's own match total, adjusted by that post-filter.

**The caller's limit has one ceiling, `types::MAX_RESULT_ROWS` (10,000).** `SearchQuery::effective_limit()` is the only
place it's applied, so the index answer (`engine::search`) and the live walk (`live::ResultStream::new`) can't cap
differently. It's a ceiling, not a default: `default_limit()` stays 30, and a caller asking for 30 gets 30. The number
matches the frontend's `SNAPSHOT_ENTRIES_CAP` (`src/lib/search/snapshot-store.svelte.ts`) on purpose, because a
promoted snapshot consumes a whole result set — "Show all in main window" hands every returned row to a pane, so a
backend ceiling below the frontend's would silently decide how many hits a person gets to see. `total_count` keeps
counting past the ceiling either way, which is what lets the UI say "first N of M".

### Honesty: `uncovered_scopes` and `unresolved_scopes`

Two TYPED sibling fields on `SearchResult` (callers branch on emptiness, never string-match), for the two ways a scoped
search returns nothing for a STRUCTURAL reason rather than a genuine "no matches". Both the dialog
(`apps/desktop/src/lib/search/CoverageNote.svelte`) and MCP (`crates/cmdr-agent-tools/src/read/search/result.rs`) render them, with distinct copy per
field. Both are built from `Target::include_paths`, which both doors (`resolve_target`, `target_on`) keep one of each
(`one_of_each`): the dialog keys every coverage list by path, so a scope naming a folder twice closed Search with
`each_key_duplicate` (cmdr-reports#114).

- **`uncovered_scopes`** — a `from_scope` target whose volume has no persisted index (`VolumeLoad::NotIndexed`). An
  unscoped search never fills this: nobody named the boot volume, so there's no user intent to report against. The
  dialog also offers to index that drive, which is why the result names the volume it routed to.

  A LIVE run fills its twin (`SearchRunCoverage::uncovered_scopes`) for one case only: a volume no drive index can serve
  (`BackendKind::can_be_indexed`, today an SFTP or WebDAV server). `resolve_target` stamps that on the `Target` (a
  registered volume's own capability, else the server path's kind, so a saved server nobody connected answers too), and
  `run_live_blocking` answers before reading or walking anything. `Index::cover` refuses such a volume on its own too
  (`IndexError::NotIndexable`), because a walk stands an index up for whatever it walks, so no caller can build a
  server an index. The search-side gate stays anyway: it answers with the scope as uncovered, where a refused walk would
  read as an interrupted one. The dialog says search isn't available there and offers nothing; MCP says so in
  `coverage.uncoveredScopes` and a note.
- **`unresolved_scopes`** — the volume IS indexed but the specific path isn't in it. **The two causes are
  indistinguishable here**: a typo or deleted folder, and a real folder the user is standing in on a partially indexed
  volume, both land in this bucket. So the copy says what the index knows ("Cmdr's index doesn't cover this folder
  yet") and never that the folder doesn't exist. A LIVE search resolves the difference by acting rather than probing: a
  path the index has never seen is a frontier root, so the walk goes and reads it, and a path that genuinely isn't
  there is a root the walk declines. No filesystem probe inside routing, which would be a network-hang hazard on a
  scope pointing at a dead mount.

### Finder tags (`disk_tags.rs`)

`SearchQuery::tags` holds the names the dialog's `tag:` word, the AI, or an agent asked for.

- **What the index covers answers from the index** (`IndexStore::ids_by_tags`), which a pass of its own fills after a
  scan (`crates/cmdr-index/src/indexing/lifecycle/DETAILS.md` § "The tag pass").
- **What only a read found is asked on disk, at search time**: a read doesn't note tags, since that would cost every
  search what one in a hundred needs. It asks only for entries that match the rest of the query, on threads of its own
  for more than a few, and never makes a cloud provider download a file. A `tag:` search with no name over a big folder
  that isn't indexed therefore reads an attribute per entry, and Cancel is heard only between a walk's batches, ❌ not
  inside `GroundSource::tagged`.
- **Rows show their dots** whatever the query says: read for the returned rows alone (`tags_of`).
- **Whether the tags could answer is `TagCoverage`**, on `SearchResult` and `SearchRunCoverage`, and only ever for a
  query with tags: `StillReading` while the pass isn't through; `PartlyRead` for an index the pass never finished and
  nothing is finishing (unplugged, or indexing off), whose tags so far do answer; `NotKept` for a share, a phone, or any
  drive on a host without Finder tags. A share that isn't connected says `PartlyRead` too, since a kept index doesn't
  say what kind of drive it was. A live run whose whole scope is read
  off the disk misses no tag, so it says neither (`disk_tags::in_scope`). A drive that isn't connected answers if all of its tags were read before it went. A server scope
  is `uncovered_scopes` and says nothing about tags on top.

### Directory size filters and `sortBy`

Why a folder's size arrives before ranking, and through the seam: `crates/cmdr-search/DETAILS.md` § Directory size
filters and `sortBy`. The desktop's answer is `IndexSource`, a full `dir_stats` scan (`IndexStore::dir_sizes_in_range`).

### Honesty: `hidden_by_excludes`

The third typed honesty field, and the only one that fires on a search that worked perfectly. It counts matches an
exclusion rule kept out of `total_count`: the system/build/cache tier (`SYSTEM_DIR_EXCLUDES`, on unless the query sets
`exclude_system_dirs: Some(false)`) plus any `!` excludes in the scope.

**Why a filtered count needs to say so.** The defaults are right for "find my invoice" and exactly wrong for "where is
my disk space going", where `node_modules`, `Caches`, and `.git` ARE the answer. A caller that can't see the number
reads "27 files match" as the whole truth and states a wrong conclusion confidently; with it, MCP reports the number in
`coverage.hiddenByExcludes` and names the flag that reveals them in a note beside it
(`crates/cmdr-agent-tools/src/read/search/result.rs`).

Counted across BOTH halves of a live run, or it would under-report the very case the walk exists for: the arena scan
counts in `engine::search_ranked` (via `ScopeVerdict::Excluded`) and rides back on `engine::Ranked`; the walk counts in
`WalkJudge::consume` via `ResultStream::note_excluded`. `ResultStream::finish` stamps the merged total onto
`SearchRunCoverage`, the one place that has seen both.

**A match outside the include roots is NOT counted.** Scope is the question, not a filter over the answer — the user
asked about somewhere else, so those aren't results they could reveal by flipping a flag. That's why
`ScopeFilter::verdict` is three-way (`Inside` / `Excluded` / `OutsideRoots`) rather than a bool.

**`hidden_in_system_dirs` is the subset only the system tier hid**: the matches turning `exclude_system_dirs` off
brings back, so a match a `!` exclude also hides isn't one. The dialog shows THIS number ("N more matches are hidden in
boring folders", with "Show them"), because offering a flip that reveals fewer than it promised is the same
confident-wrong shape as the filtered count. Both evaluators ask `ExcludeRules::user_only` (the query's rules without
the tier) only of a match the full set dropped (`hidden_walked` for the walk, `ScopeFilter::hidden_by` for the
arena), and the two counts travel together as `excludes::HiddenMatches`.

The counters are relaxed `AtomicU32`s rather than a rayon fold, because rayon's `collect()` preserves arena order and
the ranking's tie-break rides on it; a fold/reduce would make equal-ranked results
non-deterministic to save an increment that only fires on an excluded match.

`target_volume_id` rides alongside: the ONE volume routing picked. The dialog acts on it rather than re-deriving a
volume from the scope path, which would fork routing (an SMB id keys on the ADDRESS; cloud drives route to `root`) and
could offer to index the wrong drive when the user typed a scope on another one.

A `VolumeLoad::Failed` volume (a DB that won't open, or a load cancelled by the dialog closing) also returns
`uncovered_result` on the index-only path, so it reads as "not indexed" rather than getting its own signal. That's
deliberate: for the user, search has no usable index for that drive either way, and re-indexing is the same fix. **The
live path splits them**, because there the difference decides what happens next — `NotIndexed` is walkable (that's the
whole point of the milestone) while `Failed` is a `SearchRunError::IndexUnreadable`, which no walk can fix.

A scope that spans two volumes is NOT one of these: it's a hard `Err` from `resolve_target`, because there's no volume
to return partial results from.

## A live search (`execute/live_run.rs::run_live_blocking`, `live.rs`)

On a folder the index doesn't cover, a search **reads it** rather than reporting a gap, and keeps what it found in
memory (`ground.rs`, § What a read finds below). ❌ It never writes to the drive index: a folder the index leaves out
has to stay out, and a search that wrote rows for it would put it back.

`execute.rs` routes (`resolve_target`) and answers without reading; `execute/coverage.rs` holds the coverage model
(`CoverageQuestion`, `UnreadableGround`, `coverage_of`, `coverage_scopes`, `coverage_kind`, `arena_for_coverage`), which
is decided against the index alone and says nothing about reporting; `execute/live_run.rs` is the run itself
(`start_live`, `run_live_collected`, `run_live_blocking`, `groundwork`). `start_live` and `run_live_collected` re-export
through `execute` so callers keep one path. The folded `LiveAnswer` is `cmdr-search`'s (`run/answer.rs`), the wait
budgets `cmdr-agent-tools`'; `apps/desktop/src-tauri/src/host_wiring/tools/live_search.rs` answers the agent tools'
`LiveSearch` seam over `run_live_collected`.

**An agent's search under a grant isn't live** (`execute/granted_run.rs`, `run_granted_collected`): it answers from the
index alone, over a row source that lets through only what's inside (`OnlyInside`), so the count, the cap, and the order
are all about those rows. Importance weighs in as in any search, minus the weights of the folders that hold ground
outside (`weights_inside`): such a folder scores for what's in there too. Which folders inside the index doesn't cover comes back beside the answer. Why no walk:
`crates/cmdr-agent-tools/DETAILS.md` § Under a grant.

### The shape

1. **Ask what's uncovered** — `Index::coverage(volume, scope, Listing)` per scope path, merged. Frontier roots plus the
   directories nothing will walk, plus a `CoverageToken` naming the state of the index the answer describes.

   `UnreadableGround` keeps the four "nothing will walk this" lists apart exactly as the index does
   (`crates/cmdr-index`'s `UnreadableCause`, canonically `indexing/store/DETAILS.md` § "What coverage needs"):
   `permission_denied`, `off_limits`, `declined`, and `abandoned`. ⚠️ **`abandoned` is the one that doesn't reach the
   wire as a list.** `SearchRunCoverage` carries the other three as paths and folds this one into the `abandoned_ground` boolean,
   OR-ed with what this run's own walk gave up on. That fold is what keeps a search over a wedged mount honest: the
   index remembers that ground, so the frontier never offers it, so nothing else in the answer would hint that it was
   skipped.

   What DOES cross is a COUNT, `abandoned_locations`: those paths grouped by their parent
   (`cmdr_fs::path_locations::location_count`, shared with the drive badge, which reports the same rule about a completed
   index). ❌ Never a folder count — a wedged mount marked 1,497 directories on one
   real machine, which `coverage_for_scope` already cuts to 76 shallowest ancestors, and grouping those lands on the one
   place the user would recognize. `0` alongside `abandoned_ground` is a real state and the note handles it in words:
   this run's own walk gave up on ground it recorded no path for. ❌ Still not a fourth LIST on screen — the copy that
   ground needs ("nothing for you to do, Cmdr comes back to it") is a footnote under the two lists, not a third one
   beside them.
2. **Load the arena** — after step 1, deliberately (below).
3. **Plan the rest** (`ground::with_reads`): each frontier folder is in memory, or in a read that's going on, which this
   run joins, or nobody's, and then a read starts (`Index::read_ground`, through the drive-release gate as
   `StartKind::SearchCover`: the call holds the volume's ticket, and a drive an unmount is taking down isn't read, so the
   run answers as for an unmounted drive; `crates/cmdr-drives/DETAILS.md` § "One release, one start").
4. **Answer with what there is** (`ground::answer`): the index's rows and memory's, ranked as one list. The index half
   is the identical engine pass `run_blocking` runs, and nothing enumerates covered subtrees: the frontier is exactly
   the ground the arena has nothing to say about.
5. **Follow the reads** (`live::follow`): what they find is judged by the same `CompiledQuery` an arena row gets plus the
   same `ExcludeRules` (`excludes.rs`), and streamed out through `ResultStream`.
6. **A terminal event**, with what the run could not answer for.

A read is joined BEFORE it's looked at, in one lock, so nothing falls between what step 4 shows and what step 5 hears.

A search whose folders a read is already on shows what that read has found and gets the rest as it comes: ❌ it never
waits for the read to end, and never reads the same folder beside it.

The folder a read starts from belongs to exactly one half. A read reports a folder's contents, so a root the index has
no row for is reported by the read itself (`GroundRoot::known`), or it would be the one entry neither half emits: a
scope root matches its own query as readily as anything under it. A root the index has a row for is the index's.

`run_blocking` (the index-only door) takes the same plan from `ground::from_memory`: it starts and joins nothing, and
takes a read that's going on as far as it has come. That's what search-as-you-type answers from.

### What a read finds (`ground.rs`)

One `Ground` per read: its entries as an arena like the index's own, which folders it has listed, which it couldn't
read, and the runs that follow it. Every search asks the coverage question first and comes here only for the frontier,
so the index takes over the moment it has listed a folder.

- **Decision: a store of what's on disk, per volume and process-wide**, ❌ never of a query's results or a window's.
  Each query filters it for itself, so two windows or an agent and a person share a read and never see each other's
  matches, and the next letter typed, "Show all", the next page, and going back to a result are searches like any other.
  A store of results would answer none of those but the one query it came from.
- **One read per folder.** Deciding what to read is one search at a time per volume (`plan::one_at_a_time`). Followers
  hear a read over bounded channels, so a read keeps to the pace of its slowest follower, and it stops when the last one
  leaves: nothing is written down, so nobody is left to read for.
- **A stopped read isn't lost.** What it listed answers, and the next search reads only the folders it didn't get to
  (`Piece::inside`). A search that comes right behind the stop waits for it, one second at most.
- **A folder a read got no listing for is asked for again** by the next search, whether the read was stopped, the share
  refused that one folder, or it gave up near the end (`State::is_whole`). ❌ Never go by `GroundOutcome::finished`: a
  read finishes having failed to open folders, and only its own run is told which. A folder with a reason on file (a
  refusal, a timeout) isn't asked again while the read is kept, and every answer from it says so.
- **Typing says when memory has only part of a folder**: it stays in `uncovered_scopes` or `unresolved_scopes` until all
  of it is here (`Plan::holds`), so the note offers Enter beside the rows there are.
- **A stopped read can leave tens of thousands of folders** to the next one, each a root of it. So nothing goes through
  all of them per folder or per entry (`ground/folders.rs`, `GroundRows::root_row`).
- **A search of the parent of a folder that was read** shows that folder's rows at once and passes over them when its own
  read comes by (`Plan::passed_over`).
- **How big**: `MAX_KEPT_ROWS` over all volumes, about what one arena of a big boot disk takes (~60 bytes a row). The
  oldest finished reads go first. A read that's bigger than all of it by itself still shows everything it finds, and
  isn't kept, so the next search reads again.
- **When it goes**: with the arenas, 30 s after the dialog closes or an agent has its answer
  (`volumes::drop_when_idle`). A read still going on is spared then, since a pane or an agent waits on it, and its own
  end arms the drop again. A volume that's unregistered, unmounted, or forgotten takes its reads along, and a read
  remembers the volume it was made on (a `Weak`), so a stick that comes back under the same id starts fresh. ❌ A new
  search doesn't drop anything: refining is the case the store exists for.

**Which half answers for a row both have** (`ground/answer.rs`). The index can hold rows under an unlisted folder (a
verification pass, an interrupted scan). Where a folder was read whole, the read is newer and the index's rows in it
are left out, so a file that's gone goes with them. Where it was read in part, the index keeps its rows and the read's
copies are left out. The folder's own row is the index's if it has one. `ground/tests.rs` holds random orders of
searches, stops, and index writes to "each file exactly once".

**Folder sizes** count what was read: a folder read whole has the sum of what's in it (a hardlinked file once), and so do
the index's folders above it.

**A file that went since** is dropped from the answer on the boot disk, where the index's own arena follows changes too:
the rows about to be shown are looked up on disk (`leave_out_what_went`, 300 ms at most). Elsewhere a row stays until
the read is done again, like the rows of any arena there, and acting on it answers "not found". A NEW file in a folder
that was read is found by the next read, not before: nothing watches those folders.

### Decision 12: the arena and the coverage answer have to be in step

A coverage answer that calls a subtree covered is a **promise the arena holds its rows**. An index that listed a folder
behind the arena breaks that promise, and after a search showed what's in that folder the break is silent: it isn't
frontier any more, so memory isn't asked, the arena doesn't have it, and the same query returns FEWER results than the
first time. `execute/tests/live_e2e.rs` pins it (and fails with an empty list if
`arena_for_coverage` is reduced to a plain `ensure_volume`).

Two mechanisms, both load-bearing:

- **The order.** Coverage is asked BEFORE the arena is loaded, so an arena whose load STARTED after the answer was taken
  holds every row it calls covered, whatever else landed meanwhile. That is the actual invariant, and it is causal: the
  answer read rows committed before it returned, and the load reads rows after that.
- **The mark plus the freshness test.** A folder is marked when the index may take it over behind the arena
  (`volumes/shown_beyond.rs`). Every load marks what the index doesn't cover of the whole volume, just before it reads
  the rows (`mark_unlisted`), and every search that had a frontier marks that, since it showed rows there
  (`mark_shown_beyond`). In the middle of a long walk, where listing them takes more than 10,000 folders,
  `mark_unlisted` marks the whole volume. ❌ The second alone isn't enough: a search in a folder the index covers has no frontier, so an
  arena read for it early in a first index served later searches of the whole drive without the folders listed since
  (`ground/tests/gaps.rs::a_drive_indexed_after_a_search_in_a_folder_is_searched_whole`). Typing asks the coverage
  question only on a volume with a mark (`may_lack_a_folder`) or a kept read. The catch-up (below) runs only when the
  index has listed one of them in this scope since AND the arena can't honor the answer.
  Without the freshness test, every query over such a folder pays one; without the mark, a boot disk — whose background
  indexer moves the token several times a second — would pay one in front of nearly every search, and wait for a refresh
  of the arena that's under way. What's left uncovered is ordinary index lag, which search has always had. The mark is by
  folder and stays until an arena has that folder, ❌ never used up by a search of some other one: the index can list the
  folder after it, and the search that showed it would come back short
  (`ground/tests/gaps.rs::a_search_elsewhere_doesnt_cost_the_next_one_its_rows`).

**Decision: a search limited to a folder catches up whatever the mark says** (`Target::from_scope`; David, 2026-12-25,
#2481). Otherwise a file made since the arena was read stayed missing for up to 30 s, with no word about it. Typing and an
agent's look at one index (`run_blocking_on`) ask through `coverage::arena_for_index_only`, a live or granted run
through `arena_for_coverage`, and an arena whose token is the index's own skips it. A search of a whole drive answers
from the arena it finds unless a marked folder has been listed since, and that includes a scope naming the drive's own
root (`LoadedVolume::is_whole`): the dialog's "This volume" and a volume an agent names without a folder
come as that path. What's left is the watcher's own delay, about a second, and a file that was renamed or moved, which
keeps its row id and so waits for the next refresh. Pinned by
`live_e2e.rs::a_search_in_a_folder_has_the_rows_written_since_the_arena_was_read`.

**Decision: typing over a whole drive never asks more than 10,000 folders' worth** (`FOLDERS_WHILE_TYPING`). The
coverage question costs a settled index a few milliseconds, but a walk rolls sizes up at its end, so until then it visits
every folder listed so far, on every key press. Past the limit the arena catches up without asking, which costs what was
written since the last search. Numbers: `docs/notes/search-typing-during-first-scan-2026-12-26.md`.

**Decision: catch the arena up, don't rebuild it.** `volumes::catch_up_volume` appends the rows CREATED since the arena
was read (`index::read_created_rows`: the rows with an id past its highest) and restamps its token and read instant.
It replaced a full reload, and the numbers are why: on a boot disk nearly every agent search has a few frontier roots
(three per search on David's machine), so nearly every search after the first paid a 1.2–1.5 s read
of all 6.3 M rows and a peak ~450 MiB higher, where the catch-up reads 0–2,400 rows in under a millisecond
(`docs/notes/performance/search-arena-reload-2026-09-27.md`). Why it's enough:

- **Outside a scan, created rows are exactly the ones past the arena's highest id.** The writer's one counter only climbs
  within a process, and the writer saves a live change's row as it takes the id. A process restart drops every arena, and
  an in-process destructive forget drops the affected one before any replacement database can be searched.
- **A scan breaks that, so an arena it was topped up over is read again whole, once, when the scan is over**
  (`volumes::owes_a_whole_read`, #2571). Its parallel walkers take ids before their rows are saved, so a lower id can land
  after a higher one, and no later catch-up ever looks there: on a new drive of 36,000 files, searches after the scan
  found 8 to 11 fewer and called themselves complete. The index counts such arrivals in the transaction that saves the
  rows, and the coverage token carries the count (`CoverageToken::only_grew_upward_since`), so this asks what happened,
  ❌ never whether a walk was running: a walk whose rows came in order costs nothing. ❌ Not while the scan runs, or
  every key typed would read the whole drive: until then a search goes on with the catch-up. A scan judged over too early
  (its last rows still queued) heals itself, since those rows count again.
- **After a whole read the volume rests for ten times what the read took** (`whole_read::REST`), so at most about a tenth
  of the time goes into them. Rows land out of order outside a scan too: a new folder's walk beside live changes, or a
  search's own walk, none of which the scan status covers, so a build on a boot disk would have made every key typed read
  6 M rows. Until the rest is over a search goes on with the catch-up and can lack such a row, as during a scan. On a
  small drive the rest is milliseconds. The first whole read after a cold load never waits.
- **One gap is left**: the index knows a row is late by the highest id in the table at that moment. If the row holding the
  highest id was read by an arena and then deleted, rows landing between the two highest ids aren't counted, and a
  catch-up skips them until the next whole read.
- **Created rows are the half the promise needs.** A row the index DELETED or UPDATED stays as the arena read it: a stale
  extra result or a stale size, never a missing one, which is the lag background indexing leaves in any warm arena
  (Accepted difference 6). The background refresh in `get_loaded` still rebuilds a stale arena whole, 30 s apart, while
  the dialog stays open.
- **In place, no copy, in the normal case.** The arena keeps 1/128 of its rows as spare capacity (`index::spare_rows`, ~2
  MB of rows and ~1 MB of names at 6.3 M), and the caller drops its own handle before catching up. The arena stays in
  the cache meanwhile, so a search of the whole drive is served without a wait. Behind a search still holding the arena,
  or with more rows than there's room for, it goes into a new copy sized with fresh room; the reader keeps the arena it
  was handed.
- **Two arenas of a volume at most** (`volumes/live_arenas.rs`): the one searches are handed, and the one before it that
  some search still reads. A catch-up that would need a third waits for a search to finish, then reads the new rows
  again, so everyone who queued meanwhile is served by that one. The background refresh takes its turn the same way.
  ❌ Never copy without asking there: with a copy per overlapping search, one started every 50 ms on 5 M rows passed 12
  GiB in seconds. Nobody waits over 10 s (`PATIENCE`): a folder search then answers from the arena there is, and its mark
  stays set.
- **Under the volume's load gate**, so it can't interleave with a load or a background refresh (a folder search that
  meets a refresh waits for the rest of it), and a caller that finds the arena missing meanwhile waits and gets the
  caught-up one. A caller that waited takes the arena as it is if somebody read it since the caller asked (`asked_at`):
  ❌ catching up again behind a search still reading it copies the whole arena, and on 8 M rows a queue of those made
  the median wait 2.4 s. Numbers: `docs/notes/search-fresh-files-2026-12-25.md`. An arena dropped while it caught up
  answers this search and isn't put back.

**Two ways an arena honors an answer** (`LoadedVolume::honors`), and the second exists because the first can't see a
cold load:

- Its **token** is the answer's, so the two describe the same rows outright. This is the only thing that can be said for
  a WARM arena, which was built before the question was asked.
- Its **rows were read after the answer was taken** (its load, or its latest catch-up: `read_started_at`), so it holds a
  superset of what the answer calls covered. `Instant`, not the token: `CoverageToken` is a watermark, comparable for
  equality only (`cmdr-index`'s `read/DETAILS.md` § "The freshness token"), so it can say "something changed" but never
  "this one is newer". Both stamps are read BEFORE the rows they describe, so each can only under-claim, and
  under-claiming costs a catch-up rather than serving an answer the arena can't back.

Why the second one matters: a token moves on any write, including the ones that land during the seconds an arena takes
to build. On a drive being indexed for the first time that is constant, so a COLD load — one already reading the
database after the answer, and honorable on arrival — read as "out of step" and was thrown away for a second, identical
build. Every first search of a session paid for two arenas (measured 2.0 s + 2.1 s over a 6 M-entry root index,
2026-08-15). `live_e2e.rs::a_cold_arena_is_built_once_even_though_the_index_moved_while_it_loaded` pins the count;
`a_warm_arena_a_walk_wrote_behind_catches_up_in_place_before_it_answers` pins that the protection survived without a
rebuild, and step 4 of `a_drive_with_no_index_is_walked_live_then_read_back_from_what_the_walk_wrote` still fails with
an empty list if the catch-up appends nothing.

**Known narrow hole, pre-existing:** `ensure_volume` single-flights per volume, so a caller can be handed an arena
another thread was ALREADY building when the answer was taken. The freshness test catches that and catches it up, which
runs by this call under the load gate, so a warm arena can't slip through. What's left is an arena dropped between the
two, whose replacing cold load can be donated the same way and is served unchecked. It takes an arena drop landing
between one search's `ensure_volume` and its catch-up, on a volume the index is writing to.

### Decision 11: superseding is not cancelling

Refining a query registers a new run and marks the old one superseded. "Old" is the frontend's say, not the
registry's: every dialog start carries an `order` (`RunOrigin::Dialog { order }`, minted by `nextRunOrder` in
`src/lib/search/live-search-source.ts` before the start's first await), and `register` supersedes only dialog runs with a
smaller or equal one. Two starts can reach the registry in either order (each builds its query and installs listeners
first, and commands run concurrently), so a run arriving after a later question starts out superseded. Deciding by
arrival once silenced the run the dialog was watching, which then sat in `resolvingCoverage` for good. The old run stops
emitting and goes on following its reads, so the refined query joins them where they are instead of starting over
(`ground::with_reads`). It lets go once they end or it's cancelled.

Superseding is scoped by `RunOrigin`, because it only makes sense for an asker that RETYPES. The dialog is one such
asker; an MCP call is not. So a `Dialog` run supersedes the dialog's previous run and nothing else, and closing the
dialog (`cancel_dialog_runs_except`) stops only the dialog's. Without the split, an agent's search would have emptied a
person's mid-type, and a person closing the dialog would have cancelled an agent's search out from under its caller.
Only `cancel_all_live_runs` (app quit) reaches every origin.

The one-shot fold, the terminal events, and what a live row can't carry: `live/DETAILS.md`.

### Which ground the answer came from (`CoverageKind`)

Beside the ending, the terminal answer says whether the run needed a read at all: `Covered` (the index and memory had
all of it), `Live` (every scope root was ITSELF a folder neither had) or `Mixed`. Derived by the pure `coverage_kind`
from the plan alone, so it describes the QUESTION rather than how far the run got — a cancelled run over
half-covered ground is still `Mixed`, and `WalkEnding` says the rest.

It exists to be counted: "how often does a search still have to walk" is the measure of this whole effort, and the
frontend ships it as the `coverage` prop on `search_used` (`analytics/DETAILS.md` § "The search events, in detail").
Nothing branches on it, which is why it's a field on the coverage report rather than a second signal.

### There is no way to turn live walking off

Search is a deliberate action and a walk is what it means, so ❌ don't add a setting, a per-drive opt-out, or a "search
index only" mode. A half-answer behind a preference is the confident-looking wrong answer this whole path exists to
remove. Neither indexing switch is that setting either: both govern BACKGROUND work only, so a search walks a drive
whose indexing the user turned off (`lifecycle/cover/DETAILS.md`, `src/lib/settings/sections/DETAILS.md`).

### One search can leave the index out (`SearchQuery::skip_index`)

The dialog's "Don't use the index", a backup for an index that's wrong (#1662). ❌ Not a mode: it's one search's, and
nothing saves it.

- **It's the walk of a drive nothing has indexed**, ❌ not a walk of its own: `coverage_without_index` calls every scope
  frontier and no arena is loaded, so the plan, the reads, the broad-query guard, and the endings are the ones above. A
  volume no index can serve isn't walked, and one in a full scan or unplugged refuses the read (`Interrupted`, no rows).
- **A scope Cmdr reads by no walk stays unread** (`declined`): a read takes the folder it's asked for as it is, so only
  the coverage answer knows. The index's other reasons (refused, gave up) are asked of the disk again.
- **Each one reads the disk anew**: it forgets the volume's finished and stopped reads first
  (`ground::forget_the_finished_of`), whichever search made them, since nothing watches those folders and a new file in
  them would stay missing. ❌ Not a read that's still going: it joins that one.
- **`run_blocking` with it answers from memory alone** (the next page, "Show all"), ❌ never the index, or its rows would
  come in beside the disk's. A read too big to keep has no more to give, which is why the dialog asks for every row up
  front.
- **It marks nothing as shown beyond the index** (Decision 12): the index is what the person doubts, so the next search
  owes this one nothing.
- **Agents don't get it**: their tools build the query with it off.

### The accepted differences: where indexed and live still diverge

The governing principle: **a drive being indexed or not must not produce a behavioral difference, only a speed one.**
This register is where the code does not reach that, kept complete so the gaps stay visible rather than buried, and
numbered stably because tests, module docs, and code comments across both crates cite an item by its number. Anything
found later belongs here. Each item names its canonical doc rather than restating the mechanism.

1. **An interrupted walk is narrower.** Cancel, drive disconnect, and app quit each end a walk early. The one people
   meet most, so the result list says it is a lower bound: `live/DETAILS.md` § Terminal states.
2. **Unreadable subtrees are narrower.** A refusal, a standing policy over a snapshot tree, or ground the walker gave
   up on: `crates/cmdr-index/src/indexing/read/DETAILS.md` § The descent rule.
3. **Auto-apply works on indexed drives and not on uncovered ground.** Crossing into a frontier needs Enter, because
   six keystrokes would otherwise start and abandon five multi-minute walks: `src/lib/search/DETAILS.md` § The live
   search.
4. **Ranking is not preserved.** Importance weights come from the index, so live rows rank by match quality and recency
   alone; results are capped, so at the boundary a different order is a different visible set, and the completion
   re-rank reorders what survived without recovering what the cap dropped: `src/lib/search/DETAILS.md`
   (`rankLiveResults`).
5. **Directory size filters behave differently while a folder is being read.** What it holds isn't known until the read
   ends, so a "folders over 100 MB" filter shows none of its folders in that run. The same search afterwards does.
6. **A covered-but-stale subtree is trusted, not re-walked.** A volume disconnected while its watcher was down can
   return a deleted file until `reconcile/` catches up: `crates/cmdr-index/src/indexing/read/DETAILS.md` § The descent
   rule. A folder a search read is trusted until the store lets go of it: § What a read finds above.
7. **A search reads folders the user will never see in results.** `excludeSystemDirs` is a MATCH-time filter, so a live
   search of `~/projects` reads every `node_modules` and `.git` under it. That is the multiplier on "a search of an
   unindexed drive can take minutes", and it is deliberate, since the next search may lift the filter:
   `crates/cmdr-index/src/indexing/scanner/DETAILS.md`.
8. **Media, OCR, and semantic search stay empty** on ground only searches have read: `media_index` reads the drive index,
   and a search doesn't write there. The existing `search.imageResults.notIndexed` copy is what signals it.
9. **A walk that ran to completion can still be short.** Ground the walker abandoned rides alongside the ending rather
   than inside it: `live/DETAILS.md` § Terminal states.
10. **A size filter treats hardlinks differently live than indexed.** A walk emits each entry's OWN size, before
    hardlink dedup, because that is what a listing shows; the index stores the deduplicated size, `NULL` for the 2nd+
    link. So "files over 1 MB" keeps a hardlinked duplicate on ground a search read and drops it from an indexed one. Bounded
    (multiply-linked files under a size bound only) and the live answer is the truthful one, so ❌ don't "fix" it by
    teaching the walk to dedupe.
11. Retired: the settings note that indexing off keeps no index is accurate, since a search writes none.
12. **A count while a folder is being read can count a file twice** when the index has rows under a folder it never listed
    (a verification pass, an interrupted scan) AND the index gains more of them mid-read. The rows it had when the search
    began are passed over by path (`Answer::answered`), and the next count is exact.
13. Retired: rows found under a folder the index half knew arrive in the run that finds them.
14. Retired: a search joins a read that's going on instead of answering without it.
15. **A volume mid-full-scan is not read at all.** The scan is covering that ground anyway, so the search answers from
    what the index and memory hold and says it's a lower bound (`WalkEnding::Interrupted`):
    `crates/cmdr-index/src/indexing/lifecycle/cover/DETAILS.md`.
16. **A broad query answers on a fully indexed scope and fails the whole RUN on one with any frontier.** The arena
    evaluator allows a query that narrows nothing below 100k rows; the live evaluator refuses outright where a folder
    would have to be read, and refusing takes the run with it, deliberately (answering from the index alone over uncovered ground is the
    confident-looking half-answer this path exists to remove). The starkest item in this register, and the one a user
    is most likely to read as a bug: § The compiled query below.

## The compiled query

One matcher, two evaluators, and the rules that break silently when duplicated: `crates/cmdr-search/DETAILS.md` § The
compiled query. The walk's half of the adapter is `live/walked.rs`.

## History store (`history.rs`)

The entry and its key are `crates/cmdr-search/DETAILS.md` § Recent searches; the list rules are `cmdr-recents`'; the
file (persistence to `{app_data_dir}/search-history.json`, quarantine, locking) is `crate::recents`
(`apps/desktop/src-tauri/src/recents/DETAILS.md`). What lives here:

- **`RECENT_SEARCHES`**, the `RecentsFile<HistoryEntry>` static, and the entry's `RecentEntry` impl (filename, log
  target, schema version), plus the on-disk compatibility test.
- **Cap**: `search.recentSearches.maxCount` (`DEFAULT_MAX_COUNT` = 1000, the crate's), resolved per call in
  `commands/search.rs`. `apply_max_count` trims in-memory on live-apply; `0` clears and short-circuits future adds.

## AI backend resolution

`ai/` builds the prompt and parses the reply, but it never picks a provider. `crate::ai::search_translation`, which
the `translate_search_query` command and the `ai_search` tool both run, hands both to
`crate::ai::translate::translate_once`, which resolves the backend and stops with cloud AI. Backend choice, keys, and settings therefore stay in `crate::ai`, and `search/`
takes no dependency on them.

## Image-OCR search boundary (`media_index`)

"Text in images" search is a SEPARATE query path from filename search, and it reaches a volume's `media.db` ONLY through
the [`MediaIndex`](crates/cmdr-index/src/media_index/read/mod.rs) read API — never a raw `rusqlite` dep on `media.db` (media_index Decision 8), so
that store's `platform_case`/one-writer invariants don't leak into a second subsystem. The door is the
`media_index_search_ocr` command (`commands/media_index/search.rs`), which returns `OcrHit { path, snippet }` (the
snippet is the highlighted "why matched" reason). The frontend query-ui that blends OCR hits into the results surface is a later
slice; `search/` itself takes no dependency on `media_index` today.

## Importance ranking

The blend, the degradation contract, and the scan and ranking costs: `crates/cmdr-search/DETAILS.md` § Importance
ranking. The weight map's lifecycle is the host's, below.

### The weight-map lifecycle (`volumes/weights.rs`)

Per-volume weight maps live in the `WEIGHTS` map (`volume_id → Arc<ImportanceWeights>`), built ONCE by
streaming [`ImportanceIndex::for_each_nonzero_weight`](crates/cmdr-index/src/importance/read/mod.rs) and never queried per result (a search
ranks tens of thousands of candidates):

- **Loaded with the arena, cloned per search.** `ensure_volume` loads a volume's weights alongside its arena;
  `run_blocking` clones the cheap `Arc` per target and ranks against a stable snapshot even if a reload swaps the map
  mid-search. Kept SEPARATE from `LoadedVolume` so the root recompute subscriber can swap root's map without rebuilding
  the arena.
- **Subscribe (root), snapshot (non-root).** `start_importance_weight_subscriber` (wired from `lib.rs` setup, which
  also records the app data dir) subscribes to root's
  [`read::subscribe`](crates/cmdr-index/src/importance/read/mod.rs) recompute channel and keeps root's map current on
  each pass, plus one full load up front. A non-root volume takes a load-time snapshot instead: it drops on idle and
  reloads next session, and its importance rarely recomputes mid-session. A volume with no `importance-{id}.db`
  degrades to match-quality + recency (empty map).
- **A full pass reloads; an incremental PATCHES.** `weight_refresh_for` maps each notice to one of three actions, and
  the rule that matters is that a lagged receiver reloads — see the contract in
  `crates/cmdr-index/src/importance/read/DETAILS.md` § The reload contract, which is canonical for what the notices
  mean. `apply_weight_delta` applies removals then upserts through `Arc::make_mut`, so the map mutates IN PLACE when
  nobody is searching and clones only when a search holds the `Arc` — the lock-free reader below is untouched either
  way, and no reader can see a half-applied delta. Holding the `WEIGHTS` mutex across the whole patch is what makes
  that sound (`weights_for` takes the same mutex to hand the `Arc` out).
  Measured 2026-08-03 over the real 160,302-folder `importance-root.db` (`bench::bench_weight_reload`, release, warm
  cache): a full reload is 72–74 ms; patching a typical 8-upsert / 1-removal delta is 333 ns unshared, 72 µs while a
  search holds the map. That every-60s reload was what pinned the incremental throttle window
  (`crates/cmdr-index/src/importance/scheduler/DETAILS.md` § Throttle).
- **Only non-zero weights enter the map.** Floored folders have NO row in `importance.db` (the store's compaction — see
  `crates/cmdr-index/src/importance/DETAILS.md` storage model), and `for_each_nonzero_weight` also filters `score > 0`, so the ~312k
  folders under `node_modules` on a 646k-folder home never enter the map (their lookup defaults to `0.0` anyway).
- **The map stores a hash of the path, not the path.** Nothing enumerates it and `weight_for` only does exact lookups,
  so `ImportanceWeights` keys on `hash_path(folder_path)` and each folder costs one 17-byte table slot: measured
  8.9 MB for 368,043 scored folders on the NAS and 4.5 MB for 158,457 on the home, down from 58 MB and 27 MB with
  path keys (2026-07-27, `heap_bytes_held` over the real `importance-*.db` files). Rationale, the collision argument,
  and why an `f32` weight would buy nothing: the `ImportanceWeights` doc comment in `ranking.rs`. `memory_tests.rs`
  guards the per-folder cost.
- **Rows stream straight into the compact map**, so the wide `path → weight` form never exists. That matters for the
  full reload, which builds the new map while the old one is still live: its transient is a second copy of ~4.5 MB
  rather than a ~27 MB intermediate on top of it.
- **A missing DB is empty, not an error.** `for_each_nonzero_weight` short-circuits to visiting nothing when the file is
  absent (a read-only open would fail `CannotOpen`), so an unscored volume degrades cleanly.

The blend coefficient is an unvalidated starting point (the importance weights themselves are too — see
`crates/cmdr-index/src/importance/scorer/weights.rs`).

## The goldens (`execute/tests/goldens.rs`)

End-to-end answers pinned as JSON (`execute/tests/goldens/macos.json`, `linux.json`, `windows.json`): a fixed corpus
written into a real index through `IndexStore`, loaded by the production loader, and about 45 queries plus five live-run traces through
ONE entry, `golden_run`, whose signature stays fixed while its body follows the code. They're the proof a refactor
changed nothing; a moved golden is a bug, ❌ never a re-record, apart from a deliberate behavior change said in its
commit.

- **Hermetic**: the corpus sits under `/cmdr-golden` and `/Volumes/cmdr-golden-share`, which exist nowhere and live
  under no `$HOME`, so `realpath` keeps them literal and the `~` substitution never fires. Weights go in as an argument.
- **Id order**: root, then depth-first with each folder's children in byte order of their names, so an in-memory source
  that assigns ids the same way can be required to agree on every `entry_id`.
- **Per platform**: case folding, Unicode-form matching, and the boot disk's root (`/`, or `C:/` on Windows, whose
  `root` index is mount-rooted) differ, so each platform has its own file, and every machine holds all three
  (`the_other_platforms_goldens_hold_under_its_rules`): the rules and the root are values. Record a platform's file on
  that platform, with `CMDR_RECORD_SEARCH_GOLDENS=1`: the Linux one in the Linux check container
  (`scripts/check/checks/desktop-rust-linux-container.go` names the image), the Windows one on Windows, or from Linux
  through a `x86_64-pc-windows-gnu` test build under Wine.
- **They bite**: dropping a pattern form, reversing a tie-break, or double-counting an exclusion each moves goldens (seen
  red, 2026-11-04).
- **Speed**: the scan, allocation, and load numbers the extraction stays within:
  `docs/notes/search-crate-baseline-2026-11-04.md`.
