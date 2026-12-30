# `cmdr-archive`

Presents an archive file as a browsable folder. **The first storage backend to live in its own crate, so it's the worked
example**: writing `cmdr-ftp`? Read `DETAILS.md` § "The pattern, for the next backend crate" before this.

Two layers: a `Volume`-free **reading core** (`src/read/CLAUDE.md`) that parses an archive into a synthetic tree, and
**`ArchiveVolume`** (`src/volume.rs`), the only place its archive-native types map onto `FileEntry` / `VolumeError`. Zip
(`.docx`, `.epub`, `.jar` too) browses, extracts, **writes**; every other format (tar, 7z, LZH, cab, RAR, `.dmg`,
`.iso`, `.pkg`, a single `.gz`) is **read-only**.

## Module map

- `src/volume.rs` (+ `src/volume_{load,streams,remote_source,wanted_source,check,scan,paths,password,errors}.rs`): the
  only `Volume`-trait code.
- `src/boundary.rs` (+ `src/confirmer.rs`, `src/detect.rs`): the SHARED boundary detector and confirm.
- `src/apple_double.rs`: the AppleDouble sidecar codec (`__MACOSX/._x`), read on extract and written on compress.
- `src/read/CLAUDE.md` (the reading engine: Zip Slip, DoS caps, sans-IO fsm, codecs), `src/mutation/CLAUDE.md` (the
  zip-only temp+rename write side), `src/watch/CLAUDE.md` (the live content watch).
- `src/test_fixtures.rs`: fixture builders, `pub` under `testing` so the HOST's archive tests use them. `src/sfx.rs`:
  the `.exe` probe.

## Crate must-knows

- **`cargo check -p cmdr-archive` is the whole verification loop**; nothing here may name the app.
  `index-crate-isolation` caps the public surface, so ❌ don't reach for `pub` as a compile fix.
- **The app answers through the `VolumeHost` given to `ArchiveVolume::new_at`** (`host.listings()`, `host.runtime()`).
  ❌ No ambient runtime, clock, timer, or static of your own. `crates/cmdr-fs/src/volume/host/CLAUDE.md`.
- **❌ Never gate behavior on `cfg(test)`; use `any(test, feature = "testing")`.** `cfg(test)` is set only while THIS
  crate builds its own test target, so a consumer's test build silently gets the production arm.

## Routing must-knows

- **Format is decided by NAME SUFFIX (`format_for_name`), then confirmed by magic (`boundary.rs`).** ❌ No second
  detector. A suffix the person ADDED has no format: its bytes decide, and the host registers the FOUND one, ❌ never a
  default. DETAILS § "Archive extensions the person added".
- **This backend is headless: it never registers itself.** The host mints an `ArchiveVolume` on demand and LRU-caps it;
  every read site re-resolves, so eviction is safe.
- **An `.exe` is NOT an archive by name** (`is_archive` false). Enter probes it once (`src/sfx.rs`: one read of at most
  1 MiB, the archive must parse, 2 s, cached); ❌ no scan in a pure string split. DETAILS § "Self-extracting RAR".
- **`archive_boundary_candidate` (`cmdr_fs::archive_format`) SLICES the archive path out of its input, ❌ never rebuilds
  it from components**: a rebuild collapses a remote path's `sftp://` to `sftp:/`, which breaks parent navigation in the
  pane. `Path`'s `Eq` is a component compare, so assert on `to_str()`. DETAILS § Routing.
- **Only zips are WRITABLE: `Zip` and `Ooxml`** (documents, #1736). The host refuses every other format, typed, before
  the [mutator](src/mutation/CLAUDE.md). DETAILS § "Document containers are zips you can edit".

## `ArchiveVolume` must-knows (`src/volume.rs`)

- **Read-only at this layer: every mutation method returns `NotSupported`**, `create_directory_all` included — it's
  overridden because the trait default falsely answers `Ok` for a dir that already exists. Edits route to the mutator.
- **`lane_key()`, `get_space_info()`, and `get_space_info_at()` delegate to the PARENT volume, never the archive**: the
  parent owns the serialization lane and the real disk cost, and this dodges a false `available = 0` disk-full block.
- **App-path arithmetic only; the `.zip` crosses to the OS once** (`native`). ❌ No `std::path` arithmetic.
- **Local vs remote byte source is picked by `parent.supports_local_fs_access()`, NOT by whether the path opens
  locally**: a direct-SMB parent reads through the parent, never its possibly-hung OS mount.

Depth, rationale, routing, and remote-backed archives: `DETAILS.md`. Read it before any non-trivial work here.
