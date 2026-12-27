# Volume registry details

Read this before any non-trivial work here: editing, planning, reorganizing, or advising. `CLAUDE.md` holds the
must-knows. The `Volume` trait and the app's side of each backend:
`apps/desktop/src-tauri/src/file_system/volume/DETAILS.md`.

## Key files

- **`mod.rs`**: `VolumeManager`, a thread-safe `RwLock<HashMap>` registry with a default volume. Registering takes a
  `VolumeId` and every answer names a volume by one; lookups take an id or its text, since they can only find what was
  registered.
- **`roots.rs`**: the mount-root set each entry owns and the promotion rules over it. `root_move.rs`, `root_replace.rs`,
  and `mapped_letter.rs` are the three other ways a root changes.
- **`routing.rs`**: the dispatcher over the routes, one file each: `git_routing.rs`, `restic_routing.rs`,
  `archive_routing.rs` (with `nested_archive_routing.rs` and `sfx_routing.rs`). `routing_disk.rs` is the disk they ask.
- **`route_sources.rs`**: what the routes ask the app (§ "What the routes ask the app").
- **`reconnects.rs`**: a volume that reconnects in place announces itself, and every connection transition as news.
- **`testing.rs`** (behind `testing`): `RetiringVolume` and `root_on_any_host`, for the app's tests too.
  **`test_routes.rs`**: a registry of a cell's own over routes of its own.
- **The app's half** is `apps/desktop/src-tauri/src/volume_registry.rs`: the one instance behind `get_volume_manager()`,
  the installed sources, and the two path gates with the portal switch filled in.

## Resolving a path: the three routes

`VolumeManager::resolve(volume_id, path)` (`routing.rs`) answers "which volume serves this path": the registered volume
for `volume_id`, or a volume minted by one of three ROUTES. Each hands the caller's path back verbatim and each is
capped by an LRU of its own; `ResolvedVolume.routed` says which one fired. The answer types (`ResolvedVolume`,
`RoutedKind`) are `cmdr_fs::volume` vocabulary, so a consumer reading them needs no app path.

- **`RoutedKind::GitPortal`** (`git_routing.rs`), when the path reaches into a repo's virtual `.git` trees: a
  `.git/<category>/` segment for one of the six categories, or exactly one of those category directories. Decided
  lexically; the only I/O is the portal id's `canonicalize` (see the routing-disk bullet below). `.git/` itself,
  `.git/config`, and every real entry under `.git` stay on the parent volume, which is what keeps them editable and
  keeps a repo-folder delete walking them.
- **`RoutedKind::Restic`** (`restic_routing.rs`), at and below a restic repo's `Browse snapshots` row. The candidate is
  lexical (`cmdr_fs::restic_view`); the verdict is the restic hub's memo, which the listing overlay seeds for free, and
  a miss costs one bounded listing of the repo folder, remembered either way. A real non-repo folder of that name passes
  through. The repo folder and its real files stay on the parent. When the folder's listing fails or outruns the
  deadline the verdict is UNDECIDED: `resolve` passes through with `ResolvedVolume::unconfirmed`, so a read goes to the
  drive and `route_serving` (every write gate behind it) refuses, ❌ never writing a real `Browse snapshots/` into what
  may be a repo. `crates/cmdr-drives/src/restic/DETAILS.md`.
- **`RoutedKind::Archive`** (`archive_routing.rs`), when the path crosses a `.zip` boundary. Confirming a boundary on a
  remote parent (direct SMB / MTP) costs a `get_metadata` plus a 512-byte `read_range` over the network, where a local
  parent confirms with a `std::fs` stat and magic sniff. The detectors are `cmdr-archive`'s
  (`ArchiveConfirmer::confirm_on_disk`, `confirm_remote`, one table snapshot per route); the manager forks local vs
  remote, and keeps the registration, the LRU, and the watch (its `statfs` and arming run on the blocking pool, fire and
  forget). A remote parent whose connection fails under the question (`VolumeError::transport_fault`) leaves the
  boundary UNDECIDED too. The question has no deadline of its own: a pane's listing watches it
  (`crates/cmdr-listing/DETAILS.md` § "Stalled listings"). A remote parent's archive id hashes the path as written, a
  local one's the canonical file; `forget_archive_index` tries both. When a registered archive is reused and when it's
  made anew (its volume left): `crates/cmdr-archive/DETAILS.md` § "Routing and lifecycle".
