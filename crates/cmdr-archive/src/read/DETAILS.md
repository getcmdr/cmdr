# Archive reading core — details

Pull-tier docs for the read-only reading engine. Must-know invariants live in `CLAUDE.md`. Read this before any
non-trivial work here: editing, planning, reorganizing, or advising.

This module is decoupled from the `Volume` trait on purpose — it deals in archive-native types and the
[volume layer](../volume.rs) maps them — so it's fully unit-testable without a host or any volume machinery. The
`ArchiveVolume` layer, routing, remote-backed byte source, and the `ArchiveError → VolumeError` mapping live in the
parent `../../DETAILS.md`.

## What this module does

Parse an archive's directory into a synthetic directory tree, and stream-decompress individual entries. Browse +
extract-out, read-only. It does **not** touch the `Volume` trait, capability flags, `scan_for_copy`, registration, or
any write path.

## Decision: drive rc-zip's sans-IO fsm directly, not `rc-zip-tokio`

We depend on `rc-zip` (the sans-IO core) and drive its `ArchiveFsm` (central directory) and `EntryFsm` (per-entry
decompress) ourselves, over `ArchiveByteSource`. We deliberately do **not** use the `rc-zip-tokio` wrapper, for two
reasons that are both load-bearing here:

1. **Owned, cached streams.** `rc-zip-tokio`'s only public entry reader (`EntryHandle::reader()`) borrows its
   `ArchiveHandle`, which itself borrows the byte source. That can't back a reader we hand out and keep alive alongside
   a cached, owned index. Driving `EntryFsm` ourselves lets the reader own its state (a `spawn_blocking` producer) and
   read from a shared `Arc<dyn ArchiveByteSource>` with no self-referential lifetime.
2. **Off-executor decompression.** `rc-zip-tokio` decompresses inside its `AsyncRead::poll_read` — i.e. on the async
   executor. Project principle 3 (never block the runtime) requires CPU-bound decompress off it. Our reader runs the
   whole `EntryFsm` loop on a `spawn_blocking` thread.

`rc-zip` still owns everything hard: the EOCD/zip64 hunt, central-directory parsing, filename encoding detection, and
the per-method decoders (deflate/deflate64/bzip2/lzma/zstd/xz/ppmd via cargo features on `rc-zip`). `rc-zip` is vendored
(`vendor/rc-zip/CMDR-PATCH.md`): its zstd (method 93) decoder runs on the pure-Rust `ruzstd`, the tar path's decoder
too, so no C libzstd ships; xz (95) and PPMd (98, what 7-Zip and WinZip write) are our additions, over `lzma-rust2`'s
sans-IO `XzStream` and `ppmd-rust`'s `Ppmd8Decoder`. A remote source implements the same `ArchiveByteSource` trait — one
uniform seam for local and remote — which is cleaner than `rc-zip-tokio`'s GAT `HasCursor` for our caching needs.

## The byte-source seam (`ArchiveByteSource`)

A tiny, **blocking**, positioned reader: `size()` + `read_at(offset, buf)`. Blocking (not async) because both the
central-directory parse and every entry decompress already run on `spawn_blocking`, so a sync `read_at` is the natural
fit and keeps the trait trivial. Its two defaulted extras, `sibling(name)` (the file beside it: a multi-volume set's
later part, `None` when it isn't there) and `modified_nanos()`, only RAR reads; the volume layer's sources answer them.
`Send + Sync`, shared as `Arc` across concurrent reads — `read_at` is a `pread` with no shared cursor, so parallel entry
reads don't contend.

- `LocalFileSource`: `positioned_io::RandomAccessFile` over the real file. Backs a LOCAL archive.
- `TailCachedSource` (a decorator, `Volume`-free): caches the file's tail so the central-directory parse (rc-zip hunts
  the EOCD + directory near the end) is ONE ranged read of a slow backend, not many. Applied only to the remote source.
- `BytesSource`: in-memory (tests + small resident archives).
- The REMOTE byte source (`VolumeByteSource`) lives in the `Volume`-aware `../volume_remote_source.rs`; it bridges the
  blocking `read_at` to the parent volume's async reads (one held handle, read-ahead windows). See `../../DETAILS.md` §
  "Remote-backed archives (read path)". No change to the parser or reader.

## Central-directory parse → synthetic tree

`ArchiveIndex::parse` runs in two stages, split so the tree logic is pure and I/O-free:

1. Each format's parser drives its state machine (zip: `ArchiveFsm`; tar/7z: their crates over a `SourceReader`) and
   yields a `Vec<(RawEntry, H)>`. For zip, a `read_at` returning 0 while the fsm still wants data is a truncated archive
   (`Corrupt`).
2. `build_index<H>` sanitizes each name (below), classifies it (file / explicit dir / symlink / encrypted), stashes each
   readable entry's handle for later reads, then `build_tree` synthesizes the hierarchy.

**Synthetic dirs.** Most archives carry no explicit directory entries: `a/b/c.txt` alone must produce browsable `a/` and
`a/b/`. `build_tree` walks each accepted entry's ancestors shallowest-first, creating a synthetic dir node for any
that's missing (no timestamp — it's inferred). An explicit dir entry (trailing slash or dir mode bits) that arrives
later _upgrades_ the implied one in place (fills its real mtime) rather than duplicating it; order-independent. Children
are stored per-directory, pre-sorted directories-first then case-insensitive by name.

**Path collisions are first-writer-wins (order-dependent, by design).** A malformed archive can carry both a file and a
directory at the same path. Whoever claims the path first keeps it: `foo` (file) then `foo/bar` → `foo` stays a file and
`foo/bar` is **dropped** (a file can't hold children — it is not left as an unreachable orphan); `foo/bar` then `foo`
(file) → the implied directory `foo` wins and the later file is dropped. Duplicate filenames (two files, same path) are
last-writer-wins instead — the later entry replaces the earlier node. A dropped file is also removed from the handle
map, so it can never be read via `open_read` even though its handle was parsed. Pinned by
`file_shadowing_a_directory_path_*` (both orders, unit and integration).

**`ArchiveIndex::zip_without_files` is the tree an edit will leave** when it replaces such a FILE with a folder: the
same bytes parsed again with those file entries left out (by their place in the central directory), so what they dropped
shows as the folder's contents. The write side keeps those entries (`../mutation/DETAILS.md`, "an Overwrite of a FILE
takes that entry alone"), and the copy-into planner plans the folder's items against this view. Pinned by
`archive_test.rs::a_zip_without_a_file_shows_what_the_file_hid`.

**The recorded unix mode (`ArchiveNode::mode`), and why it is an `Option`.** A `run.sh` inside a release archive is
executable, and this module is the only layer that can read what the archive recorded — the copy engine puts it on what
an extract writes (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "What mode a landed file wears"). Each
format reads its own carrier and answers `None` where there is nothing to read, ❌ never a plausible `0o644`:

- **zip**: rc-zip has already decided whether the external attributes hold a unix mode, reading them as one only for a
  Unix or macOS creator. A Windows/DOS creator's attributes become a `0o666`/`0o777` stand-in that is the DOS read-only
  flag wearing a mode's clothes; it is indistinguishable from a real mode here, which is fine, because the copy engine's
  fold lands it exactly where a plain new file would have gone anyway.
- **tar**: the header's mode field, which every tar carries.
- **7z**: the high 16 bits of the Windows attribute word, and only when `FILE_ATTRIBUTE_UNIX_EXTENSION` (`0x8000`) is
  set — p7zip's convention. A 7z written on Windows records no mode and answers `None` (verified against the p7zip
  source, 2026-09-05).

Only the low nine bits travel. setuid, setgid, and sticky are dropped at the parser: an archive is untrusted input, and
no archive is authority enough to hand a landed file one of those. A synthesized directory node has no mode either —
nothing recorded one for it.

`ArchiveNode` is archive-native (name, inner path, is_dir/is_symlink, sizes, mtime, encrypted, mode). The volume layer
maps it onto `FileEntry`. Inner paths are `/`-separated, no leading/trailing slash; the archive root is `""`. Lookups
(`get`/`list`/`is_directory`/`open_read`) trim surrounding slashes so `/dir/` and `dir` resolve the same node.

## AppleDouble sidecars: paired, hidden, and carried as xattrs

macOS archivers store each item's xattrs (Finder tags, comments, FinderInfo, a resource fork, quarantine) as an
AppleDouble sidecar, and both macOS extractors restore them and never show the sidecar. So does this index, for browsing
too (David's call, 2026-10-11: a pane matches what an extract lands, `ditto -x`, and Archive Utility). The codec (byte
layout, hostile-input rules, the compress side's "worth keeping" test) is `crate::apple_double`; this section is how the
index uses it.

- **Where they are, per format** (`SidecarLayout`, verified with the checked-in fixtures in `test_fixtures`, made by
  `ditto -c -k --sequesterRsrc` and `/usr/bin/tar -czf` on macOS 27.0, 2026-10-12):
  - **zip** (`MacosxFolder`): `__MACOSX/<parent>/._<name>`, written AFTER the item. Only the ROOT `__MACOSX` counts.
    Everything under it is hidden; a `._name` there pairs with `<parent>/<name>` and is read on demand
    (`ArchiveIndex::item_xattrs`), one entry read per item that HAS one. A `._name` sibling outside `__MACOSX` is an
    ordinary file in a zip.
  - **tar** (`Siblings`): `._<name>` right BEFORE `<name>`, plus the same xattrs again as `SCHILY.xattr.*` pax records
    on the item. A forward scan can't come back, so the parse reads every possible sidecar's xattrs as it passes
    (`RawEntry::sidecar_xattrs`) and the pax xattrs off each entry, and the index HOLDS both (`held_xattrs`). That's
    what lets the one-pass sequential extract hand each member its xattrs (`SubtreeMember::xattrs`) without reading
    anything mid-decode. A `._name` whose `name` isn't in the archive (as an entry or an implied folder) is an ordinary
    file: nothing reads it as xattrs, so it's the only copy of what it holds.
  - **7z** (`None`): no convention, so nothing pairs.
- **Pairing runs after the sanitizer**, on accepted paths only, so a sidecar can only ever name a path the tree could
  hold. `._`, `._.`, and `._..` name nothing and never pair. A sidecar never becomes a node, so listing, the copy scan's
  counts, and the walk never see one, and `open_read` refuses its path (the handle sits in the store under the sidecar's
  own key, reachable only through `item_xattrs`).
- **Total, by construction.** A sidecar that's missing, malformed, encrypted with no password, or past the cap adds
  nothing and is logged; the item's bytes are the copy. Duplicate names: the parse-held value wins over a lazily read
  one, and within the held set the later record wins.
- **Folders too**: `item_xattrs` answers for a folder's path the same way, which is what
  `ArchiveVolume::folder_metadata` serves (`../../DETAILS.md` § "The `ArchiveVolume` layer").

## Resource caps (memory-amplification defense)

The synthetic tree materializes one node (with a path string) per ancestor prefix of every entry, so a small archive can
expand into a huge tree — a browse-time DoS. Four caps bound the tree, per entry and in total, others bound what a
parser holds before there is a tree, and the rest bound decoders:

- **Per-entry depth** (`name::MAX_COMPONENT_DEPTH`, 256): an entry named `a/a/…` with N components costs O(N) nodes
  whose path strings sum to O(N²) bytes; a `u16` name field allows N ≈ 32k (≈1 GB from one entry). Over-deep entries are
  **quarantined** at sanitize time (`QuarantineReason::TooDeep`), before any tree building, so the archive stays
  browsable. 256 is an order of magnitude past any real archive's nesting.
- **Per-entry path length** (`name::MAX_ENTRY_PATH_BYTES`, 65,535, a zip's own limit): each folder on the way stores its
  own path, so length multiplies by depth. Only zip (`u16`), LZH (its header cap), cab (256 bytes), and gzip's FNAME
  bound a name themselves; a tar's long-name records and a 7z header don't, and a RAR 5 header allows 2 MiB. A longer
  entry is **quarantined** (`QuarantineReason::TooLong`), and only its first 64 KiB are held (`raw::held_name`). 64 KiB
  takes every path a zip can hold and is 16 times Linux's `PATH_MAX`, so nothing it hides could be extracted at its own
  path.
- **Total node count** (`raw::MAX_TREE_NODES`, 2,000,000): the many-entries backstop. Exceeding it fails the whole parse
  with `ArchiveError::TooManyItems` rather than risking an OOM. Checked once per seed in `build_tree` (a seed adds at
  most `MAX_COMPONENT_DEPTH` nodes, so the overshoot is bounded). Well beyond real archives (Linux kernel ~90k files,
  Chromium ~400k). Tested via `build_tree`'s injectable cap (`tree_building_fails_when_node_count_exceeds_the_cap`)
  rather than a multi-million-node fixture.
- **Total path bytes** (`raw::MAX_PATH_BYTES`, 256 MiB): fails the parse `PathsTooLong`, like the node count. It counts
  twice over, each time against the whole budget (`raw::PathBudget`): the names a parser collects (tar, 7z, and RAR as
  they go, every format in `build_index`), and the tree's paths, folders included. The per-entry caps don't replace it:
  entries that each fit still add up. At the node cap it leaves 134 bytes a path, so an ordinary archive meets the node
  cap first.

- **Compress asks first** (`ArchiveIndex::check_names`, `MAX_ITEMS`, `MAX_PATH_BYTES`): the same `build_index` pass over
  a plan's names, so a compress refuses exactly the archives a read would. That pass builds the whole tree (0.35 s for
  100,000 files, 8 s and over 1 GB near the limits, release build, 2026-12-23), so a count that's never under the tree's
  (`fits.rs::surely_fits`) lets a plan through first, in milliseconds. ❌ It never refuses one: only the reader's own
  pass does.
- **An archive Compress made past these limits is counted, not parsed** (`count.rs`, `ArchiveVolume::count_entries`):
  its directory is walked entry by entry with none of the caps above, a zip's in 1 MiB stretches and a 7z's as
  `sevenz-rust2` reads it, under a memory limit its writer names. ❌ Only for an archive this app just wrote: with no
  caps, a crafted one could take all memory.

**A path is one shared string.** `Tree` keys its nodes, its child lists, and the format's handle map with one
`Arc<str>`, and `ArchiveNode` (which owns its `name` and `path`) is built when a caller asks, so a node's path costs one
copy. Each folder still stores its full path; sharing the parts between a folder and its children would take parent
links in place of path keys.

**What a parser holds before the tree exists** has caps of its own, checked before the memory is spent:

- **A tar member's metadata** (`tar_input::MAX_MEMBER_METADATA_BYTES`, 48 MiB): the `tar` crate reads long names and
  long links whole before it hands over the member they describe, with no limit (0.4.47, read 2026-12-23), and
  `TarInput` holds a pax header's records. So `TarInput::spend` counts every header and record in front of a member, and
  one that takes more fails `TooLarge` before it's read. The number is what xattrs need: the largest we carry (16 MiB)
  raw plus bsdtar's base64 copy is 38 MiB. A global pax header is read for its size record alone, in its first 64 KiB.
- **A 7z's header** (`sevenz::HEADER_MEMORY_LIMIT_KIB`, 1 GiB): the header is usually compressed, so its names have no
  bound in the file's size. `sevenz-rust2` charges the header and everything parsed from it before allocating. The
  number is what the 2,000,000 files the tree takes need, so an ordinary 7z meets that cap first (the constant's doc has
  the bytes per file); 512 MiB refused honest archives from about a million files, or 650,000 in one that isn't solid. A
  read's re-open passes the contents' limit below, which is past it.
- Every other format's names sit uncompressed in the file, so they can't outgrow it.

`name_memory_test.rs` measures all of this, the xattrs below included, with a counting allocator
(`cmdr_fs::testing::alloc_count::heap_during`): one over-long path held 49 MB before these caps and under 0.3 MB with
them, and a long one under the cap 29 MB before paths were shared and 7.4 MB since (2026-12-23).

Two more bound AppleDouble metadata (§ "AppleDouble sidecars"): **one sidecar** (`apple_double::MAX_SIDECAR_BYTES`, 16
MiB, room for a resource fork) is checked against the claimed size AND the decoder's actual output, since a zip entry
can claim anything and inflate to more, and its values together may take no more bytes than it has
(`apple_double::Found`: nothing in the layout keeps two of them from naming the same bytes); and **the xattrs one tar
holds**, since a cached index lives as long as its volume (`raw::XattrBudget`: 32 MiB of names and values, and 1,000,000
xattrs, since each takes some 80 bytes besides). The scan takes from it before it copies a value out, pax record and
sidecar alike, so nothing piles up on the way; a sidecar counts before anyone knows whether it pairs. Past either, the
xattrs are dropped and logged, never an error, and a later one that still fits is kept.

A further cap sits in a decoder, not the tree: **an xz block's LZMA2 dictionary** (`format::XZ_MEMORY_LIMIT_KIB`, 256
MiB plus 1 MiB). The block header names the dictionary (up to 4 GiB) and the decoder's window grows with the output up
to it, so a small hostile stream decided how much real memory a read held. `XzReader::new_mem_limit` refuses before
allocating with `io::ErrorKind::OutOfMemory`, which `From<io::Error>` types as `TooLarge`. A zip's xz entries get the
same cap through the vendored `rc-zip` (`rc_zip::fsm::XZ_MEMORY_LIMIT_KIB`, asserted equal at compile time). The
constant's doc carries why 256 MiB (4× the largest preset). **A zip's PPMd model** (method 98) needs no cap of ours: its
8-bit header field tops out at 256 MiB, the xz dictionary's cap, and `7z -mmem=256m` writes exactly that, so a lower cap
would refuse real archives. `ppmd-rust` allocates and zeroes the model up front, so a tiny entry can cost that much
while it's read; a refused allocation is `OutOfMemory` and so `TooLarge` too.

