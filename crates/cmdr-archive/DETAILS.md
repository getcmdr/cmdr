# `cmdr-archive` — details

Pull-tier docs for the archive backend: the crate pattern the next backend copies, the `ArchiveVolume` `Volume` layer,
routing/lifecycle, and remote-backed archives. Must-know invariants live in `CLAUDE.md`. Read this before any
non-trivial work here: editing, planning, reorganizing, or advising.

The reading engine, the zip write side, and the live content watch each carry their own docs:

- Reading core (parse → tree, Zip Slip, DoS caps, sans-IO fsm, codecs, multi-format): `src/read/DETAILS.md`.
- Zip mutation (temp+rename, encrypted entries, metadata preservation): `src/mutation/DETAILS.md`.
- Live content watch (parent-dir watch, notification identity, remote-no-watch): `src/watch/DETAILS.md`.

Measured build-time effect of this extraction, and what it says about extracting another backend:
`docs/notes/archive-extraction-baseline.md`.

## The pattern, for the next backend crate

This crate exists partly to prove the shape a `cmdr-ftp` / `cmdr-s3` is written in. What generalizes, and what was
specific to retrofitting an existing backend:

**Generalizes.**

- **One dependency downward: `cmdr-fs`.** It carries the `Volume` trait, every type the trait exchanges (`FileEntry`,
  `DirectoryChange`, `CancellationToken`, `ListingProgress`), the typed error classification, the staging mint, and the
  host seams. A backend crate needs nothing else from Cmdr. `cargo check -p <crate>` is then the complete verification
  loop, which is the whole payoff.
- **The host is a constructor argument, kept as a field.** `ArchiveVolume::new(parent, path, format, host)`. Production
  passes the app's one host; every test passes `VolumeHost::detached()`, which answers everything with a no-op, so
  nothing needs an `Option<VolumeHost>`, and nothing needs a static of the backend's own (the rule is in `CLAUDE.md`).
- **A `testing` feature, turned on through a self dev-dependency.** That's what publishes `test_fixtures` to the host's
  tests while keeping it out of every shipped build. `cfg(test)` cannot do this job: it's set only while a crate builds
  its OWN test target.
- **Tests split at the seam, and both halves get sharper.** What the backend DOES belongs here and can be asserted
  against a recording host with no app around it; what the host does with the report belongs to the host. The archive
  watch's tests split exactly this way (`src/watch/DETAILS.md` § "Testing, split at the seam"), which took the
  FSEvents-timing-sensitive ones out of the app's test binary entirely.
- **An entry in `index-crate-isolation`'s guard list, with a public-surface ceiling**
  (`scripts/check/checks/index-crate-isolation.go`). The isolation half is free; the ceiling is what stops `pub` from
  becoming the standard fix for a cross-crate compile error.

**Was specific to a retrofit, and a greenfield backend skips it.**

- Rewriting `crate::…` paths, and re-homing the app-side tests that had grown into the backend's directory.
- Rewriting the app's call sites onto `cmdr_archive::…`. A new backend is imported by crate name from the start, so it
  has no existing paths to rewrite.
- Two rustdoc intra-doc links that stopped resolving across the boundary. One pointed at an app symbol
  (`VolumeManager::resolve`) and became prose; the other pointed at `Volume::extraction_is_sequential` and simply
  re-anchored on `cmdr_fs::`. Only app-side symbols genuinely have to go.
- Splitting the codec dependencies. Seven left the app's manifest outright (`rc-zip`, `positioned-io`, `sevenz-rust2`,
  `bzip2`, `ruzstd`, `lzma-rust2`, `zeroize`); three stayed BECAUSE the app uses them elsewhere — `zip` for the error
  reporter's bundle, `tar` + `flate2` for the macOS updater's tarball and the deflate size estimate. Cargo unifies the
  features, so each is declared where it's used and the resolved feature set is the union.

## The `ArchiveVolume` layer (`src/volume.rs`)

