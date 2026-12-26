# Volume abstraction

App-side backend and mount-registration wiring. Every operation goes through a `Volume`, **relative to its root**.

## Module map

- `mod.rs` re-exports all of `cmdr_fs::volume`; the trait is `crates/cmdr-fs/src/volume/mod.rs`.
- `mount_registration.rs`: the one way a MOUNT becomes a registered volume (startup sweep, mount watcher, adoption).
- `backends/` (own `CLAUDE.md`), `friendly_error/` (in `cmdr-fs`). Eject and the index stop/start gate:
  `volume_lifecycle/`, above this module.

## Must-knows

- **The registry is `cmdr-volumes`'** (`resolve`, mount roots, arrivals), reached at
  `volume_registry::get_volume_manager()`: read `crates/cmdr-volumes/src/registry/CLAUDE.md` first. ❌ Never re-export it here.
- **❗ Registration must never be cleverer than resolution.** A mount is registered through `mount_registration`, ❌
  never a caller's own `LocalPosixVolume::new` + `register`: resolution mints an ID for any mount this account can reach,
  so the sweep takes all of those (switcher rows are a separate, stricter question). Its net, adoption, takes a live
  mount ONLY when that mount derives exactly the requested ID, ❌ never on a prefix or path-shape test.
- **Cross-volume copy flows only through `open_read_stream` / `write_from_stream`, chunk by chunk**, ❌ never draining
  a `VolumeReadStream` or collecting a remote file into a `Vec<u8>`. Every mutation must call `notify_mutation`,
  `write_from_stream` included: its default is a no-op and SMB/MTP events are lossy, so skipping it strands the pane.
- **Generated streams use `StreamLength::Unknown`, never `Known(0)`; unopted backends refuse before I/O.**
- **Capability flags default conservative** (`Err(NotSupported)` / `false`), so a backend opts in; several break
  silently when answered wrong (`is_writable` is button state). `capabilities()` is a pure fold, ❌ never overridden.
- **Two more rules each own a `DETAILS.md` section; read it before touching that area**: a row a pane sees that no
  volume holds is a `ListingOverlay`, ❌ never a `Volume` impl (§ Architecture), and a path from the UI is anchored by
  its CALLER, ❌ never the backend (§ Path handling gotchas).
- **Every app-side index stop of a removable drive and every non-root index start goes through
  `volume_lifecycle::drive_release`** (`volume_lifecycle/CLAUDE.md`), ❌ never a bare `Index::start_volume` /
  `stop_removable_volume`.

Every rule above owns a `DETAILS.md` section carrying its rationale and edge cases. Read the one you're touching, and
the rest before any non-trivial work here: editing, planning, reorganizing, or advising.