- **❌ `resolve` never asks the disk on the executor** (`routing_disk.rs`, #1182). A "local" parent includes an
  OS-mounted share, where the archive `stat` and sniff and the portal id's `canonicalize` can wait 30–120 s. `resolve`
  asks them through `RoutingDisk` on the blocking pool under `ROUTING_DISK_DEADLINE` (2 s, `blocking_with_timeout`).
  Past it, an archive answers UNDECIDED (`ResolvedVolume::unconfirmed = Archive`: reads go to the drive, writes refuse,
  like restic's), the two archive predicates answer false (a parent can't write inside a real archive FILE anyway), and
  git routes on the lexical root. `resolve_local_only` asks the same disk inline on its walker thread. Pinned by
  `routing_disk_tests.rs` with a disk that never answers, on a current-thread runtime.

- **The leftmost CONFIRMED boundary wins.** The routes nest both ways (a `.zip` or a `.git/branches` inside a restic
  snapshot, a restic repo inside a git snapshot), so `resolve` collects every lexical boundary, tries them left to
  right, and takes the first that confirms. An unconfirmed one (a real folder named `photos.zip`, a non-repo
  `Browse snapshots`, the portal switched off) hands over to the next, ❌ never ends routing: a repo inside a real
  folder named `backups.zip/` still browses. The restic and archive confirms are why `resolve` is `async`.
- **One route nests: an archive inside a restic snapshot** (#631, `RoutedKind::ArchiveInSnapshot`). Once the restic
  boundary confirms, the first archive-named component below the view's root is confirmed THROUGH the view (the remote
  confirm: `get_metadata` plus a magic `read_range`) and served by an `ArchiveVolume` whose parent is the view, so its
  bytes come out of the snapshot's packs. A locked repo or a non-archive leaves the path with the view. It's browsable
  and copyable, and ❌ never written: the kind takes no write and gives up no file, so every write gate refuses it typed
  before an archive edit could start. Its registry id hashes the zip path with the view's identity, so a view re-minted
  over a replaced parent never leaves an archive reading through the retired one.
- **Archives nest inside archives, up to `MAX_ARCHIVE_NESTING` levels** (#1549, `RoutedKind::NestedArchive`). After any
  archive route (a plain one or one inside a snapshot), `resolve_nested_archives` (`nested_archive_routing.rs`) walks
  down: the next archive-named FILE below the current archive's root (a stat through it) is served by an `ArchiveVolume`
  whose parent is that archive, reading through a local copy (`crates/cmdr-archive/DETAILS.md` § "Archives inside
  archives"). Its id hashes the path with the outer volume's identity, the snapshot rule. Read-only like a snapshot's
  archive, and the archive edit gates answer false inside one, so a write meets the routed refusal. An inner archive's
  own path follows the snapshot zip's rule below: a FILE for `resolve`, entered by `resolve_to_list` (and by a
  transfer's destination, `OperationVolumes::resolve_folder`). `resolve_local_only` stops at the leftmost archive, and
  the fresh-listing oracle declines a path through a second archive name.
- **`resolve` keeps a snapshot zip's ROOT on the view; `resolve_to_list` enters it.** Everyone acting ON a path asks the
  lexical gate first, which keeps a plain `.zip` FILE a file, but under `Browse snapshots` the gate answers yes for
  everything. So `resolve` nests only paths strictly inside the zip (copy, F3, drag, and Open with get the backed-up
  file), and the listing seam (`host_wiring/listing/volumes.rs`, every resolve the listing engine makes) calls
  `resolve_to_list`, which also enters the root. `resolve_local_only` never nests (the confirm needs I/O); the
  fresh-listing oracle declines such a path on its own. Pinned by `restic_routing_tests.rs` and
  `apps/desktop/src-tauri/src/operations_host/restic_archive_tests.rs`.

- **`ResolvedVolume.path` is the caller's input path, verbatim.** A routed resolve only swaps the volume; the
  `ArchiveVolume` maps the whole `/…/foo.zip/inner` path into its own namespace via `inner_path()`, and the
  `GitPortalVolume` maps `/…/.git/branches/main/src` through `git::path::classify_in`, and the `ResticVolume` classifies
  `/…/Browse snapshots/latest/…` itself. Adoption sites read `resolved.path`, so the "path unchanged" contract lives in
  one place.
- **The seam speaks app paths.** `resolve`, `resolve_to_list`, `resolve_local_only`, and the two archive predicates take
  an `&AppPath`, and the archive route confirms, splits, and mints typed (`cmdr_archive`'s typed confirms,
  `ArchiveVolume::new_at`), so a Windows pane's `C:/…/a.zip/x` routes where its native `C:\…` text never split. The
  restic candidates (`cmdr_fs::restic_view`) read the app path and route typed (`confirm_repo_at`,
  `ResticVolume::new_at`), so a repo root on `sftp://nas/` stays whole (#1308). The git candidate
  (`cmdr_git::portal_route`) reads the app path too (Decision: `crates/cmdr-git/DETAILS.md`), and the boundaries'
  left-to-right order counts the app path's names; a worktree root crosses to the OS (`to_native`) only where gix or a
  canonicalize opens it. Callers still holding a `std::path` value cross at one named helper each, beside the seam that
  hands it over (the engines' host traits in `host_wiring/listing/volumes.rs` and `host_wiring/operations/volumes.rs`,
  the viewer's `requested_on_volume`).
- **Most readers ask `is_routed()`, not the kind.** Skipping drive-index enrich/verify follows from being routed at all:
  no kind's paths are real FS paths. A write path asks `RoutedKind::takes_writes` / `can_give_up_files`, which match
  exhaustively, so the next routed kind has to answer them (only an archive takes writes, through its edit driver).
  Compare to one variant only where the answer is about that ONE backend: the archive-edit changeset driver, the archive
  preview, the routed materialization's error mapping, and the fresh-listing oracle's unconfirmed-archive and
  unconfirmed-restic guards.
- **`path_routes_over_its_parent(path)` is the cheap gate in front of an `await`ed `resolve`** (same module). Pure
  string work plus one atomic read: a non-empty archive-inner path, anything the portal serves right now, and any path
  at or under a `Browse snapshots` component. The `.zip` FILE itself is an ordinary file that a copy, a move, and the
  viewer must treat as bytes on disk, and a `.git` path stops counting the moment the portal toggle goes off. The restic
  half is permissive (a real folder of that name answers too, then resolves to no route), so ❌ never refuse a write on
  this alone; the write guards that bypass `resolve` ask a confirmed question instead
  (`crates/cmdr-drives/src/restic/DETAILS.md` § "Write guards"). Whoever acts on the answer still reads
  `resolved.routed`; this only decides whether to ask. Its askers are the transfer source resolver, the scan-preview
  source, the local write fast path's guard, the viewer's materialization and open budget, the agent's `inspect_file`
  and its proposal boundary, and the MCP path-existence probe.
- **`app_path_routes_in_folder(folder)` is the same gate for every path right in one folder**, for a selection of
  200,000 that shares one: the archive and portal halves are the folder's, `Browse snapshots` is also read off each
  name, and a folder ending in `.git` says to ask each path. A new half of the path predicate goes in both;
  `apps/desktop/src-tauri/src/operations_host/source_routes_tests.rs` holds them equal over generated lists.
- **❌ The path predicate and `Volume::routes_over_a_parent` are two questions, and merging them would cost one of
  them.** The trait method asks whether a volume that ALREADY EXISTS is one a route minted, which is what keeps it out
  of the mount lookup; answering it needs the volume. The path predicate is asked before any volume has been resolved,
  which is the only reason it can stay lexical. One predicate serving both would force a `stat` on the hot path, or a
  downcast where only a path is in hand.
- **A routed volume is not a mount.** `mount_id_for_path` skips one because it says so: `Volume::routes_over_a_parent`
  is `false` by default and `true` on `ArchiveVolume` (root = the `.zip`), `GitPortalVolume` (root = `<worktree>/.git`),
  and `ResticVolume` (root = `<repo>/Browse snapshots`), any of which would otherwise win the longest-root race for
  every path inside it. ❌ Never a downcast to a list of concrete types: a future routed backend that forgets to join
  the list reintroduces the steal silently. By the declaration rather than by LRU membership, because registration
  happens a moment before the LRU insert. The rule is pinned against a capability-only stub
  (`mount_id_for_path_skips_any_volume_that_routes_over_a_parent`), with the three shipping backends covered beside
  their own routes.
- **`resolve_local_only` is the sync sibling, same leftmost order, with no network or remote I/O**: it confirms LOCAL
  archive boundaries only, routes restic on the hub's memo alone (❌ no confirm listing: a `read_dir` on a wedged OS
  mount blocks a scan walker for minutes), and routes git identically, canonicalizing inline. Its one caller is the
  write-op fresh-listing oracle (`Listings::authoritative_listing`), which runs on sync recursive scan walkers and
  declines an unconfirmed remote archive path and an unrouted path under `Browse snapshots` on its own, so a passthrough
  here only costs a re-read.
- **Separate LRUs, 16 archives, 8 git portals, and 4 restic views**, sharing `touch_routed_lru`. Separate on purpose:
  browsing a folder full of zips must not evict the portal of the repo the other pane is sitting in. Eviction is
  harmless either way, since the next navigation re-resolves lazily (and a restic view's hub keeps every password and
  index). The restic route also re-mints a view whose parent was replaced under the same id (an SMB reconnect).

## What the routes ask the app

A route builds a volume over things its host parks elsewhere: the volume host, the git portal and its switch, the restic
hub, and whether there are panes for an archive's content watch to refresh. `route_sources.rs::RouteSources` is that
list. `VolumeManager::new` takes it, and `host_wiring/volume_routes.rs` answers it for the app.

- **The path gates take the switch as an argument** (`app_path_routes_over_its_parent`, `app_path_routes_in_folder`):
  they answer from path text, with no registry in hand. The app's `volume_registry.rs` fills it in.
- **Installed as `run()` starts**, not in `setup()`: a gate can be asked before `setup()` runs, since Tauri opens the
  configured windows first. The adapter keeps nothing, so it needs no `AppHandle`. A registry or a gate used earlier
  ends the app: answering without the git and restic trees would let a write treat a path inside one as an ordinary
  folder, and no logger is up yet to record it. Pinned by `the_app_wires_the_routes_before_anything_can_ask_for_a_path`.
- **The app's test binary installs nothing** and gets the app's real answers, so a cell that flips the portal switch or
  seeds the restic hub drives the same ones `resolve` asks. This crate's cells get a `TestRoutes` each.
- **An archive's content watch starts on the volume host's runtime**, which in the app is `tauri::async_runtime`'s.
- **Log targets keep the name from when this was part of the app** (`cmdr_lib::file_system::volume…`), so `RUST_LOG`
  recipes and past reports still match.

## Key decisions

**Decision**: the registry is a crate below the app, and its bootstrap is the drives'

**Why**: nearly every subsystem reaches for `get_volume_manager()`. In a facade that re-exports downward, or beside the
backends' wiring, it ties everything below into one circle: they reach up for the accessor while the facade reaches
down. Which volumes get registered at startup is `cmdr_drives::startup::register_volumes`'s, and what the routes need is
handed in (§ "What the routes ask the app"). ❌ Never a `pub use` of `volume_registry` anywhere else: that brings the
old edges back.

**Decision**: `VolumeManager` uses `RwLock<HashMap>` (not `DashMap` or `Mutex`) **Why**: Volume
registration/unregistration is rare (mount/unmount events); reads are frequent (every file operation resolves a volume).
`RwLock` gives concurrent read access without pulling in an extra dependency. `DashMap` would work but is heavier than
needed for a registry that rarely exceeds ~10 entries.

**Decision**: `VolumeManager::register_if_absent` for watcher registrations **Why**: When the mount flow pre-registers
an `SmbVolume`, the FSEvents watcher would overwrite it with a `LocalPosixVolume` via `register`. `register_if_absent`
is a no-op if a volume is already registered, preserving the `SmbVolume`. The existing `register` (overwrite) is kept
for explicit replacement (like SmbVolume replacing itself on reconnect).

### Leaving the registry

**Decision**: `VolumeManager` retires a volume as it removes it, at the two ways out (`unregister`, and
`roots::remove_root`'s last-mount arm), through `Volume::retirement`. It does NOT retire on a replace.

**Why**: a backend that runs anything outliving one call has to know whether the app still routes to it, and it cannot
work that out for itself. Being replaced it learns from `on_superseded`; being unmounted it learns from `on_unmount`;
being simply REMOVED (an eject, an archive-cache eviction, the last mount root going away) it learned from nothing, so
"am I still live?" was unanswerable from inside. The state a watcher hangs off stays alive as long as any in-flight
holder has it — a running transfer holds one for its whole duration — so a dropped share kept reconnecting.

**Why not on a replace**: a re-root hands the id to another instance of a share that is still live and still watching,
and retiring there stands a healthy volume down. An upgrade's predecessor is retired by the hand-over itself. Both
non-retirements are pinned (`tests.rs::replacing_a_volume_at_its_own_root_retires_nobody`,
`roots.rs::promoting_a_surviving_mount_retires_nobody`).

Retirement is one-way, so a volume that comes back is a fresh instance under a fresh registration — which is what every
re-register path already builds. Full rationale, and the `SelfHandle` a backend reads the flag through:
`crates/cmdr-fs/src/volume/host/DETAILS.md` § "The two registry reach-backs".

### Telling someone a volume arrived

**Decision**: `VolumeManager::on_volume_arrival` takes listeners, and `register`, `register_if_absent` (when it
inserts), and `force_register` announce the ID to them once the `volumes` guard is gone.

**Why**: some work can only run when a volume is there, and has no way to go looking for it. The in-flight temp ledger
holds the `.cmdr-tmp-*` partials an interrupted transfer left on a share, and its startup sweep runs before
`register_volumes`; a NAS registers later still, or a session later. Without an announcement those records would ride
from launch to launch and never be acted on, which is the dead backstop this exists to end
(`crates/cmdr-operations/src/transfer/DETAILS.md` § "Which path space a recorded partial lives in").

**The listener takes the ID, not the handle.** It asks the registry back through `resolve`, so it can't act on a volume
a racing registration has already replaced, and the registry stays ignorant of who listens, which is what keeps the
`volume` and `cmdr-operations` subtrees acyclic. ❌ A listener runs INSIDE the registration, so it must return
immediately: real work goes to a task, and a registration must never wait on a share.

**Announced after the guard drops, and unconditionally on `register`.** A listener asking the registry for what it was
just told about would otherwise deadlock, and every `register` arm (insert, replace, identity-conflict-refused) leaves a
usable volume serving that ID. Pinned by `in_flight_temps_tests.rs::every_registration_path_announces_the_volume`.

**A registered volume that reconnects IN PLACE is announced too** (`reconnects.rs::ArrivalOnReconnect`, which
`host_wiring/volumes.rs` puts in front of every backend's event sink, app or not). A connecting backend that drops and
rebuilds its session never registers again, yet the in-flight ledger holds what a cancelled copy couldn't remove while
the share was out, and that has to be settled the moment the share is back, not at the next launch. So its `Connected`
transition calls `VolumeManager::announce_reconnected`, which announces an id the registry holds and stays silent for
any other. The backends report transitions, not states, and a retired instance stays silent
(`cmdr_fs::volume::ConnectionReporter`), so a flapping link announces once per reconnect and a superseded volume never
speaks for its successor's id. Pinned by
`arrival_tests.rs::a_registered_volume_that_reconnects_in_place_announces_itself`.

**Every transition is also news in process** (`connection_news()`, a broadcast `ArrivalOnReconnect` feeds), for work
waiting on ONE volume's next transition, including the ones that aren't arrivals (`NeedsCredentials`, a host key to
approve): Ask Cmdr's `connect_volume` waits out a reconnect on it. Subscribe BEFORE asking for the change, or it can
land unheard; a send with nobody listening is dropped.

### A volume ID owns a set of mount roots

**Decision**: a registry entry (`roots.rs::Registration`) is the volume plus the SET of mount roots known to carry its
ID, exactly one of them ACTIVE (the one `volume.root()` returns). `remove_root` and `mark_root_stale` move the ID
between them; `unregister` drops the whole entry.

`mount_id_for_path` (the longest non-`/` root over a path, for the index router and `inspect_file`'s parent-volume
lookup) skips every registered `ArchiveVolume`: an archive's root is the `.zip` file, the longest prefix of every path
inside it, but it is not a mount, and a path inside an archive belongs to the volume holding the `.zip`. Filtered by
type rather than by LRU membership, because an archive is registered a moment before it enters the LRU.

**Why**: one filesystem can be reached through several mount points and they all derive one volume ID (an SMB share keys
on `(server, port, share)`, a local disk on its filesystem UUID). Binding the ID to one root chosen purely by path shape
meant nothing re-resolved when that root went away: ejecting `/Volumes/testshare` while the same share was still mounted
at `/Volumes/testshare-1` unregistered the volume outright (the unmount path looks a gone mount up by root), so the
share was gone from Cmdr until a restart — discovery only runs at launch. The nastier shape is a NAS dropping off the
network: macOS leaves the original mount wedged and lands the reconnect at the suffixed path, both enumerate, and the
shortest-path rule picks the corpse on every launch while Finder works fine.

The rules over the set:

- **Ranking** (`MountRoot::rank`): liveness first, then shortest path, then lexicographic. The path half is the original
  dedupe rule and still decides between equally-live roots, which is what keeps a saved `/Volumes/testshare/…` path
  restoring correctly. What changed is its RANK: path shape is a guess about identity, an errno is evidence about
  health, so a proven-stale short root loses to a live long one. The tie is `AppPath`'s own `Ord`, which is `PathBuf`'s
  component order, so every root keeps its order, a `..` name included (`/Volumes/a b` against `/Volumes/a/b`, and `..`
  before any name; pinned by `the_tie_orders_roots_as_path_did`).
- **Roots are app paths**: the set holds `AppPathBuf`s, compared by `roots::same_root`, which is `AppPath`'s `==`:
  components as `Path`'s `==` read them, so `/Volumes/X/` is `/Volumes/X` (pinned by `same_root_is_paths_equality`). ❌
  Not a canonical-twin comparison: on Windows that would also equate `\\?\C:\x` with `C:\x`, which `Path` kept apart.
  The OS-event entry points (`remove_root`, `move_root`, `find_by_root`) take the NATIVE mount path an event reported
  and cross once at `roots::mount_root_from_os` (the native door, else the native row door registration reads a root
  at); a root handed back to the OS or the mount table crosses at `AppPath::to_native_row`, the row door's inverse
  (`volumes::mount_text_of` for the table's text); a root already in hand uses `find_by_app_root` and `mark_root_stale`.
  `mount_id_for_path` still reads its caller's text with `Path`'s component-wise `starts_with` (a `..` included) until
  its callers pass app paths.
- **Recording**: a mount event for an already-registered ID at a new root keeps the incumbent ACTIVE (see the next
  decision) and records the new root as a fallback. `find_by_root` therefore matches ANY known root, not just the active
  one — a sibling the lookup can't see is a sibling nothing can promote to. Callers that need "is this the active root?"
  compare `volume.root()`; `handle_volume_will_unmount` does, so losing a spare mount doesn't stop a healthy volume's
  index.
- **Promotion**: carried out through `Volume::rerooted`. On a backend that declines, the entry stays where it is
  (`RootRemoval::ActiveRootStranded`) rather than being unregistered, because a backend can decline precisely when its
  transport doesn't ride the OS mount, and then it keeps serving. `LocalPosixVolume` always re-roots; `SmbVolume`
  re-roots except when it is anchored inside its share and nothing recorded where the target root sits, since applying
  the wrong anchor would address a real path nobody asked for (`crates/cmdr-smb/DETAILS.md` § "Re-rooting a share").
- **Two triggers, no probe.** The unmount watcher calls `remove_root`; a failed operation calls
  `volume::note_root_failure`, which marks the root stale on a mount-is-gone errno (`ENOTCONN`, `ETIMEDOUT`,
  `EHOSTDOWN`, `EHOSTUNREACH`, `ENETDOWN`, `ENETUNREACH`, `ESTALE`; typed errno, never message text) and promotes. ❌
  Nothing may PROBE a root for liveness: an NSURL/`statfs` round trip on a wedged network mount blocks 30–120 s and
  froze the app at launch (`crates/cmdr-volumes/src/discovery/DETAILS.md` § "Hung mounts"). Evidence arrives as a
  failure, so a sibling that turns out to be dead too simply proves it on its own next failure. Promotion emits
  `volumes-changed` so the switcher and the panes stop pointing at a root that's no longer active.

**What a promotion does NOT do**: it never calls `on_unmount` and never stops an index — the filesystem is still there,
just addressed differently. A local-scanner index captured its mount root at start, so the unmount watcher's `Promoted`
arm hands it to `Index::follow_volume_move` through the drive-release gate, the same restart a rename takes (§ "A
renamed drive"). A share's index reads through its `Volume` and needs nothing.

**Decision**: `register` replaces only at the SAME root; an identity conflict keeps the incumbent **Why**: replacing the
volume at one root is routine (that's the SMB upgrade: an OS-mounted `LocalPosixVolume` becomes a direct `SmbVolume` at
`/Volumes/testshare`, and a live transfer holding an `Arc` keeps working through it). Two DIFFERENT roots claiming one
ID is not routine, and letting the last writer win made registration ORDER decide where the volume was rooted. A share
mounted at both `/Volumes/testshare` and `/Volumes/testshare-1` derives one ID from both mounts, so the registry ended
up rooted at `/Volumes/testshare-1` and a pane restoring a saved `/Volumes/testshare/…` path failed its listing. Keeping
the incumbent makes the outcome deterministic without pretending the ambiguity is resolved: `report_identity_conflict`
still logs it, because the honest answers (a cloned volume, a double mount) both deserve a human's attention. Discovery
collapses double mounts before they reach here (`crates/cmdr-volumes/src/discovery/DETAILS.md` § "One volume ID
publishes one mount root"); this is defense in depth, not the only guard. `is_identity_conflict` (root inequality) is
what tells the two cases apart. Restoring a remembered registration in a test goes through `force_register`, which skips
the guard, since putting back the previous value has to be unconditional.

### A mapped letter serves its share

**Decision** (`mapped_letter.rs`, #1905): when a share's drive letter (`Z:/`) registers under an id whose active root is
the share's UNC root (`//server/share/`), the letter takes the active seat, and of two letters the first by name does,
the drive table's own pick for the switcher's row. Both doors do it: `register` hands the id to the newcomer,
`register_if_absent` moves the incumbent along through `rerooted`, session and all. `note_mapped_letter` does it for the
SMB upgrade that has nothing to dial (`crates/cmdr-network/src/smb_upgrade.rs`), so the pane lists before the drive
watcher hears of the letter.

**Why**: a share outlives its letter on its UNC root (#1492), so with "the first registered root stays" the next mapping
came second for good. The pane on `Z:/` read "Path not found", and ⏏ let go of the UNC root while `Z:` stayed mapped.

- **A path is listed at the root it's spelled at** (`VolumeManager::get_at`, under every `resolve`): a pane on
  `//server/share/x` or on the share's second letter gets the volume through `Volume::addressed_at`, which moves
  nothing. It claims no watch coverage, but its rows stay live: the share reports a change at the active root, and
  `host_wiring/listing/share_roots.rs` passes it on to every pane showing that folder at another root.
- **A write takes its paths to the active root first** (`location::last_roots::share_root_move`, which every start asks,
  `crates/cmdr-operations/src/serving_root.rs`; the viewer too): the engine compares paths as text and reads through the
  id's one volume, so a file named at the other root read as already gone, and a delete said it was done while the file
  stayed. A queued delete asks again when its turn comes.
- **The id is the share, whatever the letter maps now**: a tab, a queued write, or an undo recorded at `Z:/` goes to its
  own share at the root that serves today, ❌ never to the share `Z:` maps since.
- **A letter's leave names its share** (`remove_root_where`): Cmdr reuses a freed letter at once, so the next share can
  hold `Z:/` before the last one's leave is heard, and by path alone the leave took either.
- **Only a share's drive and UNC roots** (an `smb-` id): a disk's two letters may be two disks, and macOS and Linux have
  no such roots, so every other pair keeps the root registered first (`mapped_letter_tests.rs`).

### Replacing a root in place

**Decision**: `VolumeManager::replace_root_in_place(id, expected, volume)` (`root_replace.rs`) swaps the volume serving
a REGISTERED id for one at a possibly different root, and answers `RootReplacement::Replaced { previous }`,
`NotRegistered`, or `Superseded`. It retires nobody, drops the old active root from the entry's root set (the new root
enters fresh, other fallbacks stay), and announces the id to the arrival listeners after the guard drops, as `register`
does.

**Why a compare-and-swap**: the successor rides `expected`'s connection. A disconnect and reconnect during the edit's
folder check registers a fresh instance under the same id, and a successor built over the closed connection swapped onto
it would answer `DeviceDisconnected` for good. So it replaces only while the entry's volume IS `expected`
(`Arc::ptr_eq`, data pointers only), and answers `Superseded` otherwise. Pinned by
`root_replace_tests.rs::a_replace_against_an_instance_a_reconnect_displaced_replaces_nothing`.

**Why its own door**: the one caller is a saved SFTP or WebDAV place edited while connected
(`crates/cmdr-network/DETAILS.md` § "Editing a connected place"), whose successor is a new instance SHARING the live
connection. Every existing path gets that case wrong, silently:

- `register` reads a different root under a taken id as an identity conflict: the incumbent stays active and the new
  root is only recorded as a fallback, so the edit changes nothing but a warn line.
- `connect_wiring::install_retiring_incumbent` goes through `register` and hits the same refusal, and on a same-root
  swap it calls `on_superseded`, which retires the `Retirement` the successor shares: the live place loses its reconnect
  loop and its connection events.
- `force_register` is test-only, and it would keep the old root findable.

**Why the old root leaves the set**: a fallback root is a claim that another mount reaches the same filesystem. After a
root edit it would make `find_by_root` keep answering for a path the place no longer covers. Pinned by
`root_replace_tests.rs`.

### A renamed drive

**Decision**: a drive renamed while mounted MOVES its root (`VolumeManager::move_root`, `root_move.rs`), keeping its id.
❌ Not an unmount plus a mount. **Why**: renaming moves the mount point (`/Volumes/Old` → `/Volumes/New`) and nothing
else, and macOS posts ONE `NSWorkspaceDidRenameVolumeNotification` naming both, no unmount or mount around it (verified
on macOS 27.0, APFS and FAT32 disk images under a Swift `NSWorkspace` observer while `diskutil rename` ran, 2026-10-05).
Before the handler, the registry stayed rooted at a path that no longer existed, so listings, the index, and the panes
all failed until a restart. Unmount plus mount would stop the drive's index and send every pane on it home, for a drive
that never left.

What `crates/cmdr-drives/src/platform/lifecycle.rs::handle_volume_renamed` does with it:

- **Only when the id survives.** The new root has to derive the same id the old one is registered under (a UUID-keyed
  local volume does). A volume with no UUID keys on its path, so its rename IS a new id, and unmount plus mount is the
  honest model for that one.
- **The registry**: the active root moves via `Volume::rerooted`, the old root leaves the set, nothing is retired (the
  same mount goes on). A fallback root moving only renames it in the set.
- **The panes**: `volume-root-changed` with `RootChangeKind::Moved`, so a pane deep inside keeps its place under the new
  root rather than being sent to the top (`navigation/root-change-follow.ts`).
- **The index**: `Index::follow_volume_move` restarts a local-scanner drive's index at the new root, through the
  drive-release gate as `StartKind::DriveRenamed` (`crates/cmdr-drives/DETAILS.md` § "One release, one start"). Why a
  restart and what it costs: `crates/cmdr-index/src/indexing/lifecycle/DETAILS.md` § "A drive whose mount point moved".

Pinned by `root_move_tests.rs` and, on real APFS and HFS+ images,
`crates/cmdr-drives/src/platform/macos/rename_real_image.rs`.

**Decision**: `register` answers a `RegisterOutcome`, handing back the instance it displaced **Why**: whoever registers
over a live session owes the displaced volume its `on_superseded`, and only the registry, under its lock, knows whom it
displaced. A caller that looked the incumbent up beforehand could race another install: both would retire the first
volume, and the one swapped in between would never be retired, leaving its watcher and reconnect loop on an id it lost.
So each displaced instance is handed out once (`racing_registrations_hand_each_displaced_instance_back_once`). The
registry ❌ never runs the hook itself: a backend's may block, and this one is sync. `KeptIncumbent` and
`AlreadyServing` (the same instance again) hand back nobody, since retiring a volume that goes on serving leaves a share
listed that silently stopped seeing its own changes. The retirement follows the swap, so for a moment two watchers feed
one id, as they already did from the newcomer's dial. Who retires: `connect_wiring::register_retiring_displaced`, behind
both network installs. Callers registering plain mounts, phones, and views drop the answer: nothing there runs between
calls.

**Decision**: `report_identity_conflict` logs at WARN, not error **Why**: error level is the auto-report threshold
(`error_reporter/CLAUDE.md`: a recoverable, expected, non-user-impacting failure belongs at warn). The common case here
is a share macOS mounted twice, which is all three, and the message itself calls it expected. At error level one
machine's remount loop uploaded 98 bundles in a week, which drowned the channel the alert exists to reach. A genuine
clone would deserve louder, but nothing at this layer can tell a clone from a double mount, so the line stays loud in
the log and names both. The one case it CAN tell is a root nested inside the other's tree, which can only be the same
filesystem mounted twice (macOS's `/System/Volumes/Update` and its `mnt1` snapshot mount during an OS update, 10 times
in a week of dev logs, 2026-11-03): `identity_conflict_level` logs that one at info. So it does a Windows share's letter
beside its UNC root or its second letter, which every mapping makes.

## Testing

### Test isolation for the global `VolumeManager`

In the app, prefer a **private** registry (`volume_registry::test_support::own_registry()`), or a **unique** volume id
when the code under test reaches for `get_volume_manager()`. Neither works for the handful of tests whose subject IS a
hardcoded id: `create_*_core(None, …)`, and `write_payload_to_dir(None, …)` resolve `None` to `"root"`, so the volume
has to be registered under exactly that.

Under plain `cargo test` a crate's tests share one process, so those tests are all writing to one `"root"` slot:

- Installing an **equivalent** volume idempotently is safe. `ensure_root_volume()` (duplicated in `create/tests.rs`,
  `clipboard/paste_file_tests.rs`, `file_viewer/materialize_test.rs`, and `commands/rename.rs`) `register_if_absent`s a
  local-FS `"root"`, so whoever runs first wins and the value is the same either way.
- Installing a **different** volume needs `volume_registry::test_support::TestVolumeRegistration`, which restores the
  previous registration from `Drop` (unwind included). Without it, `commands/file_system/write_ops.rs`'s
  `InMemoryVolume` `"root"` outlives its test, `ensure_root_volume`'s `register_if_absent` then silently no-ops, and
  every later real-FS create/paste assertion fails against an in-memory volume with no hint of who swapped it.

Same guard family as `cmdr_listing::testing::TestListingGuard` (over the listing cache) and
`indexing::tests::stress_test_helpers::TestInstanceGuard` (over `INDEX_REGISTRY`).
