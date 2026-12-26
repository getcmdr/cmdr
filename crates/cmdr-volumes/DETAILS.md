# cmdr-volumes details

## Why its own crate

`VolumeManager` has to be a type a crate can name before drives, files, and the network can leave the app crate and be
handed one (#2562, `docs/specs/2562-volumes-out-of-the-app.md`). It also builds and tests by itself in seconds, without
the app's test binary.

It depends on `cmdr-fs` and on the three backends a route mints a volume of (`cmdr-archive`, `cmdr-git`, `cmdr-restic`),
plus `cmdr-local` for one question: does this folder sit on a network mount.

## The public surface

Root re-exports alone, capped at exactly these. A new one should name its caller.

- **The registry**: `VolumeManager`, and `RouteSources`, which its host answers.
- **What its calls answer**: `RootRemoval`, `StaleRootOutcome`, `RootMove`, `RootReplacement`, `ArchiveWritability`
  (crosses IPC), and `SfxProbeVerdict`.
- **Questions with no registry in hand**: `app_path_routes_over_its_parent` and `app_path_routes_in_folder` (the cheap
  gates before a resolve), `volume_holds_real_repos` (the git overlay and watcher ask it too), and `is_stale_mount`.
- **Connections**: `ArrivalOnReconnect`, the sink a host puts before its own, and `connection_news`, one channel per
  process.

`testing` (a feature, off in every shipped build) adds `RetiringVolume` and `root_on_any_host`, plus the registry calls
only a test makes.
