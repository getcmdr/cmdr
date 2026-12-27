# Host wiring

What plugs this app into its hosts, at launch. A host is split in two: the handle everyone calls (`listing_host`,
`volume_host`, `network_host`, `operations_host`, `index_host`, `visits_host`) names no other part of the app; the wiring here names whoever answers
each question, builds the host, and hands it to the handle's `install`.

## Must-knows

- **Only `lib.rs` uses this module**, plus `ipc.rs` for the listing events it registers and test code. ❌ Never call it
  from a subsystem: that ties the whole app to itself again. Call the handle, or give the handle what's missing.
- **An adapter resolves its subsystem per call, ❌ never at construction.** `listing::install` runs before
  `index::install`, so capturing `index()` there would win its slot with an unconfigured index.
- **Startup order is a contract**: the volume routes and the file tools before the app is built, then listings, volumes, the network, the operation log, operations, then the instance lock, then visits, index. The tools, then the assistant, are connected before operations.
  `lib.rs` says why at each call. The write engine's runtime is `volume_host::host()`'s, the APP runtime: ❌ never one
  built from `Handle::current()` in `setup()`, or an admitted operation lands on a runtime that dies under it.
- **Listing observer order is a contract**: the change watch, git arming, the restic snapshot watch, index sizes.
- **Listing wire payloads and every word the user sees live in `listing/events.rs`**, names and derives fixed so
  `bindings.ts` doesn't move. The engine reports facts; this module owns the policy on them.
- **A terminal emit's side effects keep their order** (`operations/terminal_effects.rs`): the MCP ring and the retained
  failure land BEFORE the emit. ❌ Never on `OperationEventSink` or a collector sink: test sinks stay side-effect-free.
- **An engine error report keeps its message and target word for word** (`operations/events.rs::raise`): dispatch
  filters and log greps key off them. Its paths go through `LogPrivate`, and a `WriteOperationError` goes in `detail=`
  as `error.log_detail()`, the frontend's JSON (its `Debug` keys are ones no report pass tokenizes).
- **An analytics event name stays a LITERAL in its `capture("…")` arm** (`analytics-event-catalog` reads it).

## Module map

- `volumes.rs`, `index.rs`, `network.rs`: the storage backends' host, the index's, and what `network` is handed. `visits.rs`: the person's visit
  store, and the counts-only view of it the folder scorer gets (`crates/cmdr-visits/CLAUDE.md`). `volume_routes.rs`: what the
  volume registry's routes ask. `file_tools/`: what the file tools ask
  (`crates/cmdr-file-tools/src/from_app.rs`).
- `panes.rs`: the main window, for parts that hold no app handle: a watched folder that's gone, and rows whose tags changed.
- `tools/`: what the agents' tools need of the app (`crates/cmdr-tools/src/from_app/mod.rs`), with the seams and writes that are the app's
  own (`live_search.rs`, `disk_access.rs`, `tags/`, `app_names/`, `memory_diagnostics/`).
- `agent/`: what the assistant needs of the app (`crates/cmdr-agent/src/from_app.rs`), with its analytics events and its
  reading of the security log.
- `listing/`: `mod.rs` (`install`, the observers, who hears of a changed directory before the panes, the test engines),
  `backends.rs` (`AppListings`, the backends' `cmdr_fs` `ListingHost`), `events.rs` (`TauriListingEvents` and the wire
  structs), `share_roots.rs` (a share shown at two of its roots), and one adapter per seam (`volumes.rs`, `index.rs`,
  `leases.rs`, `locale.rs`, `mounts.rs`, `tags.rs`).
- `operations/`: `mod.rs` (`install`, `app_answers`, the test engines), `events.rs` (`TauriEngineEvents`), `sinks.rs`
  (the per-op sink; `source_item_batch.rs` batches its per-item events), `terminal_effects.rs` + `analytics.rs`, and
  one adapter per seam (`volumes.rs`, `own_writes.rs`, `index.rs`, `pacing.rs`).

Each adapter, the observers, the sink's side effects, and why: `DETAILS.md`. Read it before any non-trivial work
here: editing, planning, reorganizing, or advising. Why handle and wiring are two modules: `apps/desktop/src-tauri/DETAILS.md` § "Where the app
answers a subsystem's seams".