**What one file of a 7z decodes with** has a limit of its own (`sevenz::CONTENT_MEMORY_LIMIT_KIB`, 1 GiB plus 4 MiB).
The archive names the dictionary, up to 4 GiB for each coder of a block. Past the limit the archive lists as ever, and
the file is refused `TooLarge` before any of it is allocated.

- **What a dictionary costs is its size**: the window grows with the output up to it, plus some 3 MiB. A PPMd model is
  there in full from the first byte.

  | Dictionary                     | Peak memory reading 4.5 GiB, one thread | Under the limit |
  | ------------------------------ | --------------------------------------- | --------------- |
  | LZMA2, 64 MiB                  | 67 MiB                                  | 67 MiB          |
  | LZMA2, 256 MiB                 | 259 MiB                                 | 259 MiB         |
  | LZMA2, 512 MiB                 | 515 MiB                                 | 515 MiB         |
  | LZMA2, 1 GiB                   | 1,027 MiB                               | 1,027 MiB       |
  | LZMA2, 1.5 GiB / 2 GiB / 4 GiB | 1,539 / 2,051 / 4,098 MiB               | refused, 2 MiB  |
  | PPMd, 1 GiB (16 MiB file)      | 1,027 MiB                               | 1,027 MiB       |
  | PPMd, 2 GiB (16 MiB file)      | 2,051 MiB                               | refused, 2 MiB  |

  (`sevenz-rust2` 0.28.0, `lzma-rust2` 0.26.1, release build on 4-core x86-64 Linux, peak RSS, 2026-12-25.)

- **Decision: always a limit, though it costs LZMA2 its threads.** Without one the crate decodes on every core, and each
  thread holds a whole independent stretch of the output, whose size the archive picks. A solid archive of one stretch,
  what Compress writes, was held whole: 2,506 MiB for 1.5 GiB of mixed data, against 67 MiB with a limit, in the same
  time (42 s and 39 s). An archive packed in 64 MiB stretches reads slower for it: 34 s instead of 17 s on four cores,
  with 4 MiB (it names a 1 MiB dictionary) instead of 603 MiB. Same setup as above.
- **Decision/Why: no threads either where all their dictionaries fit in the limit.** The header doesn't say what threads
  hold: each holds whole stretches of output, finished ones wait for an earlier one without a bound, and only the packed
  data says where a stretch ends. Two archives of the same 1.5 GiB, both naming a 1 MiB dictionary:

  | Packed by                          | Four threads, no limit | One thread, 1 GiB limit |
  | ---------------------------------- | ---------------------- | ----------------------- |
  | the crate, 64 MiB stretches, 1 MiB | 3.1 s, 519 MiB         | 10.0 s, 4 MiB           |
  | the crate, one stretch, 1 MiB      | 10.8 s, 2,674 MiB      | 10.0 s, 4 MiB           |
  | `7z -mx=5`, 16 MiB                 | 2.8 s, 615 MiB         | 8.7 s, 19 MiB           |
  | `7z -mx=9`, 64 MiB                 | 3.2 s, 1,667 MiB       | 8.1 s, 67 MiB           |

  With 16 threads the `7z -mx=5` one takes 1,775 MiB. (The crate alone, `sevenz-rust2` 0.28.0, release build, 4-core
  x86-64 Linux, 7-Zip 23.01, peak RSS, 2026-12-25.) Getting the speed back takes a reader that counts what's decoded and
  not handed out yet, off the size each LZMA2 chunk's header names, and waits at the limit: in `lzma-rust2`'s
  `Lzma2ReaderMt`, which `sevenz-rust2` would then have to use under a limit too.

- **Decision: the crate's own check isn't enough.** It holds each dictionary to the limit, and all of a block's to four
  times that, so `open_for_content` adds a block's up itself. The sum is exact: the crate refuses a block that uses one
  coder twice (read in 0.28.0, `reader.rs`; recheck on a bump).
- **A small file opens whatever its archive names**: an LZMA window never passes the block's unpacked size, and the
  check counts it so. Every block before the file's is decoded on the way, so those count too; a later one doesn't.

Pinned by `sevenz_memory_test.rs`.

Every other stream codec's working memory is bounded by its format or its decoder, whatever the header claims (verified
by reading each decoder's source, 2026-11-28): zstd's window caps at `ruzstd`'s default 128 MiB (`zstd -d`'s own default
without `--long`; past it the frame fails as `TooLarge`), an LZ4 block at 4 MiB, brotli's window at 16 MiB
(`brotli-decompressor` 6.0.1 refuses the large-window extension), Unix `compress`'s LZW table at 2^16 codes (`compcol`
0.8.0), and deflate and bzip2 at their formats' fixed 32 KiB and 900 KB. A decompression bomb therefore costs CPU, never
memory: output streams through the bounded channel below. The one decoder that holds its input is LZH's, capped per
member (§ "LZH / LHA"). A cabinet's windows are bounded by its format and range-checked before a decoder exists (§
"Cabinets"). RAR's two decoder caps are `format::RAR5_WINDOW_LIMIT`, checked from the header before compcol's decoder
exists, and `format::RAR3_PPMD_MEMORY_LIMIT`, which compcol checks at every block: `rar/DETAILS.md` § "Decoding".

## Zip Slip guarantee (`sanitize_entry_name`)

Entry names are attacker-controlled. `sanitize_entry_name` is the **single choke point** every entry passes before it
enters the tree; its guarantee: _no `Accepted` path, joined under any root, escapes that root._ Enforced at the index
layer (not only at extraction) so an escaping path never even becomes a browsable node — defense in depth.

