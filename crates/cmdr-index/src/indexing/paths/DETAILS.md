# Indexing path arithmetic details

Read this before any non-trivial work in `indexing/paths/`: editing, planning, reorganizing, or advising. Must-know
invariants are in `CLAUDE.md`.

This area is pure path arithmetic, deliberately separate from the lifecycle/registry core. It is the CANONICAL owner of
`IndexPathSpace`, the read-side path transforms (`index_read_path`), path → volume routing, firmlink normalization, and
the component-aware prefix test. The read query surface (`../read/DETAILS.md`) and the progress reporter
(`../events/DETAILS.md`) both depend on these.

**Decision/Why `IndexPathSpace` has its own file, apart from `routing.rs`:** the two have different callers and
different inputs. The scan / reconcile / live pipeline HOLDS a space (built once per scan or loop, threaded through the
scanner, reconciler, watcher, and scan completion); the read side has only a volume id and ASKS `routing.rs`. Neither
calls the other: they meet only at the shared `transports::smb::watch::index_relative_path` strip.

## `IndexPathSpace` — the mount-relative local pipeline (`path_space.rs`)

The LOCAL scan/reconcile/live-event pipeline (the guarded walker + FSEvents) had only ever run on `root`, where an
absolute FS path already equals the index-relative path (`ROOT_ID` = `/`). A `LocalExternal` drive is the first
LOCAL-scanned volume that is ALSO **mount-rooted** (`ROOT_ID` = `/Volumes/X`, like SMB/MTP). So every place the local
pipeline calls `store::resolve_path(conn, abs)` would MISS for a mount-rooted index — it walks `Volumes`→`X`→… from the
mount root. `firmlinks::normalize_path` on `event.path` is likewise boot-disk-only.

`IndexPathSpace` is the ONE seam that teaches the pipeline the mount-relative path space. It's built once per scan/loop
from the volume's kind + root + inode-trust (`IndexPathSpace::for_volume`) and threaded through `scan_completion` → the
reconciler + live loop, and through `manager::start_scan` → the scanner + local reconcile. It stores its space AS an
`ExclusionScope` (owned by `../scanner/DETAILS.md`) and reads the mount root back through it, so the path space and the
exclusion gate can't disagree about where the volume begins. Operations:

- **`absolute(raw)`** — the canonical ABSOLUTE path in this volume's world: `firmlinks::normalize_path` for the boot
  disk, identity for a mount-rooted drive (no firmlink normalization). This is what every path SET holds.
- **`index_relative(absolute)`** — the mount-relative strip on its own (identity for the boot disk, via
  `transports::smb::watch::index_relative_path` otherwise), `None` for a path outside the mount root. Reach for it only
  where the index-relative PATH is the value needed — the scan root `scan_subtree` hands `resolve_scan_root`.
- **`resolve_abs(conn, absolute)`** — `index_relative` plus the lookup: resolves that absolute path to an entry id.
  `Ok(None)` for a path outside the mount root (or a genuinely absent entry), which every caller already treats as
  skip/no-op.
- **`exclusion_scope()`** — the scope the scan/live gate uses; a mount-rooted scan skips only the per-volume tier (under
  `BootDisk` its own `/Volumes/X` subtree would be excluded and the scan would falsely complete empty). Either way the
  scope carries the volume ROOT, so the root-position pseudo-filesystem skip works on every volume.
- **`is_boot_disk()`** — read back from the scope's mount root. The shallow-`MustScanSubDirs` sweep window branches on
  this (the once-a-day window is boot-disk-only; policy owned by `../reconcile/DETAILS.md`).
- **`volume_root_string()`** — `/Volumes/X` for a mount-rooted drive, `/` for the boot disk; stored as the `volume_path`
  meta.

**The three-path-spaces discipline (the trap).** The SAME path string lives in three spaces in the live loop /
reconciler: `store::resolve_path` wants the **index-relative** path; `read_dir` / `Path::exists` / `symlink_metadata`
want the **absolute FS** path; `emit_dir_updated` / the FE `DirsUpdated` payload want the **absolute** path (to match
pane paths). So the mount-relative strip is applied ONLY at each `resolve_abs` argument — `affected_paths` /
`pending_paths` / `new_dir_paths` and every dedup key stay ABSOLUTE (via `absolute()`). Applying the strip at set
insertion breaks the FS reads and the FE emit; omitting it breaks resolution. This is why the discipline is
load-bearing, and why the mount-relative resolution tests pin both the miss (`root` space drops a `/Volumes/X` path) and
the fix (`mount_rooted` space resolves it).

