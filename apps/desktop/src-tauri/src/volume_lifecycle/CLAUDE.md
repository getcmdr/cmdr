# Volume lifecycle

Volumes coming and going: Cmdr's own eject, the gate every drive's index stop and start goes through, and what a mount,
an unmount ask, and an unmount mean to Cmdr.

## Module map

- `eject/`: teardown by kind (`mod.rs`), its platform seam (`eject/platform/`), and who holds a drive (`holders/`).
- `drive_release/`: the index stop/start gate.
- `platform/`: the mount watchers' seam. `lifecycle.rs`: the handlers macOS and Windows feed. `macos/watcher.rs` (the
  `NSWorkspace` observer), `macos/unmount_approver/` (DiskArbitration), `windows/watcher/`, `linux/` (the mount table's
  watcher and GVFS's).

## Must-knows

- **❌ `volumes`, `file_system`, and `network` never name this module**, nor does anything they use: it sits above them
  (`module-pairs`).
- **Every app-side index stop of a removable drive and every non-root index start goes through `drive_release`**, ❌
  never a bare `Index::start_volume` / `rescan_volume` / `cover` / `stop_removable_volume`. ❌ Never take the gate's lock
  while holding `IN_FLIGHT`.
- **An eject stops the index through the gate BEFORE the unmount** (FSKit wedge: kernel panic), and a stop that can't say
  the index let go means no unmount. Every teardown goes through `run_teardown`, the one place a refusal is logged.
- **`diskutil eject` takes the PHYSICAL disk**: a last volume or Eject all (`disk_reach`). ❗ `DiskMounts`, `AskGroup`,
  and `HolderScan` each carry a "couldn't tell", ❌ never an empty one.
- **The unmount path drops a root with `remove_root`, ❌ never by an ID derived from the path**: for a gone mount that ID
  is wrong. Only the volume's LAST root going tears it down.
- **On DiskArbitration's ask path: ❌ no filesystem, no SQLite, and no second pre-unmount hook.** The `WillUnmount`
  observer installs only when the approver couldn't.
- **Linux: the mount table is watched by `poll()` on `/proc/self/mounts`, ❌ never inotify**, which feeds itself, and GVFS
  shares by its D-Bus mount tracker. An unreadable table or folder is `None`, ❌ never empty. Register with
  `register_if_absent`, ❌ never `register`: that puts the slow mount back over a share's direct session.
- **Keep the `NSWorkspace` observer blocks cheap** (main thread, no I/O).
- **On Windows, one let-go per drive at a time**, and one Cmdr's own eject made ends only with the eject's take-back or
  the drive leaving.
- **Log targets here keep their old names** (`cmdr_lib::volumes::platform::lifecycle`, …): filters and past reports know
  them.

Every rule above owns a `DETAILS.md` section. Read it before any non-trivial work here: editing, planning, reorganizing,
or advising.