Rules: split on both `/` and `\`; drop empty and `.` components (collapses leading/trailing/doubled slashes); **clamp**
absolute paths to the root (strip leading slashes — the entry stays visible, can't escape, matches `unzip`);
**quarantine** (reject) any entry with a `..` component (it can't be safely clamped to one in-root location), that
normalizes to nothing, or that nests past the depth cap (see Resource caps above). Quarantined raw names are recorded on
the index (`quarantined()`) with their reason for diagnostics; they're absent from the tree.

**What the tree can't show is counted, so nobody takes the listing for everything** (`ArchiveIndex::unlisted_files`,
counted by `unlisted.rs`, #2240): someone who copies out all they see and then deletes the archive loses the rest. It's
the one number the pane's line, a copy's completion, and the agents' `archiveEntriesRejected` all read. Counted: a FILE
whose name is quarantined, one with no place in the tree (stored beneath a file or a link, or at a folder's path), and a
real file in a zip's hidden `__MACOSX` folder. No edit of a zip touches one (`ArchiveIndex::leaves_out`,
`../mutation/DETAILS.md`). Not counted:

- a folder: it holds no contents, and a tar of `.` opens with a `./` folder whose name normalizes to nothing, so
  counting those would put the line on every other tar a server makes;
- an older version of a file under the same name (how a tar is updated), left out or shown;
- a single compressed file whose recorded name is refused: it shows under the archive's own name (`compressed.rs`);
- what macOS itself keeps in `__MACOSX` (`._name` sidecars, paired or not, and `.DS_Store`): it describes other items.

A zip's folder entry can end in `\` and carry no folder attribute (old .NET). `zip.rs::names_a_folder` reads it as the
folder it is: as a file it would hide everything in it, and a root one (`\`) would count.

A name is counted once and only its hash is held: a hostile archive can bring a million 64 KiB names.

Note `..` matches only a whole component — `..foo` and `foo..bar` are legitimate filenames. (rc-zip's own
`Entry::sanitized_name` uses a coarser `contains("..")` substring test and doesn't normalize `\`; we don't use it.)

**The decision is proven, not only tested.** `walk_components` is the sanitizer's whole decision, allocation-free: it
scans bytes for `/` and `\` (ASCII, so every cut is a char boundary), hands each kept component to a closure, and
returns the verdict; `sanitize_entry_name` only joins the kept components. Two Kani proofs (`name/proofs.rs`,
`pnpm check kani`) cover every name up to 12 bytes over `{a, ., /, \}`, which is every name as far as the walk can tell:
each kept component is a plain name (never empty, `.`, `..`, or holding a separator), and the verdict is traversal
exactly when a `..` component is there, empty exactly when nothing is kept, and too deep exactly past the cap (a cap of
3 standing in for `MAX_COMPONENT_DEPTH`). The `archive_entry_name` fuzz target checks the joined `String` on top. Why
the hand-rolled scan: with `str::split`, `Vec`, or `String` inside the decision, Kani timed out at four bytes (4M SAT
variables at three; Kani 0.68.0, M1 Max, 2026-11-03), and the walk proves 12 bytes in about 95 s. A `..` quarantines on
sight, so it wins over a depth bomb it follows.

## Zip cloaking: one name per entry, the central directory's

A zip names each entry twice, in its local file header and in its central-directory record, and nothing forces the two
to agree. "Zip cloaking" (GHSA-m665-v7pm-7grj) exploits a reader pair that disagrees: the `zip` crate's
`ZipStreamReader` extracts by local-header names, while `ZipArchive` lists central-directory ones, so a scanner and an
extractor see different files. Cmdr has no such pair: rc-zip's `ArchiveFsm` lists from the central directory, and both
entry readers (rc-zip's `EntryFsm` and the `zip` crate's `by_index_decrypt`) start from that central record. The local
header supplies where the data begins (and, for rc-zip, the compression method), never the name (verified by reading
`vendor/rc-zip/src/fsm/entry/mod.rs`, rc-zip 5.4.1, 2026-10-29, and the crates.io `zip` crate's
`ZipArchive::by_index_with_options`, zip 9.5.1, 2026-11-17). The sanitizer and every extract destination see the central
name, so a cloaked zip extracts exactly what it lists. ❌ Never read entries through `ZipStreamReader` or rc-zip's
streaming reader (`ReadZipStreaming`): they trust local headers. A mutation rewrites each kept entry's local header from
the central name, so an edit also removes the cloak (`mutator_archive_shape_test.rs`). We don't opt into the `zip`
crate's strict `enforce_header_consistency`: it would refuse real zips over harmless drift (timestamps, zip64 sizes) to
defend a differential we don't have. Tests: the `cloaked_*` cases in `archive_test.rs`, built with
`test_fixtures::cloak_first_central_name`.

## Streaming reads, off the executor (`ArchiveEntryReader`)

Mirrors the SMB backend's channel-backed read (see `apps/desktop/src-tauri/src/file_system/volume/DETAILS.md` § "Pattern
B"):

- A `spawn_blocking` producer owns the `Arc<dyn ArchiveByteSource>` and the entry handle, seeks to the entry's local
  header offset, and drives `EntryFsm` (read compressed bytes → decompress) entirely off the executor. It spawns on the
  `cmdr_fs::rt::Runtime` the caller passes to `open_read` / `open_subtree_extract` / `item_xattrs` (the volume layer
  hands down `host.runtime()`), so the core never asks for an ambient one; `crates/cmdr-archive/clippy.toml` bans that.
- It sends decompressed chunks (≤ 128 KiB each) through a bounded channel (capacity 4). Peak in-flight memory is
  `capacity × chunk` (~512 KiB) regardless of the entry's uncompressed size — never the whole entry (principle 5, the
  trait's "must stream" rule). The `streams_large_entry_in_bounded_chunks` test pins the per-chunk bound.
- `next_chunk().await` pulls from the channel. Dropping the reader drops the receiver; the producer's next `send` fails
  and it stops — that's the cancel path, no extra signalling. ❗ Except while a sequential producer decodes data nobody
  wants (a solid prefix, an unwanted tar member): that sends nothing, so it asks the channel (`is_closed`) after every
  chunk it drops (`reader::discard`), or a big or hostile prefix would keep a blocking thread busy after the user closed
  F3. `sequential_producers_test.rs` holds each producer at a gate mid-prefix, drops the reader, and counts the bytes it
  reads after.

`total_size()` reports the entry's full uncompressed size (from the central directory) up front; `bytes_read()` tracks
delivery. Concurrency: each reader has its own `EntryFsm` and read offset, so N concurrent reads over one source are
independent (`concurrent_reads_are_independent`).

The fsm reads ahead (its buffer always has spare room), so it asks to read past the entry's own bytes and reaches the
real file end even for a complete entry — EOF alone is not truncation. Truncation is EOF _plus_ a `process` that then
makes no progress; that yields a typed `Corrupt` error rather than a spin on repeated empty reads
(`truncated_entry_data_errors_instead_of_hanging`).

## Typed errors (`ArchiveError`)

Every failure is a distinct variant so callers classify by `matches!`, never by message substring; `String` payloads are
display-only. `From<rc_zip::Error>` maps: `DirectoryEndSignatureNotFound → NotAnArchive` (a non-zip / RAR / 7z / plain
file — magic-byte format detection is the routing layer's job, not ours), other `Format → Corrupt`,
`Unsupported → Unsupported` (a method this build can't decode, or an LZMA variant), `Decompression → Corrupt`,
`IO(UnexpectedEof) → Corrupt` (truncated) else `Io`.

**Damaged stream or live fault (`damage.rs`).** A stream decoder or the `tar` parser says "this stream ended early or
won't decode" under whatever `io::ErrorKind` its author picked (brotli `InvalidData`, `ruzstd` its own wrapper, `tar`
`Other` for "unexpected EOF during skip"), and passes its source's real faults up beside them. So `open_decoder` and the
tar parser (`tar_input::open_archive`) tap their INPUT: an error while the input never failed is marked `DamagedStream`,
which `From<io::Error>` types `Corrupt`; after an input failure the error passes as it is, so a dropped share stays
`Io`. Typed by origin and downcast, never by message. Tests: `a_truncated_tar_in_every_codec_is_corrupt`,
`a_source_fault_mid_tar_stays_io_in_every_codec`, and the single-file pair in `format_test.rs`.

**A cut-off archive that opens says so** (`ArchiveIndex::ends_early`, `Volume::listings_end_early`). A tar, a RAR, and
an LZH keep their entries one after another, so one that was cut off lists what came before the cut, and a synchronize
run must not take the rest for deleted. What tells: a tar with no zeros at its end, a RAR 5 part with no end header, an
LZH with no closing zero byte, and a RAR 4 part whose last data runs past the file (RAR wrote no end block before 3.0,
so a cut right between two of its files stays unseen). Every other format says up front, or at its end, what it holds,
and doesn't open. Tests: `ends_early_test.rs` cuts each format at every byte.

**A source answers below its size, or fails** (`ArchiveByteSource::read_at`'s contract). A `0` means end of file, so
`LocalFileSource` turns a `0` below the size it opened at into a `SourceCameUpShort` error: the file shrank under the
reader, or a cloud provider didn't deliver its bytes (getcmdr/cmdr#1934). Passed up as a `0`, every decoder would have
read it as the archive ending early, `Corrupt`, "damaged"; as an error it's an input fault, so the tap above passes it
as `Io` in every format. A file that IS short when opened still reads as `Corrupt`: its own size says it ends there.
`ArchiveError::Io` keeps the OS's `raw_os_error`, which `to_volume_error` carries onto `VolumeError::IoError`, so the
listing and the viewer classify it (a timeout retries). Tests: `multiformat_test.rs` § "A local file that comes up
short".

**Encryption** isn't in `rc_zip::Error` — we detect it ourselves from general-purpose flag bit 0 or the AE-x marker
method. Browsing an encrypted archive always works (names live in the central directory). Extraction is covered below.

## Decryption (zip): a `zip`-crate seam alongside rc-zip

rc-zip parses the index but does NOT decrypt, so an encrypted entry's bytes are read through the `zip` crate (zip2)
instead — `zip.rs`'s `run_decrypt_producer` opens a `ZipArchive` over the same `SourceReader` and calls
`by_index_decrypt` on the entry at the same local header offset. Two crates, one archive: rc-zip stays the index/tree
authority, the `zip` crate is the per-entry decrypt engine. (7z decryption is threaded through `sevenz-rust2` instead —
see below.)

- **Decrypt by LOCAL HEADER OFFSET, never by ordinal or name.** `run_decrypt_producer` finds the `zip`-crate index whose
  `header_start()` equals rc-zip's `header_offset` (`zip_crate_index_at`, a metadata scan with no I/O). Gotcha: the
  ordinals do NOT align. The `zip` crate keys entries by raw name in an `IndexMap` and folds a duplicate into the
  earlier one's slot (the later twin's data wins, matching the tree's "later duplicate wins"), so every index after a
  duplicate is one short of rc-zip's. Decrypting by ordinal then opened the NEXT entry, which passed its own CRC and
  landed under the wrong name (#526). A name would miss on cross-crate decoding drift. An offset the `zip` crate lacks
  is refused as `Unsupported`, never answered with a neighbor. Pinned by
  `archive_test::zip_crate_ordinals_align_with_rc_zip` (distinct per-entry content, an early duplicate name) for
  ZipCrypto and `winzip_aes_mixed_archive_decrypts_each_entry_as_itself` for AES.
- **Both zip encryption kinds decrypt through this one path.** Legacy PKWARE ZipCrypto (macOS Archive Utility /
  `zip -e`) and WinZip AES (the `Method::Aex` marker; `7z -mem=AES256`, recent WinZip) share `by_index_decrypt` — the
  `zip` crate picks the cipher from the entry's own metadata. `aes-crypto` is enabled; `aes 0.9.1` (stable) unifies with
  `smb2`'s SMB3 AEAD stack (the pre-release pin that once forced deferral is gone). `open_read` routes any encrypted
  entry (flag bit 0 or AE-x) through the decrypt producer.
- **Wrong-password detection differs by cipher.** WinZip AES carries a 2-byte password-verification value, so a wrong
  password fails at open (`by_index_decrypt` → `ZipError::InvalidPassword` → `WrongPassword`, deterministic). ZipCrypto
  checks a single byte at open, so ~1/256 of wrong passwords slip through and surface LATE as an end-of-stream CRC
  mismatch: `io::ErrorKind::InvalidData`, which `pump_decrypt` maps to `WrongPassword` by the io KIND (not the message);
  the same late path also catches an AES HMAC failure. No password on an encrypted entry ⇒ `Encrypted` (the
  needs-password signal). The `ArchiveError → VolumeError` mapping (both to typed
  `NeedsPassword { container: Archive, wrong_attempt }`) lives in `../../DETAILS.md`.
- **The decrypt path decodes only the methods the `zip` crate is built with**: stored, deflate, deflate64, PPMd, and xz
  (all pure Rust; no zstd: the `zip` crate's is the C libzstd, which never ships). Its xz has no dictionary cap
  (`XzReader::new`), but the window grows with the output, so an encrypted entry's memory follows what it decodes to. It
  reports any other method as an `Unsupported`-kind io error, which `map_decrypt_io_err` maps to `Unsupported` by the io
  KIND, so an encrypted zstd entry is a typed "can't read this method", never an `Io` fault
  (`encrypted_entry_of_a_method_the_decrypt_path_lacks_is_unsupported`).

## Filename encoding

The index keys on text, so every parser decodes its names before the sanitizer and the tree see them. LZH and cabinets
have their own rules (§ "LZH", § "Cabinets").

**Zip**: rc-zip owns this. A name flagged UTF-8 (bit 11) is UTF-8, by itself (our patch, `vendor/rc-zip/CMDR-PATCH.md`:
an edit writes such a name beside legacy ones). The unflagged names share one encoding, found across all of them: UTF-8,
Shift-JIS, or CP437 (chardetng heuristic + a CP437 suspicious-byte check). We consume the decoded `entry.name` directly.
`non_utf8_name_is_decoded_best_effort` pins that a high-byte, non-UTF-8-flagged name decodes without erroring and
preserves its ASCII parts.

**Tar and cabinet**: neither says which encoding its names are in (a cabinet at most says "UTF-8", § "Cabinets"). In a
tar, a name that's valid UTF-8 stays exactly as it is. The rest share one encoding, chosen once the parser has seen
every name (`name_decode.rs`, for both formats):

1. Shift_JIS if every one of them decodes cleanly and at least one holds a character Latin-1 can't explain
   (`ByteEncoding::plainly_shared_by`).
2. Else a Cyrillic (windows-1251, KOI8, IBM866, ISO-8859-5), Chinese (GBK, Big5), Korean, or EUC-JP encoding the names
   are recognized in (`name_detect.rs`).
3. Else Windows-1252. So `a\xE9` and `a\xE8` list as `aé` and `aè`, each with its own bytes.

- **Only the names that aren't UTF-8 vote**, so one Latin-1 name never turns an archive's UTF-8 names into mojibake.
- **Why decode rather than keep the raw bytes**: macOS disks refuse a name that isn't UTF-8, so such a file would list
  but couldn't be extracted.
- The scan still has to spot a folder's trailing `/` and a `._` sidecar as it passes, before the encoding is known. It
  checks a lossy stand-in, which keeps every ASCII byte in place; neither `/` nor `.` is ever a trail byte in the
  encodings above.
- **Why clean Shift_JIS isn't enough here, as it is for LZH**: an accented byte with a letter after it usually is clean
  Shift_JIS, so `bokm\xE5l` would read as `bokm虱`, a letter short. All four GNU aspell 0.50 dictionaries found with a
  name that isn't UTF-8 (`es`, `is`, `nb`, `pt`) hold exactly one, and all four read wrong on that rule (verified
  2026-12-23 on the tarballs from ftp.gnu.org). LZH was above all the Japanese archiver; a tar has no such tie.
- **Why `chardetng`'s answer isn't enough on its own**: a wrong guess is what an extract writes to disk, and on a few
  short names it guesses `雝` for `ñu`, `鲧琰` for `öççü`, and windows-1251 for `ñáñigo`. So `name_detect.rs` takes its
  answer only when all of these hold (#2216):
  - The names hold six different characters outside ASCII in that encoding (twelve for ISO-8859-5): two or three names,
    or one long one. Decision/Why: with fewer the encodings can't be told apart, and the detector's word gives a lone
    `歌曲` (GBK) as `멱혓`, `音楽` (EUC-JP) as `不弛`, and `각색` (EUC-KR) as `唖事`. A real-looking wrong name is what
    an extract writes and nobody questions, while gibberish shows it's wrong and can still be turned back. The price: a
    lone short name that the detector would get right (`照片`, `Фото`) stays gibberish.
  - It's one of the encodings above. Taking every answer turns `Tromsø` into `Tromsų` and `Þingvellir` into
    `Ţingvellir`.
  - One name holds four or more non-ASCII bytes in a row that no Western word or name has: not one language's accents
    (`öççü`), not only signs (`½¼¾±`), and not accents in code page order (`àáâãäåæç`, as test files are named).
  - No name holds one language's accents next to an ASCII letter (`Tromsø`), so a tar of mixed encodings keeps the names
    that read right.
  - Every name decodes cleanly, so none lists with U+FFFD.
- **Measured** with `chardetng` 0.1.17 on 2026-12-23. No Western name is lost to the detector: 4.9 million words alone,
  and 4.2 million tars of one to ten made-up names (words of 32 languages in Latin letters, from `wordfreq` 3.1.1 and
  Ubuntu 24.04's word lists: one language a tar, or several in one name), all that read right without it still do. How
  often a tar of names in one encoding reads right, and in brackets how often most of its names look real and are wrong,
  because they read as Japanese, as another recognized encoding, or as UTF-8 by accident (40,000 tars each, words from
  `wordfreq` and `jieba`); the rest is gibberish:

  | Encoding                | 1 name     | 2 names      | 4 names      | 10 names |
  | ----------------------- | ---------- | ------------ | ------------ | -------- |
  | windows-1251, Russian   | 80% (0.7%) | 98.7% (0.2%) | 99.9% (0%)   | 99.9%    |
  | windows-1251, Ukrainian | 80% (0.5%) | 98.7% (0.2%) | 99.4% (0%)   | 98.3%    |
  | KOI8-R, Russian         | 78% (2.3%) | 98.4% (0.9%) | 99.9% (0%)   | 99.9%    |
  | IBM866, Russian         | 73% (13%)  | 95% (4.5%)   | 99.7% (0.3%) | 100%     |
  | ISO-8859-5, Russian     | 31% (0.4%) | 83% (0.1%)   | 99.9% (0%)   | 99.9%    |
  | EUC-KR, Korean          | 21% (0.8%) | 76% (0.5%)   | 99.9% (0%)   | 100%     |
  | GBK, simplified Chinese | 18% (4.2%) | 67% (3.8%)   | 98.2% (1.4%) | 100%     |
  | Big5, Chinese           | 14% (0.2%) | 56% (0.1%)   | 91% (0%)     | 99.8%    |
  | EUC-JP, Japanese        | 30% (1.3%) | 80% (1.6%)   | 99.7% (0.2%) | 100%     |
  | windows-1253, Greek     | 0% (4.2%)  | 0% (1.5%)    | 0% (0%)      | 0%       |

- **Known limits of the choice**:
  - In a tar that mixes encodings, a Western name of nothing but accents or signs next to its ASCII letters can pass for
    a name in the other encoding (`Ó.txt`, `étés.txt`): under one in a thousand made-up tars of one to ten such foreign
    names and one Western one, none with three Western ones.
  - A tar whose only Japanese names are half-width katakana or rarer kanji reads as Windows-1252, and a Windows-1252
    curly quote before a letter (`Don\x92t`) can still read as Shift_JIS.
  - The Shift_JIS check runs first, so names that use bytes `81` to `9F` can read as Japanese when they all happen to be
    clean Shift_JIS: rarer GBK characters, or DOS Cyrillic capitals (about a quarter of capitalized Russian words in
    IBM866 when alone, under 1% of tars of four, none of ten).
  - One or two names can still be taken for the wrong one of the recognized encodings, and so can Greek ones: the
    brackets in the table. From four names on it's under 2% of tars, from ten on hardly any.
  - In a cabinet or a tar whose path mixes encodings (a Latin-1 folder holding files with UTF-8 names), the whole path
    reads in the shared one.
  - Names in any other encoding (Polish, Hungarian, Turkish, Greek, and Vietnamese code pages) read as Windows-1252.
  - A short EUC-JP name can be valid UTF-8, and stays that: `表` is `C9 BD`, also `ɽ`.
- **Two files never share a row** (`name_decode::keep_apart`). Decoding can give two names one path: a raw `\xE9` beside
  a UTF-8 `é`, or the two spellings Shift_JIS, GBK, Big5, and EUC-JP have for some characters (`€` is `80` and `A2 E3`
  in GBK; windows-1252, the Cyrillic encodings, and EUC-KR have none, checked over every byte sequence of `encoding_rs`
  0.8.44, 2026-12-23). The tree keeps one row per path, so the other file would vanish from the listing and from an
  extract. It's numbered instead (`é (1).txt`). A name that was text already keeps its own, unless a decoded folder has
  its path. The same bytes twice stay one row: that's a tar holding two versions of a file. Folders that decode alike
  merge, which loses nothing. It costs nothing in an archive whose names are all UTF-8, and it holds hashes, not paths,
  up to the tree's own node cap.
- **Decoding never makes a separator**: where a name reads cleanly, no character that takes a non-ASCII byte is an ASCII
  one in any of these encodings (same check). The sanitizer sees the decoded name either way, so a `\` or a `..` in it
  is judged as text.

## Entry times (zip): a DOS-only time is the writer's wall clock (`zip_times.rs`)

A zip entry's MS-DOS date-and-time field has no zone, and every tool that writes one alone (Windows Explorer, macOS
Archive Utility, most DOS-era zippers) writes the local wall clock; `unzip -l` and Finder show it that way. So a
DOS-only entry lists as that wall clock in the READER's local zone. An entry with a timestamp extra field (Info-ZIP `UT`
`0x5455`, NTFS `0x000a`, PKWARE Unix `0x000d`) records the exact UTC second, and we take rc-zip's reading of it
unchanged. Cmdr's own writer writes both (`../mutation/DETAILS.md`), so its archives list the same in any zone.

- **Why a second walk**: rc-zip reads a DOS-only entry as UTC and its `Entry` doesn't say which source a time came from
  (verified on `rc-zip` 5.4.1, `Entry::set_extra_field`, 2026-10-01). `zip_times::dos_only_wall_clocks` re-reads the
  central directory by hand for each record's DOS field and extra-field tags. The `zip` crate can't stand in: its
  per-entry accessors seek each local header. rc-zip's own parsers would need `winnow` 0.5 as a direct dependency.
- **It's a cross-check, never a second authority**: it finds the directory the way rc-zip does (EOCD, then the zip64
  record its locator points at), and it must agree with rc-zip's parse record for record (signature and CRC-32 in
  order). Any surprise answers `None` and every entry keeps rc-zip's time, logged at debug.
- **Cost**: one more pass over the directory bytes. On a remote source the `TailCachedSource` window usually holds the
  whole directory, so it's no extra round trip; a directory bigger than the window is read twice.
- **Accepted shift**: an archive an older Cmdr wrote (UTC DOS field, no `UT`) now lists hours off by the reader's
  offset. David's call (#340): correct for every other tool's archives beats compatible with a short-lived writer bug.
- **DST edges**: an ambiguous wall clock takes the earlier instant. A skipped one takes the offset in force at the
  instant whose UTC reading equals the wall clock, which is the post-jump offset east of UTC and the pre-jump one west
  of it, so neither jiff's `compatible` nor its `earlier` is the rule; `wall_clock_to_unix` computes it literally.
- Tests: `zip_times_test.rs` reads with a fixed UTC+2 zone and POSIX CET and US Eastern rules (`zip::parse_in`,
  `wall_clock_to_unix`), so they don't depend on the machine's.

## Index cache (`ArchiveIndexCache`)

A plain content cache keyed by the path and the file's `FileStamp`: size, mtime, and for a local file when its record
last changed (`st_ctime`, `ChangeTime` on Windows); hits are a cheap `Arc` clone. Any external edit changes one of them,
so it's a natural miss and re-parse, with no explicit invalidation. **Why the record's date**: a sync or a download can
swap in a file with the old one's size and mtime, and a disk image's checksum verdict lives with its index, so the new
file would pass as checked. A reader that has the file open asks `index_for_opened`, whose key is the OPEN file's stamp,
❌ never a second look by path: another file may have the name by then. `index_for_local` is **blocking** (stats the
file, parses on a miss); call it from `spawn_blocking`. No eviction policy here — the volume layer owns archive lifetime
(refcount + LRU) and can `clear()` on teardown. A multi-volume RAR's later parts aren't in the key: the index records
each as parsed (`PartStamp`), and a lookup re-opens and compares them, a remote listing excepted (`rar/DETAILS.md` §
"Multi-volume sets").

## tar, 7z, and RAR (read-only, multi-format core)

The read core serves every format behind ONE tree + query surface (RAR's own notes: `rar/DETAILS.md`). Only parsing and
the per-entry read handle differ; the Zip Slip sanitizer (`name.rs`), the synthetic-tree builder and DoS caps
(`index.rs`), the byte-source seam (`source.rs`), the cache, and `ArchiveEntryReader` are all format-agnostic.

**The generic seam.** Each format's `parse` produces a `Vec<(RawEntry, H)>` — a format-neutral `RawEntry`
(name/is_dir/is_symlink/size/mtime/encrypted) plus a per-format read handle `H`. `index::build_index<H>` runs the SAME
sanitize + `build_tree` + prune over any `H`, returning a `BuiltIndex<H>` the format wraps into an `EntryStore` variant.
`ArchiveIndex::open_read` looks the node up (dir → `IsADirectory`), then dispatches to the store. So a new format is a
new `parse` + producer + `EntryStore` arm; the tree, safety, and caps come for free. `ArchiveVolume` holds the
`ArchiveFormat` (decided from the path at resolve time) and threads it into every parse. ❗ The compiler flags the
exhaustive `ArchiveFormat` and `EntryStore` matches, but not the LISTS a new variant must join: the `archive_index` fuzz
target's `FORMATS` (append only, `fuzz/DETAILS.md`), `every_label_round_trips_through_format_for_name`, and the FE
suffix arrays in `archive-paths.ts` (a parity test catches those).

**Layering: nothing points back at `index`.** `raw.rs` is the parser contract (`RawEntry`, the tree's caps) that the
parsers and the index share; it builds only on `name.rs` and `error.rs`. `EntryStore` (`index/entry_store.rs`) is the
ONLY per-format dispatcher: it opens an entry reader and, in `spawn_subtree_extract`, picks the one-pass producer, so
`extract.rs` stays a format-free channel plus consumer. `sidecars.rs` never sees the store: `ArchiveIndex::read_sidecar`
checks the claimed size (`LazySidecar::claimed_size_fits`), opens the entry, and hands the reader to
`LazySidecar::read_capped`, which bounds the decoder's actual output. So
`index → {raw, sidecars, extract, zip, tar, sevenz, compressed, lha, cab, rar}`, each parser → `{raw, extract}`, and
`sidecars → raw`. Inside `index/`, `tree.rs` and `entry_store.rs` don't know `ArchiveIndex` either: it builds on both.
Why: `index.rs` used to be the vocabulary floor AND the dispatcher, so these five modules sat in one `module-cycles`
tangle (#421). A parser or `sidecars` importing from `index` re-welds it.

**Format detection (`format.rs`).** `format_for_name` is the single source of truth (both
`has_supported_archive_extension` and the FE mirror defer to it), except for a suffix the person ADDED in Settings,
which names no format: `decode_head` (the real decoders over an in-memory prefix) lets `../detect.rs` tell a compressed
tar from one compressed file by its bytes (`../../DETAILS.md` § "Archive extensions the person added"). It matches by
NAME SUFFIX, longest-first, so `.tar.gz` is a gzip tar (not the `.tar` its substring suggests, nor a single compressed
file named `x.tar`); a bare `.gz` is a single compressed file (§ "Single compressed files"). Every codec a single file
has also wraps a tar (`TarCodec`: gzip, bzip2, xz, zstd, LZ4, brotli, `compress`), each with its short aliases, plus
`.taz` (`TarCodec::GzipOrLzw`).

- **Decision: an alias is in only when a mainstream tool reads it the same way.** The aliases come from bsdtar's
  `tar/creation_set.c` (`.tgz`, `.tbz`/`.tbz2`, `.txz`, `.tzst`, `.tZ`) and 7-Zip's handler registrations (`.tlz4` and
  `.tbr` from the 7-Zip-zstd fork), verified 2026-11-28 against both sources' main branches. `.tz` is `.tZ` lowercased.
- **Decision: `.taz` routes by name and its stream's magic picks gzip (`1f 8b`) or `compress` (`1f 9d`).** bsdtar reads
  it as gzip (and `.taZ` as `compress`), 7-Zip as `compress`, and the match is case-insensitive, so either kind exists
  in the wild. `TarCodec::compressions` lists both; the boundary confirm accepts either magic, and `open_tar_decoder`
  peeks the same bytes with the same predicate (`boundary::bytes_match_compression_magic`) to pick the decoder. Why at
  decode, not by threading a confirmed format out of the confirm: every route (pane routing, the copy planner, the
  editor, inspect) asks `format_for_name`, and both kinds are the same sequential, byte-named class, so nothing upstream
  of the decoder needs to know which.

The boundary detector (`../boundary.rs`) then confirms with per-format magic (`bytes_match_archive_magic`; a compressed
tar takes its compression's check, the same one a single file takes): zip `PK`, gzip `1f 8b`, bzip2 `BZh`, xz
`fd 37 7a 58 5a 00`, zstd `28 b5 2f fd`, LZ4 frame `04 22 4d 18`, Unix `compress` `1f 9d`, 7z `37 7a bc af 27 1c`, an
LZH's method id (`-lh5-`) at offset 2 with its level's size field plausible (`lha_header::starts_an_lha_header`), a
cabinet's `MSCF` with its zero `reserved1` and major version 1 (`cab_header::starts_a_cab_header`), RAR 5
`52 61 72 21 1a 07 01 00` or RAR 4 `52 61 72 21 1a 07 00` (RAR 1.4's `RE~^` is not read), and — the one that isn't at
offset 0 — a plain tar's `ustar` at offset 257, so the confirm reads a 512-byte prefix (`ARCHIVE_MAGIC_PREFIX_LEN`).
Brotli has no signature, so its confirm DECODES that prefix and accepts it unless the decoder calls the bytes invalid
(running out of input is fine), capped at 64 KiB of output; a mislabeled `.br` fails within a few bytes.

**Codecs — all pure-Rust, all pull-model `Read`, bounded memory (`format.rs::open_decoder`, which a compressed tar
reaches through `open_tar_decoder`).** gzip → `flate2` (`miniz_oxide`), bzip2 → `bzip2` (pure `libbz2-rs-sys` default,
no C libbz2), xz → `lzma-rust2`'s `XzReader` (the pure streaming `.xz` reader `lzma-rs` lacks), zstd → `ruzstd`'s
`FrameDecoder` driven by `ZstdFrames`, LZ4 → `lz4rip`'s frame decoder, brotli → `brotli-decompressor`, `.Z` →
`compcol`'s LZW (only its `lzw` feature). Each reads a concatenation whole, as its CLI does (`gzip -c a b`, xz streams,
LZ4 frames); `ruzstd`'s own `StreamingDecoder` stops at its first frame, which is why `ZstdFrames` exists (it also skips
skippable frames and checks each frame's content checksum). tar parsing/streaming rides the `tar` crate over a
`SourceReader` (a `Read`+`Seek` cursor on the byte source); 7z uses `sevenz-rust2`'s `ArchiveReader` (needs
`Read`+`Seek`, hence `SourceReader`). LZMA/LZMA2 (the common 7z codec) is built into `sevenz-rust2`;
`bzip2`/`deflate`/`ppmd` are feature-enabled.

**7z decryption (`aes256` on).** A per-archive password threads through `sevenz.rs`'s `parse` AND every re-open
(`SevenZStore::open_read` → `stream_entry`, `stream_subtree`) — each takes `Option<&str>` and builds a `Password` (empty
⇒ plaintext). Two shapes: CONTENT-encrypted (`7z -mhe=off`) has a plaintext header, so `parse` (browsing) works with no
password and only extraction needs one; HEADER-encrypted (`7z -mhe=on`) encrypts the metadata, so `parse` itself needs
the password. `map_sevenz_err` types the crate's signals: `PasswordRequired` ⇒ `Encrypted` (the prompt), an unknown
coder ⇒ `Unsupported`, structural faults ⇒ `Corrupt`. Wrong-password is the subtle case: 7z AES has NO password verifier
(unlike zip AES), so a wrong password decrypts to garbage that first fails a downstream integrity check
(`ChecksumVerificationFailed`, mid-stream wrapped in `io::Error::other`), or, in the coder chain `7z a -p` really makes
(LZMA2 under AES), the LZMA2 decoder's bare io error on the garbage: `InvalidInput` or `InvalidData` (a bad control
byte, chunk, or range coder), or `UnexpectedEof` (a chunk header claiming more than the stream holds) (read in
`lzma-rust2` 0.26.1, 2026-12-25). Under a supplied password, on the DECODE stream only (`garbage_after_decrypt`: the
header at the archive's end already parsed, so the pack bytes are there), those kinds, typed, are `WrongPassword` too.
The setup and header-parse path reclassifies only the first two (`is_garbage`): a short read there is the byte source's
own (truncated, dropped). `map_sevenz_err_pw` / `map_stream_err` recover the wrapped TYPED error (`io::Error::downcast`,
never a message match) and — because a password WAS supplied — type it `WrongPassword` rather than `Corrupt`; the pump
helpers (`reader.rs`) take an io-error classifier so tar keeps plain `ArchiveError::from` while 7z gets this
password-aware mapping. Pinned by `multiformat_test`'s `sevenz_*_encrypted_*` cases (content + header, right/wrong/no
password, plus a solid-block subtree extract) and by the volume-layer `header_encrypted_7z_*` tests. (Verified on
sevenz-rust2 0.21.2, `aes256` on, against writer-built AES fixtures.)

**RAR decryption** has the same two shapes (content-encrypted `rar -p` lists without a password, header-encrypted
`rar -hp` needs it to parse) and the same typed signals, decrypted by our own `rar/crypto.rs`: `rar/DETAILS.md` §
"Encryption".

**Access class — the sequential trap (`ArchiveFormat::is_sequential`, `Volume::extraction_is_sequential`).** A plain
`.tar` is RANDOM-access: `TarStore` records each member's data offset, so `open_read` seeks and streams the member's
exact bytes (no decompression); a zip or LZH member is one byte range a read seeks to and decodes alone. A COMPRESSED
tar, 7z, a cabinet (§ "Cabinets"), and a single compressed file (§ "Single compressed files") are SEQUENTIAL: there's no
random access into the decoded stream.

- **tar (compressed):** `open_read` prefix-decodes the whole stream from the start, matching the member by its data
  offset in the decoded stream (`TarMember::data_offset`, unique per member, so the later of two same-named members, the
  one the tree keeps, is served, never the first a name match would find; the one-pass producer matches the same way),
  and streams the target — O(prefix) per entry, bounded memory (data before the target is decoded and discarded). A
  member's size is the one `TarInput` settled on (§ "What a tar's headers say").
- **7z:** the header (metadata, at the file end like zip's CD) builds the index with NO decompression. `open_read`
  drives `for_each_entries_with_decision`; inside a SOLID block the entries share one decode stream, so an earlier entry
  must be fully CONSUMED (read and dropped) to advance the decoder to the target — skipping without reading desyncs it
  into a checksum failure. Reaching the target streams it, then returns `EntryDecision::Stop`. ❗ Never `SkipBlock` (or
  `for_each_entries`' `false`, which means the same): it abandons only the current block and goes on decoding every
  later one (verified on sevenz-rust2 0.25.0 by reading `for_each_entries_with_decision_impl`, 2026-11-28). Both
  producers find their entries by INDEX in the 7z's entry list (the handle `SevenZStore` keeps per path, so the later of
  two same-named entries, as the tree keeps it), matched in the callback by the entry's address
  (`sevenz::entry_address`); a name match would serve the first duplicate.

**One-pass subtree extract (`extract.rs`).** A per-entry `open_read` re-decodes the prefix, so extracting a whole
subtree file-by-file would be O(n²). `ArchiveIndex::open_members_extract(roots, source)` (any mix of files and folders;
`open_subtree_extract` is its one-root case) decodes the stream ONCE instead: a `spawn_blocking` producer
(`tar::stream_pass` / `sevenz::stream_subtree` / `cab::stream_subtree`, one decode per folder /
`rar/read.rs::stream_subtree`, one per solid group) drives a single decoder and, for each wanted FILE member in ARCHIVE
order, emits a header frame, its data chunks, and an end frame through one bounded channel. The consumer
(`SubtreeExtractReader`) pulls members with `next_member()` and drains each with `next_chunk()`. Details that make it
correct and bounded:

- **A member ends on its END frame, sent after its integrity check passed** (`SubtreeTx::send_end`; a failed check sends
  the error instead). ❌ Never on the next header, and ❌ never by stopping at the declared size: a checksum's verdict
  can come after the last byte (7z's CRC on the read that finds the end), and stopping early would drop it. Ending on
  the next header made the last write wait for the decoder to reach the next WANTED member, and pinned an error from a
  member dropped in between on the finished file before it (the copy reported that file failed though its bytes were
  fine). Now that error is the extract's: the next `next_member` returns it. The reader also holds each member to its
  declared size (a chunk past it, an end short of it, or a header or close before the end are `Corrupt`). Pinned by
  `rar/solid_test.rs::a_damaged_member_dropped_between_two_wanted_ones_fails_the_extract_not_the_file_before_it` and
  `cmdr-operations`'
  `copy_sequential_batch_tests.rs::a_damaged_member_between_two_selected_files_fails_only_the_file_after_it`.

- **Moving past a member unread releases it; every dropped chunk pulses.** `SubtreeExtractReader::advance` (what
  `next_member` loops, and what `cmdr_fs::volume::SequentialExtract::step` maps) stores the member's number in a shared
  counter before it drains, so the producer's next `send_chunk` refuses and `SubtreeTx::delivery` says `Released`: a RAR
  entry outside a solid group then stops reading (the next run seeks), and every other shape decodes its rest and drops
  it (a compressed tar, a 7z, a cab folder, a solid RAR group with a wanted member after it). Each dropped chunk, there
  and for members nobody asked for, sends a `Pulse` frame, which the consumer sees as `ExtractStep::Draining`: the copy
  engine stops or parks on each (`land_members`, `SequentialBatch::take`), so a drain is interruptible within a chunk,
  and a parked consumer parks the producer. A decoder that hands out nothing pulses nothing either, so a stop also races
  the wait itself, by dropping it (`cmdr-operations`' `stoppable_extract.rs`). The price: through members nobody wants
  the producer runs at most the channel's depth ahead. Why: a file skipped on a conflict in a multi-file F5 used to be
  fully decoded and drained, even where a seek would do, with no cancel point in the drain. Pinned by
  `rar/solid_test.rs::a_member_passed_unread_outside_a_solid_group_is_seeked_past` and
  `::a_solid_prefix_drains_one_step_per_chunk`,
  `multiformat_test.rs::one_pass_7z_member_let_go_mid_read_still_serves_the_next`, and in `cmdr-operations`
  `copy_sequential_batch_tests.rs::a_file_skipped_on_a_conflict_is_seeked_past_not_decoded` and
  `sequential_batch_tests.rs::a_cancel_during_a_solid_drain_stops_within_a_chunk`.
- **Exact lengths only.** A one-pass write declares each member's length before its bytes, so a request naming a file
  the tree can't size (a RAR entry of unknown size, a `.gz`'s one file) fails `Unsupported` before any producer runs
  (`SubtreeExtractReader::failed`), ❌ never skipping it; such a file reads alone through `open_read`.
- **Files only, never directories.** The wanted set is computed from the parsed tree (files under the roots, each as the
  `SubtreeMember` the producer sends: its tree size, so it matches `scan_for_copy` totals, and its tree date, so an
  extracted file keeps it). Directories — synthetic ones with no archive entry, and empty explicit ones — carry no
  bytes, so the copy engine creates the destination folders from the tree and reserves the one decode pass for
  byte-carrying entries (see the copy planner in `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "One-pass
  sequential extract").
