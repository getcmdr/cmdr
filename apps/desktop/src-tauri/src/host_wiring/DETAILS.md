# Host wiring: details

Read this before any non-trivial work here: editing, planning, reorganizing, or advising. `CLAUDE.md` holds the
must-knows. Why a host is a handle plus its wiring, and how the volume and index hosts differ:
`apps/desktop/src-tauri/DETAILS.md` § "Where the app answers a subsystem's seams". Which adapter answers which storage
seam: `crates/cmdr-fs/src/volume/host/DETAILS.md` § "Where the app answers each seam".

## The listing engine (`listing/`)

The handle, the composer, and the shared test engine: `../listing_host/DETAILS.md`.

### The adapters

Each is a unit struct that resolves the subsystem it answers from per call (never at construction: `install` runs
before `host_wiring::index::install`, and capturing `index()` would win its slot with an unconfigured index).

- `volumes.rs`, `AppVolumes`: the `VolumeManager`'s `get` / `resolve_to_list` / `resolve_local_only` (the listing's resolve enters a snapshot zip's root, `apps/desktop/src-tauri/src/file_system/volume/DETAILS.md` § "Resolving a path: the three routes"). `unregistered` first
  tries to adopt the mount under the path when it derives exactly that id (a cloud drive mounted into the home folder
  posts no `NSWorkspace` notification, and the startup sweep can lose the race to a restored tab), bounded at 2 s, then
  asks `unregistered_volumes::why_unregistered`.
- `events.rs`, `TauriListingEvents`: the only place the engine's facts become wire events, and every policy on them.
  `finished(Failed)` classifies the error into the typed `listing-error` (with the damaged-archive, password, and
  cloud-provider readings; only bytes or a format the archive itself decided read as a damaged archive, a failed read
  never does: `reads_as_unreadable_archive`, getcmdr/cmdr#1934), computes the PII-free analytics category, records into the MCP recent-errors ring
  (`ui_state/DETAILS.md`), records a TCC denial, and asks `note_root_failure` whether the mount went stale.
  `stalled` turns the engine's cloud-only file into the wire's `cloudDownload` (`stalled_event`: the file's name, its
  size, and the provider named off its folder under the home folder, `cmdr_fs::cloud_files::CloudDownload`, the same
  facts the viewer's `viewer-cloud-download` carries, so both say it alike; getcmdr/cmdr#1934).
  `finished(Complete)` adds the TCC restricted-empty-root hint and clears the path from the restricted set, as a cancel
  does. The hint keys on the engine's `empty_at_volume_root`, which is false when the root holds only hidden items: the
  read saw the folder, so the pane shows its hidden-items text instead (`cmdr-listing`'s `hidden_count_test.rs`), and
  false at a routed container's root (an empty `.zip`), which is never its drive's root (`at_volume_top`). Split in two so a test drives the whole policy without an `AppHandle`: payloads go through a `ListingWire`
  (the `AppHandle` in the app, `WireCollector` in tests), bookkeeping through `ListingEndEffects`, which also answers
  the facts `listing-complete` carries from memory: a share's top folder's `shareParent`, and the account a server's
  share list signed in as (`shareListAccount`, `network/share_list_volume.rs::listed_account`). The wire structs
  (`listing-progress`, `-complete`, `-error`, `-cancelled`, `-read-complete`, `-opening`, `-stalled`,
  `directory-diff`, `listing-respelled`) keep their names and `tauri_specta` derives, so `bindings.ts` doesn't move.
- `index.rs`, `AppListingIndex`: `index_host::index()`'s `enrich` and `verify_directory`.
- `leases.rs`, `AppLeases`: `priority::foreground::lease_foreground_on`, boxed as a `ForegroundHold`.
- `locale.rs`, `AppLocale`: `intl::active_locale`.
- `mounts.rs`, `AppMountTable`: the `getfsstat(MNT_NOWAIT)` snapshot on macOS (`volumes::mount_type_and_source_for`),
  `/proc/mounts` on Linux (`linux_mounts::mount_entry_for_path`).
  Its `online_only_size` is `cmdr_fs::cloud_files::online_only_size_at` (one `stat` of an archive's file).
- `backends.rs`, `AppListings`: the backends' `cmdr_fs` `ListingHost` (installed by `host_wiring::volumes::install`). The
  oracle, the open-listing question, and the archive refresh are the engine's answers; `directory_changed` goes through
  the composer, so the index and badges hear a backend's change before the panes do.
- `share_roots.rs`: on Windows a pane can show a share's folder at another root than the one a change is reported at, so
  the composer hands the panes that change once more per spelling shown (`file_system/volume/DETAILS.md` § "A mapped
  letter serves its share").

### The observers

Registered in this order by `install` (the list is `observers()` in `mod.rs`, pinned by
`adapters_test.rs::the_app_installs_its_observers_watch_then_git_portal_then_restic_then_index_sizes`), and called in it on every
open and close (after the cache removal on close):

1. **The FSEvents change watch** (`file_system::watcher::observer()`): arms through `start_watching_detached` only when
   `Volume::can_watch_listings`, and disarms in the close call, so an event landing between the removal and the disarm
   finds no listing to patch. Why the arm is detached: `file_system/DETAILS.md` § "Arming a listing watch is detached".
2. **Git arming** (`file_system::git::arming::observer()`): keeps a repo's `.git/*` watcher armed while a pane shows one
   of its virtual listings, which FSEvents can't watch (`file_system/git/DETAILS.md` § "Who arms the repo watcher").
3. **The restic snapshot watch** (`file_system::restic::snapshot_watch::observer()`): keeps a repo's real `snapshots/`
   watched while a pane shows its `Browse snapshots` root (`file_system/restic/DETAILS.md` § "A new backup reaches an
   open pane").
4. **Index sizes** (`listing_index_sizes::observer()`): routes the index's folder-size updates to the listings they
   touch, keyed on `OpenedListing`'s volume id and stored spelling, checking `still_open()` before keeping a record.
