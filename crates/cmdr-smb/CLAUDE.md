# `cmdr-smb`

Everything Cmdr says to an SMB server: the `SmbVolume` backend and its protocol layer. No `tauri`; discovery, the
keychain, mounts, and human-facing words stay in the app's `network/`.

## Module map

- `src/volume/`: the backend — `mod.rs` (structs), `volume_impl.rs` (the whole `impl Volume`), and one module per
  concern (`session`/`reconnect`, `scan_pool`, `watcher/`, `testing`).
- `src/{types,errors,connection}.rs`: share-listing vocabulary, `smb2::Error` classification, the address builder,
  re-exported at the root.

## Backend must-knows

- **The backend asks the app only through the `VolumeHost`** (`crates/cmdr-fs/src/volume/host/CLAUDE.md`); background
  work spawns onto `host.runtime()`.
- **The watcher runs on a DEDICATED session**: on death it kicks the ONE reconnect path
  (`spawn_watcher_death_reconnect`). ❌ No second loop, no cancel on pane close.
- **`SmbVolume` is a per-mount-root instance over a shared `Arc<SmbVolumeInner>`**; share-scoped background work reads
  `SmbVolumeInner::self_handle()`, ❌ never the volume id (the SUCCESSOR's after a swap).
- **A replaced volume is SUPERSEDED, never unmounted**: `on_superseded` retires the id-scoped parts and leaves the
  session to transfers still holding an `Arc`. ❌ A promotion calls neither hook on the replaced instance.
- ❗ **While an operation holds the share, no session is installed that isn't provably the same share**
  (`same_share.rs`).
- **Fallible `Volume` methods run through `guarded`** (`switched_off.rs`).
- **`paths_are_os_visible()` tracks the MOUNT**. ❌ Never hardcode `true`: a drag off a dead mount fails silently.
- **The write path** (DETAILS § Decisions): an OWNED `FileWriter` on a cloned `Connection` (❌ never under the session
  mutex: the QNAP deadlock); dates on the writer's own handle before `finish()`, ❌ never by path; a carry-on point is a
  FLUSH checkpoint, ❌ never `bytes_written`; a refused one-frame write to a non-scratch name ❌ never streams, its
  cleanup ❌ never deletes on `InvalidData`; a forced rename is one `ReplaceIfExists` swap.
- ❌ **Never turn on `one_frame_small_writes`**: older Samba (NAS firmware) drops the connection, Windows refuses.
- **Cross-share copychunk rides the DESTINATION's session** (`copy.rs`).
- **A streamed read ends at its last byte**: ❌ don't wait for `None` to drop `chunk_tx`.
- **`scan_recursive` asks its `ScanBoundary` per entry, `dir()` BEFORE the listing** (`DETAILS.md` § "Scanning").
- **Bulk work rides EXTRA sessions** (`scan_pool.rs`, `transfer_session.rs`, `link_watch.rs`); a loss there ❌ never
  moves the MAIN state.
- **An error funnels with its lease's generation**, ❌ never a fresh read (DETAILS § "Which session a loss is about").
- **A rebuilt session names only its OWN dead predecessor** (`retired_session_id`), ❌ never a live one.
- **A held reader or download outlives its session** (`resume.rs`): smb2 proves the file unchanged. ❌ Never reopen
  unchecked.
- **smb2 bounds every wait itself**: ❌ no timeout layer of ours.
- **A path call follows a DFS link only via `or_through_link`**; ❌ a bare `Tree` call fails there.
- **Every `ClientConfig` ends `..encryption::session_config()`**, ❌ never `..Default::default()`.
- ❗ **A link to another host sends nothing until a person allows the pair** (`link_consent.rs`): ❌ never `FollowAll`.
- **An xattr is a named stream** (`xattrs.rs`): ❌ never on a link (it replaces the target's CONTENT), ❌ never
  `remove_xattr` for a Finder tag (a QNAP keeps it). A copy writes them BEFORE its dates.
- **A delete takes its AppleDouble `._` sidecar** (`apple_double.rs`); ❌ never on a share without streams.
- **A link is `is_link()`, ❌ never the `REPARSE_POINT` bit** (dedup and cloud files carry it; DETAILS § "Junctions and
  symlinks"); on Samba only `entry_kind` finds one (`link_sense.rs`).
- **Path conversion matches whole COMPONENTS both ways** (`to_smb_path` / `to_display_path` join and strip
  `share_root`), on the app path's `/`-text, ❌ never `std::path` (DETAILS § Decisions). ❌ Build a volume through
  `MountAnchor`, never a bare mount path (ERR-48RZX: it addresses the share's top).
- **SMB names are opaque bytes** (ERR-VETBX): ❌ never normalize a share path, wire or watcher key (a `\` in a watcher
  filename is NAME). A foreign path gets exact only via `find_stored_spelling`, ❌ never a fold inside an operation (a
  delete could hit a look-alike). New names compose in the app's write layer, ❌ never here.

## Crate must-knows

- **Verify with `cargo check -p cmdr-smb --all-targets`.** ❌ Nothing here may name the app; the public surface is
  capped.
- ❌ **No user-facing prose here**: an error `message` is a log diagnostic.
- ❌ Never gate behavior on `cfg(test)`; use `any(test, feature = "testing")`, or it flips silently in a consumer's
  build.

Lifecycles, links, credits, tests, decisions: `DETAILS.md`. Read it first.
