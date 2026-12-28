# cmdr-local

The local disk: `LocalPosixVolume` (the `Volume` over a `std::fs` root) and its Windows sibling `LocalWindowsVolume`,
the local reader, the one no-replace rename, local volume space, and the mount probes. Tauri-free. Callers name the
alias `LocalVolume`; only OS-dependent code names a sibling (`platform/mod.rs`).

## Module map

- **platform/** picks the volume per OS family: **local_posix.rs** with **local_posix/** (`scan`, `links`, `mutations`,
  one-line delegations), **local_windows.rs** with **local_windows/** (`paths`, `rename`, `links`, `mutations`, `scan`),
  the pure Windows rules (**anchor.rs**, **reparse.rs**, **short_names.rs**), and both siblings' **streams.rs**,
  **copy_scan.rs**, **item_metadata.rs**, **attributes.rs**, **xattrs.rs**.
- **reading.rs** (the local reader; the watcher and `tags.rs` read through it) with **reading/row.rs** (row paths) and
  **reading/bulk.rs** (macOS `getattrlistbulk`), **reading/follow.rs** (links), **mutation.rs** (a mutation's listing
  patch), **taken_names.rs** (conflict scan), **space.rs** + **live_space.rs**, the OS probes (**filesystem_kind.rs**,
  **mount_table.rs**, **statfs.rs**, **nsurl.rs**, **linux_mounts.rs**), and **mounts/**, the one door to the mount
  table.

## Must-knows

- **It reaches the app only through its `VolumeHost`** (`host.listings()`: pane patches, watch coverage, name order), a
  required constructor argument. ❌ Never default it to `VolumeHost::detached()` in production: the scan oracle's fast
  path turns off and panes go stale after every local copy. ❌ Never depend on `cmdr-listing` or the app.
- **❗ On Windows, `std::fs::rename` REPLACES**: forced path only.
- **One crossing per OS** (`os_path`, `locate`: `to_native`); rows join by `AppPath::join`, ❌ no `Path::join`. A
  refused path is refused typed, ❌ never written as its text; a non-canonical one crosses at its canonical twin, one
  with none (relative, `..`) is `NotCanonical`. A mount-table root takes `try_on_mount`, ❌ never `on_mount` (panics).
  DETAILS § "App paths in and out".
- **`rename_local_exclusive` is the ONE no-replace rename**, and it degrades on a filesystem with no kernel flag (smbfs
  answers `ENOTSUP`). ❌ Never write a second `renamex_np` call: a separate copy once failed every rename on a mounted
  SMB share (ERR-8RFN4). DETAILS § "Local renames are atomic-exclusive".
- **`write_from_stream` hands each file to its drive; `flush_writes` makes it durable** (per-file `fsync`, the device
  barrier from `DeviceBarriers` every 2 s and in `flush_writes`). ❌ Reporting a write done, or deleting a moved source,
  without `flush_writes` first loses data on eject. DETAILS § the durability decision.
- **Force-rename is an atomic replacement** (`supports_atomic_replace_rename()` is true): network backends whose force
  path deletes first must not inherit that answer.
- **❗ The two listers yield the same entries, field for field** (`reading_parity_test.rs` runs every cell through
  both): delete trusts `is_symlink`, hardlink dedup `inode`. A doubtful bulk record re-stats through `entry_from_lstat`,
  a doubtful stream re-lists through `read_dir` from scratch: ❌ never drop, invent, merge, or return a partial listing.
  `added_at` is filled on APFS/HFS+ by either lister and by `get_single_entry`. DETAILS § "The local reader".
- **`FileEntry::is_hidden` folds in `UF_HIDDEN` and root-only `/.hidden`** on top of the dot check, with no extra
  syscall.
- **Feed `on_progress` in `list_directory`** through the tally the async side samples. DETAILS § "The local reader".
- **Follow a link only through `LinkFollow`** (`crates/cmdr-local/src/reading/follow.rs`): inline, and off protected
  places while the Full Disk Access question is open (#2116). ❌ No bare `stat` of a target in a lister. DETAILS §
  "Following a link".
- **A test build answers space from `statvfs`, never NSURL** (#357). Gate test scaffolding on
  `any(test, feature = "testing")`, ❌ never `cfg(test)` alone: the app's tests turn `testing` on and need the same
  behavior. A gate that changes BEHAVIOR reads `TEST_FAST_PATHS` instead, so the engine's bench measures what ships.

Decisions, the reader, space, the rename's degradation, attributes, the tests, and the capped surface: `DETAILS.md`.
Read it before any non-trivial work here.
