# RAR reading: details

Read this before any non-trivial work here: editing, planning, reorganizing, or advising. Built under issue #726 (the
design came from `docs/specs/rar-read-plan.md`, since wiped).

## Decisions and scope

- **Read only, forever.** No RAR encoder or writer. `ArchiveFormat::Rar` is unwritable because it isn't a zip (`Zip` or
  `Ooxml`), so `ensure_zip_writable` needed (and ❌ must get) no change. Comic archives route to their container: `.cbr`
  RAR, `.cb7` 7z, `.cbt` tar, all read-only, and `.cbz` a zip, writable like one (it's a user-assembled image archive;
  nothing breaks if a page is renamed). Enter on any of them follows the `zip` key of `archive-enter-policy.ts` (default
  Ask, which offers Open), with no `comic` key of its own.
- **Clean-room references only.** Allowed, with attribution: RARLAB's public technote, libarchive's
  `archive_read_support_format_rar{,5}.c` (BSD-2), rar-codec's `read.rs` in `danalec/rgx` (Apache-2.0), and rarchive
  (MIT, `gelenmedya/rarchive`). ❌ Never UnRAR, the `unrar` crate, or 7-Zip's `Rar*` decoders (they carry the UnRAR
  restriction). Ported code gets an SPDX/attribution header in the file AND a credit in
  `scripts/check/checks/third-party-vendored.json` in the same commit (that list feeds the shipped notices); today
  that's rarchive, for the RAR 4 KDF layout.
- **Our own container parser, sans-IO, over `ArchiveByteSource`**, so every parent (local, SMB, MTP, SFTP, restic) works
  with no new code; compcol only decodes. **compcol is young** (first release 2026-09, 14 stars, breaking changes in
  minors; verified 2026-11-28), which is why it sits behind `decode.rs`, the minor version is pinned, and the goldens
  and fuzz targets watch it. If it disappoints, rarchive (MIT, broader coverage including ARM) is the obvious second
  source, ❌ not without David's call.
- **`is_sequential` is true for every RAR, solid or not.** The one-pass producer seeks past an unwanted non-solid entry,
  so a non-solid archive costs O(wanted bytes) through it and a solid one O(group prefix); `open_read` of a non-solid
  entry is direct. So the one-pass route is never worse on decode cost, and the per-archive solid flag never has to
  reach the name-only `is_sequential`. The cost, as for every 7z: members land in archive order with no per-file retry
  (`crates/cmdr-operations/src/transfer/DETAILS.md` § "Scope: streaming writes only").
- **A later part is no archive by name** (`../../../DETAILS.md` § "Routing and lifecycle"). A set whose first part a
  user renamed to look like a later one isn't browsable; accepted. Enter on a dimmed later part opens the set from its
  first part when the folder holds it, else the part as a plain file.
- **A missing later part fails the whole listing** (`MissingVolume`), never a partial one: a file's header sits in the
  part where the file starts, so a partial list would silently omit files.