`src/volume.rs` is the one file in this backend that touches the `Volume` trait, with its stream adapters in the private
child `src/volume_streams.rs` (`ArchiveVolumeReadStream`, the sequential extract's `MemberStream`, and
`VolumeByteSource`, none of which touches `ArchiveVolume`'s fields), and its copy scan in `src/volume_scan.rs`: sizes
from the central directory, plus every entry handed to a transfer tree's recorder from the same index, so a copy out of
an archive draws a full tree rather than one opaque row per source. Every read stream reports its entry's date from the
parsed index, so an extract keeps it (contract: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep
the source's metadata"). It maps the archive-native core (`ArchiveIndex` / `ArchiveNode` / `ArchiveEntryReader` /
`ArchiveError`) onto `FileEntry` / `VolumeReadStream` / `VolumeError`, and holds an `Arc<dyn Volume>` **parent** (the
volume physically storing the `.zip`), the archive path, the display name, and an `Arc<ArchiveIndexCache>`.

**The namer is the format's, not the kind's**: `Volume::namer` answers `ArchiveFormat::namer` (a 7z stores UTF-16 names,
a zip or tar bytes), where `BackendKind::Archive` alone would say bytes for all three. The operation log reads a
pre-escape row on this volume through it, and every row spells through it too: an index name (the text the reading core
decoded) enters an app path through `AppNameBuf::from_native_text(name, namer)` (`ArchiveVolume::node_row`,
`volume_paths::entry_path`), and a volume path goes back to the index's key through the exact inverse,
`AppName::native_text_in(namer)` (`volume_paths::inner_path`). So a literal escape-range code point in an entry name
stays literal, ❌ never read as a LIVE escape (a different name that an extract would write). A path holding a name with
no text in that alphabet (a raw byte in a zip, an unpaired surrogate in a 7z) names no entry: `NotFound`, ❌ never a
lossy look-alike. Pinned by `volume_escape_names_test.rs` (zip, tar, 7z). A tar or zip name the reading core decodes
lossily (`tar.rs`'s `from_utf8_lossy`, a legacy code page) stays that text; the index keys on it.

**The parent seam.** Two answers a read-only archive can't give itself come from the parent:

- `lane_key()` returns `parent.lane_key()` — archive work must share the physical device's serialization lane (a zip on
  an SMB share shares that share's lane), never key on the archive path. Consequence: two zips on the same mount
  serialize; only zips on different mounts parallelize (the existing per-device write-serialization).
- `get_space_info()` delegates to the parent, and `get_space_info_at()` asks the parent about the `.zip`'s own path (see
  the decision below).

`ArchiveVolume` serves BOTH a local parent (`LocalFileSource` + `index_for_local`'s local stat+parse) and a remote one
(`VolumeByteSource` + `index_for_source`, freshness from the parent's metadata). It picks by
`parent.supports_local_fs_access()` (§ "Remote-backed archives (read path)"). The index and reader are unchanged either
way — both already speak `dyn ArchiveByteSource`.

**Path namespace.** `root()` is the `.zip`'s app path (an `AppPathBuf`) and inner entries join under it by the app
path's own arithmetic (`src/volume_paths.rs`), so `/path/to/foo.zip/inner` renders transparently (the FE splits on `/`),
a remote `sftp://…/a.zip` keeps its `//`, and a Windows `C:/x/a.zip` never gains a `\`. `inner_path()` maps a
volume-namespace path back to the index key: it strips the archive-path prefix (the FE sends full absolute paths), and
for a bridge caller also accepts an already-inner relative path and an empty path / `.` as the root `""`.
`node_to_entry` builds each `FileEntry`'s full path as `archive_path/inner`; the root node (`""`) carries the archive's
own filename and path.

- **Two constructors** (Decision/Why: the wave-B rule, no `pub` signature change while other crates call it):
  `ArchiveVolume::new_at(parent, AppPathBuf, …)` is the typed one, `pub` since the app's routing seam went typed (10c;
  the surface ceiling rose by this one item), and `ArchiveVolume::new(parent, PathBuf, …)` stays for the `std::path`
  callers (`cmdr-operations`' `fresh_validate` and tests, the app's backend suites): it keeps the `PathBuf` as the
  native backing file exactly as given and takes its app spelling through the bridge, so `root()` and every row keep
  their text (pinned by `the_std_path_constructor_keeps_its_spelling_and_takes_relative_inner_paths`). It goes when
  those callers switch (the operations engine, 10d's suites).
- **The local backing file crosses to the OS once**, at construction (`native`, from `AppPath::to_native` through
  `boundary::native_of`; a browser build answers `NotLocal`): the `std::fs` stat and `pread` source of the local fast
  path and the content watch's `notify` arm read it. A refusal is kept and answered at the first local read, ❌ never a
  fallback to the app text. A remote archive's cache key is its app path (`ArchiveIndexCache::index_for_source`).
- **A non-canonical path keeps `Path`'s answer, so the wire stays byte-identical on macOS and Linux** (only the bridge
  makes one: `new`'s `PathBuf`, a caller's relative or `//` text). `volume_paths.rs` routes it through `std_view`
  (`volume.rs`), the crate's one `as_std_legacy`; the typed arithmetic, through the archive's alphabet, answers every
  canonical path, escapes included. Verified by a differential run of `main`'s bodies against these (3,873,528 generated
  cases: root rows, entry rows, `NotFound` text, sequential-extract `source_path`s, and `inner_path`; 0 differences,
  2026-11-21).
- **What still bridges, and who takes it** (`app-path-std-bridge` counts six): `new`'s one `legacy_unchecked` (its
  callers' conversions), `std_view` and its way back `from_std_view` (the bridge shapes above, plus two seams that still
  speak `std::path`: the transfer engine's `ScanRecorder`, `record_subtree`'s one crossing, and the listing host's
  `refresh_archive_listings`, which the content watch names the archive to; they go when those seams take app paths and
  the bridge is deleted), and `volume_test.rs`' two relative-spelling cells (the bridge's deletion turns them into
  refusal pins). `ArchiveNode::modified` is Unix seconds, matching `FileEntry` (a negative timestamp is dropped), and
  it's the only date a member carries (`supported_dates` keeps the trait's Modified-only default). `FileEntry` has no
  `encrypted` field, so `index()` is `pub`: a host caller that must name encryption (the Ask Cmdr `inspect_file` tool)
  queries the same cached `ArchiveIndex` the listing maps from (`get` / `list` / `has_encrypted_entries`, keyed by the
  inner path `archive_boundary_candidate` splits off), so the two never disagree. For 7z the per-entry flag is derived
  from the entry's block: an `AES256_SHA256` coder in its chain (`sevenz.rs`); an entry with no block (a directory, an
  empty file) is never flagged.

**Streaming reads.** `open_read_stream` / `open_read_stream_at_offset` parse the index (cached) and open the byte source
on `spawn_blocking`, then wrap `ArchiveEntryReader` as an `ArchiveVolumeReadStream`. A compressed entry has no random
access, so a non-zero offset means "decompress from the start and discard the leading `offset` bytes" — correct, not
cheap. `total_size()` reports the FULL uncompressed size (per the trait); `bytes_read()` counts only the delivered
segment. Nothing calls the at-offset path with a non-zero offset today, so the common path discards nothing.

