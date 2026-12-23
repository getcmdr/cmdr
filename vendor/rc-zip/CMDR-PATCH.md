# rc-zip 5.4.1, patched

The crates.io release of `rc-zip` 5.4.1 (upstream `bearcove/rc-zip` at `373fa9bb`, tag `rc-zip-v5.4.1`, path `rc-zip`),
swapped in through the root `Cargo.toml`'s `[patch.crates-io]` and repeated in `fuzz/Cargo.toml`'s. Everything here is
the published package byte for byte, apart from the changes below and the one file left out:

- `Cargo.lock`: a path dependency resolves through the workspace lockfile, so it was never read, and `osv` would scan
  its stale pins as if they shipped.

## The change: zstd (method 93) decodes through the pure-Rust `ruzstd`

Upstream's `zstd` feature decodes through the C `zstd` crate (`zstd-sys`, libzstd), which put C code into every shipped
`cmdr-archive` build, and its 0.13 line carries RUSTSEC-2026-0391 and 0395–0406. With this patch `cmdr-archive` carries no
C zstd (`cargo tree -p cmdr-archive -e normal -i zstd-sys` finds nothing), and its tar path already decodes zstd with
`ruzstd`.

- `Cargo.toml`: the `zstd` feature now enables `dep:ruzstd` (0.9, the line `cmdr-archive` uses) instead of
  `dep:zstd`. `Cargo.toml.orig` is left as published.
- `src/fsm/entry/zstd_dec.rs`: rewritten over `ruzstd`'s `FrameDecoder`; `ZstdDec::new` keeps its signature, so
  `src/fsm/entry/mod.rs` is untouched. `FrameDecoder` reads a whole frame header or block from a reader and breaks if
  the reader runs dry mid-unit, so the decoder buffers the entry's input (at most 256 KiB) and hands `ruzstd` one
  complete unit at a time, computing each unit's length from the frame and block headers (zstd spec, RFC 8878). It
  decodes the next block only once the previous block's output is out, so memory stays at one window plus one 128 KiB
  block however well an entry compresses (4 MB of zeros compress to a few hundred bytes). Like libzstd's
  stream API it reads concatenated frames as one stream, skips skippable frames, checks a frame's content checksum, and
  ignores one stray byte past the last frame (upstream's `found-me-zstd.zip` corpus case, whose compressed size counts
  one byte past the frame). A stream that ends mid-unit is `Error::Decompression`, never a hang.