- **SFX `.exe` archives** open through a probe, not by name (`../../../DETAILS.md` § "Self-extracting RAR"). **Out of
  scope**: RAR 1.4 (its `RE~^` signature doesn't confirm, so Enter opens it with the default app), RAR 1.5 data
  (compcol's `rar1` isn't license-clean), and the ARM filter (compcol lacks it; #1593).
- **The user sees generic copy for named refusals**: `volume_errors.rs::to_volume_error` collapses `Unsupported` into
  `NotSupported` and every cap into `ArchiveTooLarge`, so `Unsupported("RAR 7 large dictionary")` and the caps' names
  are log text. ❌ Don't promise them in UI copy. `MissingVolume` is the exception, typed end to end
  (`MissingArchivePart` in the listing reason and `WriteOperationError::ArchiveMissingPart`, ❌ never `NestedArchive`'s
  English `IoError` fallback).
- **One password per archive**, like 7z. RAR allows a different password per file (rare); a member that fails with the
  archive's is `WrongPassword` for that member only.
- **Tests never need RARLAB tools**: fixtures and goldens are checked in, and the tools only regenerate them (§ "The
  oracle"). The header-decryption path isn't fuzzed yet (#1594).

## What reads today

- **RAR 5 lists** in full: every header type, every extra record, links, modes, times, encryption flags. **RAR 4 lists**
  too: main, file, new-style sub-blocks, and end blocks parsed, the old 0x75–0x79 blocks skipped by size, Unicode names,
  DOS and extended times, Unix symlinks, modes, and encryption flags.
- **Entries held whole in one volume read, stored or compressed, solid or not, encrypted or not**, through `open_read`
  and the one-pass extract alike, checksum verified: RAR 5, RAR 2.9–4.x (LZ, PPMd, and the standard VM filters), and RAR
  2.x outside solid groups (§ "Solid groups"). Header-encrypted archives list with their password (§ "Encryption").
- **Refused typed, before a byte moves** (`read::plan`, `decode::codec_for_run`): a file split into a part the set never
  reaches, an entry of unknown size inside a longer run, a solid member behind one of those in its group, an encrypted
  stored entry of unknown size, a stored member or RAR 2 data in a solid group, RAR 7's large-dictionary algorithm, RAR
  1.5 data, an unknown algorithm version, RAR 2.0's cipher (and older), and an unknown RAR 5 cipher version are
  `Unsupported`; a RAR 5 window or a KDF cost over its cap is `TooLarge`; an encrypted entry with no password is
  `Encrypted`; a hard link with no earlier regular file to point at, a solid member with no group to continue, encrypted
  data that isn't whole AES blocks, and a stored entry whose packed and unpacked sizes differ (past an encrypted one's
  padding) are `Corrupt`. A decoder that refuses mid-stream is `Corrupt`, `Unsupported` for a feature compcol lacks (RAR
  5's ARM filter, a custom RAR 3 VM program), or `TooLarge` for a RAR 4 PPMd model over its cap (§ "Decoding"). To the
  user, `Unsupported` is the generic "not supported" copy, and `TooLarge` an archive too large to read
  (`volume_errors.rs::to_volume_error`).
- **Unknown size (RAR 5 file flag 0x8, what `rar -si` writes) reads like a single `.gz`**: the tree lists no size
  (`RawEntry::size` `None`, ❌ never a made-up `0`), `ArchiveIndex::unknown_length_files` counts it for the copy's scan,
  and `open_read` declares no length and reports `stored_progress` over the entry's packed bytes (counted by
  `Parts::tapped`), so the copy decodes it once with honest progress, or measures first for a destination that needs a
  length (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` § "A source of unknown length"). Decision: it reads
  only ALONE (non-solid, or a solid group's first member): compcol's `rar5` with no size stops at the FIRST last-block
  flag, and the next member's start would be unknown, so a run through one is `Unsupported`. Compressed data decodes to
  its last-block flag under `format::rar_unknown_size_limit` (`TooLarge` past it; the only output bound such a stream
  has, the why beside the constant), checksummed with one chunk held back so a damaged entry still never delivers its
  end; stored data is its packed bytes, unless encrypted (the padding can't be told from the file: `Unsupported`). A
  one-pass extract can't take one (it declares each member's length up front), so `open_members_extract` refuses a
  request naming one `Unsupported`, and the copy engine sends such a file through its per-file leaf instead. libarchive
  and `unar` refuse these entries; `rar` reads them.
- **Multi-volume sets list and read whole** (§ "Multi-volume sets"): every part's headers, a file split across parts one
  entry, read across them through decryption and decoding, solid runs included. A missing part is `MissingVolume`,
  naming it. A later part opened on its own refuses `Unsupported`: RAR 5's main header carries a volume number, and a
  RAR 4 part without the first-volume flag (0x100) refuses at its first file continuing from an earlier part (RAR before
  3.0 never set that flag, so a missing flag alone proves nothing).

## Format notes (RAR 5)

From RARLAB's technote (<https://www.rarlab.com/technote.htm>, verified 2026-11-28) and the fixtures.

- **Two different `0x8` flags**: header flag 0x8 is "data continues from the previous volume" (in the first volume,
  `Corrupt`); file flag 0x8 is "unpacked size unknown" (the size lists as unknown and the golden says `null`).
- **vints**: up to 10 bytes; RAR pads a reserved vint with `0x80` bytes, so non-minimal encodings are legal. An 11th
  byte, or a 10th byte with anything past bit 63, is `Corrupt`. The header-size vint is at most three bytes (2 MiB).
- **Header CRC32** covers the header from its size field through the extra area; a mismatch is `Corrupt`.
- **Header order**: the main header comes right after the signature (after the encryption header with `-hp`), else
  `Corrupt` at open. libarchive tolerates its absence; RAR doesn't, and neither do the goldens. A header of size 0 or 1
  can't hold its type: `Corrupt` (this is why five libarchive "decoder" fixtures refuse at open).
- **The extra area is the header's last `extra_size` bytes**; one that overlaps the fixed fields is `Corrupt`, and so is
  a record, a name, or an owner string that runs past what's left (`vint::Fields` checks every read).
- **End of archive flags may be missing**: libarchive's `rar5_bad_tables` and `rar5_solid_window_grow` end with an end
  header holding no flags field, and RARLAB's `rar` extracts both, so a missing field reads as no flags.
- **Names** are UTF-8 with `/` separators. A Unix name with bytes that weren't text carries them as U+E080–U+E0FF plus a
  U+FFFE marker anywhere in the string; `v5::decode_name` maps them back and decodes best-effort. The sanitizer sees the
  result, like every format's names.
- **Times**: the high-precision time record wins over the header's Unix `mtime`; FILETIME converts from 1601, and
  nanoseconds drop (the tree keeps seconds). **Modes**: host OS Unix only, low nine bits, `0o000` reads as `None` (as
  tar and 7z read it); a Windows host records no mode.
- **Links**: redirection types 1–3 (Unix symlink, Windows symlink, junction) and unknown types list as symlinks of size
  0 with no bytes to read; any data they carry never reaches a reader (a listed size the read didn't deliver failed a
  folder copy `SourceChanged`). Their target is the record's (`../DETAILS.md` § Links), and an absolute Windows one
  (types 2 and 3) is `Unreadable`. Types 4–5 (hard link, file copy) list as files and read their target's bytes,
  resolved once at parse (`walk::resolve_link`) by SANITIZED name to the latest EARLIER entry under it, which must be a
  regular file. A later entry, a link, a directory, or itself reads `Corrupt`. ❌ A target is never joined onto a path.
- **Service headers** (`CMT`, `QO`, `ACL`, `STM`, `RR`) are parsed for their bounds and never become nodes. The
  quick-open record is a possible future speedup only: the technote warns that listing and extraction must read the same
  headers, so it'd have to serve both.
- **Solid groups**: an entry with data and the solid bit (compression-information mask 0x40) continues an earlier
  member's dictionary. Entries with no data (directories, links) neither open nor break a run, so a solid entry with no
  earlier data entry is an orphan. The walk records each regular file's `group_start` (§ "Solid groups").

## Format notes (RAR 4)

From RARLAB's RAR 2.x–4.x technote (`technote.txt` in the RAR 4 distributions), libarchive's
`archive_read_support_format_rar.c` (BSD-2), and the fixtures (verified 2026-11-28).

- **Blocks**: `HEAD_CRC` u16, `HEAD_TYPE` u8, `HEAD_FLAGS` u16, `HEAD_SIZE` u16 (the whole header), then the type's
  fields; flag 0x8000 adds a data area. The signature is itself the marker block. A `HEAD_SIZE` under seven is
  `Corrupt`, so every block advances the walk.
- **CRCs**: the low 16 bits of the CRC32 from `HEAD_TYPE` to the header's end, checked on main, file, sub-block, and end
  blocks. The old blocks (0x75 comment, 0x76 authenticity, 0x77 old sub-block, 0x78 recovery, 0x79 signature) and
  unknown types are skipped by `HEAD_SIZE` plus their `ADD_SIZE` without a check: their CRCs cover different spans per
  type, and nothing in them reaches the listing; a wrong size lands the walk on a header whose own CRC catches it.
- **Main header**: right after the signature, else `Corrupt` (the five hostile libarchive fixtures). Flag 0x200 adds an
  encryption-version byte; 0x80 is header encryption.
- **File header**: `PACK_SIZE` is the data area's length (plus `HIGH_PACK_SIZE << 32` with flag 0x100, likewise the
  unpacked size), `METHOD` 0x30 is stored, flag 0x10 solid, 0x04 encrypted (with an 8-byte salt after the name under
  0x400), 0x01 / 0x02 split before / after. New-style sub-blocks (0x7a: `CMT`, `RR`, `AV`) share the layout and never
  become nodes.
- **Names**: flag 0x200 means `OEM bytes \0 encoded UTF-16` (RAR's high-byte compression, `v4::decode_unicode`, capped
  at `NAME_SIZE` units), or UTF-8 throughout when there's no zero byte. Without it, valid UTF-8 reads as UTF-8 and
  anything else as CP437. RAR 4 stores `\` as the separator; the parser turns it into `/`, as every RAR tool shows it,
  so the tree, the quarantine list, and the goldens all see the same name.
- **Kinds**: a directory has all three dictionary bits (0xe0) set, or the directory attribute of its host (DOS 0x10 for
  hosts 0–2, `S_IFDIR` for Unix host 3; a Unix mode's 0x10 is group-write). A Unix symlink is host 3 with `S_IFLNK`; its
  stored data is the target, and it extracts to nothing. **Modes**: host 3 only, low nine bits.
- **Times**: `FTIME` is a DOS date-time, the writer's wall clock, read in the system zone through
  `zip_times::wall_clock_to_unix` (tests inject a zone through `parse_in`). The extended-time record (flag 0x1000) adds
  the odd second to the mtime; its sub-second bytes drop.

## Multi-volume sets (`volumes.rs`, `walk.rs`)

- **Names come from the first part's own file name**, ❌ never from inside the archive (RAR 5's metadata record carries
  an "original archive name"; it's ignored), and they're generated, ❌ never found by listing the folder (a remote
  listing is expensive and can't be trusted complete). Numbered (every RAR 5 set, RAR 4 with main flag 0x10): the LAST
  digit run before the extension counts up, keeping its width until it outgrows it (`part9` → `part10`) and the name's
  case. Old style (RAR 4 without 0x10): `name.rar`, `name.r00`…`name.r99`, `name.s00`…, up to `name.z99`, past which
  it's `Unsupported`. A name that can't number its parts (no digits, or no name: a parse told none) is `Unsupported`.
- **The sibling seam is the byte source itself**: `ArchiveByteSource::sibling(name)` opens the file beside it, `None`
  when it isn't there, an error for anything else (so a dropped SMB session never reads as a missing part). The volume
  layer's sources answer it (`volume_streams.rs`' `LocalArchiveFile` by app-path arithmetic crossing to native once,
  `volume_remote_source.rs`' `VolumeByteSource` through the parent's `get_metadata`, then a handle of the part's own;
  `TailCachedSource` passes it through), so every place a source already travels (the parse, `open_read`, the one-pass
  extract, `item_xattrs`) carries it with no signature change. ❌ No part's source is cached in the index: it outlives
  reads, so a read opens the parts its segments need, one at a time (`volumes::Parts`), and drops them with it.
- **The walk** (`walk::walk`): the first part's main header has the volume flag and its end header (RAR 5 flag 0x1, RAR
  4 `ENDARC_NEXT_VOLUME`) says another part follows; with no end header, a file left split does. Each later part must be
  the same RAR version, carry the volume flag, and sit where it says (RAR 5's volume number, required; RAR 4's end-block
  number, counted from 0, when recorded), else `Corrupt`. Up to `volumes::MAX_VOLUMES` (10,000) parts, `TooLarge` past
  it. A header-encrypted part has its own encryption header (RAR 5) or salted blocks (RAR 4); each part entered grants
  the key ring one more derivation (`KeyRing::begin_volume`), so per-part keys are bounded by the part cap, not by
  `RAR_KDF_MAX_DERIVATIONS`.
- **A split file is one entry of several `Segment`s** `(part, offset, len)`. Its continuation header (header flag 0x8 in
  RAR 5, file flag 0x01 in RAR 4) is the next file header RAR writes, in the next part, and must match: the same name,
  the same unpacked size, the same cipher, salt, and IV, else `Corrupt`; a split file that never continues is `Corrupt`
  too. The listing's size, times, and mode come from the first header; the checksums and the encryption flags from the
  LAST.
- **Checksums**: every part's header but the last records the CRC32 (and BLAKE2sp, with `-htb`) of THAT PART's packed
  bytes, encrypted ones as stored, ❌ never tweaked; the last part's covers the whole unpacked file, tweaked when the
  file is encrypted with RAR 5's tweak flag, which only the LAST part's encryption record carries (verified on
  `cmdr5_volumes_encrypted`, `cmdr4_old_volumes`, `rgx5_mv`, and `rar_multivolume` by hashing each part's data,
  2026-11-29). `read::Packed` checks each part's bytes as they pass, so a damaged middle part fails `Corrupt` at its own
  boundary.
- **Index cache freshness** (`read/cache.rs`): the index records each later part's `(name, size, mtime)` as the walk
  opened it (`PartStamp`). A local lookup re-opens every later part and compares (stat-cheap). A remote LISTING trusts
  them (each check is a `get_metadata` round trip, and this is every listing's path), while the read paths
  (`open_stream`, `open_sequential_extract`, through `load`) check them all, since a stale part would feed wrong
  offsets. A changed or gone part drops the entry and re-parses, which then names what's missing. Remote cost: N parts
  are N `get_metadata` plus N header walks per parse, and N more `get_metadata` per read; fine for tens of parts, slow
  for hundreds.
- **The content watch** (`src/watch/`) watches the first part's folder and matches the set's later parts too, by the
  names the cached index read (`ArchiveIndexCache::later_part_names`), so a rewritten `part3` refreshes the open panes
  and its next lookup re-parses. Remote parents have no watch.

## The read-ahead (`read_ahead.rs`)

RAR headers sit at the front, interleaved with data, so a remote parent would pay one round trip per header. The walk
owns a forward window: the first is 64 KiB; when a header straddles the window's end after it served several, the next
doubles (up to 1 MiB); when the walk skips a data area longer than the window, the next shrinks to a quarter (down to 4
KiB). So 12,000 small files list in a handful of ranged reads (`volume_rar_test.rs`), and an archive of big files costs
a few KiB per header instead of a megabyte (`hostile_test.rs::big_files_list_without_reading_their_data`).

Decision: the window lives in the walk, ❌ not as a decorator on the source. `volume.rs::open_remote_source` builds ONE
format-agnostic source that `load()` hands to both the parse and every entry read, so a forward cache there would
re-buffer entry data and need a per-format switch in the volume layer.

## Integrity (`checksum.rs`)

Every read verifies the CRC32 the header recorded and the BLAKE2sp hash record (`rar -htb` writes only the latter); a
mismatch is `Corrupt`. The check runs before the entry's LAST chunk goes out, so a corrupted entry that fits one chunk
delivers nothing. An entry that recorded no checksum at all has nothing to check; encrypted too, with no password check,
it refuses (§ "Encryption"). BLAKE2sp is written from its spec (RFC 7693's BLAKE2s, plus the BLAKE2 paper's tree
parameters), since the `blake2` crate can't set them; no code is ported, and the RFC's `abc` vector plus the `-htb`
fixtures pin it.

## Decoding (`decode.rs`)

The only file that imports `compcol` (MIT, `#![forbid(unsafe_code)]`, `no_std`; facts below verified by reading its
source: 0.8.0 on 2026-11-28, and `rar3` and `Error` again in 0.8.3 on 2026-12-24). It picks the decoder, sizes what it
may allocate, drives it, and maps its errors.

- **Which decoder**: RAR 5 compression version 0 → `rar5`; version 1 with bit 0x100000 (version-1 dictionary bits over
  the version-0 algorithm) → `rar5` too; version 1 without it → `Unsupported("RAR 7 large dictionary")`. RAR 4 `UNP_VER`
  29 and 36 → `rar3`; 20 and 26 → `rar2`; 15 → `Unsupported("RAR 1.5")` (compcol's `rar1` isn't license-clean).
- **RAR 5 dictionary bits** (the technote counts bits from 1): mask 0x7c00 is N, `128 KiB << N`, at most 15 in version 0
  (else `Corrupt`); version 1 adds mask 0xf8000's fraction in 32nds, rounded up to a power of two.
- **Window sizing**: `max(min(dict, 8 MiB), min(dict, next_pow2(unpacked)))`, at least 128 KiB, `TooLarge` over
  `format::RAR5_WINDOW_LIMIT` (1 GiB). The 8 MiB floor: compcol refuses a filter whose block exceeds half the window,
  and filter blocks reach 4 MiB, so a smaller window turns a real executable `Corrupt` (`cmdr5_x86` pins it). compcol
  CLAMPS a larger request silently and allocates eagerly, so the cap is checked before it's constructed.
- **RAR 3 streams**, whatever the packed size: compcol (since 0.8.1) decodes the input as it arrives and holds a few
  hundred KiB of it, about 4.3 MiB of output (it releases output one dictionary behind), and the 4 MiB dictionary. So no
  packed size is refused, and output comes in bursts of about 4 MiB. The end of a solid member's data (its end marker
  sets up the next member) is read before the member's last output goes out, so the pump never leaves it unread
  (`decode_test.rs::rar3_unpacks_the_same_from_feeds_of_any_size`).
- **RAR 3's PPMd model** is sized by a byte in the stream, 1 to 256 MiB, at any block that starts a new one.
  `format::RAR3_PPMD_MEMORY_LIMIT` (128 MiB, the most `rar`'s `-mc` switch takes) goes to compcol's
  `with_max_ppmd_memory`, which refuses before allocating and frees the old model first, so one is the peak. compcol
  answers `Unsupported` for this, a feature it lacks, and an allocation the system refused alike, so `Unpacker::refusal`
  reads the member's first two bytes, where its first block's header is, and answers `TooLarge` when they ask for more.
  A header further into the member can't be found from outside the decoder and stays `Unsupported`; only a crafted
  archive has one. On an encrypted member `TooLarge` is `WrongPassword`: a wrong key's noise asks for too big a model
  one time in eight.
- **RAR 3 peak memory, measured** (heap of a whole read, x86-64 Linux, release, compcol 0.8.3, 2026-12-24, members made
  by `rar3_streams.rs`; "solid" reads the second of two such members). It doesn't move with the packed size:
  - LZ, alone and solid: 9.0 MiB at 50, 300, and 1,000 MiB packed.
  - PPMd with a 128 MiB model, alone and solid: 137 MiB at 50, 300, and 1,000 MiB packed.
  - Re-measure with `rar4_big_member_test.rs::rar4_peak_memory` (a few minutes; its comment has the command).
- **Why 1 GiB for the RAR 5 window**: it's compcol's own maximum, so every archive up to `-md1g` opens (WinRAR users do
  pick 1 GB dictionaries for big backups), and the sizing rule keeps the common case small. RAR 7's `-md2g` / `-md4g`
  stay on the version-0 algorithm and refuse `TooLarge` only when the run's data is over the cap.
- **RAR 2 rides on its CRC alone**: compcol's README says `rar2`'s audio, long-match, and long-distance paths were never
  verified against a real RAR 2 archive, and today's `rar` can't make one.
- **The pump** (`Unpacker::next_member`, once per member of a run): feeds ≤ 64 KiB of packed bytes, drains ≤
  `CHUNK_SIZE` outputs, and requires exactly the declared size (short is `Corrupt`; the decoders never go past it:
  `rar5`'s constructor size is its only bound, as its `set_output_limit` is a no-op; `rar3` gets `set_output_limit`,
  `rar2` `with_unpack_size`). Feeding discipline: `rar5` queues ALL input it's given and decodes a block (≤ 16 MiB) only
  once it's whole, so a new feed goes in only after a call that wrote nothing with the last feed taken; that bounds the
  queue at one block plus one feed (`decode_test.rs::rar5_is_fed_a_block_at_a_time`). `rar3` takes a feed in pieces of
  `RAR3_PIECE`, so each call is short, and a member's packed bytes are followed by `RAR3_TRAILER` zeros: compcol holds a
  member's last 16 KiB back until as much follows them or the input ends, and then decodes all of it in one call. Those
  16 KiB can start 2,000 PPMd models, so that one call took 79 s with 128 MiB models; with the zeros behind them the
  longest call is 1.4 s, 32 models (both measured on x86-64 Linux, release, compcol 0.8.3, 2026-12-24). A sound member
  ends before the zeros. One cut short decodes into them and fails its CRC, which every RAR 4 file has.
- **Cancel**: the pump asks `gone` before every decoder call, ❌ not only through a failed send: data can unpack to
  nothing for as long as it likes (block after block that only announces the next), and nothing sent means nothing fails
  (`rar4_big_member_test.rs::closing_a_read_stops_a_member_that_unpacks_to_nothing`,
  `::the_consumer_is_asked_all_through_a_members_last_bytes`). A consumer has to let go for that: one that waits for the
  next chunk without looking for a stop waits as long as the archive likes, so the copy engine and the previews race the
  wait (`cmdr-operations`' `transfer/volume/stoppable_extract.rs`, the app's `file_viewer/materialize_stream.rs`).
- **Errors**: compcol's `Unsupported` → `Unsupported`; every other named variant and the `#[non_exhaustive]` `_` arm →
  `Corrupt`. A damaged byte fails `Corrupt` whether the decoder or the checksum catches it, and a late one (many chunks
  out) lands no partial file: the copy engine stages every write (`cmdr-operations`'
  `strategy_sequential_tests.rs::a_late_corrupt_rar_member_lands_no_partial_file`).
- **Throughput** (measured 2026-11-28, M3 Max, release, one decoder thread): RAR 5 83 MB/s, RAR 5 solid 69 MB/s, RAR 4
  214 MB/s; faster than `unar`'s decoder except on RAR 5 solid (0.42x), and 5–8x behind RARLAB's multi-threaded `rar t`.
  Method, corpus, and the re-measure recipe (`throughput_test.rs`): `docs/notes/rar-decode-throughput-2026-11-28.md`.
- **Peak memory per read**: the window (or, for RAR 3, the numbers above) plus one feed, one output chunk, and the
  bounded channel. Each read owns its decoder, so N concurrent reads hold N windows or models.
- **What several reads add up to**: nothing counts decoders or caps their sum; who asks bounds how many run. A copy
  decodes one file at a time, and one operation runs per drive (`cmdr-operations`' lanes). Ask Cmdr's `inspect_file`
  reads 4 at once per call: 4 × 137 MiB at most for RAR 4, or four RAR 5 windows. The viewer and "Open with" add one per
  file someone opens, Quick Look one, and a listing never reads a member. So the PPMd limit is never what a sum turns
  on: a RAR 5 window may be eight times as big.

## Solid groups

- **What a group is**: a run of regular files where each after the first carries the solid flag (RAR 5
  compression-information 0x40, RAR 4 file flag 0x10). The walk gives each regular file its `group_start` (the latest
  non-solid file, itself included), so every regular file between that one and it is a member. RAR 4's main-header solid
  flag (0x08) only says the archive has groups; the per-file flag decides membership, as in libarchive, so the walk
  doesn't read the main flag.
- **A read is a run** (`read::Plan::Data`): the entry alone, or its group's members from the start through it. One
  decoder unpacks the run (`decode::Unpacker::next_member` per member); the members before the target are decoded and
  dropped, the target delivered. RAR 5 feeds the members' packed data as ONE stream, the unpack size their sum, with
  each member's start registered by `add_file_boundary` (the x86 filters are relative to the file, so without it only a
  filtered member corrupts). RAR 3 runs `with_solid` + `begin_solid_member` per member, each member's data its own byte
  stream, with `set_output_limit` covering the whole run.
- **The window serves the run**: the LARGEST dictionary any member declares and the run's total (`codec_for_run`).
  libarchive never shrinks a solid window either; `rar5_solid_window_grow` (a later member declares a bigger dictionary)
  and `_shrink` pin both directions.
- **What a run can't pass through**: every member must have a known size (an unknown one leaves the next member's start
  unknown) and not continue into a part the set never reaches (an encrypted member is fine, § "Encryption"); a stored
  member or RAR 2 data in a run is `Unsupported` (compcol's `rar2` has no solid mode, and whether stored bytes join the
  dictionary is nowhere written down; no RAR writer we know makes one).
- **Cancel while discarding**: the discard reports every dropped chunk (`RunOut::dropped`): a single read asks the
  channel, a one-pass extract pulses (`../DETAILS.md` § "One-pass subtree extract"); closing F3 mid-prefix stops the
  decode within a chunk (`read::tests`, `solid_test.rs`).
- **A member let go of mid-read** (a one-pass consumer moved past it, `read::Sent::Released`): the last member of its
  run stops there, so outside a solid group the next run seeks; one with a wanted member after it in the group decodes
  its rest and drops it, since the dictionary needs it.
- **The one-pass extract** groups wanted members by run start, plans each group ONCE, for its last wanted member (❌
  never each member from the group's start: 20,000 files cost 4 s before the first byte, and it grows with their square,
  all of it deaf to a cancel), and decodes it ONCE, through that member; non-solid entries are a seek each, and unwanted
  ones cost nothing. Each wanted SANITIZED tree path resolves to the entry index the tree kept for it (the later of two
  same-named entries), and the producer matches on that index, ❌ never on a name (`patched5_duplicate` pins both
  routes). Hard links and file copies go after the pass, each re-reading its target, from its group's start when that's
  solid (rare: only `rar -oh` makes them, and a tee would have to buffer the target).
- **Readers that loop over members**: the only one that reads archive members without the user picking each is Ask
  Cmdr's `inspect_file` (up to 200 paths a call). Two or more members of one sequential archive in a call share ONE
  `Volume::open_sequential_extract` (`apps/desktop/src-tauri/src/tools/read/inspect/one_pass.rs`), the same "these
  members" extract a multi-FILE selection copy rides (`crates/cmdr-operations/src/transfer/volume/DETAILS.md` §
  "One-pass sequential extract"). A lone member, and any member that pass leaves out, still extracts alone, O(prefix)
  each. Its runner bounds how many start (4 at once, 5 s each, 20 s a call), but an abandoned read still decodes its
  whole prefix: `file_viewer/materialize.rs` checks its cancel flag between chunks, and a prefix sends none. Media tags,
  `cmdr-about`'s sniff, and icons read local files through `std::fs` and never reach a member (audited 2026-11-28).
