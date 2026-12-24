# Host wiring

What plugs this app into its hosts, at launch. A host is split in two: the handle everyone calls (`listing_host`,
`volume_host`, `index_host`) names no other part of the app; the wiring here names whoever answers each question, builds
the host, and hands it to the handle's `install`.

## Must-knows

- **Only `lib.rs` uses this module**, plus `ipc.rs` for the listing events it registers and test code. ❌ Never call it
  from a subsystem: that ties the whole app to itself again. Call the handle, or give the handle what's missing.
- **An adapter resolves its subsystem per call, ❌ never at construction.** `listing::install` runs before
  `index::install`, so capturing `index()` there would win its slot with an unconfigured index.
- **Startup order is a contract**: listings, volumes, (instance lock), index. `lib.rs` says why at each call.
- **Listing observer order is a contract**: the change watch, git arming, the restic snapshot watch, index sizes.
- **Listing wire payloads and every word the user sees live in `listing/events.rs`**, names and derives fixed so
  `bindings.ts` doesn't move. The engine reports facts; this module owns the policy on them.

## Module map

- `volumes.rs`, `index.rs`: the storage backends' host and the index's, one file each.
- `listing/`: `mod.rs` (`install`, the observers, who hears of a changed directory before the panes, the test engines),
  `backends.rs` (`AppListings`, the backends' `cmdr_fs` `ListingHost`), `events.rs` (`TauriListingEvents` and the wire
  structs), `share_roots.rs` (a share shown at two of its roots), and one adapter per seam (`volumes.rs`, `index.rs`,
  `leases.rs`, `locale.rs`, `mounts.rs`, `tags.rs`).

Each adapter, the observers, and why: `DETAILS.md`. Read it before any non-trivial work here: editing, planning,
reorganizing, or advising. Why handle and wiring are two modules: `apps/desktop/src-tauri/DETAILS.md` § "Where the app
answers a subsystem's seams".