- **Early stop.** `stream_subtree` removes each delivered path from `wanted` and returns the moment it empties, so a
  subtree near the front of a large archive doesn't decode the tail. A not-wanted entry is still read through the one
  decoder and dropped (`reader::discard`) — the honest single-pass cost of reaching later members — except a RAR entry
  outside a solid group, which the producer seeks past (`rar/DETAILS.md` § "Solid groups").
- **Bounded memory + drop-cancel.** Same channel discipline as `ArchiveEntryReader`: `pump_chunks` bounds each chunk to
  `CHUNK_SIZE` and the channel to `CHANNEL_CAPACITY`, so peak memory is independent of the subtree size; dropping the
  reader closes the channel and the producer's next `send` fails, stopping the decode. While it drops unwanted data it
  pulses per chunk (above), and a failed pulse is the same stop.
- **Random-access formats yield nothing.** A zip, plain-tar, or LZH store has no producer, nor has a single compressed
  file's (the planner never routes them here: it gates on `Volume::extraction_is_sequential`), so `spawn` drops the sink
  and the stream is empty.

**Remote (SMB/MTP).** tar/7z fall out of the remote seams naturally: `SourceReader` reads over any `ArchiveByteSource`,
including the parent-backed `VolumeByteSource`, so a remote tar/7z browses and extracts through the parent's ranged
reads with no new code. A compressed-tar index parse streams the whole file once, in the source's growing windows; a 7z
header parse benefits from `TailCachedSource`. The plain-tar random-access path issues one backend read per member read
(more for a member past one window).

