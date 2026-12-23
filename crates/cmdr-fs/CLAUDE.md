# `cmdr-fs`

The filesystem vocabulary and host primitives every layer of Cmdr speaks in, with **no `tauri` in its dependency tree**,
so the index reaches `Volume` and `FileEntry` without reaching the app. App code uses the re-exports at their original
paths (`crate::file_system::volume::VolumeError`); other crates use `cmdr_fs::…`.

## Module map

- `volume/`: the `Volume` trait and its types, the ID funnel, the copy-scan seam, the free backend bodies,
  `InMemoryVolume`, `host/` (read `src/volume/host/CLAUDE.md` before writing a backend), and `connection.rs`'s four
  remote types, whose header says which answers what; ❗ confusing any two is a bug.
- `app_path/`: the typed app path, its arithmetic, the lossless escape, and the native crossings.
- Around it: `entry.rs` + `icons/`, `sqlite_util.rs`, `staging.rs`, `metadata/`, `private_file/`, `attr_buf.rs` (macOS:
  THE `getattrlistbulk` decoder), and leaves: DETAILS § Module map.

## Must-knows

- **`#![deny(missing_docs)]` holds here**; `specta` is pinned to the app's exact version for `bindings.ts`.
- **It builds for `wasm32` too**: host-only code is gated `cmdr_host`, POSIX calls `cfg(unix)`, ❌ never
  `not(target_family = "wasm")`. DETAILS § The browser build.
- **`Volume::capabilities()` is a PURE FOLD of the trait's predicates, published over IPC.** ❌ Never override it: add a
  predicate instead (`src/volume/capabilities.rs`).
- **`Volume::notify_mutation` defaults to a no-op**: a new mutable backend overrides it, or panes go stale after a copy.
  DETAILS § What the app kept.
- **❌ Never gate BEHAVIOR on `cfg(test)` here; use `any(test, feature = "testing")`.** `cfg(test)` is off in a
  consumer's test build, so production behavior leaks into their suite.
- **`InMemoryVolume` is the oracle for the data-safety `Volume` contracts**, and LIES on request to test defenses. ❌
  Never relax a contract to green a test. Cross-backend promises: `volume::conformance`.
- **Stream length is explicit** (`StreamLength::Known` for real files); a backend not opted into `Unknown` rejects
  before opening anything.
- **`supports_atomic_replace_rename` means force-rename is ONE replacement step**; delete-then-rename backends keep the
  default.
- **An app path is an `AppPath`, ❌ never `std::path` arithmetic on one**, and ❌ no `From`/`AsRef`/`Deref` between
  them: cross at `to_native` / `from_native`, ❌ never app text into a `Path` constructor. DETAILS § App paths.
- **❌ Never build a volume ID by hand, or by stripping characters.** `volume::ids` is the one funnel: a lossy ID hands
  two disks one identity and sends deletes to the wrong one.
- **❌ Never open SQLite outside `sqlite_util`'s factories.** They install the process-wide page-cache slab, which only
  the first connection can (`desktop-rust-sqlite-open-direct`). ❌ Nor unlink a database by hand: `delete_database`
  closes the cached connections first.
- **Nothing here produces user-facing prose**: errors carry typed reasons and structured params, the frontend renders
  every word, and `FileEntry.git_meta` / `restic_meta` state FACTS, ❌ never a sentence. DETAILS § The one place prose
  is produced here.
- **A removable-volume test uses `testing::disk_images` (macOS)**, ❌ never its own `hdiutil` / `diskutil`.
- **List, walk, and delete folders through `dir_read`**: `std`'s and `walkdir`'s panic when a drive leaves, so clippy
  refuses them. DETAILS § "Reading a folder whose drive can leave". A size total walks `walk_sizes`; ❌ no data-safety
  decision on a size it lists. DETAILS § "A size walk lists in bulk".
- **A secret-holding file comes from `private_file`**, ❌ never `OpenOptions` + a mode (Windows ignores modes).
- **Log a user value as `LogPrivate`, a path-carrying error as `LogError(&e)`.** ❌ Never a `String` of either, ❌ no
  marking `Display`.
- **The global allocator is decided here** (`process_memory/allocator.rs`). Gate its code on the `cmdr_mimalloc` cfg, ❌
  never `feature = "mimalloc"` (false on Linux).
- **A stat-and-listing backend implements `ScanSource`, `MakesDirectories`, `PatchSource`, ❌ never its own walk**
  (DETAILS § Bodies a backend gets for free). `secret_store.rs` is its only door to the credential store.

Rationale, boundary decisions, and what stayed in the app: `DETAILS.md`. Read it before any non-trivial work here.
