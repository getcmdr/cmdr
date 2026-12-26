# cmdr-volumes

Which volumes there are, which ones a run holds, and which one serves a path. No `tauri` and no app: the host makes the
registry and hands in what it and discovery can't know.

- `src/discovery/`: the drives, mounts, cloud folders, and favorites the switcher lists, per OS. Its must-knows:
  `src/discovery/CLAUDE.md`.
- `src/registry/`: `VolumeManager` and the git, restic, and archive routes. Its must-knows: `src/registry/CLAUDE.md`.

## Must-knows

- **❌ No global instance here.** The app's one is `apps/desktop/src-tauri/src/volume_registry.rs`; a test makes its
  own.
- **Below every volume's wiring.** `discovery` may use `registry`, ❌ never the other way. ❌ Never a dependency on
  `cmdr-operations`, `cmdr-listing`, or a server's backend: they are built over a registry, or registered in one.
- **The public surface is capped** (`index-crate-isolation`): a new root item is argued in `DETAILS.md` first.

Why, and what each public name is for: `DETAILS.md`. Read it before any non-trivial work here.