## Single compressed files (`compressed.rs`)

A bare `notes.txt.gz` (or `.bz2`, `.xz`, `.zst`, `.lz4`, `.br`, `.Z`) is `ArchiveFormat::Compressed`: a read-only folder
holding the one decompressed file, the way 7-Zip and Total Commander show it. Its "index" is what the stream records
about its file, read without decoding, and the one entry still passes `sanitize_entry_name` and `build_tree`. The outer
file's name and date come in as `OuterFile` (`ArchiveIndex::parse_named`; the cache passes them on every parse), because
the bytes alone can't name the file. Sequential like a compressed tar, but with ONE member its `open_read` is already
the single decode a one-pass extract would be, so the store has no one-pass producer and `ArchiveVolume` answers
`extraction_is_sequential` `false`: a copy of the folder takes the per-file pipe, the one path that handles an unknown
length.

- **Decision: the name is gzip's FNAME when it's one clean component, else the outer name minus its suffix**
  (`decompressed_name`: `notes.txt.gz` → `notes.txt`), else the outer name itself. Why FNAME first: it's the file's real
  name when a `.gz` was renamed, and what 7-Zip shows and `gunzip -N` restores. A FNAME holding a `/` or `\` is refused
  outright rather than sanitized into a nested path: gzip strips directories when it writes FNAME, so one that has any
  is hostile or broken. Only gzip records a name. `.tgz`-style aliases are tars, never this.
- **Decision: the date is gzip's MTIME when set (0 means none), else the outer file's**, as `gunzip` and `xz -d` give
  their output the compressed file's date. No format records a mode, so `mode` is `None`.
- **Decision: a size is listed only where the format records one, and promised only where it's exact.** xz: every
  stream's index summed (`lzma_rust2::xz_uncompressed_size`, tail reads only, like `xz --list`), exact for the whole
  file, so the read declares it. zstd and LZ4: the FIRST frame's content size when its header has one (`zstd` writes it
  for a file, `lz4` only with `--content-size`), listed but never declared, since a concatenation (`cat a.zst b.zst`)
  decodes to more. gzip: ISIZE is the LAST member's size mod 2^32, wrong past 4 GiB or for a multi-member file, so it's
  not read at all and the size lists as unknown, the same as bzip2, brotli, and `.Z`, which record none. ❌ Never fill a
  missing size with a guess (ISIZE, compressed size times a ratio): the listing shows `None` as unknown.
- **Decision: a read with no exact size declares `Unknown` and reports its compressed progress; ❌ it never measures.**
  The reader taps its `SourceReader`'s position (`reader.rs::StoredTap`), so `ArchiveEntryReader::stored_progress` says
  how far the decode is through the compressed file, whose size the byte source knows, reaching its total at the clean
  end. The copy engine decodes ONCE into a destination that takes an unknown length and bases the bar and the ETA on
  that progress; only a destination that needs the length before it starts (MTP, a WebDAV server that has shown it does)
  gets a measuring pass, and the engine runs it, with pause, cancel, and progress
  (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A source of unknown length"). Why not here: a measure
  inside the archive ran with the bar at zero, beyond pause, and doubled every copy's decode (and a remote parent's
  reads) whatever the destination. `ArchiveIndex::unknown_length_files` names such a file off the index, for the copy's
  scan.
- **Multi-member gzip, concatenated xz streams, zstd and LZ4 frames all decode whole**, like their CLIs (§ "Codecs").

## What a tar's headers say (`tar_input.rs`, `tar_pax.rs`)

`TarInput` sits between the decoder and the `tar` crate, walks the headers itself, and hands the crate each one with its
size settled. What a tar's metadata means is decided there, once for the index scan and every later walk. It passes on
exactly as many bytes as it reads, so the crate's offsets stay the file's.

- **Pax records are read by the length each one gives, and hidden from the crate** (it gets newlines, which end its
  record list). The crate cuts records at newlines (0.4.47), but a value is any bytes. A long file name with a newline
  lost its `path` record that way and came out under the 100 bytes in its header, over the file really named so; a
  binary xattr value took the `size` record after it along. So the crate's `Entry` knows only header fields and GNU long
  names: ❗ `parse` asks `Member::records` first.
- **The size**: the member's own `size` record (the last one, if it has two), else a global pax header's, else the
  header's. A pax tar puts a size past 8 GiB in the record and leaves 0 (GNU tar) or a cut-off number (bsdtar) in the
  header. A record that is no size, and a binary (base-256) header size past 2^63, fail the whole archive as `Corrupt`:
  nothing says where the next member starts. ❌ Never the header's number in its place: it's 0 there, and when the
  contents start with zeros, 0 reads as an empty file at the archive's end.
- **A record that can't be read** may have said anything about its member, a name or a size included, so the member
  lists with no size and its read fails (`Unreadable::DamagedRecords`). `tar -x` complains and carries on; a listing has
  nowhere to complain.
- **A symlink, device, folder, or pipe has no data**, whatever its size field says (`has_no_data`): old writers left a
  size there, and at its word the member after it is gone.
- **A size field of nothing but NULs is 0**: GNU tar writes its label's so. Any other the crate can't read is damage.
- **GNU tar's label (`V`) is no file, and the rest of a file from another volume (`M`) is unreadable**
  (`Unreadable::Continued`): bsdtar extracts that rest as the file.
- **A name or a link name ends at its first NUL**, wherever it's written. The cut comes before the sanitizer.
- **The magic doesn't matter**: a pax header or a long name counts in a header without the `ustar` magic, and so does
  Solaris's own kind of pax header (`X`), as in `tar -x`. Nor does the version after `ustar`: the crate takes a name's
  folder (its `prefix` field) only from version `00`, so `TarInput` writes that one.

GNU tar 1.35 and bsdtar 3.7.2 (Linux, 2026-12-23) were the oracle, on hand-made tars. They disagree on a global `size`:
GNU tar and POSIX apply it, bsdtar passes over global headers.

## Sparse files in a tar (`tar_sparse.rs`)

`tar -S`, and bsdtar without being asked, store a sparse file (a disk image, a database) without its holes: the pieces
between them end to end, and a map of where each goes. `Stored::sparse` holds the map (`SparseMap`), and `unpacked` puts
the holes back on every route: the direct read of a plain tar, the prefix decode, and the one-pass extract. Read without
it, every byte after the first hole is in the wrong place, with no word about it.

- **Four spellings, all checked against what the tools wrote** (`test-fixtures/tar-sparse/`): GNU tar's own headers
  (type `S`, four pieces in the header and 21 in each block after it), and `GNU.sparse.*` pax records in versions 0.0 (a
  record for each number), 0.1 (one record), and 1.0 (at the start of the data, in decimal lines; what GNU tar's posix
  format and bsdtar write). 0.1 and 1.0 put the file's name in `GNU.sparse.name` and a made-up one in `path`.
- **`TarInput` turns a GNU sparse header into a regular one** whose data starts with the map's other blocks, so all four
  read alike, and the `tar` crate's own sparse reading (0.4.47) never runs: it drops each piece off the front of a list,
  so listing a 5 MB `.tar.gz` with 1.9 million empty ones in a sidecar took over a minute (2026-12-23).
- **A map has to add up, or its file is unreadable** (`Unreadable::DamagedMap`), ❌ never a guess: pieces in order and
  apart, each but the last a whole number of blocks, the last ending where the file does, and their sum what's stored.
  Every writer ends the map at the file's end, with an empty piece if it has to, so a map that lost its tail shows.
- **Sizes**: the listing, the space check, and every limit take the whole size, holes included, since a copy writes the
  zeros. `compressed_size` is what's stored, which is how `extract_archive` tells a bomb by its ratio.
- **`tar_sparse::MAX_SEGMENTS`** (4,000,000 pieces, 64 MB) caps the maps of one archive, `TooLarge` past it. A map with
  more is refused by its count or while it's read, empty pieces included, so it never fills the memory first.
- **star's and Solaris's spellings aren't read, only known** (`SCHILY.realsize`, `SUN.holesdata`, and type `S` without
  GNU's magic): such a file is unreadable. A sidecar (`._x`) stored sparse stays an ordinary file.

## Hard links in a tar (`tar_links.rs`, `tar_input.rs`)

A tar stores a file's data once, under the first of its names; each further name is an entry of type `1` that holds a
link name and no data. `tar_links::resolve` gives every such entry its target's contents at parse, so the listing, a
read, the viewer, search, and a copy all take one answer from the tree. `tar -x` was the oracle for every rule here (GNU
tar 1.35 and bsdtar 3.7.2 on Linux, run on hand-made tars, 2026-12-23):

- **A name means what it meant at that point in the archive.** `resolve` replays the entries in order, as inodes. A
  target a later entry replaces keeps its OLD contents under the link, and the new ones under its own name. A chain ends
  at the file it starts from, and a link to a symlink is that symlink (its row says so, and it copies out as one does).
- **It leads nowhere** when no earlier entry has the name: a missing target, a later one, itself, a folder, a name the
  sanitizer refuses. Then it's `Unreadable::LeadsNowhere`: it lists with no size, and a read is `Corrupt`, which a copy
  words as a damaged entry and pins on the link's path. `None` also routes it to the per-file read in a folder copy,
  whose OPEN fails. ❌ Never size 0: a destination may write an empty file without reading a byte.
- **Names compare in the archive's own bytes, before `decode_names`** (`path_key`): minus their empty and `.` parts, and
  ❌ not as the sanitizer cleans them, since it reads a `\` as a `/` and so makes one of `a\b` and `a/b`. A tool writes
  a file's name and a link to it in the same bytes, and two files whose names decode alike are told apart only there
  (one is numbered `é (1).txt` right after). The link name isn't put to the encoding's vote: the target's own name
  already is.
- **A link may carry data** (POSIX 2001 pax; cpio's habit of storing it with a later name). It becomes the contents of
  every name sharing the file, as bsdtar extracts it. GNU tar ignores such data.
- **A size with no data behind it** is what POSIX 1988 asked writers for. The `tar` crate takes a size at its word and
  would read the members after the link as its data, so `TarInput::link_has_data` looks at what follows: a header means
  no data, a damaged one (the `ustar` magic without the checksum) included, which then fails the archive. What looks
  like the archive's end means the same, unless a pax header went by; then it's data if it holds more than zeros or a
  member follows (`InputState::ends_in_links_zeros`, known only once the scan is through). bsdtar 3.7.2 believes every
  size in a pax tar and so loses the next member, or zeros the file at the archive's end; GNU tar 1.35 believes none.
  Two cases stay undecidable, and read as GNU tar has them: without a pax header, data that starts with 1 KiB of zeros
  is the archive's end, and a link's data that starts with a tar header (the file is a tar itself) is the next members.
- **A link with as much data as its file already has** leaves the file's in place. Honest data is the same, and a size
  that ran into the archive's end would replace it with zeros.
- **Xattrs** come from the target when the link has none (GNU tar records them once; bsdtar repeats them), within the
  same `XattrBudget`. Mode and date are the link entry's own, which both tools copy from the file.
- **Limits.** Each name counts at the full size, in the scan, the space check, and `extract_archive`'s byte limit, since
  each lands as its own file. `compressed_size` is what the archive holds of the target: 0 would make one link to a big
  file look like a bomb by its ratio. Sums saturate.

**In a one-pass extract** the target's bytes pass once, for however many wanted names. `tar_links::passes` plans it
before the decode starts: a file up to `MAX_REPEATED_BYTES` (4 MiB) is held in memory, one at a time, and goes out under
all its wanted names on the spot; for a bigger one, each further name takes another decode, shared with every other big
file's. So the decodes number the most names any ONE big file has in the request, and a folder whose links point outside
it still takes one. Which names are wanted decides the order, so `ArchiveIndex::stream_positions` takes them all at
once.

- **Decision: a further decode, not a spill file.** This core writes nothing to disk, and the names of a big file are
  few in practice. A hostile archive can make each decode long; it can be stopped at every chunk, and each decode still
  hands out more than 4 MiB that counts against the limits.
- **Decision: ❌ no real hard links on disk.** `docs/threat-model.md` rules them out: a later write through one name
  would change the other, on an archive's say.

## Links

A link lists as a link and has no bytes: `open_read` refuses it (`ArchiveError::IsALink`), and the one-pass extract
leaves it out, ❌ never an empty file or a file holding the target. `ArchiveIndex::link_target` answers where it points,
as text and exactly as stored. How a copy makes it, and why that's safe:
`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "An archive's links land last".

