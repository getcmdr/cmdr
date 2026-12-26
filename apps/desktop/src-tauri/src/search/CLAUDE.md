# Search module (host)

The desktop host of the drive search. The core (query model, matcher, ranking, the arena and its scan, the seam) is
`crates/cmdr-search` (`crates/cmdr-search/CLAUDE.md`); its modules keep their `crate::search::…` paths through
`mod.rs`'s re-export. **One volume per search, enforced at the API** (`resolve_target`): ❌ no fan-out, the only way a
search can silently omit a drive. Scope routes the volume (or the caller placed it: `run_live_collected`'s
`on_volume`); unscoped means boot volume.

`execute.rs` routes index/live search over `execute/coverage.rs`; `index_source.rs` answers the seam from SQL;
`index/load.rs` reads arenas; `volumes.rs` caches them; `ground.rs` keeps what searches read off disk;
`disk_tags.rs` reads the Finder tags the index doesn't have;
`live.rs` holds the one run registry and feeds the reads into the crate's `ResultStream` (`live/CLAUDE.md`);
`history.rs` owns recents; `ai.rs` hands the crate's NL translation (`crates/cmdr-search/src/translate/CLAUDE.md`) this
machine's calendar (`cmdr_agent_tools::zone::SystemZone`) and the home folder.

## Must-knows

- **`search/` consumes `cmdr-index` ONE WAY** — ❌ no matcher, query, or search type inside `cmdr-index`, and ❌ no
  `cmdr-index` in `cmdr-search`.
- **❌ A search never writes to the drive index.** What it reads where the index has nothing goes into `ground.rs`: per
  volume, in memory, bounded, gone with the arenas. ❌ Never a query's results, and ❌ never answered from without the
  coverage question first.
- **The index and memory never both answer for a row**: `ground/answer.rs` decides which, `ground/tests.rs` pins it.
- **The broad-query guard is per evaluator**: a refusing walk takes the whole RUN with it, ❌ never answering from the
  index alone.
- **A stale root arena is SERVED**, refreshed in the background: ❌ never reload-on-mismatch. Two searches CATCH UP
  first (append created rows, ❌ never reload whole): one limited to a folder (❌ not the drive's root), and
  one whose coverage answer the arena can't honor, or the NEXT query silently returns fewer. `LoadedVolume::honors`:
  equal tokens or rows READ after the answer, ❌ never token alone. One exception: rows a scan saved out of id order are
  missed by every catch-up, so the arena is read again whole once the scan is over (`owes_a_whole_read`).
- **At most two arenas per volume**: a new one asks `volumes/live_arenas.rs` first.
- **Superseding a run ≠ cancelling it**: events stop, its reads run on, and stop with the last run on them. Cancel is the dialog close (which SPARES
  `keep_run_id`), Escape, or quit — ❌ never the arena idle-drop, `RunOrigin::Dialog` only.
- **Non-root indices (and Windows' `root`, at `C:/`) are root-relative**: PREFIX the mount root onto read paths, STRIP
  it from scopes, ❌ never a bare `format!` join (a drive root ends in `/`). Mount root is
  `cmdr_agent_tools::place::volume_root`'s (live registry first, else the `volume_path` meta), ❌ never assume the meta is set.
  ❌ Never `realpath` a NAS scope (smbfs makes it NFD): `Target::canonical_scope`.
- **Honesty is TYPED, diagnostics are structural**: `uncovered_scopes`, `unresolved_scopes`, and `SearchRunCoverage`.
  `summarize_query_for_diagnostics` logs the pattern's shape only; `summarize_query` stays literal for MCP
  `interpreted_query`. A resolved scope can't distinguish a typo from not-yet-walked ground.
- **A source read error is `IndexUnreadable`** in a live run (`covered_half_for_run`), ❌ never `Query` with SQL text.
- **`prepare_search_index`'s `loading` says whether an event is COMING**; `loading: false, ready: false` is the terminal
  "no index here", or a machine that declined indexing waits forever.
- **Memory is the design constraint**: an idle arena drops 30 s after its dialog or MCP call; the load's eight workers
  share rowid chunks, all reading ONE moment, and its merge is the memory peak (DETAILS § Loading in parallel).
- **The goldens** (`execute/tests/goldens.rs`) pin today's answers: a moved golden is a bug, ❌ never a re-record.

Rationale, flows, and decisions: `DETAILS.md`. Read it before any non-trivial work here: editing, planning,
reorganizing, or advising.
