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

Cmdr's tests: `crates/cmdr-archive/src/read/archive_test.rs`, `reads_zstd_compressed_entry` (the 200 KB case),
`reads_zstd_entry_of_several_frames`, `reads_zstd_entry_with_one_stray_trailing_byte`,
`reads_highly_compressible_zstd_entry_in_bounded_chunks`, `corrupt_zstd_entry_errors_typed`, and
`truncated_zstd_stream_errors_typed`. The `archive_index` fuzz target's seeds include a two-frame zstd zip
(`fuzz/seeds/archive_index/zstd.zip.bin`).

## Dropping it

When an rc-zip release decodes zstd in pure Rust (or offers a feature that does), move to it, run the tests above
against it, then delete this folder, its two `[patch.crates-io]` lines (root and `fuzz/`), and its `exclude` entry, and
keep the tests. Check `cargo tree -p cmdr-archive -e normal -i zstd-sys` still finds nothing.
`desktop-rust-vendor-patch-applied` fails as soon as a bump past 5.4.1 makes cargo resolve crates.io again.
