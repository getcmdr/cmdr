# Listing host: details

Read this before any non-trivial work here: editing, planning, reorganizing, or advising. `CLAUDE.md` holds the
must-knows. Who answers the engine, and the observers: `../host_wiring/DETAILS.md` § "The listing engine". What each seam asks: `crates/cmdr-listing/src/host/DETAILS.md`; the engine itself:
`crates/cmdr-listing/DETAILS.md`.

## The one engine

`host_wiring::listing::install(app)` runs first thing in `lib.rs`'s `setup()`, before `host_wiring::volumes::install`
and `host_wiring::index::install`. It builds the engine and hands it to `install` here, with who hears of a changed
directory before the panes (`BeforePanes`), and both sit in one `OnceLock`. `listings()` hands the engine out. What
the wiring builds:

- `Listings::builder(AppVolumes, TauriListingEvents)` plus `AppListingIndex`, `AppLeases`, `AppLocale`, and
  `AppMountTable` (the shared `builder` helper, so the test engines carry the same answers).
- The runtime: Tauri's own tokio handle, so listings share one thread pool with the app and a watcher's OS thread (no
  reactor) can still start a refresh.
- The overlay: the git portal's `.git/` category rows (`file_system/git/overlay.rs`).
- The observers, in order (`../host_wiring/DETAILS.md` § "The observers").

`setup()` also calls `listings().start_orphan_reaper()` and seeds the scratch visibility from settings; the two
settings commands (`commands/settings.rs`) read `scratch_visibility()`, flip one flag, and write it back.

**A read before `install` is loud.** `index_host::index()` uses `get_or_init`, so an early read would win the slot
forever; for listings that would be an engine whose events go nowhere and every pane stuck on "loading". So outside
tests an early read logs once (`log_error!`) and answers from a SEPARATE detached engine, leaving the slot free, and
`install` reports that early events were dropped. Only the test binary, where nothing installs, builds its engine on
first read (`host_wiring::listing::test_listings`).

## The composer

`directory_changed(volume_id, parent_path, change)` is where every directory change enters: `AppListings` (every
backend's `notify_mutation` and watcher), git wiring, the local backend's mutation patch (deletes, renames, and Cmdr's
own creates), and the rename command. It tells each subsystem that keeps a copy, in this order:

1. **The drive index** (`index_host::index().apply_directory_change`), FIRST, before any pane work. The SMB watcher runs
   for the whole volume's lifetime, not just while a pane shows the share, so the index must update with no listing
   open; and writing it before the panes' enrich means the enrich (and the `DirsUpdated` the writer emits) see the
   just-written sizes. A no-op for `root` and any non-indexed volume.
2. **The cloud badge** (`sync_status::invalidate_dir`, macOS), which caches per directory. One hash lookup.
3. **The restic snapshot watch** (`file_system::restic::snapshot_watch::directory_changed`): a change in a watched
   repo's `snapshots/` re-lists its `Browse snapshots` panes, which is how a direct SMB share's watcher shows a new
   backup. Returns at once while no such pane is open (`file_system/restic/DETAILS.md` § "A new backup reaches an open
   pane").
4. **The panes** (`Listings::directory_changed`), then once more per other spelling of the folder a pane shows
   (`host_wiring/listing/share_roots.rs`).

The first three are one function in the wiring (`host_wiring::listing::tell_before_panes`), and the other spellings are a
second. `install` gets both as `ChangeHooks`, so this module names none of them.

A setting that changes what a listing SHOWS re-reads the listings it touches through the composer with
`refresh_listings_where(predicate)` (`FullRefresh` per cached listing the predicate accepts, from the listing cache,
❌ never a watcher registry): the `.git` portal toggle (`.git` paths). An archive-extension edit re-reads every listing
through `watcher::reread_every_listing` instead, whose outcome handling lands a pane inside an archive that's a plain
file now on the folder holding it (`DirectoryGone`).

The coupling is one-directional: listing → indexer, never the reverse. The archive content watch's
`refresh_archive_listings` deliberately skips the composer: an archive-inner path isn't a real filesystem path
(`crates/cmdr-archive/src/watch/DETAILS.md`).

## Tests

The app's half of the engine's tests. Beside the wiring (`../host_wiring/listing/`): each adapter against the real
subsystem it answers from (`adapters_test.rs`, plus the locale and mount-table cells in `locale.rs` / `mounts.rs`), and
the events policy's reaction matrix (`streaming_reaction_test.rs`). In `tests/`, the cells whose point is an app piece:
the FSEvents watch going with an ended
listing (`caching_reaper_test.rs`) and its disarm order (`lifecycle_order_test.rs`), archive and SMB integration, the
MTP spelling, the git overlay's refresh, and the SMB-upgrade respell. The engine's own cells build an engine of their
own in `crates/cmdr-listing/`.

The test binary shares ONE engine, `test_listings()`: events dropped, the fallback runtime, every app answer (so tests
list through the real registry, index, lease, language, and mount table), the git overlay, the change watch, git
arming, and restic snapshot watch observers, and a lifecycle probe last (`tests/support.rs`). Index sizes stay out, since its worker needs an
`AppHandle`. Because it's shared, cells keep unique ids (`TestListing` derives one from `cmdr_fs::testing::unique_test_id`)
and `TestListingGuard` ends its listing on drop. `host_wiring::listing::engine_reporting_to(events)` builds an app-wired engine of a cell's
own, with no observers, for a cell that reads what the engine reported.