- **Cost**: a single read of a solid member is O(its group's prefix) by nature, which is why `is_sequential` is true for
  every RAR. Decoder state isn't cached across reads.

## Encryption (`crypto.rs`)

Decrypt-only, RustCrypto's `aes` + `cbc` over keys we derive ourselves (facts from the technote, rarchive's RAR 4 notes,
and the fixtures, verified 2026-11-29).

- **RAR 5 content** (file encryption record, version 0): PBKDF2-HMAC-SHA256 over the password's first 127 characters
  (UTF-8) and the record's 16-byte salt, `2^lg2_count` iterations, is the AES-256 key; the SAME chain 16 iterations on
  is the hash key, 16 more the password check (XOR-folded to 8 bytes). One loop gives all three, on `sha2`'s raw
  compression (two per iteration once the HMAC pads are compressed). AES-256-CBC with the record's IV over the packed
  data, padded to 16 bytes.
- **The password check** (record flag 0x1): 8 bytes plus the first 4 of their SHA-256. All zeros or a tail that doesn't
  match judges nothing (`rar` skips it too; `unar` calls it wrong: `patched5_no_check`). Otherwise a mismatch is
  `WrongPassword` before any decode, and a match makes every later failure the archive's (`Corrupt`).
- **Tweaked checksums** (record flag 0x2): the header holds HMAC-SHA256(hash key, CRC32 as 4 LE bytes) XOR-folded to 32
  bits, and HMAC-SHA256(hash key, BLAKE2sp digest); `checksum::Verifier::tweaked` compares in that form.
