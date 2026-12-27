# Archive reading core

The read-only engine under `ArchiveVolume`: parse an archive's directory into a synthetic tree and stream-decompress
entries. Every format shares ONE tree + query surface.

**Volume-free by design.** The [volume layer](../volume.rs) maps these archive-native types onto `FileEntry` /
`VolumeError`. ❌ No `Volume` trait, capability flag, or write path here.

## Module map

- `index.rs`: `ArchiveIndex` (queries; zips' own: `index/zip_entries.rs`), the generic `build_index<H>` seam.
  `index/tree.rs`: `ArchiveNode`, `build_tree`. `index/entry_store.rs`: `EntryStore`, per-format dispatch. `fits.rs`:
  would a plan open? `count.rs`: entries without a tree. `raw.rs`: the parser contract, caps. Nothing imports back from
  `index` (DETAILS § Layering).
- `format.rs`: `open_decoder` (every codec), plus the naming vocabulary (`ArchiveFormat`, `format_for_name`), which
  lives in `crates/cmdr-fs/src/archive_format.rs` because `FileEntry.is_archive` reads it.
- `zip.rs` / `tar.rs` / `sevenz.rs` / `compressed.rs` (a bare `.gz` as a one-file folder) / `lha.rs` / `cab.rs`: per-
  format parse + producer + `EntryStore` arm (LZH, cab: + a sans-IO `*_header.rs`, a `*_codec.rs` seam). `zip_times.rs`:
  DOS times. `name_{decode,detect,encoding}.rs`: legacy name code pages. `tar_{input,pax,links,sparse}.rs`: DETAILS §
  "What a tar's headers say".
- `source.rs`: the `ArchiveByteSource` seam + `LocalFileSource` / `BytesSource` / `TailCachedSource`.
- `reader.rs`: `ArchiveEntryReader`. `extract.rs`: `SubtreeExtractReader`, the decode-once bulk extract.
- `links.rs` (over `link_target.rs`): where a link points. `sidecars.rs`: each format's AppleDouble sidecars and their
  xattrs.
- `rar/CLAUDE.md`: RAR.
- `name.rs`: `sanitize_entry_name`, Kani-proven (`name/proofs.rs`). `unlisted.rs`: counts what the tree can't show.
  `cache.rs`: `ArchiveIndexCache`. `error.rs`: `ArchiveError` (+ `damage.rs`).

## Must-knows

- **A tar's pax records reach `Member::records`, ❌ never the `tar` crate's `Entry`.**
- **A tar's hard link reads its target's bytes, resolved by RAW name before names decode.** What a tar can't give
  (`Unreadable`) fails its read, ❌ never an empty file.
- **A link has no bytes** (`IsALink`); its target is an attacker's text, ❌ never joined or opened. DETAILS § Links.
- **Zip Slip: `sanitize_entry_name` is the single choke point every entry passes before entering the tree; don't bypass
  it.** Not rc-zip's coarser `Entry::sanitized_name`.
- **We drive rc-zip's sans-IO fsm, NOT `rc-zip-tokio`.**
- **Decompression runs on the passed `Runtime`'s blocking pool**, ❌ never an ambient `spawn_blocking`, in chunks.
- **Compressed tar, 7z, cab, RAR, and a single compressed file are SEQUENTIAL** (`ArchiveFormat::is_sequential`); plain
  `.tar`, zip, and LZH are random. `Volume::extraction_is_sequential` says `false` for a single file: one read is its
  one decode.
- **A size is listed only where the format records one, and a read declares only an exact one**, else `Unknown` with its
  `stored_progress`. ❌ Never a guessed or measured size: the copy engine measures. DETAILS § "Single compressed files".
- **Encryption: browsing usually works; extraction decrypts with a per-archive password.** Zip decrypts through the
  `zip` crate's `by_index_decrypt`, paired by LOCAL HEADER OFFSET (❌ never by ordinal: duplicate names shift it). No
  password ⇒ `Encrypted`; wrong ⇒ `WrongPassword`, typed. HEADER-encrypted 7z and RAR need it to BROWSE. DETAILS §
  "Decryption (zip)", `../../DETAILS.md` § "Password-protected archives".
- **`ArchiveNode::mode` is what the archive RECORDED, `None` when it recorded nothing.** ❌ Never a plausible `0o644`:
  the copy engine writes it. Low nine bits only; setuid/setgid/sticky drop at the parser.
- **Index cache key: `(path, size, mtime)`**, plus a RAR set's later parts; `index_for_local` blocks.
- **DoS caps**: an entry too deep or too long (`name.rs`) quarantines. Total nodes and path bytes (`raw.rs`), a tar
  member's metadata, a 7z's header and dictionaries, an xz dictionary, an LZH member's buffer, and RAR's decoder and KDF
  caps fail typed; xattrs past theirs drop. ❌ Remove none. DETAILS § "Resource caps".
- **AppleDouble sidecars (`__MACOSX/._x`, a tar's `._x`) pair AFTER the sanitizer and never become nodes**: their xattrs
  ride the item (`item_xattrs`). DETAILS § "AppleDouble sidecars".

Depth and tests: `DETAILS.md`. Read it before non-trivial work here.
