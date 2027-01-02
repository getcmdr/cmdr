# cmdr-symbols details

## The file

`<arch>.cmdrsym`, integers little-endian:

- **Header, 40 bytes**: `CMDRSYM1`, the executable's `LC_UUID` (16 bytes), the payload's length, the number of
  functions, where the last one ends (from the image's start), and a CRC-32 of everything else in the file.
- **Payload, one `.xz` stream**: for each function a varint of its distance from the one before, then a varint naming
  it: 0 for the next new name, else how many names back. Then the names, each ended by a NUL, in order of first
  appearance.

Decisions:

- **Only `__text`, one name per address, neighbors with one name merged.** An address past the last function has no
  name, where a plain symbol table would credit a stub to it.
- **xz over zstd**: 1.3 MB for 0.66.0's 198,691 named starts, with a decoder the app already ships (`lzma-rust2`, for
  `.tar.xz`).
- **Whole names.** On 0.66.0's symbols a prototype came to 1.18 MB with generics and 0.72 MB without (2027-01-02).
- **One pass, kept small.** The names are 28 MB decoded, so `names_at` streams past them and keeps the ones asked for.
  It holds the 8 MiB dictionary and the table of starts (1.6 MB). About 120 ms for a 30-frame stack (M3 Max, load 16,
  0.66.0's file, 2027-01-02), so a caller names many stacks in one call.

## Which functions, and which names

- **A Rust name wins an address** it shares with another symbol, then the alphabetically first, so a file doesn't depend
  on the linker's order.
- **`{:#}`**, `rustc-demangle`'s form without the hash, is what `std::backtrace` prints.
- **`has_function_names`** tells a stripped image from a whole one. A stripped one still defines a symbol or two
  (`__mh_execute_header`), and looking addresses up in that names every frame after it.

## Why its own crate

The release step and the app must agree on the format and on the demangling, and the step can't build the app to find
out. It depends on three small crates, so the release builds it in seconds.

## Tested

`table_tests.rs` (round trips, every cut, every flipped byte, random files), `macho_tests.rs` (hand-built images), the
app's `own_frames/platform/macos_test.rs` (the running image), and the writer's own read-back on each release binary.
