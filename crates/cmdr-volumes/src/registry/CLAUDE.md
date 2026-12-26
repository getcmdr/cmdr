# Volume registry

The volumes a run holds, by id, and which one serves a path: `VolumeManager`. The app's one instance is
`get_volume_manager()`, in `apps/desktop/src-tauri/src/volume_registry.rs`.

## Module map

- `mod.rs`: register, look up, unregister, the listeners. `roots.rs` with `root_move.rs`, `root_replace.rs`, and
  `mapped_letter.rs`: the mount roots an entry owns. `reconnects.rs`: a reconnect as an arrival.
- `routing.rs` (`resolve`), with one file per route and `routing_disk.rs`. `route_sources.rs`: what the routes ask the
  host. `testing.rs`: the retiring volume, for the app's tests too.

## Must-knows

- **❌ No global instance or source here**: what a route needs is a `RouteSources` question, handed to
  `VolumeManager::new` and answered in `host_wiring/volume_routes.rs`. ❌ And no `pub use` of `volume_registry`
  elsewhere in the app: that ties everything above it into one circle (`module-pairs`).
- **A site passing a path calls `VolumeManager::resolve(volume_id, path).await`, ❌ never `get(volume_id)`.** It routes
  `.zip`, `.git/<category>/`, and `Browse snapshots` paths, path UNCHANGED, and answers `is_routed()`. The sync
  `resolve_local_only` serves the ONE caller that can't `.await`.
- **`register` replaces only at the SAME root** (or for a mapped letter); an edited root uses `replace_root_in_place`.
  Watcher-pre-registered volumes use `register_if_absent`, else FSEvents overwrites an `SmbVolume`.
- **An entry owns a SET of mount roots, one active.** `remove_root` promotes a survivor and unregisters ONLY on the
  last; ❌ never `unregister` over one mount, or a share mounted twice vanishes on the first eject. `find_by_root`
  matches ANY known root, so compare `volume.root()`.
- **A REMOVED volume is retired** (`Volume::retirement`), standing its watcher and reconnect loop down; a replace isn't.
- **❌ Never probe a mount root for liveness**: one on a wedged mount blocks 30–120 s and once froze the app at launch.
  Promotion waits for evidence: an unmount event, or `note_root_failure`'s mount-is-gone errno
  (`crates/cmdr-volumes/src/discovery/DETAILS.md` § "Hung mounts").
- **Work that must WAIT for a volume subscribes with `on_volume_arrival`, ❌ never polls the registry.** A listener gets
  the ID only and runs INSIDE the registration or reconnect: return at once, hand work to a task.
- **Log targets here keep their old names** (`cmdr_lib::file_system::volume…`): filters and past reports know them.

Every rule above owns a `DETAILS.md` section. Read it before any non-trivial work here: editing, planning, reorganizing,
or advising.
