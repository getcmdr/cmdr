# `cmdr-archive`

Presents an archive file as a browsable folder. **The first storage backend to live in its own crate, so it's the worked
example**: writing `cmdr-ftp`? Read `DETAILS.md` § "The pattern, for the next backend crate" before this.

Two layers: a `Volume`-free **reading core** (`src/read/CLAUDE.md`) that parses an archive into a synthetic tree, and
**`ArchiveVolume`** (`src/volume.rs`), the only place its archive-native types map onto `FileEntry` / `VolumeError`. Zip
browses, extracts, **writes**; tar (every codec), 7z, LZH, OOXML, and a single `.gz` (and kin) are **read-only**.

## Module map

- `src/volume.rs` (+ `src/volume_streams.rs`, `src/volume_scan.rs`, `src/volume_paths.rs`): the only `Volume`-trait
  code.
- `src/boundary.rs` (+ `src/boundary_on_parent.rs`): the SHARED boundary detector, magic, and local-or-remote confirm.
- `src/apple_double.rs`: the AppleDouble sidecar codec (`__MACOSX/._x`), read on extract and written on compress.
- `src/read/CLAUDE.md` (the reading engine: Zip Slip, DoS caps, sans-IO fsm, codecs), `src/mutation/CLAUDE.md` (the
  zip-only temp+rename write side), `src/watch/CLAUDE.md` (the live content watch).
- `src/test_fixtures.rs`: fixture builders, `pub` under the `testing` feature so the HOST's archive tests use them too.

## Crate must-knows

- **`cargo check -p cmdr-archive` is the whole verification loop**, and nothing here may name the app:
  `index-crate-isolation` keeps `tauri` / `cmdr` out and caps the public surface, so ❌ don't reach for `pub` as a
  compile fix. `#![deny(missing_docs)]` holds too.
- **Everything the app answers arrives through the `VolumeHost` given to `ArchiveVolume::new`**: `host.listings()` for
  the watch, `host.runtime()` for every spawn. ❌ No ambient runtime, clock, or timer (`clippy.toml` bans them), and
  never a static of your own. `crates/cmdr-fs/src/volume/host/CLAUDE.md`.
- **❌ Never gate behavior on `cfg(test)`; use `any(test, feature = "testing")`.** `cfg(test)` is set only while THIS
  crate builds its own test target, so a consumer's test build silently gets the production arm.

## Routing must-knows

- **Format is decided by NAME SUFFIX (`format_for_name`, the single source of truth), then confirmed by per-format magic
  (`boundary.rs`).** Longest-suffix wins: `.tar.gz` is a gzip tar, a bare `.gz` a one-file folder. ❌ Don't fork a
  second detector; the host shares this one.
- **This backend is headless: it never registers itself.** The host mints an `ArchiveVolume` on demand, routes to it,
  and LRU-caps it. Every read site re-resolves, so eviction is safe.
- **`archive_boundary_candidate` (`cmdr_fs::archive_format`) SLICES the archive path out of its input, ❌ never rebuilds
  it from components**: a rebuild collapses a remote path's `sftp://` to `sftp:/`, which breaks parent navigation in the
  pane. `Path`'s `Eq` is a component compare, so assert on `to_str()`. DETAILS § Routing.
- **Only `ArchiveFormat::Zip` is WRITABLE** — the host refuses every other format, typed and untouched, before the
  [mutator](src/mutation/CLAUDE.md) sees it. `Ooxml` (`.docx`/`.jar`/…) exists to ride that refusal: those ARE zips, so
  sharing `Zip` would let the mutator rewrite a user's document. ❌ Never fold it in. DETAILS § "document container".

## `ArchiveVolume` must-knows (`src/volume.rs`)

- **Read-only at this layer: every mutation method returns `NotSupported`**, `create_directory_all` included — it's
  overridden because the trait default falsely answers `Ok` for a dir that already exists. Edits route to the mutator.
- **`lane_key()`, `get_space_info()`, and `get_space_info_at()` delegate to the PARENT volume, never the archive** — the
  parent owns the serialization lane and the real disk cost (asked at the `.zip`'s own path, so an SD card answers for
  itself), and this dodges a false `available = 0` disk-full block.
- **App-path arithmetic only; the `.zip` crosses to the OS once** (`native`). ❌ No `std::path` outside `std_view`.
- **Local vs remote byte source is picked by `parent.supports_local_fs_access()`, NOT by whether the path opens
  locally** — a direct-SMB parent must read through the parent, never its possibly-hung OS mount.

Depth, rationale, routing, and remote-backed archives: `DETAILS.md`. Read it before any non-trivial work here.