**Root-only sites left as `BootDisk` / `ROOT_VOLUME_ID` (deliberate).** Journal replay and the post-replay background
verification it feeds are gated on `has_event_journal()` (boot disk only), so their `ROOT_VOLUME_ID` / boot-disk scope
stays. Replay still threads the space (it's `root` today) so it resolves in the same space as the live loop that
follows. The per-navigation verifier is NOT one of these: it runs on every volume the user navigates and takes its
space + volume id off the running instance (`../reconcile/DETAILS.md`). Write-side storage is already mount-relative:
`resolve_scan_root` maps a volume-root scan → `ROOT_ID` kind-agnostically, and the fresh scanner attributes children via
the carried `parent_id`, so a mount-rooted fresh scan naturally stores `EntryRow`s under `ROOT_ID` by mount-relative
name (mirroring SMB/MTP).

**The inode-trust axis.** `IndexPathSpace` also carries `inodes_trustworthy`, resolved once per scan from the volume's
`FilesystemKind` (via `transports::local_external::classify`; see `../transports/DETAILS.md`). Only a FAT/exFAT local
external drive is `false`. `trust_inode(raw)` is the single choke point every local write path funnels a snapshot's
inode through before persisting it: the raw inode on a trustworthy filesystem, `None` on FAT/exFAT. With no stored inode
the local rename pre-pass can never match, so an inode-reused delete+create can't become a false `MoveEntryV2` that
re-homes a deleted entry's `dir_stats`. The boot disk (APFS) and every trait-scanned volume (SMB/MTP, which don't run
the local pre-pass) are `true`. `for_volume` / `mount_rooted` default to trustworthy; `with_inodes_trustworthy` carries
the FAT/exFAT fact.

**`root` on Windows is mount-rooted at the system drive.** Each drive is its own volume there (plan D1), so `root`'s
index starts at `cmdr_fs::mount_layout::boot_volume_root()` (`C:/`) and every `root` branch here (the space,
`index_read_path`, `exclusion_scope_for_volume`) strips that root like any mount; `routing::root_mount_root` is `None`
on macOS and Linux, where those branches stay the `/`-rooted pass-through. A path on another drive (`D:/…`, a share)
routes to that drive's own id (`is_off_the_boot_volume`), so `root` never claims it. ❌ Never start `root` at a bare `/`
on Windows: it reads as the process's CURRENT drive. The scanner's `std_read_dir` and the `notify` watcher hand back
app-spelled paths there (`C:/Windows/x`), since Windows joins children with `\`.

## `index_read_path` — the read side (`routing.rs`)

The READ side needs the same transform as the SMB/MTP write side. Enrichment and the dir-stats IPC receive
MOUNT-ABSOLUTE paths but `resolve_path` against a non-root index walks from `ROOT_ID` (the mount root). Without
stripping the mount root, an indexed SMB folder enriches to nothing — the bug that made the whole feature invisible.

`index_read_path(volume_id, abs_path)` is the live mapper; `index_read_path_pure(volume_id, abs, mount_root)` is the
pure, unit-tested decision it wraps:

- **`root`** — pass-through (its index is rooted at `/`; firmlink-normalized absolute paths are already index-rooted).
- **MTP** (id recognized by `cmdr_fs::volume::mtp_ids::is_mtp_volume_id`) — `mtp_index_relative_path` strips the
  `mtp://{device}/{storage}` scheme + segments to the inner `/path` the index stores under. The path's device+storage
  must match the volume id (a `:`-in-serial device id round-trips verbatim); a plain `/inner` path already
  storage-relative is accepted as-is; anything else ⇒ `None`.
- **ADB** (id recognized by `VolumeScheme::Adb`) — `adb_index_relative_path` reads the serial off the path
  (`cmdr_fs::volume::adb_serial_of_path`), requires `adb_volume_id(serial)` to equal the volume id, then strips
  `adb_app_root(serial)` with the shared `index_relative_path`, leaving the device path (`/sdcard/DCIM`). A bare
  `/sdcard/…` is `None`: scheme-free is the Mac's boot disk in app vocabulary, and nothing hands this index one.
- **SMB (non-root with a known mount root)** — strip the mount root via `transports::smb::watch::index_relative_path`.
  `None` for a path not under the mount root, or a volume with no registered mount root (drop rather than mis-root).

**Decision/Why MTP and ADB route purely rather than through the registry's `root()` prefix:** a device's index outlives
its volume. Unplugging a phone unregisters the volume and keeps the index (registered, Stale), so a registry match would
answer `root` for that phone's paths from the moment the cable came out. Both schemes carry their identity in the path,
so no lookup is needed. A path-shaped registry match would also be the one generic tier that could serve SFTP/WebDAV,
which have no index to route to.