- This also retires two earlier patches to the C decoder: the `zstd` 0.13 → 0.14 bump (upstream PR `bearcove/rc-zip`
  #173), and a fix for upstream's leftover check, which failed any zstd entry big enough to fill the C decoder's 32 KiB
  output buffer on its last read (a 200 KB one did; upstream `master` at `15fb2e34` still has it).

Cmdr's tests: `crates/cmdr-archive/src/read/zip_codec_test.rs`, `reads_zstd_compressed_entry` (the 200 KB case),
`reads_zstd_entry_of_several_frames`, `reads_zstd_entry_with_one_stray_trailing_byte`,
`reads_highly_compressible_zstd_entry_in_bounded_chunks`, `corrupt_zstd_entry_errors_typed`, and
`truncated_zstd_stream_errors_typed`. The `archive_index` fuzz target's seeds include a two-frame zstd zip
(`fuzz/seeds/archive_index/zstd.zip.bin`).

## The addition: xz (method 95) and PPMd (method 98) decode, in pure Rust

Upstream lists both methods but decodes neither (`MethodNotSupported`). 7-Zip and WinZip write PPMd var. I rev. 1 for
text-heavy zips, and 7-Zip writes xz. Two new features, off by default like the others:

- `Cargo.toml`: `xz = ["dep:lzma-rust2"]` (0.25, `std` + `xz`, the line `cmdr-archive` uses for `.tar.xz`) and
  `ppmd = ["dep:ppmd-rust"]` (1.5.2, the 100% safe-Rust line; 1.4.1 fixed out-of-bounds access in PPMd8's model
  restoration, GHSA-rqc2-j9v2-j22v).
- `src/fsm/entry/mod.rs`: the two `AnyDecompressor` arms and their `cfg(not)` fallbacks, as for every other method.
  `src/fsm/mod.rs` re-exports `XZ_MEMORY_LIMIT_KIB`.
- `src/fsm/entry/xz_dec.rs`: a thin adapter over `lzma-rust2`'s sans-IO `XzStream`, which keeps its own place across
  calls. Concatenated streams and padding decode as one, as `xz` does; data after the stream, or a stream that ends
  short, is `Error::Decompression`. Its dictionary cap, `XZ_MEMORY_LIMIT_KIB` (256 MiB plus 1 MiB), is the one
  `cmdr-archive` puts on `.tar.xz` (asserted equal in its `read/format.rs`); past it `XzStream` refuses before
  allocating, kept as an `OutOfMemory` `Error::IO` so the caller can tell "too big" from corrupt by kind.
- `src/fsm/entry/ppmd_dec.rs`: reads the two property bytes (order, model MiB, restore method), then drives
  `ppmd-rust`'s `Ppmd8Decoder`. That decoder pulls its input one byte at a time from a reader and is broken by a reader
  that runs dry mid-symbol, so the adapter buffers the entry's input (at most 64 KiB) and, until the fsm says the input
  is complete, decodes at most `buffered / 256` symbols per call: one symbol of a valid stream reads at most about 90
  bytes (one range-decoder renormalization of at most five bytes per context visited, at most 17 contexts). A decoder
  that starves anyway is corrupt input, `Error::Decompression`. Output stops at the entry's uncompressed size, since
  the zip format doesn't promise an end marker, and whatever follows (7-Zip's end marker and flush bytes) is dropped.
  The model memory is the header's (at most 256 MiB, the field's ceiling and what `7z -mmem=256m` writes), allocated
  up front; a refused allocation is an `OutOfMemory` `Error::IO`.

Cmdr's tests: `crates/cmdr-archive/src/read/zip_codec_test.rs`, the PPMd and xz section (a 7-Zip fixture at three
model orders and both restore methods, encrypted entries, corrupt and truncated streams, hostile PPMd properties, an
xz dictionary past the cap, a model that fills and restarts across many input refills, and bounded chunks). The
`archive_index` fuzz target's seeds include one zip per method (`fuzz/seeds/archive_index/ppmd.zip.bin`, `xz.zip.bin`).

## The fix: a name flagged UTF-8 is UTF-8

Upstream picks one encoding for the whole archive from the names without the UTF-8 flag (bit 11) and decodes every name
by it, the flagged ones too. So one unflagged CP437 name turned a flagged `é.txt` into `├⌐.txt`, and beside Shift-JIS
names a flagged one read as other characters or failed the whole parse (`EncodingError`). 7-Zip writes such zips (the
old code page where it has every letter, else UTF-8), and so does any edit that puts a new name into a zip with legacy
ones.

- `src/parse/central_directory_file_header.rs`, `as_entry`: a flagged name or comment that is valid UTF-8 decodes as
  UTF-8; everything else by the archive's encoding, as before.

Cmdr's tests: `read/archive_test.rs`, `a_name_flagged_utf8_reads_as_utf8_beside_legacy_ones`, and
`mutation/mutator_raw_names_test.rs`, `a_shift_jis_zip_still_browses_with_a_renamed_entry_in_it` (both in
`crates/cmdr-archive/src/`).

## Dropping it

When an rc-zip release decodes zstd in pure Rust (or offers a feature that does), decodes xz and PPMd, and reads each
name by its own UTF-8 flag, move to it (renaming `cmdr-archive`'s `xz` and `ppmd` features to its names), run the tests
above against it, then delete this
folder, its two `[patch.crates-io]` lines (root and `fuzz/`), and its `exclude` entry, and keep the tests. Check
`cargo tree -p cmdr-archive -e normal -i zstd-sys` still finds nothing. `desktop-rust-vendor-patch-applied` fails as
soon as a bump past 5.4.1 makes cargo resolve crates.io again.

## Packaging: capped lints

`Cargo.toml` also ends with `[lints.rust] warnings = "allow"`, which every vendored crate carries and every re-vendor keeps (`docs/guides/update-dependencies.md`, the vendored-crate step). It changes no code.
