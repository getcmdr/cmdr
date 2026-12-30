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
- **The host is a constructor argument, kept as a field.** `ArchiveVolume::new_at(parent, path, format, host)`.
  Production passes the app's one host; every test passes `VolumeHost::detached()`, which answers everything with a
  no-op, so nothing needs an `Option<VolumeHost>`, and nothing needs a static of the backend's own (the rule is in
  `CLAUDE.md`).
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
`LocalArchiveFile`), the remote byte source in `src/volume_remote_source.rs` (`VolumeByteSource`; none of these touches
`ArchiveVolume`'s fields), the password and its unlock seam in `src/volume_password.rs`, the `ArchiveError` →
`VolumeError` mapping in `src/volume_errors.rs`, what an extract finds at the top of it in `src/volume_top_level.rs`
(`top_level` sorts the entries into the links, unusable names, and the rest; `check_password` asks for the password
before anything is written; `listing_fetches_it_whole` says when reading the contents list costs the whole archive), and
its copy scan in `src/volume_scan.rs`: sizes from the central directory, plus every entry handed to a transfer tree's
recorder from the same index, so a copy out of an archive draws a full tree rather than one opaque row per source. Every
read stream reports its entry's date from the parsed index, so an extract keeps it (contract:
`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "Copies keep the source's metadata"). It maps the
archive-native core (`ArchiveIndex` / `ArchiveNode` / `ArchiveEntryReader` / `ArchiveError`) onto `FileEntry` /
`VolumeReadStream` / `VolumeError`, and holds an `Arc<dyn Volume>` **parent** (the volume physically storing the
`.zip`), the archive path, the display name, and an `Arc<ArchiveIndexCache>`.

**The namer is the format's, not the kind's**: `Volume::namer` answers `ArchiveFormat::namer` (a 7z stores UTF-16 names,
a zip or tar bytes), where `BackendKind::Archive` alone would say bytes for all three. The operation log reads a
pre-escape row on this volume through it, and every row spells through it too: an index name (the text the reading core
decoded) enters an app path through `AppNameBuf::from_native_text(name, namer)` (`ArchiveVolume::node_row`,
`volume_paths::entry_path`), and a volume path goes back to the index's key through the exact inverse,
`AppName::native_text_in(namer)` (`volume_paths::inner_path`). So a literal escape-range code point in an entry name
stays literal, ❌ never read as a LIVE escape (a different name that an extract would write). A path holding a name with
no text in that alphabet (a raw byte in a zip, an unpaired surrogate in a 7z) names no entry: `NotFound`, ❌ never a
lossy look-alike. Pinned by `volume_escape_names_test.rs` (zip, tar, 7z). A tar or zip name the reading core decodes
from a legacy code page (`src/read/DETAILS.md` § "Filename encoding") is that text from then on; the index keys on it.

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
for a row-spelled caller also accepts an already-inner relative path and an empty path / `.` as the root `""`.
`node_to_entry` builds each `FileEntry`'s full path as `archive_path/inner`; the root node (`""`) carries the archive's
own filename and path.

- **One constructor, typed**: `ArchiveVolume::new_at(parent, AppPathBuf, …)`, `pub` since the app's routing seam went
  typed (the surface ceiling rose by this one item).
- **The local backing file crosses to the OS once**, at construction (`native`, from `AppPath::to_native` through
  `boundary::native_of`; a browser build answers `NotLocal`): the `std::fs` stat and `pread` source of the local fast
  path and the content watch's `notify` arm read it. A refusal is kept and answered at the first local read, ❌ never a
  fallback to the app text. A remote archive's cache key is its app path (`ArchiveIndexCache::index_for_source`).
- **A non-canonical path reads at its canonical twin** (`volume_paths.rs`); one with none (relative text, the root as
  `""`) names no entry, `NotFound` (pinned by `a_relative_inner_path_names_no_entry`). The typed arithmetic, through the
  archive's alphabet, answers every canonical path, escapes included. The archive's own entry and a name the typed join
  doesn't take join as text with a `/`, so a Windows archive never gains a `\`. The crate holds no `std::path` crossing.
- **The scan recorder takes app paths**: `record_subtree` joins each entry's name typed, and a name no app path joins (a
  `..` or `/` an archive spelled) is left out of the tree with everything below it. `ArchiveNode::modified` is Unix
  seconds, matching `FileEntry` (a negative timestamp is dropped), and it's the only date a member carries
  (`supported_dates` keeps the trait's Modified-only default). `FileEntry` has no `encrypted` field, so `index()` is
  `pub`: a host caller that must name encryption (the Ask Cmdr `inspect_file` tool) queries the same cached
  `ArchiveIndex` the listing maps from (`get` / `list` / `has_encrypted_entries`, keyed by the inner path
  `archive_boundary_candidate` splits off), so the two never disagree. For 7z the per-entry flag is derived from the
  entry's block: an `AES256_SHA256` coder in its chain (`sevenz.rs`); an entry with no block (a directory, an empty
  file) is never flagged.

**Streaming reads.** `open_read_stream` / `open_read_stream_at_offset` parse the index (cached) and open the byte source
on `spawn_blocking`, then wrap `ArchiveEntryReader` as an `ArchiveVolumeReadStream`. A compressed entry has no random
access, so a non-zero offset means "decompress from the start and discard the leading `offset` bytes" — correct, not
cheap. `total_size()` reports the FULL uncompressed size (per the trait); `bytes_read()` counts only the delivered
segment. Nothing calls the at-offset path with a non-zero offset today, so the common path discards nothing.

**AppleDouble xattrs ride the item.** A stream's `metadata` carries the entry's xattrs from its sidecar or pax records
(`src/read/DETAILS.md` § "AppleDouble sidecars"): a zip sidecar is read at open, before the first byte (one more entry
read, only for an entry that has one), and a tar's were read by the parse. `folder_metadata` answers a folder the same
way, and costs no byte source for a folder with nothing to carry. The sidecars themselves never list, count, or open.

**Reading the contents list is a listing phase** (`src/volume_read_progress.rs`, `ListingPhase::ReadingArchive`). A
parse enumerates nothing until it's done, and a compressed tar's reads the whole file, so past 8 s the stall watch
called a healthy drive silent (#2227). A listing's parse therefore reads through a `MeteredSource`, over the local
`pread` and under a remote parent's tail cache alike, and the listing reports its count every 100 ms it moved, by time
so a slow link still ticks. ❌ Only bytes that arrived are movement: a drive that stops partway still reaches the stall
screen. The total is the file's size (raised to the count when a parse reads a stretch twice), and only for a compressed
tar: every other format reads its contents list or its headers alone, so "12 MB of 40 GB" would promise a wait that
never comes (`reads_whole_file`). A cached index reads nothing and reports nothing. Because one backend read says
nothing until it's whole, a remote source's read-ahead only grows while the next one still fits in half the watch, 4 s
(`volume_remote_source.rs::next_read_ahead`). A doubled read takes at most twice as long, so a link that's fast but far
still gets the whole 4 MiB window. Pinned over the real watch by `crates/cmdr-listing/src/stall_archive_test.rs`.

**`scan_for_copy`.** Counts and byte totals come straight from the central directory — no decompression during the scan.
A single file is one entry at its uncompressed size; a directory walks the subtree via the index's per-dir child lists
(the selected dir counts too, as in every backend: `CopyScanResult::dir_count`). `dedup_bytes == total_bytes`: a copy
writes every name as its own file, a tar's hard links included. Sizes are the ones a read promises
(`ArchiveIndex::copy_size`): a single compressed file whose header records only a first frame's size (`zstd -k`) lists
it but counts as nothing, as a `.gz` does, since the copy adds such a file's work as it opens it and a header size on
top left the bar short of full.

**Capability flags (set explicitly, not inherited).** `local_path = None` and `supports_local_fs_access = false` (inner
paths aren't reachable via `std::fs`, so no `copyfile` fast path and the legacy synthetic-diff path is skipped);
`space_poll_interval = None` (a read-only archive's space never changes — the default `Some(2s)` would poll
pointlessly); `local_backing_file` = the archive file when the parent is local, and the outer archive's inside another
one, so whatever leaves the archive can carry its quarantine (`cmdr_fs::volume::DownloadMark`; this crate never reads
it); `max_concurrent_ops = 1`; `supports_export`/`supports_streaming = true`. `listing_watch_coverage` reports the
ceiling `start_content_watch` was armed with, and only while that watch is established (`src/watch/DETAILS.md`):
`EveryWriter` for an archive on local disk, `ThisMachineOnly` for one on an OS-mounted share (the watch is FSEvents on
the archive's parent directory, blind to other clients there), `None` otherwise. `can_watch_listings` stays `false`:
that flag drives the generic per-listing FSEvents dir-watcher, which can't watch an archive-inner path — the archive
self-watches its backing `.zip` instead.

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

**Why**: `to_volume_error` (`src/volume_errors.rs`) maps the path-shaped errors to their `VolumeError` twins
(`NotFound → NotFound`, `IsADirectory → IsADirectory`) so path-aware callers keep working, damaged data
(`Corrupt → ArchiveDamaged`, typed so a copy says "this archive entry is damaged" with no Retry and no auto-sent report,
cmdr-reports#142), a faulted byte source (`Io → IoError`, with the OS's errno), the encryption pair
(`Encrypted → NeedsPassword { container: Archive, wrong_attempt: false }`,
`WrongPassword → NeedsPassword { container: Archive, wrong_attempt: true }` — the typed signal the frontend prompts on,
see below), an archive past one of our limits (`TooLarge`, `TooManyItems`, and `PathsTooLong` → `ArchiveTooLarge`), and
the rejection family (`NotAnArchive` / `Unsupported` `→ NotSupported`). This is a **mid-browse backstop** (the archive
was swapped or corrupted after navigation). The user-facing "damaged archive" copy is NOT produced here: the listing
seam (`apps/desktop/src-tauri/src/host_wiring/listing/events.rs`) turns a failed `.zip` browse into
`ListingErrorReason::ArchiveUnreadable`: `ArchiveDamaged` by its type, and from the PATH + the error (`NotSupported`, or
`ENOTDIR` from a mislabeled file the sniff didn't route, on a path that targets a real archive file;
`events.rs::reads_as_unreadable_archive`). Any other `IoError` is a read that failed, not the archive's fault, so it
takes the generic errno path with its Retry and cloud-provider hint (getcmdr/cmdr#1934). `ArchiveTooLarge` has its own
reason and words, because that archive may be fine and nobody should go after a fresh copy of it, and the agent's
`list_dir` and `inspect_file` say the same, as do a copy (`WriteOperationError::ArchiveTooLarge`) and the viewer
(`ArchiveFailureKind::TooLarge`). In a cloud folder no error about the archive itself
(`VolumeError::is_archive_verdict`) takes the provider's advice, which can't change what the archive holds. A valid
archive with a missing inner path stays `NotFound` (not an integrity fault). This mapping stays message-string-free and
keeps only the coarse family the FE needs, because a SINGLE combined message ("damaged, encrypted, or an unsupported
format") covers the whole family — the same wording the viewer uses (`viewer.error.archiveUnreadable`), so recovering
the fine `ArchiveError` distinction downstream isn't needed.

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

**The bridge (`VolumeByteSource`, `src/volume_remote_source.rs`).** The core's `ArchiveByteSource::read_at` is blocking
(the parse and every decompress run on the host runtime's blocking pool), but the parent's reads are async.
`VolumeByteSource` holds the host's runtime (`host.runtime()`, handed in by `open_remote_source`, never an ambient
`Handle::current()`) and `block_on`s the parent inside the blocking read. In the browser build, where a page can't
block, it answers `NotSupported`. Sound because `read_at` only ever runs on a `spawn_blocking` thread (never a runtime
worker), so `block_on` doesn't reenter the executor: the same bridge the viewer's archive extractor uses. It clamps
requests to the known size so rc-zip's read-ahead past EOF doesn't ask the backend for absent bytes.

**One held handle and a read-ahead window per source.** A decoder refills 256 KiB at a time, so a source that sent each
`read_at` to the parent's `read_range` paid, on SMB, a CREATE + READ + CLOSE per 256 KiB: a 20 MB stored entry came out
at ~10 MB/s on a 3.5 ms link. Now each source:

- Opens ONE `Volume::open_random_reader` handle on its first read and reads through it until its lease closes it. A
  parent that answers `NotSupported` (every backend but SMB) gets `read_range` per backend read instead; any other open
  failure stays an error, and the next read tries again.
- Keeps the last backend read as a window and serves reads inside it from memory. A read that carries on where the
  window ends fetches twice the last fetch, up to `MAX_READ_AHEAD` (4 MiB) and only while a read that long fits half the
  stall watch ("Reading the contents list is a listing phase" above); any other read (a seek: the tail, a 7z header, a
  sidecar, a RAR walk's next header) fetches only what it asks. So random access pays for nothing extra, a big entry
  reaches 4 MiB windows after four reads, and the bytes fetched past a small entry's end stay bounded by the ramp.
- Holds at most one window: the old one goes before the next fetch.
- Serializes its reads behind a tokio lock held across the backend call, so `close` waits out a read in flight and ❌
  never drops one (an MTP read dropped mid-transfer wedges the phone). Cancel stays between chunks: a dropped stream's
  producer stops at its next send, at most one window later.
- Measured: the 20 MB entry 2,017 → ~590 ms, about raw `smb2 get` speed; a 748 KB deflated one 136 → 58 ms
  (`docs/notes/performance/zip-on-smb-extraction-bench.md`). Pinned by `src/volume_remote_source_test.rs` and the
  held-handle RAR set test in `src/volume_rar_volumes_test.rs`.

**The lease closes the handle when the work ends, ❌ not at drop.** `open_remote_source` returns a `SourceLease` with
the source, and whoever owns the work closes it: `index()` after the parse, `load()`'s callers at their end (the entry
stream at its last chunk or first error, the one-pass extract at `Done` or an error, `folder_metadata` after its sidecar
read, `open_stream` when the open fails). The parse and the entry read inside one `load()` share the source, so an
uncached read opens one handle. A source nobody closed (a dropped stream, whose producer lets go of it at its next
failed send; a multi-volume set's later part, which `sibling` opens with a handle of its own) closes from `Drop`,
spawned on the host runtime. A new `load()` caller closes its lease too: the `Drop` backstop leaves the handle open
until the producer notices.

**One tail read for the central directory (`TailCachedSource`, `src/read/source.rs`).** rc-zip's sans-IO fsm finds the
EOCD by reading backward from the end, then reads the central directory that precedes it — all near the tail. Without
caching, each of those `read_at`s would be a separate backend round-trip (slow on SMB/MTP). `TailCachedSource` wraps the
remote source and, on the first read that lands in the tail window (`DEFAULT_TAIL_CACHE_LEN`, 256 KiB), fetches the
whole tail once and serves every subsequent tail read from memory. A read before the window (an entry's bytes mid-file,
or a central directory larger than 256 KiB) falls through to a real ranged read. So a normal remote browse issues ONE
`read_range` for the CD parse (plus one `get_metadata` for size/mtime, which isn't a `read_range`); a giant directory
adds a second. Pinned by `src/read/source.rs`'s fetch-count tests and `src/volume_test.rs`'s
`remote_central_directory_parse_is_a_single_tail_read`. Entry extraction streams the entry's compressed range through
the source's windows (above).

**The parent's two read primitives.** `Volume::open_random_reader(path)` (a held handle: `SmbVolume` only, one
`smb2::FileReader`, which also carries itself across a reconnect, `crates/cmdr-smb/DETAILS.md` § "Carrying a handle
across a reconnect") and `Volume::read_range(path, offset, len)` (stateless: `LocalPosixVolume` a `pread`, `MtpVolume`
one bounded `GetPartialObject64`, `SmbVolume` a CREATE + READ + CLOSE, ADB a bounded `dd`). Both default to
`NotSupported`. The source prefers the handle and falls back to ranges. Pinned end to end by the app's
`smb_integration_archive_browse_and_extract_via_read_range` (browse + extract a zip on a real Docker Samba share). The
freshness key for the remote index cache comes from the parent's `get_metadata` (`size` + second-granularity
`modified_at` widened to nanos): a remote `.zip` can't be `std::fs`-stat'd. That stat runs once per `index()` and once
per `load()`, so a Quick Look pays two (one round trip each, under 1% of a big entry's read); sharing one across calls
would key the cache on a stat that may be stale.

## Disk images: the check before a copy

`Volume::check_before_copying_out` (`src/volume_check.rs`) compares a `.dmg` with its own checksums, once per opened
image, and reports how far it is; dropping the future stops it. Every other format, and every other volume, answers at
once. `Volume::copies_go_unchecked` says when nobody checked: a remote parent, or an image without checksums. A network
share the OS mounted counts as remote too, since the check would fetch the whole image over it. What it compares and
why: `src/read/DETAILS.md` § "Disk images". Who asks: `crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A disk
image is checked before a copy".

A `.dmg` or `.iso` is confirmed by its NAME alone: what says "disk image" is in the file's last 512 bytes, or 32 KiB in
for a disc, and a raw one says it nowhere, so there's no signature to sniff at the front. The parse decides, and a file
that's no image at all answers `DiskImageFault`, so the pane explains it.

**A parse nobody waits for stops** (`src/volume_wanted_source.rs`), for every format: it runs on the blocking pool,
where dropping the future that asked for it stops nothing, so its source fails its next read once nobody waits.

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

## Archives inside archives (`src/volume_local_copy.rs` + the host's `resolve_nested_archives`)

`backup.zip/logs.tar.gz/` browses like a top-level archive (getcmdr/cmdr#1549), up to
`cmdr_fs::archive_format::MAX_ARCHIVE_NESTING` (4) levels, the outermost included.

- **Each level is an `ArchiveVolume` whose PARENT is the archive around it.** The host walks down after the outer
  archive routes (`crates/cmdr-volumes/src/registry/archive_routing.rs::resolve_nested_archives`): the next
  archive-named FILE below the current root (a stat through it, a cached index lookup) registers as
  `RoutedKind::NestedArchive`, keyed on the outer volume by identity, the way an archive in a snapshot keys on its view.
  An inner archive's own path stays a FILE in the one around it unless a listing enters it (`resolve_to_list`).
- **It reads through a local copy.** An archive serves its entries as streams only (`Volume::reads_need_a_local_copy`),
  and a zip or 7z parse reads the tail first and then seeks back, so a positioned read over a replayed decode would be
  quadratic. The inner archive is unpacked ONCE into the host's scratch space (`VolumeHost::scratch`,
  `crates/cmdr-fs/src/volume/host/scratch.rs`) and then parses as a local file, the `LocalFileSource` path. The copy
  lives as long as the volume (the archive LRU bounds both), is remade when the outer entry's size or date changes, and
  its folder goes when the volume drops. There's no magic sniff for an inner archive: the unpack is the confirm, and a
  mislabeled one lists as unreadable.
- **One budget for every level of every stack**, the host's (the app sizes it like the viewer's kept copies). A declared
  size over it is refused before a byte is written; a source that declares none (a single `.gz`) or lies (a zip's
  central directory is only checked at the end) stops AT the cap. Both answer the typed
  `VolumeError::NestedArchiveTooLarge`. ❌ Never write past `ScratchDir::cap`. The per-level decoder caps are unchanged,
  and only one level decodes at a time.