- **RAR 5 headers** (`rar -hp`): an archive encryption header (same KDF fields, one salt per volume) right after the
  signature; every later header is a 16-byte IV plus the header AES-256-CBC encrypted and padded to 16. The first block
  gives the size vint (the same three-byte cap) before the rest is read. Data areas aren't header-encrypted; files carry
  their own records.
- **RAR 4** (file flag 0x04 with the 0x400 salt, `UNP_VER` 29 and up): SHA-1 over 2^18 rounds of
  `UTF-16LE(first 127 characters) + salt`, each followed by a 3-byte LE round counter; byte 19 of the running digest
  every 2^14 rounds is the IV, the final digest's first four words byte-swapped the AES-128 key. RAR 2.9's SHA-1 hashed
  whole 64-byte blocks in place and left their message schedule's last 16 words in the buffer, so a password of 28+
  characters changes the key material between rounds (`Sha1Stream`; `cmdr4_long_password` and `_over_127` pin it).
  Header encryption (main flag 0x80): each later block is an 8-byte salt plus the block AES-128-CBC encrypted under that
  salt's key and IV, padded to 16. RAR 4 has no password check.
- **RAR 2.0's own cipher** (an encrypted entry with `UNP_VER` below 29, and older) is `Unsupported`, ❌ never
  `Encrypted`: a prompt for a password we can't use would loop.