| Format | What makes it a link                               | Where its target is                                   |
| ------ | -------------------------------------------------- | ----------------------------------------------------- |
| Zip    | the Unix mode in the external attributes           | the entry's data, read (and decrypted) when asked     |
| 7z     | the Unix mode in the attributes (p7zip's `0x8000`) | the entry's data; all links' in one decode, then held |
| Tar    | the entry's kind                                   | pax `linkpath`, else GNU's long link, else the header |
| RAR 5  | the redirection record, types 1 to 3               | the record                                            |
| RAR 4  | the Unix mode                                      | the entry's stored data                               |
| LZH    | the Unix mode                                      | after the `\|` in its name                            |

- **A tar's hard link to a link is that link** (`tar_links.rs`).
- **A target nobody can use is `Unreadable`**, and the link is left out: an empty one, one with a NUL, one over
  `MAX_LINK_TARGET_BYTES`, one that isn't text, one behind a damaged pax record, an absolute Windows one in a RAR. A
  newline is fine: a target may hold one.
- **A tar's target in an old encoding** is decoded like the archive's names (`name_decode.rs`), since that's how the
  file it points at is called now. With no such name to tell the encoding by, or when two names had to be numbered
  apart, it's unreadable: a guess would land a link that leads nowhere.

## Disk images (`disk_image/`)

A `.dmg` reads as the tree macOS shows on the mounted image: Apple's UDIF container (stored, zlib, bzip2, LZFSE, LZMA,
ADC, or no container at all), an Apple, GUID, or no partition map, and HFS+, HFSX, or APFS inside. An `.iso` reads the
same way (§ "Discs" below), and either name opens either kind. The parsers are the pure-Rust `atlas-*` crates. Why
these, and what real downloads hold: `docs/specs/disk-image-plan.md`; how they compare with macOS file by file, and the
six rules `facts.rs` and `check.rs` implement: `docs/notes/disk-image-proof-2026-12.md`. Each rule has a test in
`rules_test.rs` or `check_test.rs`.

- **One module names the libraries** (Decision): they're weeks old with one author, so `disk_image/` turns everything
  into `RawEntry`, `ArchiveError`, and bytes at its edge, and another library can take their place. The one trait taken
  from them is `BlockSource`, which `bytes.rs` implements.
- **What's in the tree**: a lone volume's items sit at the root; several volumes get a folder each, by the volume's name
  (`Name 2` for a second one). Partitions of other kinds are passed over, and one that claims HFS+ or APFS but can't be
  read fails the image, ❌ never a list with a volume missing. Hidden files show as in other archives, except HFS+'s own
  journal files, which macOS hides from every program. Pipes, sockets, and devices have no bytes to copy and are left
  out.