- **Progress is a listing phase** (`ListingPhase::UnpackingArchive`), reported every 100 ms, so the pane shows the
  unpack moving and the stall watch counts it as progress. An encrypted outer entry answers `NeedsPassword` for the
  OUTER archive, typed, through the usual unlock prompt.
- **Read-only, a nested zip too**: an edit would have to rewrite every archive around it. `RoutedKind::NestedArchive`
  takes no write and gives up no file, and the host's archive-edit gates (`path_is_inside_archive`,
  `path_crosses_archive_boundary`, a transfer's `resolve_folder`) answer false for a path inside one, so the write meets
  the routed refusal, ❌ never the outer archive's edit driver.

## Routing and lifecycle (`src/boundary.rs` + `src/confirmer.rs` + `VolumeManager::resolve`)

An `ArchiveVolume` is never constructed here directly in production — it's minted on demand by
`VolumeManager::resolve(volume_id, path)` when a path crosses a `.zip` boundary. The detector is `src/boundary.rs`:

- **Two tiers.** `archive_boundary_candidate` (in `cmdr_fs::archive_format`, so the listing engine asks it without
  depending on this crate) is a pure string split (extension-only, leftmost `.zip` component wins: the outermost archive
  is the one on the disk; the levels below it route one at a time, see "Archives inside archives" below). Listing an
  archive-named FILE no route took (past the depth cap, or a host with no scratch space) answers the typed
  `VolumeError::NestedArchive`, never `NotFound` (`ArchiveVolume::unlistable`), so the pane says why it can’t open.
  `confirm_archive_boundary` adds the I/O: the component must be a real FILE (a directory named `foo.zip` loses to
  normal navigation) whose first bytes are a zip signature (a mislabeled file isn't routed). Extension-only feeds
  `FileEntry.is_archive` at listing time (no per-entry byte read — that's a round-trip-per-file on a remote backend);
  confirm runs once at navigation time.
- **A later RAR part is no archive, by name.** `format_for_name("x.part2.rar")` is `None` (a guard before the suffix
  table, so reshaping the table can't drop it), so its row isn't `is_archive` and no route ever mints a volume for it;
  only the set's first part (`x.part1.rar`, `x.part01.rar`, `x.rar`) browses. Enter on a later part opens the set from
  its first part when the pane's listing holds it (`archive_set_first_part_name` maps the name, `cmdr-listing`'s
  `VisibleRows::archive_set_first_part` looks the row up, `entry-activation.ts` re-enters with it), else opens the part
  as a plain file. The cases, first parts included, live in `crates/cmdr-fs/src/archive_continuation_cases.txt`, which
  the Rust test and the FE mirror's Vitest both read. Comic suffixes route to their container: `.cbr` RAR, `.cb7` 7z,
  `.cbt` tar, `.cbz` zip (so writable).
- **The confirm answers a format, not a yes.** For a built-in name it's the name's, magic-checked; for a name the person
  added, the one its bytes are ("Archive extensions the person added" below). The host registers exactly that.
- **Confirm is parent-aware, so `resolve` is `async`, and this crate owns both halves.** `confirm_archive_boundary` is
  `std::fs`-only, so it can confirm only a LOCAL parent. For a REMOTE parent (direct SMB / MTP, a restic snapshot), the
  `.zip` isn't reachable through the local filesystem, so `ArchiveConfirmer::confirm_remote` (`src/confirmer.rs`)
  confirms through the parent volume's OWN I/O: `parent.get_metadata(zip)` (must be a file, not a directory) plus a
  `parent.read_range(zip, 0, ARCHIVE_MAGIC_PREFIX_LEN)` (512 bytes, one tar block) sniffed with the SAME
  `bytes_match_archive_magic` predicate the local path uses: one shared detector, never forked.
  `ArchiveConfirmer::confirm_on_parent` picks between them by `parent.supports_local_fs_access()`, keeping the local
  path's zero-I/O fast filter (no archive-extension component ⇒ no I/O at all). The host's `VolumeManager` keeps only
  what needs its registry (minting and registering the `ArchiveVolume`, the LRU, the content watch and its coverage
  probe, the archive-in-snapshot nesting, the route dispatcher); its `resolve` and both boundary predicates are thin
  calls into these two functions. A parent whose connection fails under the metadata question answers with its fault
  (`VolumeError::transport_fault`), ❌ never "no archive": the host leaves that path undecided. Tests:
  `src/confirmer_test.rs`, on `InMemoryVolume` parents.
  - **Refuse-typed when the primitive is missing.** If `read_range` is `NotSupported` (a backend without a positioned
    read) or hits a transient remote fault, we can't rule the file out, so we route it anyway. The archive layer then
    re-attempts the read while parsing and surfaces it typed (`NotSupported` → `ArchiveUnreadable`; a read fault stays
    `IoError`, with its errno's Retry) rather than mis-listing the `.zip` as a plain file — and it starts browsing for
    real, with no code change, the moment the backend's `read_range` works. Only a _successful_ read whose bytes AREN'T
    a zip signature (a genuinely mislabeled remote file) declines the route.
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
- **The host's routing confirms typed**: `ArchiveConfirmer`'s `confirm_on_parent`, `confirm_remote`, and
  `confirm_on_disk` (the sync local confirm, for `resolve_local_only` and the location resolver) take app paths, and
  `ArchiveVolume::new_at` is the constructor the route mints with; the `std::path` forms of those three are gone from
  the surface. `path_crosses_archive_boundary` (an operation's create asks it) and `path_is_inside_archive` (only tests
  do) have only their `std::path` form; routing goes through the parent-aware `VolumeManager` pair. The typed split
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
- **The local sniff reads only what's cheap, and a failed read isn't a verdict** (`boundary.rs::sniff_verdict`,
  getcmdr/cmdr#1934). A cloud-only file (`cmdr_fs::cloud_files::is_online_only_at`: `SF_DATALESS`, or a Windows
  online-only placeholder, read off metadata) is confirmed by its name, unread: its first bytes would make the provider
  download the whole file to check four of them, so the archive's own load, which the person asked for, does the
  download. A read that FAILS confirms by name too, logged with its errno, so the load meets the same fault and reports
  it typed. Before, it said "not an archive", the parent listed the `.zip` as a folder, and `ENOTDIR` showed as a
  damaged archive: a OneDrive stub's first read fails fast (verified from a tester's log, macOS + OneDrive, 2026-12-11).
  Only bytes that were READ decide against an archive (a mislabeled file, an empty one).
- **Write-routing reuses the same parent-aware confirm.** The write seams (delete / rename / create / copy-out-source)
  don't `resolve` — they need only a yes/no "is this archive-inner?" — so they call
  `VolumeManager::path_is_inside_archive` / `path_crosses_archive_boundary` (in `crates/cmdr-volumes/src/registry/`),
  the async siblings of the `std::fs`-only `src/boundary.rs` predicates, both over
  `ArchiveConfirmer::confirm_on_parent`. Without them a write inside a remote zip falls through to the parent volume and
  errors; see `crates/cmdr-operations/DETAILS.md` for the "Reaching the edit driver: parent-aware write-routing"
  section.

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
site re-resolves: an evicted archive re-registers lazily on the next navigation (`ArchiveVolume::new_at` is cheap; the
index re-parses on demand). No frontend refcount exists — the FE never holds an archive id, so there's nothing to
refcount.

**A registered archive is replaced when the volume it reads through left.** A share that drops and is mounted again is a
new instance under the same volume id, and the old one stays disconnected for good. An `ArchiveVolume` holds the parent
it was minted over, so `register_archive` mints it again when that one is no longer registered
(`VolumeManager::still_serves`, `ArchiveVolume::reads_through`). The password entered for it goes too, so an encrypted
archive asks again. Work already running keeps its own `Arc` of the old one.

❗ The test is "still registered", ❌ never "the same volume as the asker's": the id names the file, and two live
volumes reach one file (a zip in Dropbox or on a USB drive through that drive's id, and through `root`, which a paste
asks), so the stricter test would drop the password on every change of asker. One exception, one way: an archive read
through an OS mount moves to the share's direct connection.

**Read-only write guards.** Because routing is path-based, the write seams that bypass `VolumeManager` guard themselves
against an archive target: the local `copy`/`move`/`delete`/`trash` fast-paths and the cross-volume dest reject with
`WriteOperationError::ReadOnlyDevice`; the managed instant-op forks (`create_directory_core`, `create_file_core`,
`rename_managed`) return a clean refusal. Move also rejects an archive SOURCE (a move deletes the source side). These
seams are the archive-edit routing points when the target is a writable zip. The live watch turns the edit's final
atomic rename into the post-edit refresh; see `src/watch/DETAILS.md`.

## Archive extensions the person added (getcmdr/cmdr#1736)

Settings › Opening files lets a person add extensions (`.ktmod`, `.war`) and remove built-ins (`.cbr`). The table and
its global live in `cmdr-fs` (`crates/cmdr-fs/DETAILS.md` § "Archive extensions the person edits"); this section is what
the confirm and the host do with an ADDED name, the self-extracting tier above being the precedent (a name that says
"archive" only once bytes are read).

- **An added name says "archive", never a format** (`NameVerdict::Added(kind)`): `is_archive` is true and every pure
  split stops at it, but `format_for_name` answers `None`. **Decision/Why: added names are confirmed by bytes, never
  defaulted.** The person typed an extension, not a format, and a guess is a data hazard: the host's old
  `register_archive` fell back to `Zip` for a name with no format, which for an added name would have handed the zip
  mutator any file so named (a 7z, a text file) as writable. So the confirm returns the format it FOUND and the host
  registers exactly that (`ArchiveFile::plain(path, format)`, as SFX passes `Rar`); no route re-derives a format from a
  name, and no format means no route: the file stays a plain file, and Enter opens it as one (the frontend asks
  `archive_writability` first).
- **The row decides what a zip is.** A zip whose extension sits in the Docs & packs row registers as `Ooxml`
  (`AddedKind::registered_format`), so it gets a document's guards when edited (no `__MACOSX` sidecars, an EPUB's
  `mimetype` first): the write guard and `is_document_container` read the REGISTERED format.
- **The confirm is an `ArchiveConfirmer`** (`src/confirmer.rs`): one table snapshot per route plus the host's
  `AddedFormatMemo`. Every question a route asks reads that one table, and a test hands in its own, ❌ never the
  process-wide one. A FOLDER named like an archive (`mods.ktmod/`) hands over to the next archive-named name to its
  right (`archive_boundary_candidates_at_in`), locally and remotely.
- **Detection** (`src/detect.rs`): every signature on the first 512 bytes, the same predicates a built-in name's confirm
  uses (zip, RAR, 7z, cab, ustar tar, the compressions; LHA's heuristic last, as the weakest). Brotli has no signature,
  so it's never tried and a brotli-only file stays plain. A compression's magic is ambiguous between a tar and one
  compressed file, so the stream's start is decoded (`read::decode_head`, the real decoders over the prefix) and `ustar`
  looked for at offset 257. zstd, LZ4, and bzip2 emit whole blocks, so the prefix grows: locally 512 B → 64 KiB → 1 MiB
  (`DETECT_PREFIX_STEPS`); through a volume 512 B, then ONE read at the 1 MiB cap (a round trip each), from one stream
  when the volume has no positioned reads. A remote sniff decodes on the runtime's blocking pool, ❌ never the executor.
  Still undecided at the cap, a stream whose start decodes is called a single compressed file (the reading that always
  opens). Bytes behind a real magic that don't decode are no archive.
- **Read once per file identity.** The memo keeps the DETECTED format per file (local path or remote wire path) and its
  identity (size and modification time), so resolving inside an added-name archive again reads nothing, and a file
  replaced under the same name (a zip that became a 7z) is read again. The host's `register_archive` then replaces a
  route registered under the same id with another format, so writability follows the bytes. A failed read is never
  remembered.
- **No name fallback.** A built-in name routes on a cloud-only file and on a failed read (`sniff_verdict`); an added
  name has nothing to fall back on, so both are "not an archive" and the file opens as one. A local confirm that outran
  the routing deadline is the host's `Undecided`, as for any name: the listing shows the drive's own wait.
- **A table edit** unregisters every archive route whose name no longer admits its format (removed, or moved between
  rows; `NameVerdict::admits`), under the same lock a registration re-checks the table in force under, so a confirm that
  ran on the old table can't land a route after the sweep. Then every listing re-reads, and one inside an archive that's
  a plain file now lands on the folder holding it.

## Self-extracting RAR (an `.exe` with an archive appended)

Old SFX installers (a Windows stub with a RAR appended, `setup.exe`) open like any RAR. Decision (the contributor's and
the maintainer's, getcmdr/cmdr#1591): **every `.exe` row stays a plain file**, and the bytes decide only when Enter
asks.

- **A second tier in the ONE suffix vocabulary** (`cmdr_fs::archive_format`): `format_for_name` / `is_archive` / the
  pure splits believe the direct table alone, so `setup.exe` is never an archive by name (no Enter popup, no `archive`
  role, no write route). `sniffed_format_for_name` (`.exe` → `Rar`) and `sfx_boundary_candidate_at` (the split that also
  stops at an `.exe`) are the sniff tier, asked only where bytes are read anyway. Never a second detector.
- **The probe** (`src/sfx.rs`, `ArchiveVolume::sniff_sfx_offset`): ONE read of the file's first 1 MiB plus eight bytes
  (`SFX_SCAN_LIMIT`; one `pread` locally, one ranged read on a remote parent; a source that returns short is looped), an
  in-memory search for a RAR 5 or RAR 4 signature that STARTS inside the limit, then a full parse from each hit (the
  first four) through `OffsetSource`; the archive must parse (a header-encrypted one counts, it needs a password). So a
  fake marker in the stub, a truncated archive, or a signature past 1 MiB stays a plain file. **Why 1 MiB:** real stubs
  are tens to a few hundred KiB, and a plain `.exe` (the common case, a miss) must cost a bounded read, never a walk
  over a multi-gigabyte installer; erring past the bound is the safe side (the file launches as it always did).
- **The verdict cache** (`SfxVerdicts` in the host's `sfx_routing.rs`, owned by its `VolumeManager`; this crate keeps no
  state and only asks through `ArchiveVolume::sniff_sfx_offset`'s lookup closure): by path, valid for the
  `(size, mtime)` it was read at, so a replaced file is scanned again; a plain verdict is kept too; 256 entries, oldest
  out. A timeout, a cancel, or an unopenable file is never cached.
- **Where the probe runs, and where it doesn't.** Only (1) Enter on an `.exe` (`probe_sfx_archive`, the FE
  `entry-activation.ts`), which leaves the verdict behind, and (2) a path genuinely INSIDE an `.exe` (a non-empty inner
  path no plain file has: history, a restored tab, Go to path, an F3 or a copy of an entry), which probes on demand. So
  the host's cheap lexical gate (`app_path_routes_over_its_parent`) passes a path inside an `.exe`, or the viewer, copy,
  and stat open it with `std::fs` and fail (`notFound`, `Not a directory`). The `.exe` ITSELF (a copy's source, the
  viewer, a stat, a watcher, `resolve` of its path) only consults the cache, with no I/O, so a path that merely ends in
  `.exe` costs nothing. `resolve_local_only` (the sync walkers) and every pure split ignore the tier.
- **The FE's memory.** A hit is remembered by path (`confirmed-sfx-archives.svelte.ts`, reactive), and every pure
  boundary check in `archive-paths.ts` reads it, so pane capabilities (read-only), drag (copy), and transfers agree with
  the backend. Enter's probe fills it; a listing that enters an `.exe` it doesn't hold yet (a restored tab, history, Go
  to path) asks the same probe first (`listing-loader.ts`), which also lets the backend route a listing of the `.exe`
  itself, which reads only the cache.
- **Enter:** a hit browses the archive; a miss launches as before. Past `SFX_PROBE_DEADLINE` (2 s, `sfx_routing.rs`) the
  file counts as a plain program, so the worst case is an SFX that launches as one, today's behavior. A stall (300 ms)
  shows the existing "Opening {file}…" toast; Esc (the pane's loading-cancel route) cancels and launches nothing.
- **Read-only.** SFX reuses `ArchiveFormat::Rar`, so it is read-only everywhere; the host mints the volume with
  `with_sfx_offset` and every byte source it opens (local `pread`, remote parent, later reads) is shifted by it. Its
  registry id carries the offset. A multi-volume SFX isn't supported: `OffsetSource` opens no siblings.
- **Measuring the cost.** One debug line per probe, target `sfx_probe`:
  `SFX probe: backend=Smb bytes_read=… elapsed_ms=… verdict=sfx-rar|not-an-archive|timeout|cancelled|unreadable`, no
  path. The file log always has it (`cmdr.log`, Debug); on the terminal, `RUST_LOG=sfx_probe=debug pnpm dev` (the target
  is the bare `sfx_probe`, so a `cmdr_lib::` prefix matches nothing; the verbose toggle shows it too). `backend` is the
  parent volume's kind: an OS-mounted share (`/Volumes/<share>`) reads as `Local`; a direct session reads `Smb`. A cache
  hit reads `bytes_read=0`. Model: about one round trip plus 1 MiB over the link's bandwidth (LAN ~5–20 ms, VPN ~50–200
  ms, MTP ~100 ms–1 s).
- Tests: `src/sfx_test.rs` (the fixtures: a fake PE stub plus an appended RAR, a plain `.exe`, a fake marker, a
  signature past 1 MiB, the single-read window, the cache hit, local and remote browsing) and `sfx_routing.rs`'s tests
  (no scan on a pass-through, read-only, cancel).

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
`src/confirmer_test.rs` the parent-aware confirm (the local-or-remote fork, a folder named `foo.zip`, a mislabeled file,
and the sniff's refuse-typed routing on a missing primitive or a transient fault). `src/volume_compressed_test.rs`
drives a single compressed file through the trait on a local and a remote parent (the listing's unknown size, a copy's
read of unknown length and its compressed progress, `unknown_length_files`, every codec over `read_range`); the copy
engine's own cells are `crates/cmdr-operations/src/transfer/volume/strategy_compressed_file_tests.rs` and
`unknown_length_tests.rs` beside it. The reading-core, mutation, and watch tests live with their modules.

## Left for later

`ArchiveVolume` (browse + extract + `scan_for_copy`) and backend routing (§ "Routing and lifecycle") are landed:
`VolumeManager::resolve`, the shared `src/boundary.rs` detector, the archive LRU, the read-only write guards, the live
content watch, zip mutation (browse + extract + edit, local and remote-hosted), and the lean append that adds to a zip
without rewriting it (`src/mutation/DETAILS.md` § "Adding without rewriting"). What's still ahead is tracked in GitHub
issue [#260](https://github.com/getcmdr/cmdr/issues/260).

"Open with" on a file inside an archive launches the app on a fresh read-only copy, with its own
persist-until-next-launch lifecycle: `apps/desktop/src-tauri/src/file_viewer/DETAILS.md` § "Open with on a routed file".
A file inside a zip Cmdr can write gets a working copy instead, whose saves go back into the zip, from Enter and F4 too:
`apps/desktop/src-tauri/src/remote_edit/DETAILS.md` § "Files inside a zip". In every other archive Enter opens the
viewer.

A REMOTE source copied INTO a zip (an MTP/SMB file dropped onto an archive) now works: the source subtree is pulled to a
local scratch dir first, then the ordinary local ingest runs against the pulled bytes (source-side pull in
`crates/cmdr-operations/src/archive_edit/DETAILS.md`). The archive itself may be local or remote independently.

## `is_writable()` answers for the VOLUME, not for the zip

`ArchiveVolume` declares `is_writable() == false`. ⚠️ That declaration never reaches the frontend: an `ArchiveVolume` is
registered under a `routed_volume_id` (`archive-{16 hex}`), an id that never appears in the discovered `LocationInfo`
list, so `enrich_from_volume_registry` never sees it and no `VolumeInfo.capabilities` is published for it. The
declaration exists for the conformance assertion and for backend-side callers. That is NOT a claim that a zip can't be
edited: a zip CAN, through the app's managed archive-edit flow, which rewrites the whole archive through a staged temp
and never mutates through this volume. ❌ Never flip the predicate to track editability — the frontend resolves an
in-archive pane's write capability from the PATH (`pane/volume/volume-capabilities.ts`, `capabilitiesForPane`),
precisely because the volume can't answer it. `conformance::assert_writability_matches_the_mutations_offered` pins the
declaration against the refusals.

## Document containers are zips you can edit

The enum and its suffix table live one crate down, in `crates/cmdr-fs/src/archive_format.rs`; what the variant means is
here.

`.docx`, `.xlsx`, `.pptx`, `.jar`, `.apk`, `.epub`, `.ipa`, `.xpi`, `.vsix`, and `.whl` map to `ArchiveFormat::Ooxml`.
They are zips down to the last byte: they read through the identical code path (one shared match arm in the index
parser, the same `PK\x03\x04` magic confirm), and the host's write guard (`ensure_archive_writable` in
`crates/cmdr-operations/src/archive_edit/routing.rs`) admits `Zip` and `Ooxml` alike.

**Decision/Why**: David decided documents and packages are editable
([#1736](https://github.com/getcmdr/cmdr/issues/1736)): Cmdr lets a person edit anything it can technically handle, and
keeping them read-only was a poor design decision. A person who renames or deletes a part of a Word file asked for that
edit; what Cmdr owes them is that nothing ELSE changes.

**Why `Ooxml` is still its own variant**: what's around the bytes differs. An edit adds no `__MACOSX` sidecar to a
document (below), and Compress never creates one (`creatable_format` reads the built-in table and refuses it: Compress
makes archives, and a fresh `.docx` of someone's files opens in no app). The same names also default Enter to Open
(`apps/desktop/src/lib/file-explorer/pane/DETAILS.md` § "Enter-behavior policy (archives and bundles)") and may claim a
document in `cmdr-about`'s sniff. `label()` answers `"zip"` for it (the container it genuinely is) and it is excluded
from `every_label_round_trips_through_format_for_name`: one variant covers 10 suffixes, so no label round-trips to it.

**What keeps an edited document intact** (the mutator's guards, `src/mutation/DETAILS.md` § "Documents"):

- **An EPUB's `mimetype` stays the first entry, STORED, with no extra field.** OCF requires it, ODF the same of an
  OpenDocument file. A kept `mimetype` raw-copies in place (the full rewrite keeps the original order; the lean append
  adds behind everything). One the edit WRITES (an Overwrite, a re-add) goes first, stored and bare, and forces the full
  rewrite. The rule follows the entry, not the format, so an `.odt` the person added as an extension (which registers as
  `Zip`) gets it too. Pinned by `src/mutation/mutator_document_test.rs`.
- **No `__MACOSX` sidecar goes into a document.** A copy-in sets `Changeset::document` from the archive's name
  (`is_document_container`), and the mutator then writes no AppleDouble entry: Word, an EPUB reader, or the JVM would
  meet a stray `__MACOSX/` part. A plain zip keeps its sidecars. Pinned by `mutator_apple_double_test.rs` and
  `copy_into_tests.rs` (macOS only: the sidecars come from real xattrs).

**What an edit costs a document, said rather than blocked**:

- **A signed package loses its signature on ANY edit**: a `.jar`'s `META-INF/*.SF` / `.RSA`, an `.xpi`'s
  `META-INF/mozilla.rsa`, a `.vsix`'s `.signature.p7s`, an `.ipa`'s `_CodeSignature`, and a signed Office file's
  `_xmlsignatures/` all hash entries the edit changed, so verification fails (Java refuses a tampered signed jar, iOS
  won't install the `.ipa`). An `.apk`'s v2+ APK Signing Block sits between the last entry and the central directory and
  signs both: the full rewrite drops it (it's no entry, so nothing copies it), and the lean append keeps it in place but
  writes new entries and a new directory behind it, which it no longer covers. A `.whl`'s `RECORD` lists every file's
  hash, so an installer that checks it refuses a changed one. Re-signing is the owner's job, with their key. The
  frontend says so before such an edit (`isInsideSignedPackage` in `pane/volume/archive-paths.ts`, by name: `.apk`,
  `.ipa`, `.jar`, `.vsix`, `.whl`, `.xpi`): a sentence in the delete dialog's archive banner, and a note under the copy
  and move dialog's path for a copy or move into one or a move out of one, which "Skip confirmation" never skips.
- **A new OOXML part is unknown to `[Content_Types].xml`** unless the person edits that too, and Word may then offer to
  repair the file. Replacing an existing part (an image under `word/media/`) has no such cost.

The frontend mirrors the guard with two suffix lists in `pane/volume/archive-paths.ts` (browsable vs writable), and
tests there parse this crate's `SUFFIXES` table: the browsable list must equal it, and the writable one must equal its
`Zip` and `Ooxml` rows.