- **Blame**: with no check value deciding (RAR 4 always, RAR 5 without a usable one), a decoder error or a checksum
  mismatch on an encrypted member is `WrongPassword` (a wrong key feeds the decoder noise), and a header that won't
  parse right after the key took over is `WrongPassword` at listing. libarchive's `rar*_encrypted` give `d.txt` a
  password of its own: with the archive's it's `WrongPassword` for that member only, and a folder copy holding it fails
  up front.
- **Nothing to check against, refused**: an encrypted entry with neither a data checksum nor a password check (RAR 4
  never stores one) has nothing that could catch a wrong password: AES decrypts any key to bytes, and stored noise would
  land as the file. `read::servable_size` refuses it `Unsupported` (with or without a password, so never a prompt),
  except an empty one; either check alone is enough. An UNENCRYPTED entry with no checksum still reads: there the only
  risk is damage, which a checksum-less RAR always carried, and refusing would lock out archives other tools extract
  (`encrypted_test.rs::an_encrypted_entry_nothing_could_check_refuses_unsupported`).
- **Solid + encrypted**: each member is encrypted on its own (its own IV, padded to 16) while the decoder's dictionary
  carries across. RAR 5 decodes a run as ONE stream, so `decode::BlockFrame` follows each padded member's block sizes to
  its last block and drops the padding before the next member's blocks; RAR 3 decodes member by member anyway.