- **A library call goes through `ImageBytes::call`**: it contains a panic (the image is then `Damaged`), and a read that
  faulted underneath is the answer whatever the library made of it, since some faults come back as a missing attribute.
- **Whose reads they are** (`bytes.rs`): a mounted volume keeps its byte supply for good, but each operation has its own
  source and its own cancel. So an operation binds its source to the thread it decodes on, and every read asks whether
  the operation is still wanted.
- **The check** (`check.rs`): the libraries don't compare checksums, and a wrong byte in a stored or LZFSE chunk comes
  out without a word. So an image on a local disk is unpacked whole and compared with each partition's CRC-32 and the
  master one before the first byte of any file leaves it, once per opened image. A copy asks first, with progress
  (`Volume::check_before_copying_out`, `../../DETAILS.md` § "Disk images: the check before a copy"); a reader that
  didn't ask waits for it in `DiskImageStore::open_read`. Far away (`ArchiveByteSource::is_near` is false) there's no
  check: it would fetch the whole image. An image that records no checksums (`UDRW`, a raw disk) can't be checked
  either. Both answer `ArchiveIndex::goes_unchecked`, and the copy says so.
- **The file under it may change** (`ArchiveByteSource::still_as_opened`): the check keeps no verdict when the image was
  written to meanwhile, and a file's last bytes go out only while the image is as it was opened. Both answer a fault of
  the source, which a Retry reads afresh. Another file under the image's name is another index (§ "Index cache").
- **Sizes**: a file whose stream isn't as long as its listed size is `Damaged`, ❌ never short.
- **Discs** (`disc.rs`): ISO 9660 and UDF. Where a disc has both, UDF is read (a Windows installer's ISO 9660 side holds
  a note and nothing else), and Joliet's or Rock Ridge's long names go before the short ones. What the libraries get
  wrong is listed at the top of the file, each point with a test in `disc_test.rs`.
  - Decision: a bare file with a disc's descriptors is a disc, whatever partition map or HFS+ it has besides (a Linux
    installer has a map for USB sticks). In a UDIF container it's HFS+ or APFS first, and a disc only without those.
  - Two items of one name are legal on a disc, so the second is `name 2`. On HFS+ and APFS they mean damage.
  - No format-wide checksum exists, so nothing is checked and, as with a tar, a copy ❌ doesn't say so
    (`DiskImageStore::goes_unchecked`).
  - A file squeezed by `mkzftree` (zisofs), stored sparse, or interleaved is listed without a size and its read is
    `Unsupported`, ❌ never the raw bytes. A resource fork (an "associated file") isn't listed: macOS shows it as an
    attribute, we don't carry it.
  - A link on a UDF disc from `hdiutil` has no target anywhere; macOS can't read it either (`LinkTarget::Unreadable`).
  - Listing may read 16 GiB at most, so a small disc whose folders all claim one long run of bytes ends as `TooLarge`.
- **Limits**, all held before or while the library reads: 8 MiB of property list (`atlas-dmg` allows 256 MiB, and hunts
  for a trailer through 512 MiB when the last 512 bytes hold none, which `container.rs` refuses first), 32 MiB a chunk,
  256 volumes, a set of visited folders per volume (one in two places is `Unsupported`, which is where a loop ends), the
  shared depth, path, and node caps (pipes, sockets, and devices count too), 64 MiB and 4,096 attributes an item.
- **A tree without an end** (`disk.rs`): the libraries walk a B-tree's leaves without a limit, so an HFS+ leaf chain in
  a ring goes round for good, and APFS branches that share leaves multiply one small tree into billions of visits. Every
  read of the unpacked disk therefore asks `ImageBytes::still_wanted`, where a chunk already unpacked reads nothing of
  the file, and an APFS root that claims more than `MAX_NODES` nodes is `TooLarge` before the walk. An HFS+ ring is
  ended only by the person leaving. `endless_test.rs` builds both.
- **What isn't read**: an encrypted image or volume (`Encrypted`); a sparse image, a sparse bundle, ASIF, another
  filesystem, or a chunk packed in a way the libraries don't know (`Unsupported`); a mismatch, an impossible name, or
  two items of one name (`Damaged`). These are `cmdr_fs::volume::DiskImageFault`, one text each.
- **Tests**: `images.rs` holds three small `hdiutil` images, a UDIF writer whose every field a test can get wrong, and a
  volume that answers whatever a test tells it to (`hostile_test.rs`). Fresh images in every packing, with a signed app
  that has to pass `codesign`, and fresh discs:
  `crates/cmdr-operations/src/transfer/volume/copy_disk_image_real_image_tests.rs` (`pnpm check disk-images`). Fuzzed by
  `disk_image` in `fuzz/`.

## Installer packages (`pkg/`)

A `.pkg` is a xar archive: a short header, a zlib-packed XML document that lists the files, and a heap they sit in, each
on its own. Its payloads (`Payload`, `Scripts`, `LargeSegmentedPayload`) each hold a packed list of the files that get
installed, and show as folders of them, as `pkgutil --expand-full` lays them out. An old-style package is a folder
already and never gets here.

- **One file per format**: `xar.rs`, `payload.rs` (gzip, bzip2, xz, pbzx), `cpio.rs`, and `extract.rs` for the one-pass
  extract.
- **Decision: `quick-xml` plus our own reading, ❌ no xar, pbzx, or cpio crate.** `quick-xml` was in the tree; the
  crates are weeks old or bring signing and an HTTP client (`docs/specs/disk-image-plan.md`).
- **Sequential** (`is_sequential`). A payload is one packed stream, and the package's `Bom` lists names without offsets,
  so listing a package reads all of it, from a server too, like a `.tar.gz`. A file out of a payload costs unpacking
  what's before it; the one-pass extract goes through each payload once (`StreamPosition`: the package's own files
  first, then payload by payload).
- **Which file is a payload**: by its name, then by its first bytes, then by a list in the old portable cpio form
  (`070707`), the one macOS installs from. Packed in any other way (Apple's `aa`), it stays a plain file.
- **`LargeSegmentedPayload` cuts a file over 8 GiB into pieces of 1 GiB**, each with a header of its own under the same
  name (verified on macOS 27.0.1, an 8,300 MiB file through `pkgbuild --large-payload`, 2026-12-30). `Pieces` joins
  them. In a `Payload`, a name held twice is its later file, as in a tar.
- **What a list says**: `._name` siblings are the files' extended attributes (`SidecarLayout::Siblings`), hard links
  each carry the whole content, and pipes and devices are left out. Names that aren't UTF-8 go through `name_decode.rs`.
- **Checks**: a file in the xar is held to its listed size and checksum (SHA-1, 256, or 512) as it's read (`Checked`).
  The parse reads each payload to its end, so gzip's, xz's, and xar's own checksums are all compared before the first
  listing. Damage anywhere refuses the whole package (`Corrupt`), ❌ never a list with files missing.
- **The signature isn't checked**: what's shown is what's in the package, whoever signed it. The Installer app does
  that.
- **Limits**: 64 MiB of document (packed and unpacked), 300 levels in it, and no document type (where an XML bomb
  hides); 64 MiB a pbzx chunk, which is held in memory whole; the shared node, path, xattr, and link-target caps over
  every payload together, records that show nowhere included. Payloads can't add up to more bytes than the package has,
  or a small one could name the same payload thousands of times.
- In the document, an element is known by where it stands: an extended attribute has a name and an offset too, and they
  aren't the file's. `productbuild` dates the packages inside one 1970, which is no date.
- **Bytes say `Pkg` for any xar** (`xar!`), so an extension a person added (`.xar`, `.xip`) opens too.
- **Tests**: `fixtures/` holds packages from `pkgbuild` and `productbuild` in each packing, `test_packages.rs` a writer
  whose every field a test can get wrong. A signed app out of fresh packages, which has to pass `codesign`:
  `copy_disk_image_real_image_tests.rs` in `cmdr-operations` (`pnpm check disk-images`). Fuzzed by `archive_index`. How
  it compares with `pkgutil`: `docs/notes/disk-image-proof-2026-12.md` § "Packages (`.pkg`, 2026-12-30)".

## LZH / LHA (`lha.rs`, `lha_header.rs`, `lha_codec.rs`)

`.lzh` and `.lha` are `ArchiveFormat::Lha`, read-only. An LZH is a run of members, each a header followed by its stored
bytes, ended by a zero byte.

- **Our own sans-IO header parser** (`lha_header::parse_header`): handed the bytes at a header's start, it answers the
  header, the end, or `NeedBytes(n)`, and never reads. Levels 0 to 3, with the extended headers a listing needs (file
  and folder names, UTF-16 names, code page, Unix mode and mtime, Windows FILETIMEs, 64-bit sizes) and the integrity
  checks each level has: the 8-bit sum (levels 0 and 1) and the header CRC16 (levels 2 and 3, the CRC record's own bytes
  read as zero). Every size is checked against the buffer, and a header past `MAX_HEADER_LEN` (64 KiB) is refused before
  it's buffered, as libarchive refuses one. Written from the public format notes with libarchive's reader as a
  cross-check of field offsets; no code ported. Level 1's gotcha: its compressed size COUNTS the extended headers, so
  the data starts after the chain and is that much shorter.
- **Decision: random-access (`is_sequential` is `false`).** Every header records its member's stored length, so the walk
  hops header to header without decoding, and a member is one contiguous byte range a read seeks straight to. So no
  one-pass extract: the copy engine reads member by member, as for a zip. The walk reads headers through a 64 KiB window
  (`HeaderWindow`), so a remote archive of small members costs one ranged read per window, not one per member (pinned by
  `the_header_walk_reads_small_members_through_one_window`).
- **Decoders: `compcol`'s `lha` feature, behind `lha_codec.rs` alone.** `-lh1-`, `-lh2-`, `-lh4-` to `-lh7-` decode;
  `-lh0-` and LArc's `-lz4-` are stored. `-lh3-`, `-lh8-`, `-lzs-`, `-lz5-`, and any other id list but read as typed
  `Unsupported` (compcol's `lzs` is Stac LZS and its `lz5` is Lizard, not LArc's). The streaming API fits with one cost:
  compcol 0.8.0 buffers a member's whole COMPRESSED payload before decoding (the static-Huffman methods end only at a
  block boundary), and `-lh1-` / `-lh2-` also build their whole output (verified by reading compcol's `lha` module
  source, 2026-11-28). So `lha_codec::MAX_BUFFERED_BYTES` (256 MiB) caps what a member may make it hold, typed
  `TooLarge` before a byte is read; output still reaches the pump in caller buffers, so the chunk channel stays bounded.
  Every decoder gets the header's original size (`DecoderConfig::with_len`), which `-lh1-` and `-lh2-` need to know
  where they end.
- **Integrity: every read checks the member's length and CRC16 at its end** (`CheckedMember`), typed `Corrupt` through a
  private error type downcast at the pump (`classify_read_error`), as compcol's own errors are downcast in
  `lha_codec::classify`. ❌ Never by message.
