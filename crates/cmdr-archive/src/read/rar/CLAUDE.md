# RAR reading

Read-only RAR 5 and RAR 4 (issue #726): our own sans-IO container parser, `compcol` for decoding, and our own crypto.
Stored and compressed entries, solid groups, encryption, and multi-volume sets all read.

## Module map

- `vint.rs` + `v5.rs` (RAR 5 headers), `v4.rs` (RAR 4 blocks): bytes in, no I/O. `walk.rs`: the header walk over every
  part (`read_ahead.rs` its window, `collector.rs` what it keeps), producing `entry.rs` entries. `volumes.rs`: part
  names and a read's parts.
- `mod.rs`: `RarStore`. `read.rs`: what a read serves, the reader, the one-pass producer; `deliver.rs`: where the
  decoded members go; `packed.rs`: packed bytes across parts, decrypted. `decode.rs`: the ONLY `compcol` importer.
  `crypto.rs`: KDFs, AES, tweaked checksums (`fuzz_kdf.rs`: the fuzz-only memo and lower cost cap). `checksum.rs`:
  CRC32, BLAKE2sp.
- Tests: `golden_test.rs` (every fixture against its golden), `hostile*_test.rs`, `decode_test.rs`, `solid_test.rs`,
  `encrypted_test.rs`, `volumes_test.rs`, `rar4_big_member_test.rs` (members made at run time by `rar3_streams.rs`); the
  oracle in `oracle_test.rs` + `oracle_test_support.rs` + `fixture_patches.rs`.

## Must-knows

- **❌ Never read, copy, or paraphrase RARLAB UnRAR source** (nor the `unrar` crate, nor 7-Zip's `Rar*` decoders).
  Allowed references, with attribution: DETAILS § "Decisions and scope".
- **The parser does no I/O**: `v5.rs` / `v4.rs` answer "parsed" or "need N bytes"; only `walk.rs` reads. The read-ahead
  lives in the walk, ❌ never as a decorator on the source (it also serves entry reads).
- **Every size is attacker-chosen**: checked against what's left of its header, offsets `checked_add`. Refusals are
  typed: `Corrupt` a lie, `TooLarge` past a cap, `Unsupported` what we can't serve.
- **`Encrypted` only for a cipher we decrypt** (it opens the prompt): RAR 2.0's cipher, an unknown RAR 5 version, or a
  KDF over its cap refuse first. A decode or checksum failure blames the password unless a check value proved it. ❌
  Never log a password, salt, or key.
- **compcol stays behind `decode.rs`**: no compcol type leaves it, every current `compcol::Error` variant is named, and
  whatever a header or the data sizes is capped `TooLarge` before it's allocated. Re-read compcol's `Error` on every
  bump.
- **Reads refuse up front** (`read::plan`): a one-pass extract plans every wanted member first, matches by the tree's
  kept entry index, and ❌ never skips one.
- **A hard link resolves at parse to an EARLIER regular file**, else `Corrupt`; links never chain.
- **Later parts are named from the first part's file name** (❌ never from inside the archive or a folder listing),
  opened through `ArchiveByteSource::sibling`; ❌ no part's source in the index.
- **RAR 4 DOS times are wall clock**: tests parse through `parse_in` in UTC, like the goldens.
- **Tests compare against the goldens, never the tools.** ❌ Never hand-edit a golden or a `patched*.rar`: change the
  expectation or recipe and regenerate.

Decisions, format notes, decoding, encryption, sets, fixtures, and the oracle: `DETAILS.md`. Read it before any
non-trivial work here: editing, planning, reorganizing, or advising.