- **Key derivation is per operation**: a listing, one read, or one one-pass extract owns a `KeyRing` that derives each
  `(salt, cost)` once (`rar` writes one salt per session), wipes keys on drop, and stops a running derivation when the
  consumer leaves (`tx.is_closed()`, every 4,096 rounds). Keys aren't cached across reads: the index outlives the
  password's "remember for this archive" lifetime, so keys held there would outlive a forgotten password. A one-pass
  extract derives and checks every key before its first byte, so a wrong password writes nothing.
- **The KDF loops are written for the unoptimized test build**: the hash crates run at `opt-level = 3` there (root
  `Cargo.toml`), but this crate doesn't, so every iterator adapter or `Zeroizing` deref in a per-round step is a real
  call. RAR 5's chain (`Rar5Chain`) keeps U and the accumulator as state words over one block buffer whose padding tail
  never changes, and RAR 4's `rewrite_block` is a 16-word ring unrolled over literal indices. Measured on an idle M3 Max
  in a test build (2026-11-29): RAR 5 at 2^15 went 35 ms to 4 ms, a 127-character RAR 4 password 1.1 s to 0.28 s (a
  short one is ~10 ms, no rewrite). `crypto_test.rs` holds both to textbook versions.
- **Where it shows**: a wrong password at read time arrives on the stream (the derivation runs in the producer, off the
  executor), as zip's and 7z's do; a header-encrypted listing fails at parse. Both map to `NeedsPassword` through
  `volume.rs`, so the pane, the copy dialog, and the unlock flow are 7z's unchanged (`volume_rar_password_test.rs`).

## Caps

- Entries: `raw::MAX_TREE_NODES` file headers, `TooManyItems` past it (`parse_capped` takes a smaller cap in tests).
- Names: `raw::MAX_PATH_BYTES` over all of them, `PathsTooLong` past it. One name can run to its header's 2 MiB; past
  `name::MAX_ENTRY_PATH_BYTES` its entry quarantines.
- Header size: three-byte vint, so under 2 MiB, which also bounds the read-ahead's one oversized fetch.
- Every header advances the walk by at least seven bytes, so no header can make it spin.
- Decoders: the RAR 5 window and RAR 3's PPMd model (§ "Decoding"), and an entry of unknown size's output
  (`format::rar_unknown_size_limit`, § "What reads today").
