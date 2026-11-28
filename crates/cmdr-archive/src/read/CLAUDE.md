# Archive reading core

The read-only engine under the `ArchiveVolume` backend: parse an archive's directory into a synthetic tree and
stream-decompress entries. Every format shares ONE tree + query surface; only parsing and the per-entry read handle
differ.

**Volume-free by design.** Everything here deals in archive-native types (`ArchiveIndex` / `ArchiveNode` /
`ArchiveError`); the [volume layer](../volume.rs) maps them onto `FileEntry` / `VolumeError`. Keep this module free of
the `Volume` trait, capability flags, and any write path.

## Module map

- `index.rs`: `ArchiveIndex` (tree + query surface), `ArchiveNode`, the generic `build_index<H>` seam, and `EntryStore`,
  the one per-format dispatcher. `raw.rs`: the leaf parser contract, `RawEntry` + `MAX_TREE_NODES`. Nothing imports back
  from `index` (DETAILS § Layering).
- `format.rs`: `open_decoder` (every stream codec), plus a re-export of the naming vocabulary (`ArchiveFormat`,
  `format_for_name`, `is_sequential`), which lives in `crates/cmdr-fs/src/archive_format.rs` because
  `FileEntry.is_archive` reads it.
- `zip.rs` / `tar.rs` / `sevenz.rs` / `compressed.rs` (a bare `.gz` etc. as a one-file folder) / `lha.rs` (LZH): per-
  format parse + producer + `EntryStore` arm (LZH: + `lha_header.rs`, `lha_codec.rs`). `zip_times.rs`: DOS-only times.
- `source.rs`: the `ArchiveByteSource` seam + `LocalFileSource` / `BytesSource` / `TailCachedSource`.
- `reader.rs`: `ArchiveEntryReader`, chunked off-executor decompression. `extract.rs`: `SubtreeExtractReader`, the
  decode-once bulk extract for sequential formats.
- `sidecars.rs`: which entries are AppleDouble sidecars per format, and the xattrs they carry.
- `name.rs`: `sanitize_entry_name`, the Zip Slip defense, Kani-proven (`name/proofs.rs`). `cache.rs`:
  `ArchiveIndexCache`. `error.rs`: `ArchiveError`.

## Must-knows

- **Zip Slip: `sanitize_entry_name` is the single choke point every entry passes before entering the tree; don't bypass
  it.** No `Accepted` inner path escapes its root. Don't swap in rc-zip's coarser `Entry::sanitized_name`.
- **Format is decided by NAME SUFFIX (`format_for_name`, the single source of truth), then confirmed by per-format magic
  (in `../boundary.rs`).** Longest-suffix wins: `.tar.gz` is a gzip tar, a bare `.gz` a one-file folder.
- **We drive rc-zip's sans-IO fsm directly, NOT `rc-zip-tokio`** (which borrows its handle and decompresses on the
  executor).
- **Decompression runs on the passed `Runtime`'s blocking pool**, ❌ never an ambient `spawn_blocking`; reads are
  chunked, never whole-entry buffered.
- **Compressed tar, 7z, and a single compressed file are SEQUENTIAL-access**; plain `.tar`, zip, and LZH are random.
  `ArchiveFormat::is_sequential` declares the class (surfaced as `Volume::extraction_is_sequential`).
- **A size is listed only where the format records one, and a copy read always declares an exact length**
  (`open_read_for_copy` measures with a counting pass when it isn't). ❌ Never a guessed size. DETAILS § "Single
  compressed files".
- **Encryption: browsing usually works; extraction decrypts with a per-archive password.** Zip (ZipCrypto and WinZip
  AES) decrypts through the `zip` crate's `by_index_decrypt`, paired by LOCAL HEADER OFFSET (❌ never by ordinal, which
  a duplicate name shifts). No password ⇒ `Encrypted`; wrong ⇒ `WrongPassword`, typed. A HEADER-encrypted 7z needs the
  password to even BROWSE. DETAILS § "Decryption (zip)", `../../DETAILS.md` § "Password-protected archives".
- **`ArchiveNode::mode` is what the archive RECORDED, `None` when it recorded nothing.** ❌ Never a plausible `0o644`:
  the copy engine puts it on what an extract writes. Low nine bits only; setuid/setgid/sticky drop at the parser.
- **The index cache key is `(path, size, mtime)`** (external edits auto-invalidate); `index_for_local` is blocking, call
  it from `spawn_blocking`.
- **DoS caps**: per-entry depth (`name::MAX_COMPONENT_DEPTH`, over-deep entries quarantine), total node count
  (`raw::MAX_TREE_NODES`), an xz block's dictionary (`format::XZ_MEMORY_LIMIT_KIB`, every xz path, zip's included), and
  an LZH member's buffer (`lha_codec::MAX_BUFFERED_BYTES`) fail as `TooLarge`; one sidecar's and one index's held xattr
  bytes drop metadata. ❌ Don't remove any. DETAILS § "Resource caps".
- **AppleDouble sidecars (`__MACOSX/._x`, a tar's `._x`) pair AFTER the sanitizer and never become nodes**: their xattrs
  ride the item (`item_xattrs`). DETAILS § "AppleDouble sidecars".

Depth, rationale, and the full test list: `DETAILS.md`. Read it before any non-trivial work here.