Firmlink normalization stays local-only — it must NOT touch virtual SMB/MTP/ADB paths. `index_read_path` is called by
`read/enrichment.rs`, `read/queries.rs`, and `lifecycle/progress_reporter.rs` (which maps firmlink-normalized hot paths
into index-relative space before the partial-aggregate send, so the same transform is single-sourced).

## Path → volume routing (`routing.rs`)

`volume_id_for_local_path(path)` resolves which index volume owns a path, seven tiers in order, each mapping to the SAME
id its volume and index register under:

1. **SMB** — `transports::smb::index::smb_volume_id_for_path` (probes the mount, keys by `(server, port, share)`).
2. **MTP** — `mtp_volume_id_for_path`, the pure `mtp://` half: strip the scheme, take the first two `/`-segments,
   require the storage segment to parse as a `u32` (so a malformed `mtp://` path doesn't resolve to a bogus volume),
   yield `{device}:{storage}`.
3. **ADB** — `adb_volume_id_for_path`, pure the same way: the serial `adb_serial_of_path` reads mints the id
   (`adb_volume_id`). A path naming no serial (`adb://`) falls through.
4. **Server** — `cmdr_fs::volume::server_of_path`, pure too: the `sftp://` / `webdav://<user>@<host>:<port>` account
   mints `sftp_volume_id` / `webdav_volume_id`, so a saved server nobody connected routes like a live one. No drive
   index serves a server, so the id owns none and a read skips; the tier exists to keep a server's path off `root`,
   where a search from a server pane used to answer with the Mac's boot disk. A path missing its user, host, or port
   falls through.
5. **Mount inside the boot tree** — `boot_tree_mount_volume_id_for_path`: a filesystem mounted OUTSIDE the external
   prefixes (an rclone or sshfs mount in the home folder, pCloud's `~/pCloud Drive`, a disk image or NFS share mounted
   anywhere) routes to its own registered id. The boot scan stops at every such mount (`../scanner/DETAILS.md` §
   "Filesystems mounted inside the boot tree"), and both read the SAME cached mount table
   (`scanner::boot_tree_mounts::current`), so routing can't send a path away from rows `root` really holds. The path is
   firmlink-normalized for the lookup, and the registry is asked with the mount point as the TABLE spells it, since
   that's how the host registered it (a table can list a home mount through `/System/Volumes/Data/...`). The boot disk's
   own Data volume never enters the set. A mount the registry hasn't adopted yet stays on `root` until a pane lists it.
   Pinned by `a_mount_inside_the_boot_tree_routes_to_its_own_volume`, `the_data_volume_stays_on_root`, and
   `a_mount_listed_through_the_data_volume_routes_to_its_own_volume` (`../read/queries.rs`).
6. **Local external mount** — `external_mount_volume_id_for_path`: fast-reject with
   `scanner::is_on_mounted_external_volume` (a pure prefix check, no registry lock) so ONLY a path under an excluded
   mount prefix (`/Volumes`, `/mnt`, `/media`) can leave `root`, then route by the host's volume registry
   (`mount_id_for_path`, the longest non-root ancestor mount). The fast-reject is the load-bearing trap-guard: a
   registered cloud-drive folder in the home dir (`~/Library/CloudStorage/…`) is a non-root registered volume too, but
   `root`'s index owns it — a naive "any registered non-root volume" prefix match would divert it to an index-less id
   and drop its sizes. Pinned by `a_registered_folder_that_is_not_a_mount_point_stays_on_root`.
7. **Everything else** → `root` (the boot disk, plus cloud-drive folders root's index owns).

`exclusion_scope_for_volume(volume_id)` derives the read-side scope (root ⇒ boot disk; every other registered volume ⇒
mount-rooted at its registered root). An UNREGISTERED non-root id yields an empty mount root — still mount-rooted, but
no path sits at that root, so the pseudo-filesystem rule never fires (inert; `index_read_path` drops the path a moment
later anyway).

## Firmlink + `/private`-symlink normalization (`firmlinks.rs`)

Parses `/usr/share/firmlinks`, builds a prefix map, and normalizes paths to the canonical form the index stores and
every lookup uses. Converts `/System/Volumes/Data/Users/foo` → `/Users/foo`, and resolves the well-known macOS
`/private` symlinks (`/tmp` → `/private/tmp`, `/var` → `/private/var`, `/etc` → `/private/etc`) so listing paths match
the index's canonical paths.

The invariant is **canonical form everywhere**: stored keys and lookup keys are both `/private/tmp`, never `/tmp`. The
scanner does NOT follow symlinks (`follow_links(false)`), so the canonical contents come for free from walking the real
`/private`. The scanner's related `is_canonicalization_alias` skip (so the three `/private` root symlinks don't collide
on the real directory's `(parent_id, name_folded)` slot) lives with the exclusion policy in `../scanner/DETAILS.md`.

## Component-aware prefix tests (`path_prefix.rs`)

Absolute-path prefix checks that respect path components, so `/a/bc` is never treated as a child of `/a/b`. Shared by
the rescan ancestor-collapse and removal-storm coalescing (owned by `../reconcile/DETAILS.md` and
`../watch/DETAILS.md`), and by `index_read_path`'s deepest-hot-path selection.

## App paths at the edges (`app_text.rs`)

The index takes each volume's root, and walks a share or a phone, by the typed app path the `Volume` names
(`cmdr_fs::app_path`; `crates/cmdr-fs/DETAILS.md` § "App paths"). Inside, it keeps the TEXT it always kept: stores, path
spaces, claims, and exclusion scopes compare strings. `app_text.rs` holds every crossing between the two, so no body
does `std::path` arithmetic on a share's path (on Windows `Path::join` put a `\` into `sftp://…` and `/Volumes/…` text,
and `Path::file_name` split on one).

- **App path → stored text, the ONE key function**: `stored_text` for a path, `stored_name` for one listed name. Every
  index key that starts from an app path goes through it: a volume's root (`volume_path` meta, the mount-root strip in
  `IndexPathSpace` and `index_read_path`), a scan root (`store::ScanContext::new`), and every row a trait walk writes or
  compares (`network_scanner`'s full, cover, and reconcile walks). While `cmdr_fs::app_path::ESCAPES_LIVE` is off it's
  the own text, or, for a root the transition bridge escaped (a mount point that isn't Unicode text), the lossy spelling
  the index always stored: byte for byte `as_std_legacy().to_string_lossy()` (verified on macOS 27, 2,000,000 generated
  roots, 0 differences, a throwaway harness, 2026-11-21). For every name a backend lists while off, that's
  `name.wire()`, so rows keep their bytes. Once live it's `wire()`, the canonical escaped text a pane sends, so the flip
  changes one const and migrates no row (an escaped name's row is one remove and one add, then convergence).
  - **Decision/Why one function**: the scan root used to key by its own escaped spelling while rows and strips used the
    lossy one, so a bridge-escaped subtree root on Linux resolved to a row no walk wrote (pinned by
    `a_bridge_escaped_scan_root_resolves_to_the_row_its_stored_text_names`, `../scanner/tests.rs`).
  - **The read side and a cover root take a pane's WIRE text**, which is the key as is once live. While off, a pane path
    under a bridge-escaped mount root spells the escape and the stored root the U+FFFD, so it misses until the flip;
    text alone can't tell that escape from a literal escape-range character, which the index keys as itself.
- **Root, app path → native**: `native_root`, once per `IndexManager` (`../lifecycle/manager/root.rs`: `root_text`,
  `local_root`). `None` for a root no OS opens (`mtp://`, `adb://`): those volumes never run the local pipeline, so the
  space and mount questions are skipped where they used to ask `statvfs` about `mtp://…` and log a warning. Byte-exact
  for every canonical root. A root is the bridge's unnormalized text of what its registration got
  (`LocalPosixVolume::on_mount`), so a bridge-only shape (a trailing `/`, `//`, `.`) crosses as its canonical twin, the
  place the OS opens for that text; only a `..` refuses. A `None` there would send a local drive to the SMB gate, never
  to be indexed. ❗ A `//`-led root of three names reads as UNC on POSIX (#1309) and refuses `WrongFlavor`. On Windows
  the root crosses PLAIN (`D:\src`, `\\nas\s`), verbatim only past what a plain path can spell: the host's mount answers
  compare `Path`s, and a verbatim prefix equals no plain one, so with `to_native` a share classified as a local drive
  and a drive's mount identity went unanswered (verified on Windows 10 22H2, the builder's `cmdr-index` suite,
  2026-11-21).
- **Row, text → app path**: `app_path_of` (`FileEntry.path`, a frontier root on a share). Borrowed when the text is
  canonical, which every backend's row is; else the canonical place it names; `None` for text naming no place, which no
  walk descends into. ❗ The respelling folds separators only: non-canonical text holding an escape-range code point is
  `None`, since canonicalizing escapes respells a name (two byte escapes of `é`'s UTF-8 become `é`) and a walk would
  list a look-alike folder's children under the row (pinned by
  `a_fresh_walk_never_lists_a_look_alike_for_a_folder_spelled_with_escape_code_points`). A cover root came from stored
  text, so its row lookup reads its `wire()`, the stored text back; ❌ not `stored_text` while escapes are off, whose
  lossy decode would respell a borrowed literal escape-range character (once live the two agree). The same text the
  bridge handed the volume for every canonical row but one class: a name holding a literal escape-range code point,
  which the bridge re-escaped and the typed path keeps as the row spelled it (#1310, settled with the escape's landing).
- **Child, folder + listed name**: `network_scanner::child_of`, the app path's own join. A name that isn't one plain
  name (`..`, empty, `a/b`) gives `None`, and the folder is indexed as a row, never descended: the reconcile walk used
  to ask the volume to list `dir/..`.
- **Stored text → local walker**: `local_path`, the ONE way stored text reaches an OS call on a local volume: the cover
  walk and its stat, the stitch's read, the verifier's and background verification's subtree scans, the pseudo-fs stat,
  replay's and the live loop's rescan roots, and every branch handed the OS watcher. ❌ Never `Path::new` on stored text
  elsewhere. While `ESCAPES_LIVE` is off it's `Path::new` over the text, borrowed (Windows opens `D:/x` as it opens
  `D:\x`), so a literal escape-range character opens the real name it is (pinned by
  `stored_local_text_is_its_own_native_path_while_escapes_are_off`). Live, text holding an escape crosses through
  `AppPath::to_native`, which decodes it to the byte or unit the walk met; `None` (not canonical, or the other OS's
  alphabet, which the local pipeline never writes) and each caller skips it as unreadable. The local scanner,
  reconciler, watcher, and phase machine stay native inside. A cover root's own `CoveredEntry` takes `local_path` on
  local ground and `carried_path` (the text in a `PathBuf`, never opened) on a trait-scanned volume, as that walk's rows
  carry theirs, until `CoveredEntry.path` goes typed with the listing host seam.
- **Native → stored text, the local pipeline's way up**: `native_text` for a path (a walked child, a watcher event, a
  scan or rescan root, a path set's key), `native_name` for a walked child's name. ❌ Never `to_string_lossy` on a path
  headed for index text: on Windows it spells `D:\x`, which no root, strip, or `resolve_path` (all splitting on `/`)
  reads, so rows landed as `D:\src\…` names or not at all (#1232). `native_text` crosses through
  `AppPathBuf::from_native_unicode` (`D:\x` → `D:/x`, `\\?\D:\x` → `D:/x`).
  - **Byte-exact on macOS and Linux, and free**: there `native_text` IS `to_string_lossy`, by construction (the native
    text of a Unicode path is its app text, a non-canonical shape such as a trailing `/` or `//` stays as spelled, and a
    path the app path can't hold keeps the lossy text either way), so the walk pays what it always did. `native_name`
    adds one byte scan for `0xF4` per name (every escape code point sits in plane 16) to count the lossy ones. On
    Windows a path already spelled with `/` is borrowed; a `\` one allocates its respelling. Verified on macOS 27
    (2026-11-21, a throwaway harness against `to_string_lossy`): 2,000,000 generated paths (NFC and NFD, `\`, `:`,
    invalid bytes, literal escape code points, `//`, a trailing `/`) and 1,713,933 names, 0 differ; 3,011,023 real paths
    under a home folder and Dropbox (539 non-ASCII, 329 NFD), 0 differ, every one borrowed. Folded names are computed
    from those same bytes, so they match too.
  - **A name the app path can't hold yet** (not Unicode text, or a literal escape-range code point, while
    `cmdr_fs::app_path::ESCAPES_LIVE` is false) keeps today's lossy row and is COUNTED (`names_kept_lossy`, logged once
    and at each walk's end), ❌ never dropped. Counted at the NAME crossing only (`native_name`), once per crossing: a
    path under a lossy folder is lossy too, and the walker crosses each child's path and name both, so counting paths
    would report one odd name as thousands. Milestone 10f swaps in `from_native`, which escapes it, and the row's name
    changes once (one remove, one add, then convergence).
- **Text put back together from names**: `path_prefix::rooted`, the one join every helper that rebuilds a path uses
  (`store`'s `reconstruct_path`, `capped_prefix`, `deepest_common_ancestor`), and `compute_parent_path` and
  `self_and_ancestors` stop at the same root. On Windows a first name that is a drive (`D:`) roots the text at `D:/`, so
  a row chain `D:` → `src` reads back `D:/src`, never `/D:/src`, and an ancestor chain ends at `D:/`. Gated on
  `PathFlavor::HOST`: on macOS and Linux a top-level folder named `D:` is a folder, and every answer is byte for byte
  what it was.