- Key derivation: `format::RAR_KDF_MAX_LG2_COUNT` (2^24 iterations) and `format::RAR_KDF_MAX_DERIVATIONS` (64 distinct
  keys per operation, plus one per later part of a header-encrypted set), each `TooLarge` before deriving. The
  `archive_index` fuzz target lowers the first to 2^15 and memoizes keys across inputs through `fuzz_kdf.rs` (`fuzzing`
  feature, off until a target calls `crate::fuzzing::cheap_rar_kdf`, so this crate's tests derive the production way).
- Parts: `volumes::MAX_VOLUMES` (10,000) per set, `TooLarge` before opening the one past it.

## Fixtures

All in `crates/cmdr-archive/test-fixtures/rar/`: 124 archive files forming 104 sets (about 830 KB; each file under 64
KiB). Fixtures never ship, so their license texts sit beside them in `LICENSES/` instead of in the shipped notices.
`.gitattributes` there turns off line-ending conversion, since the goldens hash the bytes.

### Goldens

One `<first volume minus .rar>.expected.json` per set (`cmdr5_volumes.part1.expected.json` for `cmdr5_volumes.part1.rar`
and its parts). Keys are sorted; entries are in archive order. The oracle writes them in the commit hook's oxfmt layout
(`golden::golden_text`: a scalar array that fits 120 columns goes on one line), so a regenerate over an unchanged tree
is a no-op; `every_golden_is_laid_out_the_way_the_oracle_writes_it` pins it.

- `format`: `rar5` or `rar4`, from the signature.
- `error`: an `ArchiveError` variant the whole archive must fail with. Present instead of `entries`.
- `password`: the one to open with, as the user types it (the 148-character one included; RAR uses its first 127).
- `volumes`: every part's file name, for a multi-volume set only.
- `entries[]`: one per stored header, duplicates included.
  - `path`: the raw stored name as `lsar` decodes it (RAR4 `\` already shown as `/`), BEFORE `sanitize_entry_name`.
  - `is_dir`, `is_symlink` (RAR5 redirection types 1–3, or a RAR4 Unix symlink), `encrypted`.
  - `size`: the unpacked size (absent for directories, `null` when the header says it's unknown).
  - `mtime`: Unix seconds. DOS times (RAR4) are read as UTC wall clock: the RAR4 fixtures were made with `TZ=UTC`, so
    the value equals the file's real time. RAR4's extended-time record (the odd second) comes from `7z`, which reads it,
    where `lsar` drops it, or from RARLAB's `rar lt` where `7z` can't list the archive (`rar_invalid1`).
  - `mode`: the low nine bits, only for a Unix host (RAR5 OS 1, RAR4 OS 3), as a decimal number (`420` = `0o644`).
  - `symlink_target` / `hardlink_target`: informational; a hardlink or file copy (RAR5 types 4–5) lists as a file.
  - `sha256`: the content, when an oracle could extract it; a hardlink carries its earlier target's.
  - `error`: the `ArchiveError` variant reading this entry must fail with. It can sit beside `sha256` when an oracle
    reads what Cmdr refuses by design (`rar5_arm`'s ARM filter).

`golden_test.rs`'s per-entry checks (reads, password prompts, one-pass copies) decode and decrypt every fixture, so each
is a `chunked!` module of 12 tests nextest runs in parallel, chunk `k` taking the goldens at sorted positions `k` modulo
12: a new fixture always lands in a chunk, and `the_chunks_cover_every_residue` fails if the macro's list loses one.
Each chunk asserts every fixture does what its golden says (a listable archive must parse, every kept file is in the
tree), so the coverage counts are predicted from the goldens alone: `the_goldens_keep_their_coverage_floors` holds them
to floors that only rise. Why: as three loops they ran 2–5 s each on an idle M3 Max and past nextest's 8 s cap on the M1
CI runner under load (2026-11-29); chunked, the slowest is under 1 s.

### The oracle

`src/read/rar/oracle_test.rs`. Regenerate with `cargo nextest run -p cmdr-archive rar_oracle --run-ignored all` (~30 s);
it rewrites the patched fixtures, then every golden, and a second run leaves the tree unchanged.

- Listing: `lsar -json`, or `7z l -slt` for a fixture whose expectation says `listed_by_7z` (`lsar` can't list it
  whole). Content: `unar -o - -i N` after `lsar -t -i N` confirms the checksum (`unar` alone exits 0 on a bad CRC).
  Where `unar` fails, RARLAB's `rar p` (the reference) supplies the content, and that's recorded as a gap.
- Cross-checks, each a "gap" when it disagrees: `rar p` on every member with known content, `7z l -slt` entry for entry
  (paths, dir flags, sizes, times) plus `7z x` of STORED members (Homebrew's p7zip ships without its RAR codec),
  `bsdtar -t` and `-x` (skipped for encrypted and multi-volume sets, which libarchive can't read by design), and
  rar-codec's `.expected` bodies.
- Tools run with `TZ=UTC`, no stdin, and a 10 s cap each (`bsdtar` spins forever on `rar5_dirdata`).
- Passwords reach the tools truncated to 127 characters: `lsar`, `unar`, and `7z` don't truncate.
- The curated part lives in `oracle_test_support.rs`: passwords, archive-level and entry-level errors (each with its
  reason), and `KNOWN_GAPS` (fixture, tool, why). An unlisted gap fails the run, and so does a listed one that closed.
- `rar_goldens_cover_every_fixture` always runs: one golden per set and no orphan volumes, valid error kinds, every
  `patched*.rar` byte-equal to its recipe's output, and no expectation or gap naming a missing fixture.

Tools (verified 2026-11-28 on macOS arm64): `lsar`/`unar` 1.10.7 and `7z` (p7zip 17.05) from `/opt/homebrew/bin`,
`bsdtar` 3.5.3 (libarchive 3.7.4) from the system, and RARLAB's trial `rar` 7.23 in `~/.local/bin` (from
`rarmacos-arm-723.tar.gz`). RAR 7 can't WRITE RAR4 any more (`-ma4` is gone), so the RAR4 fixtures were made with `rar`
6.24 (`rarmacos-arm-624.tar.gz`, installed as `~/.local/bin/rar6`). The trial CLIs only make test data.

### Findings the goldens encode

- Four libarchive "decoder" fixtures (`rar5_distance_overflow`, `_invalid_dict_reference`, `_leftshift1`, `_leftshift2`)
  and `_truncated_huff` start with a header of size 0, and `_different_window_size`, `_different_solid_window_size`, and
  `_dirdata` have a broken main header (`rar t`: "Corrupt header is found"). A strict parser refuses them at open, so
  they never reach the decoder; the fuzz targets cover that ground.
- `rar5_bad_tables` is valid to RARLAB's `rar`, which extracts it with a good CRC, while libarchive, `unar`, and compcol
  reject it: its bit-length table is oversubscribed (twenty 1-bit codes) and its main table empty. Cmdr reads it
  `Corrupt`; matching `rar` would mean reproducing how UnRAR builds a table from invalid lengths, which only its source
  shows. The golden keeps `rar`'s SHA-256.
- RAR requires the main header right after the signature (after the encryption header in a header-encrypted RAR5).
  libarchive tolerates its absence; the goldens don't (`rar5_redir_overflow`, `rar_endarc_huge`, `rar_newsub_huge`,
  `rar_symlink_huge`, `rar_ppmd_use_after_free{,2}`).
- libarchive's `rar4_encrypted` and `rar5_encrypted` give `d.txt` a password of its own: `WrongPassword` for that member
  only.
- `rar5_extra_field_version` stores `bin/2to3` twice (one with a file-version record); libarchive and 7z show the
  versioned one as `bin/2to3;1` / `[VER]/1/bin/2to3`. The golden keeps the stored name twice (later wins).
- `unar` gets a 127-character RAR4 password wrong (`cmdr4_password_over_127`); `rar` takes the full 148 characters and
  refuses the first 126, so truncation at 127 is real for both formats.
- libarchive and p7zip show `rar_unicode`'s names in NFD on macOS; `rar` and `lsar` show the stored NFC.
- `rar5_multiarchive_solid`'s last member (`elf-Linux-ARMv7-ls`) is ARM-filtered, like `rar5_arm`'s, so it refuses
  `Unsupported` (compcol has no ARM filter) and a folder copy of the set fails up front; its seven other members read.

### Provenance

libarchive (BSD-2, `LICENSES/libarchive-COPYING`), commit `0f88440faf2fd20894ff35de1eeb7e52b3ebcd95`, each
`libarchive/test/test_read_format_<name>.uu` uudecoded to `<name>`:

- RAR4: `rar.rar`, `rar_unicode`, `rar_windows`, `rar_compress_normal`, `rar_compress_best`, `rar_multi_lzss_blocks`,
  `rar_encryption_data` / `_header` / `_partially` (password `12345678`), `rar4_encrypted`, `rar4_encrypted_filenames`,
  `rar4_solid_encrypted` (password `password`), `rar_subblock`, `rar_noeof`, `rar_multivolume.part0001`–`0004`, and the
  hostile `rar_invalid1`, `rar_endarc_huge`, `rar_newsub_huge`, `rar_symlink_huge`, `rar_ppmd_use_after_free{,2}`.
  `rar_filter.rar` (94 KB) stays out; `cmdr4_x86` covers RAR4's VM filter instead.
- RAR5: `rar5_stored`, `_compressed`, `_multiple_files`, `_multiple_files_solid`, `_solid`, `_unicode`, `_win32`,
  `_symlink`, `_hardlink`, `_blake2`, `_fileattr`, `_owner`, `_extra_field_version`, `_solid_window_grow`,
  `_solid_window_shrink`, `_arm`, `_encrypted`, `_encrypted_filenames`, `_solid_encrypted` (password `password`),
  `_multiarchive_solid.part01`–`04`, and the hostile `_bad_tables` (valid after all, see above), `_distance_overflow`,
  `_extra_field_underflow`, `_redir_overflow`, `_truncated_huff`, `_unpacked_size_exceeds_declared`,
  `_window_buf_and_size_desync`, `_bytes_remaining_underflow`, `_invalid_dict_reference`, `_leftshift1`, `_leftshift2`,
  `_owner_name_toolong`, `_group_name_toolong`, `_different_window_size`, `_different_solid_window_size`, `_dirdata`.

rar-codec in rgx (Apache-2.0, `LICENSES/rgx-LICENSE-APACHE` and `rgx-NOTICE-excerpt.txt`), commit
`aa3809a746c2407d88d61c040b6e3a0ea5011da4`, `crates/rar-codec/testdata/rar/`: `rar5-mv.part01`–`05.rar` as
`rgx5_mv.part01`–`05.rar` (made by RARLAB `Rar.exe` 7.20, `a -ma5 -m3 -v1k -ep1`), and `rar5-note.expected` /
`rar5-body.expected` as `rgx5_mv.note.expected` / `rgx5_mv.body.expected`.

Made for Cmdr (`cmdr5_*` by `rar` 7.23, `cmdr4_*` by `rar` 6.24), every command run as
`rar a -idq -m3 <switches> <archive> <files>` from the input folder with `TZ=UTC`. Inputs are fake: short `test_user_1`
text files (`notes.txt`, `hidden.txt`, `docs/*.txt`, a 0-byte `empty.txt`, an `empty_dir/`, a `0o755` `run.sh`,
`precise.txt` with a nanosecond mtime), all at 2024-01-02 03:04:05 local (02:04:05 UTC), plus three seeded-generator
outputs: `story.txt` (16 KB of English-like text), `test_program.bin` (100 KB of x86-like code dense in E8 calls), and
`spanning.bin` (50,000 random bytes). Extract an archive to get its input back.

- `cmdr5_basic`: `-ma5 -m0`, `notes.txt docs empty.txt empty_dir run.sh precise.txt`.
- `cmdr5_compressed`: `-ma5`, `story.txt notes.txt`.
- `cmdr5_solid`: `-ma5 -s`; `cmdr5_solid_groups`: `-ma5 -s=2f` (a new group every two files); both
  `docs story.txt notes.txt`.
- `cmdr5_encrypted`: `-ma5 -ptest_password_1`, `notes.txt hidden.txt story.txt`.
- `cmdr5_header_encrypted`: `-ma5 -hptest_password_1`, `notes.txt hidden.txt`.
- `cmdr5_long_password`: `-ma5 -ptest_password_1_long_enough_for_sha1`; `cmdr5_password_over_127`:
  `-ma5 -p<the 148-character password>` (`rar` warns it truncates); both `notes.txt`.
- `cmdr5_blake2_stored`: `-ma5 -m0 -htb`, `notes.txt docs`; `cmdr5_blake2`: `-ma5 -htb`, `story.txt`.
- `cmdr5_quick_open`: `-ma5 -qo+`, `notes.txt docs`. `cmdr5_comment`: `-ma5 -z<comment file>`, `notes.txt`.
  `cmdr5_recovery`: `-ma5 -rr`, `notes.txt story.txt`.
- `cmdr5_volumes.part1`–`3`: `-ma5 -m0 -v20k`, `notes.txt spanning.bin hidden.txt` (`spanning.bin` spans all three).
- `cmdr5_x86`: `-ma5 -md8m -mce+`, `test_program.bin` (x86 filter forced, 8 MB dictionary).
- `cmdr5_two_blocks`: `-ma5`, `big_notes.txt` (8,072,146 bytes of `test_user_1 note <i % 977>: alpha|beta` lines from
  `awk 'BEGIN{srand(7); for(i=0;i<300000;i++) printf "test_user_1 note %d: %s\n", i%977, (rand()<0.02?"alpha":"beta")}'`),
  which packs to 40 KB in two compressed blocks: the feeding-discipline and late-damage fixture.
- `cmdr5_solid_prefix`: `-ma5 -s`, `big_notes.txt want/notes.txt` (8 MB of solid prefix ahead of a small member: the
  cancel-mid-prefix fixture).
- `cmdr5_solid_links`: `-ma5 -s -oh`, `notes.txt story.txt twin/up.txt` (`twin/up.txt` a hardlink of `story.txt`, the
  group's later member; `rar` sorts a solid archive by file name, so the names put the link last).
- `cmdr5_links`: `-ma5 -m0 -oh -ol`, `links/aaaa.txt links/hard.txt links/zzzz.txt links/syml.txt` (`hard.txt` a
  hardlink of `aaaa.txt`, `syml.txt` a symlink to it).
- `cmdr5_names`: `-ma5 -m0`, `abcevil.txt dups/one.txt dups/two.txt` (the base for the name patches).
- `cmdr4_stored`: `-ma4 -m0`, `notes.txt docs empty.txt empty_dir run.sh`.
- `cmdr4_normal`: `-ma4`, `story.txt notes.txt`. `cmdr4_ppmd`: `-ma4 -m5 -mct+` (PPMd forced; `-m5` alone picks LZ),
  `story.txt`. `cmdr4_solid`: `-ma4 -s`, `docs story.txt notes.txt`.
- `cmdr4_encrypted`, `cmdr4_header_encrypted`, `cmdr4_long_password`, `cmdr4_password_over_127`: as their RAR5 twins,
  with `-ma4`.
- `cmdr4_old_volumes.rar` / `.r00` / `.r01`: `-ma4 -m0 -vn -v20k`, `notes.txt spanning.bin hidden.txt`.
- `cmdr4_x86`: `-ma4 -mce+`, `test_program.bin` (RAR4's E8 VM filter). `cmdr4_names`: `-ma4 -m0`, `abcevil.txt`.
- `cmdr5_volumes_encrypted.part1`–`3`: `-ma5 -ptest_password_1 -v20k`; `cmdr5_volumes_header_encrypted.part1`–`3`:
  `-ma5 -hptest_password_1 -v20k` (an encryption header per part); `cmdr4_volumes_header_encrypted.part1`–`3`:
  `-ma4 -hptest_password_1 -v20k` (numbered parts, salted blocks per part); all `notes.txt spanning.bin hidden.txt`,
  compressed. `lsar` doesn't follow the header-encrypted RAR 5 set past its first part, so its golden is listed by `7z`
  and its content extracted by `rar p` (`Expect::listed_by_7z`, a known `unar` gap).

Hand-patched (`patched*.rar`), each derived by a recipe in `fixture_patches.rs` that fixes the header CRC:
`patched5_dotdot` and `patched4_dotdot` (`../evil.txt`, `..\evil.txt`), `patched5_duplicate` (`dups/two.txt` renamed to
`dups/one.txt`), `patched5_hardlink_later` / `_to_symlink` / `_self`, `patched5_unknown_size` (file flag 0x8; its
content is `cmdr5_compressed`'s `story.txt`), `patched5_lg2_count_25`, `patched5_dict_8g_v1` (RAR 7's version-1
algorithm with an 8 GiB dictionary: `rar` shrinks the dictionary to fit small input, so only a patch makes one),
`patched5_dict_2g` (a 2 GiB version-0 dictionary on tiny content), `patched5_no_check` (`cmdr5_encrypted` with every
password check value zeroed), and `patched4_unp_ver_15` (RAR 1.5 data).

The Playwright password spec's RAR archives (`apps/desktop/test/e2e-shared/archive-fixtures/`, beside `locked.7z`) hold
that spec's `notes.txt` and `hidden.txt` under its password `hunter2`, made by `rar` 7.23 the same way: `locked.rar` is
`-ma5 -hphunter2`, `encrypted.rar` is `-ma5 -phunter2`.

Adding a fixture: drop it in (or add a recipe), add an expectation if it needs a password or must fail, regenerate, and
list it here.