- **Names: decoded once the walk has seen every header**, so an archive's names read in one encoding (`NameDecoder`,
  over the archive-wide choice in `name_encoding.rs`, `ByteEncoding::shared_by`): a UTF-16 name wins, then a recorded
  code page (UTF-8, 932, 437, 1252), then UTF-8 if every remaining name is valid UTF-8, then Shift_JIS if every one
  decodes cleanly as it (LHA was above all the Japanese archiver), else each header's OS default: CP437 for MS-DOS,
  OS/2, and level 0, Windows-1252 otherwise. `0xFF` (the folder separator in level 1 to 3 folder headers, and a level
  0/1 quirk in names) becomes `/` BEFORE decoding, which is safe because `0xFF` is never part of a UTF-8 or Shift_JIS
  character, while `\` is split only AFTER decoding, by the sanitizer, because it's a Shift_JIS trail byte (`表` is
  `95 5C`). Tradeoff: a European name that happens to decode cleanly as Shift_JIS reads as kanji. Then every name passes
  `sanitize_entry_name`.
- **What a member records**: a link (Unix mode `S_IFLNK`) names its target after a `|` in its own name, which the
  listing drops; mode is the low nine bits, `None` when no Unix mode was recorded (a DOS attribute byte isn't one); a
  DOS time (levels 0 and 1 without a Unix extension) is the writer's wall clock, read like a zip's
  (`zip_times::wall_clock_to_unix`).
- **Broken archives**: bytes that aren't an LHA header at the start are `NotAnArchive`; a bad header later, a cut-off
  header, or a checksum or CRC mismatch is `Corrupt` for the whole parse; a level past 3 is `Unsupported`. A member
  whose data runs past the file's end is the last one: it lists, and its read fails `Corrupt`, so a cut-off download
  still shows what it holds. Bytes after the zero end mark (libarchive's `withjunk` fixture) are ignored. A
  self-extracting `.exe` LZH isn't routed (the boundary magic wants a method id at offset 2).

## Cabinets (`cab.rs`, `cab_header.rs`, `cab_codec.rs`)

`.cab` is `ArchiveFormat::Cab`, read-only. A cabinet is a header, its folders, its files, then each folder's data
blocks. A FOLDER is the compression unit: its files are byte ranges (`uoffFolderStart`, `cbFile`) of the one stream its
data blocks decode to.

- **Our own sans-IO record parser** (`cab_header.rs`): each of CFHEADER, CFFOLDER, CFFILE, and the CFDATA header takes
  the bytes at its start and answers the record or `NeedBytes(n)`, and never reads. Every length is checked against the
  buffer; a file name past 256 bytes and a cabinet or disk name past 255 are refused before they're buffered; the
  reserve areas (per cabinet, folder, and data block) are skipped by their recorded lengths. Written from Microsoft's
  public Cabinet File Format spec (MS-CAB), with libarchive's reader as a cross-check of field offsets; no code ported,
  and libmspack (LGPL) not read.
- **Integrity: every data block's checksum is verified** when the writer recorded one (0 means none): the spec's
  `CSUMCompute` over the data, then over the header's lengths and reserve seeded with that. A mismatch is `Corrupt`.
- **Decision: sequential (`is_sequential` is `true`).** MSZIP's deflate history, LZX's, and Quantum's all carry from
  block to block across a folder, so a file is reachable only by decoding its folder from the start, and the data blocks
  record no index to seek by. Folders are independent, which the one-pass extract uses: it groups the wanted files by
  folder, decodes each folder ONCE, and delivers its files in stream order (sorted by offset; a hostile cabinet whose
  files overlap gets that folder decoded again from the start rather than a wrong range). Most cabinets have a single
  folder, so this is the solid-7z shape.
- **Decoders through one seam (`cab_codec.rs`)**, each folder's blocks fed in order:
  - Stored: a block's bytes, which must equal its decoded length.
  - MSZIP: `CK` plus a raw deflate stream per block, whose back-references reach into the previous blocks' output
    (makecab's cabinets do; gcab's don't). flate2 can preset that 32 KiB history only on a zlib backend, so the block
    decodes with `miniz_oxide`'s inflate core (flate2's own backend, same version) into one 32 KiB ring: a fresh decoder
    per block, the ring (no non-wrapping flag) as its history. A block may not decode past its header's length, checked
    as it goes, so a deflate bomb stops at 32 KiB.
  - LZX: `compcol`'s CAB-profile decoder over the blocks joined, window from `typeCompress` (15 to 21 bits), E8
    translation per the stream's first bit, a 16-bit realign per 32 KiB frame (verified by reading compcol 0.8.0's LZX
    decoder source, 2026-11-28, and by libarchive's `lzx_e8` and `lzx_16bit` fixtures). Its framing needs the folder's
    whole decoded length up front (the last frame ends there; a shorter length would cut it and translate its E8 calls
    differently), so a read first hops the folder's data block headers (`Blocks::decoded_len`, a 4 KiB window, no data
    read): one extra pass of small reads per LZX read, free locally, a few round trips remotely.
  - Quantum: `compcol`'s decoder with the folder's window (10 to 21 bits), over each block followed by the `0xFF` a
    Quantum frame ends on, which a cabinet leaves out (libmspack's `cabd` adds it the same way, per compcol's notes). It
    records no length, so a reader takes only the bytes it needs.
  - Anything else (a method past 3, a window out of range) lists, and its files read as typed `Unsupported`.
- **Memory**: every window is bounded by the format (2 MiB for LZX and Quantum, 32 KiB for MSZIP) and range-checked by
  the parser before a decoder is built, and a block's stored bytes by its 16-bit length. Nothing holds a folder.
- **Multi-cabinet sets are out of scope.** A file marked continued from the previous cabinet (`0xFFFD`, `0xFFFF`) or to
  the next (`0xFFFE`) lists with its size and reads as typed `Unsupported`, and so does every file of the first folder
  when any file continues into it (its stream starts in the other cabinet). A file of the last folder that isn't itself
  continued lies before the split and reads. A block that decodes to 0 bytes (a split block) ends what the folder holds
  here. The one-pass extract refuses a wanted unreadable file before decoding anything, so a copy lands nothing rather
  than a part.
- **Names**: UTF-8 when `_A_NAME_IS_UTF` is set, or when every file without the flag has a UTF-8 name. The flag counts
  only on a name that is UTF-8: gcab sets it on every name outside ASCII, whatever the bytes (verified on gcab 1.6's
  output, 2026-12-23), and `bokm\xE5l` and `bokm\xF8l` would share the row `bokm\u{FFFD}l`. Every other name is in the
  cabinet's own code page, chosen once by the rule tars use (`name_decode.rs`, § "Filename encoding"): Windows-1252 is
  the ANSI code page makecab wrote outside East Asia, and the detector serves a Russian or a Chinese PC's cabinet as it
  does their tars. So a cabinet whose only Japanese names are half-width katakana or rarer kanji reads as Windows-1252,
  the price of `bokm\xE5l` never reading as `bokm虱` (#2215). `\` separates folders and is split by the sanitizer only
  after decoding, so a Shift_JIS trail byte never cuts a name.
- **What a file records**: a DOS date and time, the writer's wall clock, read like a zip's (`zip_times`; makecab writes
  local time, gcab 1.6 writes UTC, so a gcab cabinet lists hours off outside UTC, as in 7-Zip); DOS attributes only, so
  `mode` is `None`; no compressed size of its own (it's a range of its folder's stream), so 0.
- **Broken cabinets**: fewer than four bytes or no `MSCF` is `NotAnArchive`; a major version other than 1 `Unsupported`;
  a cut-off directory or a file naming a folder the cabinet lacks is `Corrupt` for the whole parse. A cut-off data
  block, a checksum mismatch, a block of the wrong length, MSZIP without `CK` or with a deflate stream that doesn't
  decode, and a file running past what its folder decodes to are `Corrupt` at the read, typed through a private
  `DataFault` downcast at the pump (`cab_codec::classify`), never by message. A match into history the folder hasn't
  produced yet reads the zeroed window in MSZIP and LZX, where libarchive refuses it (`lzx_invalid_history`): wrong
  bytes for a broken cabinet, never memory outside the window.
- **Remote parents**: the directory walk reads through a 64 KiB window (`source::ReadWindow`, shared with LZH), so a
  remote cabinet's index is usually one ranged read (pinned by `a_remote_cabinets_directory_is_one_ranged_read`), and a
  folder decode reads its blocks through a 64 KiB buffer.

## Testing

`test_fixtures.rs` (lives at the archive root, shared with the volume/mutation/watch tests) builds clean zips with the
`zip` crate (no checked-in blobs; `large_file(true)` for a real zip64 fixture) and byte-patches hostile variants
(traversal name via equal-length patch, encrypted GP flag, overstated EOCD record count, a central name cloaked from its
local header).

`archive_test.rs` covers parse + listing, synthetic dirs, Zip Slip quarantine, zip cloaking, the depth-bomb quarantine,
first-writer-wins file/dir collisions (both orders), the empty archive, a zip64 round-trip, encrypted/corrupt/not-an-
archive typed errors, streaming (bounded chunks + decompression correctness + truncated-entry error), stored reads,
concurrent reads, best-effort encoding, and cache hit/invalidation. `zip_codec_test.rs` covers the methods past Deflate:
zstd (method 93: a big entry, several frames, a stray trailing byte, a bounded-chunk RLE run, corrupt, truncated),
Deflate64 (method 9) from a 7-Zip fixture (plain, encrypted, corrupt, truncated), and PPMd (98) and xz (95) from a 7-Zip
fixture (three model orders and both restore methods, WinZip AES over each, corrupt, truncated, hostile PPMd properties,
an xz dictionary past the cap, data after the xz stream), plus a PPMd model that fills and restarts across many input
refills and a bounded-chunk zero run for each. `zip_large_deflate_test.rs` round-trips a generated 512 MiB Deflate entry
(word runs and noise, `zip`'s encoder against rc-zip's decoder), checked by CRC-32 and length without holding it whole;
it ruled out a decoder bug for ERR-C48MB, and it's `#[ignore]`d (~75 s in a debug build), so run it by hand after
touching rc-zip's Deflate path. `name.rs` and `index/tree.rs` carry pure unit tests for the sanitizer (incl. the depth
cap) and the tree builder (incl. the node-count cap and the collision orders).

`multiformat_test.rs` builds tar and 7z fixtures in memory (dev-only encoders: `tar`/`flate2`/`bzip2` writers,
`lzma-rust2`'s `XzWriter`, `zstd`, `lz4rip`'s frame encoder, `compcol`'s brotli and LZW encoders, and `sevenz-rust2`'s
`compress` feature — this crate's own path stays decode-only) and covers the tar synthetic tree, a per-codec round-trip
of a 300 KB member (every `TarCodec`), bounded-chunk streaming, the tar Zip Slip quarantine (a hostile `../evil.txt`
injected as a raw ustar header), and 7z browse + solid-block extract of a later member. It also pins the ONE-PASS
extractor: a `CountingSource` (counts offset-0 reads = decode passes) proves `open_subtree_extract` decodes a compressed
tar / solid 7z subtree exactly once (not once per file), delivers only the subtree's files, and round-trips a later
chunk-spanning member.

`tar_names_test.rs` pins tar names that aren't UTF-8, on a plain tar and a `.tar.gz`: two Latin-1 names apart with their
own bytes, UTF-8 names unchanged beside one, a folder's children, a lone Latin-1 name never read as Japanese, one
plainly Japanese name settling the rest, a Shift_JIS trail byte that's a `\`, GNU long-name and pax `path` records,
sidecar pairing, a traversal still quarantined, and two names that decode alike (more of that in `name_decode_test.rs`).
`tar_links_test.rs` pins hard links (§ "Hard links in a tar") on tars GNU tar and bsdtar wrote
(`test-fixtures/tar-hard-links/`, provenance on `written_by_tools`) and on hand-made ones for what no tool writes, and
the one-pass extract's order, passes, and released names.

`links_test.rs` pins § "Links" for every format on `test_fixtures::links_archive`'s hand-made archives, and on what
p7zip and Info-ZIP wrote (`test-fixtures/links/`). The fuzz target `archive_index` holds the same rules on mutated ones.

`tar_pax_test.rs` pins § "What a tar's headers say", all on hand-made tars (`tar_fixtures.rs`).

`tar_sparse_test.rs` pins § "Sparse files in a tar" on tars GNU tar and bsdtar wrote (`test-fixtures/tar-sparse/`,
provenance on `written_by_tools`), and damaged and hostile maps on hand-made ones.

`tar_encodings_test.rs` pins the recognized encodings on tars GNU tar wrote (`test-fixtures/tar-names/`, listing, reads,
and the one-pass extract), and that no name in `name_lists.rs` that reads right without the detector reads wrong with
it.

`format_test.rs` decodes what the real CLIs wrote (`test-fixtures/compressed/`, provenance on
`test_fixtures::COMPRESSED_NOTES`) through every codec, concatenations included, plus zstd's skippable frame, bad
checksum, oversized window, and truncation. `tar_codecs_test.rs` does the same for `.tar.lz4`, `.tar.br`, and `.tar.Z`
(`test-fixtures/compressed-tar/`, provenance on `test_fixtures::COMPRESSED_TAR_TOP`): the listing, member reads, the
one-pass extract, an LZ4 tar whose frame boundary falls inside a member, and truncated, corrupt, and non-stream bytes
failing typed. A truncation surfaces as `Corrupt` from LZ4 but `Io` from brotli and from the `tar` crate's skip (both
reach the user as the same `VolumeError::IoError`). `compressed_test.rs` covers a single compressed file's name (FNAME,
the outer-name fallback, hostile FNAMEs), date, listed versus declared size per format, the compressed progress of a
read of unknown length, which files count as unknown length, the absent one-pass producer, bounded chunks for an 8 MiB
bomb, and corrupt streams. Suffix detection and the sequential class are `cmdr_fs::archive_format`'s tests.

`lha_test.rs` reads libarchive's LZH fixtures (`test-fixtures/lha/`, BSD-2, made by LHa for UNIX and a Windows LHA,
provenance on `test_fixtures::lha_fixture`; `lsar`, `7z`, and libarchive's own expectations were the oracle) at every
level and with `-lh5-` to `-lh7-`, Shift_JIS, UTF-16, and Latin-1 names, and libarchive's regression cases. Every method
round-trips at every level through `test_fixtures::lha_archive`, our own writer over compcol's encoders (CRC computed by
an independent bitwise CRC16), and the hostile cases fail typed: traversal names, bad checksums and CRCs, lying size
fields, truncation at a header and in data, an unsupported method, a member past the buffer cap, and every prefix and
single-byte flip of a small archive. `lha_header_test.rs` pins the parser's `NeedBytes` contract and the magic check;
`../volume_lha_test.rs` drives the `Volume` trait on a local and a remote parent.

`cab_test.rs` reads libarchive's cabinet fixtures (`test-fixtures/cab/`, BSD-2: makecab's stored, MSZIP, and LZX
cabinets, plus its LZX, name, two-folder, multi-cabinet, and regression cases), one gcab-made MSZIP cabinet (four
blocks, a UTF-8 name) and one whose Windows-1252 names it flagged UTF-8, four lcab-made ones holding one Windows-1252
name each, and two holding windows-1251 and GBK names, provenance on `test_fixtures::cab_fixture`; `7z x` CRCs and
libarchive's own expectations were the oracle. `test_fixtures::cab_archive` writes what no tool does on demand (Quantum
folders from compcol's test vectors, reserve areas, continuation flags, unknown methods, hostile blocks), with an
independently written checksum. It pins the one-pass extract (one decode per folder, overlapping files), bounded chunks,
every hostile case typed, and every prefix and byte flip of the makecab fixtures. `cab_header_test.rs` pins the parsers'
`NeedBytes` contract, the name caps, the compression field, and the checksum; `../volume_cab_test.rs` drives the
`Volume` trait (the one-pass extract included) on a local and a remote parent.
