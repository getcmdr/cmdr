# cmdr-volumes details

## Why its own crate

`VolumeManager` has to be a type a crate can name before drives, files, and the network can leave the app crate and be
handed one (#2562, `docs/specs/2562-volumes-out-of-the-app.md`). It also builds and tests by itself in seconds, without
the app's test binary.

Discovery is here too because it fills the registry (`CloudDrives`) and reads it back onto its rows
(`enrich_from_volume_registry`), and everything above asks both.

It depends on `cmdr-fs` and on the three backends a route mints a volume of (`cmdr-archive`, `cmdr-git`, `cmdr-restic`),
plus `cmdr-local` for the mount table, a mount's kind, and the local volume itself.

## The public surface

The registry's root re-exports and one public module, capped at exactly these. A new one should name its caller.

- **The registry**: `VolumeManager`, and `RouteSources`, which its host answers.
- **What its calls answer**: `RootRemoval`, `StaleRootOutcome`, `RootMove`, `RootReplacement`, `ArchiveWritability`
  (crosses IPC), and `SfxProbeVerdict`.
- **Questions with no registry in hand**: `app_path_routes_over_its_parent` and `app_path_routes_in_folder` (the cheap
  gates before a resolve), `volume_holds_real_repos` (the git overlay and watcher ask it too), and `is_stale_mount`.
- **Connections**: `ArrivalOnReconnect`, the sink a host puts before its own, and `connection_news`, one channel per
  process.

- **`discovery`**, a module and no list of names, since its surface is a platform seam: `platform/mod.rs` exports what
  the app asks of every OS, plus what only one has, and the app re-exports it whole as `crate::volumes`. Beside it: the
  model, `DiscoverySources` and `RowSources` (what a host hands in), `cloud_drives`, and `cloud_watch`.

`testing` (a feature, off in every shipped build) adds `RetiringVolume` and `root_on_any_host`, the registry calls only
a test makes, and a played cloud drive (`cloud_drives::play_folder`).