**AppleDouble xattrs ride the item.** A stream's `metadata` carries the entry's xattrs from its sidecar or pax records
(`src/read/DETAILS.md` § "AppleDouble sidecars"): a zip sidecar is read at open, before the first byte (one more entry
read, only for an entry that has one), and a tar's were read by the parse. `folder_metadata` answers a folder the same
way, and costs no byte source for a folder with nothing to carry. The sidecars themselves never list, count, or open.

**`scan_for_copy`.** Counts and byte totals come straight from the central directory — no decompression during the scan.
A single file is one entry at its uncompressed size; a directory walks the subtree via the index's per-dir child lists
(the top-level dir isn't counted, matching `LocalPosixVolume`). `dedup_bytes == total_bytes`: a zip has no hardlinks.
Sizes are the ones a read promises (`ArchiveIndex::copy_size`): a single compressed file whose header records only a
first frame's size (`zstd -k`) lists it but counts as nothing, as a `.gz` does, since the copy adds such a file's work
as it opens it and a header size on top left the bar short of full.

**Capability flags (set explicitly, not inherited).** `local_path = None` and `supports_local_fs_access = false` (inner
paths aren't reachable via `std::fs`, so no `copyfile` fast path and the legacy synthetic-diff path is skipped);
`space_poll_interval = None` (a read-only archive's space never changes — the default `Some(2s)` would poll
pointlessly); `local_backing_file` = the archive file when the parent is local, so the copy engine can carry its
quarantine onto an extract (this crate never reads it); `max_concurrent_ops = 1`;
`supports_export`/`supports_streaming = true`. `listing_watch_coverage` reports the ceiling `start_content_watch` was
armed with, and only while that watch is established (`src/watch/DETAILS.md`): `EveryWriter` for an archive on local
disk, `ThisMachineOnly` for one on an OS-mounted share (the watch is FSEvents on the archive's parent directory, blind
to other clients there), `None` otherwise. `can_watch_listings` stays `false`: that flag drives the generic per-listing
FSEvents dir-watcher, which can't watch an archive-inner path — the archive self-watches its backing `.zip` instead.

**Bulk extract is one-pass for sequential archives.** Extracting a whole subtree from a compressed tar / solid 7z /
cabinet would be O(n²) if the copy engine read it entry-by-entry (each `open_read_stream` re-decodes the prefix). It
doesn't: `Volume::extraction_is_sequential` declares the class, and the copy planner routes a sequential directory
source through a one-pass extractor (`Volume::open_sequential_extract` → `ArchiveIndex::open_subtree_extract`) that
decodes the stream ONCE. The extractor mechanism lives in `src/read/DETAILS.md` § "One-pass subtree extract"; the
copy-engine dispatch (create dirs from the tree, then a single decode pass for the files) lives in
`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "One-pass sequential extract". A plain `.tar`, zip, and LZH
are random-access and keep the per-entry path. So does a single compressed file: it holds one file, whose per-entry read
already is the one decode (`extraction_is_sequential` answers `false`).

**The volume tells the copy which order the pass yields files in.** `Volume::sequential_extract_order` sorts paths by
`ArchiveIndex::stream_position`, read off the parsed index with no I/O: a tar member's decompressed data offset, a 7z or
RAR entry's index, a cab file's (folder, offset). Each is the order that format's one-pass producer sends members in,
pinned per format by `src/read/stream_position_test.rs`. The copy starts several selected files in that order, so it
never asks for one the pass already went by. A zip, LZH, or single compressed file has no position.

**A read of unknown length is honest about it, a copy's as much as a view's.** For a single compressed file whose format
records no size (a `.gz`), and a RAR entry whose header says its size is unknown (`src/read/rar/DETAILS.md` § "What
reads today"), every read stream declares `StreamLength::Unknown` and answers `VolumeReadStream::stored_progress` (how
far the decode is through the compressed file, whose size is known), and `Volume::unknown_length_files` names it, off
the index, for the copy's scan. The copy engine streams it in one decode and measures it first only for a destination
that needs a length up front (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A source of unknown length").
The format side: `src/read/DETAILS.md` § "Single compressed files".

### Decision: `get_space_info` delegates to the parent volume

**Why**: An archive isn't a disk with its own free space. The pre-copy space check
(`crates/cmdr-operations/src/transfer/volume/copy.rs`) blocks a copy when `dest.available_bytes < total_bytes`, so
reporting zeros (or `available = 0`) would read as "disk full" and block a paste with a spurious message instead of the
correct read-only / `NotSupported` outcome. Any archive edit (temp+rename) is built on the parent drive, so the parent's
free space is the honest constraint AND a non-blocking answer. Delegating is one line and stays correct when mutation
turns on. `get_space_info_at(path)` forwards to the parent with the `.zip`'s own path, whatever inner path is asked: a
parent can span several filesystems (a phone's shared storage beside its SD card), and the transfer pre-flight asks
about the destination folder, so a copy into an archive on the card is judged against the card. Both are pinned by
`get_space_info_delegates_to_the_parent`.

### Decision: `max_concurrent_ops = 1` for the read-only phase

**Why**: The core supports concurrent independent reads (each `ArchiveEntryReader` owns its `EntryFsm` and read offset
over a shared `pread` source, no shared cursor — `concurrent_reads_on_two_entries_are_independent` proves it through the
`Volume` API). But the copy engine's parallelism is a separate hint; a single stream in flight against an archive is
pinned for this phase. Raise it later if a real workload wants parallel extract.

### Decision: typed `ArchiveError → VolumeError` mapping, no message strings

**Why**: `to_volume_error` maps the path-shaped errors to their `VolumeError` twins (`NotFound → NotFound`,
`IsADirectory → IsADirectory`) so path-aware callers keep working, damaged data (`Corrupt → ArchiveDamaged`, typed so a
copy says "this archive entry is damaged" with no Retry and no auto-sent report, cmdr-reports#142), a faulted byte
source (`Io → IoError`), the encryption pair (`Encrypted → NeedsPassword { container: Archive, wrong_attempt: false }`,
`WrongPassword → NeedsPassword { container: Archive, wrong_attempt: true }` — the typed signal the frontend prompts on,
see below), and the rejection family (`NotAnArchive` / `Unsupported` / the `TooLarge` DoS cap `→ NotSupported`). This is
a **mid-browse backstop** (the archive was swapped or corrupted after navigation). The user-facing "damaged archive"
copy is NOT produced here: the listing seam (`apps/desktop/src-tauri/src/listing_host/events.rs`) turns a failed `.zip`
browse into `ListingErrorReason::ArchiveUnreadable`: `ArchiveDamaged` by its type, and from the PATH + the collapsed
error kind (an integrity collapse, `NotSupported`/`IoError`, on a path that
`archive::boundary::path_targets_archive_file` says targets a real archive file). A valid archive with a missing inner
path stays `NotFound` (not an integrity fault). This mapping stays message-string-free and keeps only the coarse family
the FE needs, because a SINGLE combined message ("damaged, encrypted, or an unsupported format") covers the whole family
— the same wording the viewer uses (`viewer.error.archiveUnreadable`), so recovering the fine `ArchiveError` distinction
downstream isn't needed.

The match is **exhaustive on purpose — no wildcard**. It's a compile-time tripwire (the repo convention, per
`apps/desktop/src-tauri/src/analytics/mod.rs`): a new `ArchiveError` variant must fail to compile here and force a
conscious mapping. A catch-all `_ => NotSupported` would silently mis-serve a future _non-rejection_ variant — say a
transient remote-source error once remote-backed archives grow, which wants a retryable classification, not "not
supported". The one-time cost is naming each new variant; the payoff is that no failure mode is ever classified by
omission.

## Remote-backed archives (read path)

A zip on a direct SMB or MTP volume browses and extracts through the SAME `ArchiveVolume` as a local one — only the byte
supply differs. The read side is landed for both SMB and MTP; the write (edit) side pulls the archive local, edits, and
uploads (see `src/mutation/DETAILS.md` and `crates/cmdr-operations/src/archive_edit/DETAILS.md` § "Remote edit").

**Local vs remote is the parent's capability, not the path.** `ArchiveVolume::parent_is_local()` returns
`parent.supports_local_fs_access()`. A `LocalPosixVolume` parent (a plain drive OR an OS-mounted share) reports `true` ⇒
the fast local path: `LocalFileSource` `pread` + `ArchiveIndexCache::index_for_local` (local `std::fs` stat). SMB
(direct) and MTP report `false` ⇒ the remote path. The discriminator is deliberately NOT "can the archive path be opened
locally": a direct-SMB volume keeps its `/Volumes/...` mount point, so the `.zip` might still be openable through the OS
mount — but reading it that way defeats the direct connection and can block on a hung mount. Keying on the capability
forces the read through the parent volume.

**The bridge (`VolumeByteSource`, `src/volume_streams.rs`).** The core's `ArchiveByteSource::read_at` is blocking (the
parse and every decompress run on the host runtime's blocking pool), but `Volume::read_range` is async.
`VolumeByteSource` holds the host's runtime (`host.runtime()`, handed in by `open_remote_source`, never an ambient
`Handle::current()`) and `block_on`s the parent's `read_range` inside the blocking read. In the browser build, where a
page can't block, it answers `NotSupported`. Sound because `read_at` only ever runs on a `spawn_blocking` thread (never
a runtime worker), so `block_on` doesn't reenter the executor: the same bridge the viewer's archive extractor uses. It
clamps requests to the known size so rc-zip's read-ahead past EOF doesn't ask the backend for absent bytes.

**One tail read for the central directory (`TailCachedSource`, `src/read/source.rs`).** rc-zip's sans-IO fsm finds the
EOCD by reading backward from the end, then reads the central directory that precedes it — all near the tail. Without
caching, each of those `read_at`s would be a separate backend round-trip (slow on SMB/MTP). `TailCachedSource` wraps the
remote source and, on the first read that lands in the tail window (`DEFAULT_TAIL_CACHE_LEN`, 256 KiB), fetches the
whole tail once and serves every subsequent tail read from memory. A read before the window (an entry's bytes mid-file,
or a central directory larger than 256 KiB) falls through to a real ranged read. So a normal remote browse issues ONE
`read_range` for the CD parse (plus one `get_metadata` for size/mtime, which isn't a `read_range`); a giant directory
adds a second. Pinned by `src/read/source.rs`'s fetch-count tests and `src/volume_test.rs`'s
`remote_central_directory_parse_is_a_single_tail_read`. Entry extraction opens its own (uncached) source and streams the
entry's compressed range through the parent's `read_range` in bounded chunks.

**The positioned-read primitive (`Volume::read_range(path, offset, len)`).** Optional trait method, `NotSupported`
default. `LocalPosixVolume` implements it as a `pread` (`FileExt::read_at` loop), `MtpVolume` as one bounded
`GetPartialObject64` window opened at the offset, and `SmbVolume` via `smb2::FileReader` — an open handle that serves
positioned `read_at(offset, len)`s (the SMB analog of `pread`) then an explicit `close`. `SmbVolume::read_range` does
one `open_file_reader` → `read_at` → `close` per call: the `Volume` trait is stateless (no handle persists across
calls), so opening per call is the simple, correct shape. `FileReader` itself serves many reads per open, so caching an
open reader per path is a cheap future optimization if the round-trip ever matters; a normal remote browse issues only a
handful of `read_range`s (the `TailCachedSource` collapses the CD parse to ~1). Pinned end to end by the app's
`smb_integration_archive_browse_and_extract_via_read_range` (browse + extract a zip on a real Docker Samba share). The
freshness key for the remote index cache comes from the parent's `get_metadata` (`size` + second-granularity
`modified_at` widened to nanos) — a remote `.zip` can't be `std::fs`-stat'd.

**`smb2::FileReader` (published crate).** `smb2` exposes `FileReader`, an open handle serving positioned
`read_at(offset, len)`s plus an explicit `close` — the primitive `SmbVolume::read_range` needs. `smb2 = "0.12.0"` in
`apps/desktop/src-tauri/Cargo.toml` pulls it straight from crates.io; there is no workspace `[patch.crates-io]`
override. (A hand-rolled `read_at` would need `Tree::close_handle`, which stays `pub(crate)`, so it'd leak an SMB handle
per call — `FileReader` owns the close.)

## Password-protected archives (decryption)

Browsing an encrypted archive USUALLY works (names live in the plaintext central directory / 7z header) and only
EXTRACTING needs a password — decrypted per entry in the reading core: zip (ZipCrypto AND WinZip AES), 7z, and RAR
(content- and header-encrypted) — see `src/read/DETAILS.md` § "Decryption". The exception is a HEADER-encrypted 7z
(`-mhe=on`) or RAR (`rar -hp`), whose metadata is itself encrypted, so even BROWSING needs the password (below). The
`ArchiveVolume` layer owns the password lifetime and the typed frontend signal.

**Password-on-volume = remember-for-this-archive.** `ArchiveVolume` holds an interior-mutable
`password: Mutex<Option<Zeroizing<String>>>` (`Zeroizing` wipes it on drop). `set_password` / `clear_password` are what
the host's unlock seam (`PasswordLocked`, answering `Stored`) calls; `password_snapshot` clones it into the blocking
read closure. Because `VolumeManager::resolve` mints ONE `ArchiveVolume` per archive and LRU-caches it (cap 16), that
instance's lifetime IS "remember for this archive". **LRU eviction forgets the password**: a re-minted instance starts
empty, so the frontend re-prompts (pinned by `volume_test`'s LRU-semantic test). A wrong password never persists —
`set_password` overwrites, and the frontend overwrites-then-retries after a `WrongPassword`.

**Where the password threads in.** `password_snapshot()` flows into every parse and read seam that can hit encrypted
bytes: `open_read` (per-entry extract, via `open_stream`), `open_sequential_extract` (compressed tar / solid 7z /
cabinet bulk extract — a content-encrypted solid 7z decrypts here), AND `index()`/`load()` parse (a header-encrypted 7z
needs the password to read its metadata; zip and content-encrypted 7z ignore it at parse). Each seam takes
`Option<&str>`; the `Volume` trait's read methods are NOT widened with a password param — the password stays internal to
the backend.

**Typed signal to the frontend — three paths.** `Encrypted` / `WrongPassword` map to
`VolumeError::NeedsPassword { container: Archive, wrong_attempt }` (above). The `container` is what lets the frontend
word the prompt for an archive even when the archive sits inside a restic snapshot, whose path runs through the repo.
This surfaces on:

- The EXTRACT path (a copy whose source is inside the archive) for any encrypted archive — riding
  `WriteOperationError::ArchiveNeedsPassword { path, container, wrong_attempt }` (mapped in
  `crates/cmdr-operations/src/transfer/volume/copy.rs`'s `map_volume_error`), so the frontend dispatches its password
  dialog and, after `unlock_container`, retries the copy.
- The BROWSE/listing path for a HEADER-encrypted 7z or RAR (even listing fails) —
  `crates/cmdr-fs/src/volume/friendly_error/volume_error.rs` maps `NeedsPassword` to
  `ListingErrorReason::ArchiveNeedsPassword { container, wrong_attempt }` (NOT the unreadable-archive reason), and
  `crates/cmdr-listing/src/streaming.rs` surfaces it without provider enrichment. The frontend's listing-loader
  intercepts that reason and raises the SAME `UnlockDialog` at browse time; on unlock it re-lists the directory.
- The VIEW path (Enter, double-click, or F3 on an entry, which the viewer pulls into a temp) for any encrypted archive,
  riding `ViewerError::NeedsPassword { container, wrong_attempt }`, so the viewer window raises the SAME `UnlockDialog`
  and, after `unlock_container`, retries the open (`apps/desktop/src/routes/viewer/DETAILS.md` § "A file in a locked
  archive").
- The "Open with" path (an app picked for a file inside the archive, which needs a copy first): the pull's
  `VolumeError::NeedsPassword` becomes `ViewerError::NeedsPassword { container, wrong_attempt }`
  (`crates/cmdr-viewer/src/volume_error.rs`), then the refusal event's `needsPassword`. The main window raises the same
  `UnlockDialog` and, on unlock, retries the parked launch. Mechanism:
  `apps/desktop/src-tauri/src/file_viewer/DETAILS.md` § "Open with on a routed file".

All four are machine-readable.

## Routing and lifecycle (`src/boundary.rs` + `src/boundary_on_parent.rs` + `VolumeManager::resolve`)

An `ArchiveVolume` is never constructed here directly in production — it's minted on demand by
`VolumeManager::resolve(volume_id, path)` when a path crosses a `.zip` boundary. The detector is `src/boundary.rs`:

- **Two tiers.** `archive_boundary_candidate` (in `cmdr_fs::archive_format`, so the listing engine asks it without
  depending on this crate) is a pure string split (extension-only, leftmost `.zip` component wins so a nested
  `a.zip/b.zip` treats the inner as a plain file; nested archives are out of scope, getcmdr/cmdr#1549). Listing one
  (Enter on its row, which reads as an archive) answers the typed `VolumeError::NestedArchive`, never `NotFound`
  (`ArchiveVolume::unlistable`), so the pane says why it can’t open. `confirm_archive_boundary` adds the I/O: the
  component must be a real FILE (a directory named `foo.zip` loses to normal navigation) whose first bytes are a zip
  signature (a mislabeled file isn't routed). Extension-only feeds `FileEntry.is_archive` at listing time (no per-entry
  byte read — that's a round-trip-per-file on a remote backend); confirm runs once at navigation time.
- **A later RAR part is no archive, by name.** `format_for_name("x.part2.rar")` is `None` (a guard before the suffix
  table, so reshaping the table can't drop it), so its row isn't `is_archive` and no route ever mints a volume for it;
  only the set's first part (`x.part1.rar`, `x.part01.rar`, `x.rar`) browses. Enter on a later part opens the set from
  its first part when the pane's listing holds it (`archive_set_first_part_name` maps the name, `cmdr-listing`'s
  `VisibleRows::archive_set_first_part` looks the row up, `entry-activation.ts` re-enters with it), else opens the part
  as a plain file. The cases, first parts included, live in `crates/cmdr-fs/src/archive_continuation_cases.txt`, which
  the Rust test and the FE mirror's Vitest both read. Comic suffixes route to their container: `.cbr` RAR, `.cb7` 7z,
  `.cbt` tar, `.cbz` zip (so writable).
- **Confirm is parent-aware, so `resolve` is `async`, and this crate owns both halves.** `confirm_archive_boundary` is
  `std::fs`-only, so it can confirm only a LOCAL parent. For a REMOTE parent (direct SMB / MTP, a restic snapshot), the
  `.zip` isn't reachable through the local filesystem, so `confirm_remote_archive_boundary`
  (`src/boundary_on_parent.rs`) confirms through the parent volume's OWN I/O: `parent.get_metadata(zip)` (must be a
  file, not a directory) plus a `parent.read_range(zip, 0, ARCHIVE_MAGIC_PREFIX_LEN)` (512 bytes, one tar block) sniffed
  with the SAME `bytes_match_archive_magic` predicate the local path uses: one shared detector, never forked.
  `confirm_archive_boundary_on_parent` picks between them by `parent.supports_local_fs_access()`, keeping the local
  path's zero-I/O fast filter (no archive-extension component ⇒ no I/O at all). The host's `VolumeManager` keeps only
  what needs its registry (minting and registering the `ArchiveVolume`, the LRU, the content watch and its coverage
  probe, the archive-in-snapshot nesting, the route dispatcher); its `resolve` and both boundary predicates are thin
  calls into these two functions. Tests: `src/boundary_on_parent_test.rs`, on `InMemoryVolume` parents.
  - **Refuse-typed when the primitive is missing.** If `read_range` is `NotSupported` (a backend without a positioned
    read) or hits a transient remote fault, we can't rule the file out, so we route it anyway. The archive layer then
    re-attempts the read while parsing and surfaces a clean typed "unreadable archive" (`NotSupported`/`IoError` →
    `ArchiveUnreadable`) rather than mis-listing the `.zip` as a plain file — and it starts browsing for real, with no
    code change, the moment the backend's `read_range` works. Only a _successful_ read whose bytes AREN'T a zip
    signature (a genuinely mislabeled remote file) declines the route.
  - **The sync `resolve_local_only`** confirms only LOCAL boundaries (no async I/O) for the one caller that can't
    `.await`: the write-op fresh-listing oracle (`cmdr_listing::Listings::authoritative_listing`), which runs on sync
    recursive scan walkers. That oracle guards a REMOTE archive-inner path itself (a non-local parent's volume-level
    `listing_watch_coverage` would falsely claim freshness for an archive whose content watch is local-only and never
    established), declining the cache so the pre-op scan reruns honestly.
- **The split SLICES the archive path out of its input; it never rebuilds it from components.** A remote volume
  addresses its files as `<scheme>://<authority>/…` (`crates/cmdr-fs/src/volume/remote_paths.rs`), and `Path` reads that
  as RELATIVE — `sftp:` is an ordinary component — so pushing the components into a fresh `PathBuf` collapses the `//`
  into `sftp:/…`. Every inner entry's path joins under the archive path (`node_to_entry`), so that one lost slash
  reaches the pane, where `toCanonical` (`apps/desktop/src/lib/path/canonical.ts`) rejects it: the pane's canonical path
  goes `null`, Backspace inside the archive silently no-ops, and the synthetic `..` row falls back to the empty path,
  which the backend lists as the VOLUME ROOT. That's ERR-J2U6A, on an SFTP share; SMB, WebDAV, MTP, and ADB all spell
  their paths the same way.
  - Reads survived it because every consumer downstream compares paths by COMPONENT (`Path`'s own `Eq`, `strip_prefix`,
    `RemoteRoot::to_remote_path`), and `sftp:/a` and `sftp://a` have identical components. Only the frontend, which does
    string arithmetic on the path, could see the difference. ❗ That also means a `PathBuf` assertion can't defend the
    spelling — a regression test has to compare `to_str()`.
- **The host's routing confirms typed**: `confirm_archive_boundary_on_parent`, `confirm_remote_archive_boundary`, and
  `confirm_archive_boundary_at` (the sync local confirm, for `resolve_local_only` and the location resolver) take app
  paths, and `ArchiveVolume::new_at` is the constructor the route mints with; the `std::path` forms of those three are
  gone from the surface. The other typed forms (`path_crosses_archive_boundary_at`, `path_is_inside_archive_at`,
  `path_targets_archive_file_at`) stay `pub(crate)` beside their `std::path` twins (tested here, `expect(dead_code)`
  outside tests): the crate's surface cap (`index-crate-isolation`) has no headroom, so each turns `pub` with the
  consumer that switches to it (the operations engine), as its old form goes. The typed split
  (`cmdr_fs::archive_format`'s `archive_boundary_candidate_at`, beside the `std::path` split, so the browser demo asks
  it too) reads the canonical twin's text left to right, root included, as the `std::path` split reads components, and
  reads each name as its native text (`AppName::native_text`: a byte-escaped name is checked by its decoded bytes, so a
  name that isn't UTF-8 is never an archive). The local confirm opens the archive through `native_of`. Agreement with
  the `std::path` split is the same differential run's (every canonical generated path, 0 differences), with one
  deliberate exception set aside: a match INSIDE the root (`sftp://box.zip/…`, a POSIX-host `//srv/share.zip/…` read as
  a UNC root) splits `None`, where the `std::path` split answered the root text, which names no file, so its confirm
  answered `None` too. Pinned by `archive_format.rs`'
  `the_typed_split_takes_the_first_archive_name_and_keeps_a_remote_root_spelled_exactly`.
- **`SUPPORTED_ARCHIVE_EXTENSIONS` is the one source of truth** shared by `is_archive` and boundary detection; confirm's
  magic check carries a sibling signature per format.
- **Write-routing reuses the same parent-aware confirm.** The write seams (delete / rename / create / copy-out-source)
  don't `resolve` — they need only a yes/no "is this archive-inner?" — so they call
  `VolumeManager::path_is_inside_archive` / `path_crosses_archive_boundary` (in
  `apps/desktop/src-tauri/src/file_system/volume/manager/`), the async siblings of the `std::fs`-only `src/boundary.rs`
  predicates, both over `confirm_archive_boundary_on_parent`. Without them a write inside a remote zip falls through to
  the parent volume and errors; see `crates/cmdr-operations/DETAILS.md` for the "Reaching the edit driver: parent-aware
  write-routing" section.

**resolve returns the FULL path, unchanged.** The decision (over returning a stripped inner path): `ArchiveVolume`
already maps a volume-namespace path to its inner key via `inner_path()`, `node_to_entry` builds full paths, and
`root()` is the `.zip` — so a full-path passthrough makes every adoption site uniform (`resolve` only swaps the volume,
never rewrites the path) and keeps the listing cache, the FE, and the entries all speaking full paths.

**Routing id vs display id.** The registry id is `archive-{hash(canonical zip path)}`, backend-internal only: it never
enters FE state, history, persistence, or MCP sync. The FE holds the PARENT drive id (display), and
`resolve_path_volume` / `resolve_location` return that parent drive for an archive-inner path (resolved from the
`.zip`'s real location, since the inner path isn't a real FS path). So the listing cache keys on the parent id too, and
the downstream re-read sites (`notify_full_refresh`, `try_get_authoritative_listing`,
`watcher::handle_directory_change`, `refresh_listing`) RE-RESOLVE from `(parent_id, full_path)` rather than `get`-ing a
stored archive id — which is what makes LRU eviction safe.

**Archive LRU (cap 16).** `VolumeManager` tracks archive registration recency; resolving past the cap unregisters the
least-recently-resolved archive (its `ArchiveIndexCache` drops with the volume). Eviction is harmless because every read
site re-resolves: an evicted archive re-registers lazily on the next navigation (`ArchiveVolume::new` is cheap; the
index re-parses on demand). No frontend refcount exists — the FE never holds an archive id, so there's nothing to
refcount.

**Read-only write guards.** Because routing is path-based, the write seams that bypass `VolumeManager` guard themselves
against an archive target: the local `copy`/`move`/`delete`/`trash` fast-paths and the cross-volume dest reject with
`WriteOperationError::ReadOnlyDevice`; the managed instant-op forks (`create_directory_core`, `create_file_core`,
`rename_managed`) return a clean refusal. Move also rejects an archive SOURCE (a move deletes the source side). These
seams are the archive-edit routing points when the target is a writable zip. The live watch turns the edit's final
atomic rename into the post-edit refresh; see `src/watch/DETAILS.md`.

## Testing

`src/volume_test.rs` (colocated with `src/volume.rs`) drives `ArchiveVolume` against real zips written to a temp file
(the local source needs a real path): list/metadata/exists round-trips incl. synthetic dirs and the transparent path,
absolute-path prefix stripping, the progress tick, the cancelable-listing default, streaming extract + the at-offset
tail, concurrent two-entry reads, `scan_for_copy` (subtree / single file / missing), every-mutation-unsupported (incl.
the `create_directory_all` guard), encrypted/corrupt/non-zip typed errors through the `Volume` API, the parent
`lane_key` / `get_space_info` delegation, and the capability flags. It uses the shared `src/test_fixtures.rs` builders
(at the archive root), and names entries through `src/testing.rs`'s `at` (a typed join under a root, so a test never
hands a volume a native or relative spelling). `src/boundary_test.rs` tests the per-format magic (incl. plain-tar
ustar-at-257), the double-extension split, and the typed split's agreement with the `std::path` one;
`src/boundary_on_parent_test.rs` the parent-aware confirm (the local-or-remote fork, a folder named `foo.zip`, a
mislabeled file, and the sniff's refuse-typed routing on a missing primitive or a transient fault).
`src/volume_compressed_test.rs` drives a single compressed file through the trait on a local and a remote parent (the
listing's unknown size, a copy's read of unknown length and its compressed progress, `unknown_length_files`, every codec
over `read_range`); the copy engine's own cells are
`crates/cmdr-operations/src/transfer/volume/strategy_compressed_file_tests.rs` and `unknown_length_tests.rs` beside it.
The reading-core, mutation, and watch tests live with their modules.

## Left for later

`ArchiveVolume` (browse + extract + `scan_for_copy`) and backend routing (§ "Routing and lifecycle") are landed:
`VolumeManager::resolve`, the shared `src/boundary.rs` detector, the archive LRU, the read-only write guards, the live
content watch, and zip mutation (browse + extract + edit, local and remote-hosted). What's still ahead is tracked in
GitHub issues [#258](https://github.com/getcmdr/cmdr/issues/258) and [#260](https://github.com/getcmdr/cmdr/issues/260);
the settled design for the fast zip tail-add in #258 is `docs/notes/m-append-spike.md`.

"Open with" on a file inside an archive launches the app on a fresh read-only copy, with its own
persist-until-next-launch lifecycle: `apps/desktop/src-tauri/src/file_viewer/DETAILS.md` § "Open with on a routed file".
Enter still opens the viewer.

A REMOTE source copied INTO a zip (an MTP/SMB file dropped onto an archive) now works: the source subtree is pulled to a
local scratch dir first, then the ordinary local ingest runs against the pulled bytes (source-side pull in
`crates/cmdr-operations/src/archive_edit/DETAILS.md`). The archive itself may be local or remote independently.

## `is_writable()` answers for the VOLUME, not for the zip

`ArchiveVolume` declares `is_writable() == false`. ⚠️ That declaration never reaches the frontend: an `ArchiveVolume` is
registered under `archive_volume_id()` (`archive-{16 hex}`), an id that never appears in the discovered `LocationInfo`
list, so `enrich_from_volume_registry` never sees it and no `VolumeInfo.capabilities` is published for it. The
declaration exists for the conformance assertion and for backend-side callers. That is NOT a claim that a zip can't be
edited: a zip CAN, through the app's managed archive-edit flow, which rewrites the whole archive through a staged temp
and never mutates through this volume. ❌ Never flip the predicate to track editability — the frontend resolves an
in-archive pane's write capability from the PATH (`pane/volume/volume-capabilities.ts`, `capabilitiesForPane`),
precisely because the volume can't answer it. `conformance::assert_writability_matches_the_mutations_offered` pins the
declaration against the refusals.

## Why a document container is its own format

The enum and its suffix table live one crate down, in `crates/cmdr-fs/src/archive_format.rs`; the reason this variant
exists is here, because it's the app's write guard that the variant serves.

`.docx`, `.xlsx`, `.pptx`, `.jar`, `.apk`, `.epub`, `.ipa`, `.xpi`, `.vsix`, and `.whl` map to `ArchiveFormat::Ooxml`
rather than to `Zip`, even though they are zips down to the last byte and read through the identical code path (one
shared match arm in the index parser, the same `PK\x03\x04` magic confirm).

**Decision/Why**: the app's write chokepoint is `ensure_zip_writable`, which admits `Some(ArchiveFormat::Zip)` and
refuses everything else. Every archive-edit route — create, rename, delete, copy-in, move-out — funnels through it. So
the format a name maps to IS its writability, and `.docx == Zip` would have made every Office document mutable: delete
`word/document.xml` out of a Word file and the user gets a corrupt document from having wandered in to look around.
`Ooxml` is unwritable because it isn't `Zip`, which needed no change to the guard at all — the invariant is
unrepresentable rather than stated, the preference `AGENTS.md` asks for. ❌ Never fold it back into `Zip`, and never add
it to the guard.

`label()` answers `"zip"` for it (the container it genuinely is) and it is deliberately excluded from
`every_label_round_trips_through_format_for_name`: one variant covers 10 suffixes, so no single label can round-trip to
it. It is not a Compress target.

The frontend mirrors the same split with two suffix lists in `pane/volume/volume-capabilities.ts` (browsable vs
writable), and a test there parses this crate's `SUFFIXES` table and asserts set equality, since drift between the two
is silent and the dangerous direction — a suffix the backend browses but the FE doesn't know — leaves a pane writable
inside a read-only container.
