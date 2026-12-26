# File system module

Volume management and file watching. The engines are crates: listing `crates/cmdr-listing`, writes
`crates/cmdr-operations`, and opening, tagging, and cloud actions `crates/cmdr-file-tools` (re-exported here by name).

## Module map

- Submodules with their own docs: `volume/`, `git/`, `restic/`. Around them, the leaves (`watcher.rs`, `index_provider.rs`,
  …), one line each in DETAILS § Module map.
- `tool_wiring/`: the app's side of the file tools. ❌ Name `state_recovery` for them only in its `state_files.rs`.
- `mod.rs` is a facade: it re-exports downward and bootstraps the volume registry (`init_volume_manager`), which is why
  it may know every backend.

## Gotchas

- **Reach the volume manager at `volume_registry::get_volume_manager()`; ❌ never re-export it here**: that ties
  everything below back into one circle. `crates/cmdr-volumes/src/registry/CLAUDE.md`.
- **Transient scratch hides on the listing READ path only** (`CachedListing::rows`): a watcher-side skip strands an
  entry forever. Cmdr's own (`.cmdr-tmp-*`) hides by OWNERSHIP, others' (`.sb-`) by NAME. § "Hiding transient scratch".
- **Watcher rules** (each has a `DETAILS.md` section; read them before touching `watcher.rs`):
  - ❌ Never `tokio::spawn` from a watcher OS thread (no reactor: it panics). Use `tauri::async_runtime::spawn`.
  - Arm with `start_watching_detached`, ❌ never `start_watching` (p90 653 ms inline); `arm_missed_a_change` (mtime)
    gates the catch-up re-read, ❌ never an unconditional one.
  - Rebase event paths (`rebase_event_path`), or firmlinks and a symlinked root drop every event.
  - A `Structural` change on the ROOT re-reads; ❌ not a root `Content` change (every child change bumps its mtime).
  - macOS uses `cmdr-fsevent-stream`, ❌ never `notify`: it dropped lost-history flags anchored ABOVE the folder.
    § "Lost history".
  - A Windows watch blocks renames above its folder; Cmdr's writes release it (`watcher/release.rs`).
  - Test builds arm no OS stream unless `watch_for_real`. § "Tests arm no OS stream".
  - A re-sorted row is one `DiffChangeType::Move`, ❌ never a remove plus an add (cursor and selection ride along by
    identity). § "Reordered rows".
- **A watch on an OS-mounted network share is `WatchCoverage::ThisMachineOnly`, never `EveryWriter`** (FSEvents on
  `smbfs` sees this machine's writes only). Arm it anyway, but it must never let a delete walker or copy scan skip a
  read. `volume/DETAILS.md` § "Trait capability model".

Read `DETAILS.md` before non-trivial work here: watchers, scratch, and local-disk checks.
