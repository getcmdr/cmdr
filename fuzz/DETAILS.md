# Fuzz targets: details

## Why this crate looks the way it does

- **One shared crate, not a `fuzz/` per crate.** 15 targets, 13 across eight crates plus two app decoders, share one
  instrumented build (one `target/`, one lock, one CI cache). Per-crate dirs would build the common dependency graph
  (tokio, quick-xml, the codecs) once per crate.
- **Outside the workspace** (`[workspace]` in its own `Cargo.toml`): the sanitizer build needs nightly flags no other
  lane should see, and cargo-fuzz wants its own lock and target dir. The lane holds no lock on the shared `target/`. The
  cost: no workspace lane compiles the targets, so `desktop-rust-fuzz-targets-compile` (`fuzz-compile`) does, a plain
  stable `cargo check` into `target/fuzz-check/` on the landing Rust lane. Before it, an `ArchiveIndex::open_read`
  signature change broke `archive_index` and only the next day's slow-checks run noticed (fixed in 08a9ac4afb).
- **`libfuzzer-sys` only, no `arbitrary`**: every target reads raw bytes, which is what the attacker sends. A target
  that needs structure takes it from leading bytes (`adb_sync`'s feature byte, `archive_index`'s format byte).
- **Seams behind a `fuzzing` feature** where the parser is `pub(crate)`. The seam adds no logic: it calls the parser the
  way the transport does (lossy UTF-8 for XML bodies, a scripted `AdbConnection` for the ADB wire).
- **Versions** (verified on crates.io and GitHub, 2026-10-05): `libfuzzer-sys` 0.4.13 (2026-06-04), cargo-fuzz 0.13.2
  (2026-06-09, pinned in `desktop-rust-fuzz.go`), the nightly shared with cargo-udeps.

## Targets

- `adb_sync`: `SyncSession` stat, listing, and pull against device-chosen bytes; first byte picks v1/v2 verbs and the
  compressed pull. Asserts every listed name is one path segment (not empty, `.`, `..`, or holding a `/`) and every
  pulled chunk is at most `MAX_DATA_CHUNK`.
- `adb_lz4`: the frame reader behind a compressed pull, on its own so a mutation doesn't have to survive a stat and a
  listing first; the first byte picks the packet size, and a chunk past `MAX_DATA_CHUNK` panics. Seeds: `liblz4`'s
  linked frame (`crates/cmdr-adb/src/testing/liblz4_frame.bin`), plus stored, independent, checksummed, and 4 MiB-block
  ones. The same bytes then round-trip as plaintext: our `Lz4Writer` encodes them, our `Lz4Reader` decodes them back
  unchanged in packets of the chosen size.
- `adb_shell`: shell v2 frames, bounded and unbounded, then `parse_df_k` on stdout. Asserts a bounded read never returns
  more stdout than its bound, and that a `df -k` answer written from the first 24 bytes (toybox or busybox layout) reads
  back as its own figures.
- `webdav_propfind`: `parse_multistatus` and `every_propstat_succeeded` on the raw body (namespaces, entities, hrefs,
  RFC 3339 and HTTP dates). Then a round trip: a one-file answer written from the input (`join_remote`'s URL echoed
  absolute or path-only, our encoding or a looser one carried by XML entities, a 404 `propstat` with a wrong size before
  the 200 one, dates in any zone) must read back with the same path, kind, size, and dates.
- `webdav_challenge`: `WWW-Authenticate` headers, one per input line, through `SignInOffer::read`, then a request signed
  for whatever Digest they offer; asserts the answer reads back as one, signed for the target asked for, so nothing a
  server chose breaks out of its quotes. Then a round trip: a Digest challenge written from the input (its quotes
  escaped, its names in either case), with a `Negotiate` holding a token68 before it and a `Basic` after it or not, in
  one header or several, must read back as written, and offer Basic exactly when it was there.
- `s3_xml`: every S3 response parser over one body (`xml::parse_tree` plus the per-document readers). Then two round
  trips: a key sent in `delete_objects_body`, echoed back as S3's `DeleteResult` does, must name the same key, and a
  one-object listing, URL-encoded (as we ask for) and literal, must read back with its key, prefix, and size untouched.
- `nfs_reply`: one reply record through `decode_reply`, then its results through every portmap, MOUNT, and NFSv3 decoder
  (the record doesn't say which call it answers, so all of them); asserts a READ never yields more than `MAX_PAYLOAD`.
  Seeds: the knfsd captures (`crates/cmdr-nfs/src/proto/testdata/knfsd/`, hex to binary, no record mark) plus hand-built
  WRITE and COMMIT answers, which no capture has.
- `archive_index`: `ArchiveIndex::parse` over in-memory zip, tar (plain, gzip, bzip2, xz, zstd, LZ4, brotli,
  `compress`), 7z, LZH, a cabinet (stored, MSZIP, LZX, Quantum), RAR (selector 12; formats only ever append to
  `FORMATS`, so a seed keeps its format), an installer package (selector 13, seeds `*.pkg.bin`: xar, gzip and pbzx, and
  cpio in one parse; without `xar!` in front it's the list's text, a zero byte, and the heap, so a changed byte gets
  past the list's own checksum), and a single compressed file under every codec; walks the tree asserting every listed
  path is safe, consistent, and within the length limit, then reads up to 256 KiB from each of the first three files. A
  tar or a package goes through its one-pass extract as well, and both reads have to agree: the same bytes, and as many
  as the listing says. Links, in every format: none is a folder or holds anything, none opens or comes out of the
  one-pass extract as a file, and a target that reads is one a link can hold (`links.*` seeds, one per format, and
  `hard-links-to-links.tar`). Tar seeds for what its headers can say: `hard-links`, `pax-records`, and `sparse`. RAR
  seeds: `seeds/archive_index/` `*.rar.bin`, the RAR fixtures behind a `0x0c` byte, plus three made by
  `rar3_streams.rs`: `rar4_ppmd_over_limit` and `rar4_ppmd_over_limit_mid_member` (a 256 MiB PPMd model asked for in a
  member's first block and in a later one) and `rar4_blocks_of_nothing` (blocks that unpack to nothing). The selector's
  high bit (`PASSWORD_BIT`) gives a RAR the fixtures' password for the parse and the reads, so header decryption (RAR
  5's encryption header and per-header AES, RAR 4's salted blocks), the KDF caps, and the wrong-password blame path run;
  the low seven bits pick the format, and other formats ignore the bit (7z's 2^19-round KDF would cost every input tens
  of milliseconds). Its seeds are `*.pw.rar.bin` behind `0x8c`: the header-encrypted fixtures, both sets' first parts,
  and the data-encrypted `cmdr*_encrypted`. The target turns on `cmdr_archive::fuzzing::cheap_rar_kdf` at init: real
  keys memoized across inputs, and a RAR 5 cost past 2^15 refused `TooLarge`, so only a mutated salt pays for a
  derivation (`crates/cmdr-archive/src/read/rar/fuzz_kdf.rs`).
- `rar_headers`: the RAR 5 header and RAR 4 block parsers and the walk through `cmdr_archive::fuzzing` (RAR 4 blocks
  after a RAR 4 signature; otherwise RAR 5 headers, with or without the signature); asserts a header that parsed also
  parses from exactly its own bytes, which is what lets the walk's read-ahead window end right after one. Seeds: RAR 5
  and RAR 4 fixtures from `crates/cmdr-archive/test-fixtures/`.
- `disk_image`: a `.dmg`, a disc (`.iso`), or a bare volume with no image around it, through `cmdr_archive::fuzzing`:
  the container, the partition map, the HFS+, APFS, ISO 9660, and UDF trees, the check, and the first 4 KiB and the
  attributes of every item, each under a budget; asserts every item sits in a folder the image has, by a path no part of
  which steps elsewhere. The libraries may panic and the reader contains it, so the target replaces libFuzzer's hook,
  which would abort on a contained panic; one that gets out still aborts. APFS blocks and UDF descriptors get their
  checksum made right first, or the libraries would refuse every changed one before parsing it. Seeds: the reader's
  fixtures.
- `archive_entry_name`: `sanitize_entry_name` never accepts a name that escapes its root, and accepting is idempotent.
- `app_path_native`: the app path's native boundary (`cmdr_fs::app_path`). The input is a POSIX path's bytes and, read
  as UTF-16LE, a Windows path's units; asserts the lossless escape round-trips every byte and unit, and that an app path
  `from_native_windows` or `from_native_posix` builds is canonical, keeps a reported plain path's last name as stored
  (trailing dots included), and survives `to_native` and back with the same text. Seeds: a lone surrogate, invalid
  bytes, and the verbatim, `UNC`, `Volume{`, plain-drive, plain trailing-dot, and dot-name shapes.
- `pdf`: the app's `pdf-extract` calls (load, page tree, encryption, Info strings, the first three pages) inside
  `catch_unwind`, behind the app's `parent_chain_ends` guard. Crash-only by design: only third-party code runs, and the
  app contains its panics.
- `image_headers`: the `image` dimensions read and EXIF shaping, which the app does NOT contain, so a panic counts.
  Crash-only: only third-party decoders run, with no Cmdr line for a property's mutant to change.
- `about_provenance`: the download record's decoders (`com.apple.quarantine`, `kMDItemWhereFroms`,
  `user.xdg.origin.url`) over the raw bytes, then over a binary plist written from the input's lines. Asserts every
  string that reaches a card row is free of control, bidirectional, and invisible characters and within its cap, a kept
  address is within its cap, a host is a DNS name and nothing else (which is all that leaves the machine), a record
  yields at most 16 sources, and a well-formed record reads back as the strings it holds.

- `write_sequences`: the write engine, not a parser. The input decodes to a short program over a pair of
  `InMemoryVolume`s, each playing a real backend (copies, moves, deletes, zip steps, Change attributes and its undo,
  each with an interrupt at an exact volume call), run through the managed starts on one paused runtime, every step
  judged by the step oracle, and some of the moments the app could have died in by the crash oracle; a finding is a
  clause's panic. The step oracle's messages each have a mutant record, and the crash oracle one here; seeds are written
  from `crates/cmdr-operations/src/fuzzing/seeds.rs`, never by hand. Everything about it: that folder's `DETAILS.md`.

## Running and reproducing

- Everything: `pnpm check fuzz` (`CMDR_FUZZ_SECONDS=600` for a real hunt). Per target, from `fuzz/`:
  `cargo +<nightly> fuzz run -O -a <target> corpus/<target> seeds/<target> -- -max_total_time=120 -timeout=20`, plus
  `target/large-seeds/<target>` and the target's `-max_len` where it has them (the lane unpacks the first and passes the
  second). `./scripts/check/check --print-nightly` prints the nightly.
- **Some targets**: `CMDR_FUZZ_TARGETS=a,b` runs only those, `CMDR_FUZZ_SKIP_TARGETS=a,b` all but those (both
  comma-separated, combinable). The filter narrows the build too: with neither set and no flagged target (below), the
  lane builds every target in one `cargo fuzz build -O -a`; otherwise it builds each selected target by name
  (`fuzzBuildTargets`). A name `cargo fuzz list` doesn't print fails the lane, so a typo can't empty a CI job.
- **Per-target `RUSTFLAGS`** (`fuzzTargetRustflags` in `desktop-rust-fuzz.go`): `write_sequences` builds with
  `--cfg tokio_unstable`, the only way tokio's runtime builder exposes `rng_seed`, so its `select!` branch order is
  deterministic; `fuzz_targets/write_sequences.rs` refuses to build under `cfg(fuzzing)` without it (why there:
  `crates/cmdr-operations/src/fuzzing/DETAILS.md` § "Determinism"). Every cargo-fuzz command for a flagged target
  (build, run, cmin) sets `RUSTFLAGS` to the inherited value plus the target's flags, and passes
  `--target-dir target/rustflags/<target>`. cargo-fuzz appends an inherited `RUSTFLAGS` after its own sanitizer and
  coverage flags, so ours add to them (verified on cargo-fuzz 0.13.2, its `Project::cargo` builder:
  `if let Ok(other_flags) = env::var("RUSTFLAGS")` pushes them after its own; read from the crates.io tarball,
  2026-12-04). **Why its own target dir**: `RUSTFLAGS` apply to every crate in the graph, and cargo fingerprints them,
  so a flagged and an unflagged build sharing `target/` would rebuild the whole graph each time a run switched between
  them; under `target/` it still rides the fuzz job's build cache. Reproduce a flagged target the same way:
  `RUSTFLAGS='--cfg tokio_unstable' cargo +<nightly> fuzz run -O -a --target-dir target/rustflags/write_sequences write_sequences <input>`.
- **CI's long run** (`slow-checks.yml`, nightly): 18 minutes per target but `write_sequences`, about 250 minutes in all,
  under a 300-minute job timeout. `write_sequences` runs in its own job, `fuzz-write-sequences`: 30 minutes a night and
  five hours when the scheduled run falls on a Sunday (UTC), after a step that runs every seed twice and diffs their
  trace digests (`CMDR_SEQ_DIGEST_OUT`); it uploads its grown corpus and libFuzzer log (`CMDR_FUZZ_LOG_DIR`) as
  `fuzz-seq-corpus` (14 days) and a finding as `fuzz-seq-artifacts`. **Why apart**: a cmdr-operations ASan build plus 20
  more minutes would push the `fuzz` job past its timeout (`docs/tooling/ci.md` § Slow checks cadence). The grown corpus
  is cached run to run; a target's corpus past 32 MiB (`fuzzCorpusBudget`) is minimized with `cargo fuzz cmin` after its
  run, so the cache stays far below GitHub's 10 GB ceiling.
- A finding lands in `artifacts/<target>/` (CI uploads it as `fuzz-artifacts`). Reproduce with
  `cargo +<nightly> fuzz run -O -a <target> artifacts/<target>/<file>`; minimize with `fuzz tmin`, except
  `write_sequences`, which shrinks its decoded program instead (`crates/cmdr-operations/src/fuzzing/DETAILS.md` § "A
  finding, start to end").
- Then: a regression test in the owning crate, red first, then the fix. Copy the input into `seeds/<target>/` once it
  passes, so every run replays it.
- New target: a `fuzzing` seam if the parser is private, a file in `fuzz_targets/`, a `[[bin]]` in `Cargo.toml`, a seed
  dir, and a mutant record per assertion. The lane discovers targets through `cargo fuzz list`.

## Large inputs

libFuzzer caps an input at `-max_len`, which defaults to its largest starting input (4 KiB at least), so with small
seeds no run reaches a bug that needs a large one. Targets whose deep code sits behind size get an explicit cap in
`fuzzTargetMaxLen` (`scripts/check/checks/desktop-rust-fuzz.go`) and large seeds shaped to reach it, gzipped in
`large-seeds/<target>/` (the lane unpacks them to `target/large-seeds/<target>/` and adds that dir to the run):

- `adb_lz4`, 4 MiB + 64 KiB: a stored block at the format's 4 MiB maximum with a content checksum, and 192 KiB of
  plaintext (16 KiB of noise, 12 times) whose round trip writes linked blocks that reach into the block before.
- `archive_index`, 4 MiB + 64 KiB: an uncompressed tar and a stored zip, each a 1 MiB file (past the target's 256 KiB
  read) plus 300 entries over 30 folders; and an uncompressed tar whose GNU and pax long names run past the 64 KiB path
  limit and stay under it.
- `disk_image`, 1.25 MiB: the reader's HFS+ and APFS fixtures repacked uncompressed, so a changed byte is a changed byte
  of the filesystem. In a compressed image it mostly breaks the chunk, and the tree walkers never see it. And its discs,
  which are never compressed; a UDF one can't be smaller than 513 KiB, since its anchor sits at sector 256.
- `nfs_reply`, 1 MiB + 4 KiB: a READ one byte past `MAX_PAYLOAD`.

libFuzzer still starts short and lengthens inputs as coverage pays (`-len_control`), so a big cap costs little until the
corpus earns it. The 20–64 MB inputs some published finds needed stay out of reach on purpose: at that size a target
runs a handful of inputs a second.

## Mutant records

Each assertion has a one-line change to the code it guards that makes it fail, recorded in
`fuzz_targets/<target>.mutants.json` with the input that catches it; `desktop-rust-property-mutants` applies each in a
mirror of the tree and runs the input through the target once. Format, lanes, and how to add one live in
`scripts/check/checks/DETAILS.md` § "Property mutants". Here:

- **Recorded**: every assertion in every target but `pdf` and `image_headers`, which run only third-party code and sit
  in `scripts/check/checks/property-mutants-allowlist.json` with that reason.
- **Catching inputs are part of the target's corpus**: a seed, or a large seed (`mutant-records` refuses any other
  path). So the mutant run is also the coverage witness: it proves an input every fuzz run starts from reaches the
  property, and that the property bites there, which a line-coverage report alone can't.
- **Each record aims at a bug class the property exists for**: a 4 GiB size read as 32 bits, a lost `&`, a trimmed key,
  an off-by-one February, a `propstat` status read too loosely, a window dropped between LZ4 blocks.
- **In `archive_entry_name`, the root-escape check runs before the per-component one**: the component check also fails
  on every `..` and leading `/`, so run second, the escape check could never fire and no mutant could reach it. The
  component check owns the `.` and empty components `Path` normalizes away.

## Findings

- **ADB listing names, ours, fixed**: `push_entry` dropped only `.` and `..`, so a device could list an empty name or
  one holding a `/`, which the volume would join into a path naming another file. Now dropped like NFS does
  (`a_listed_name_that_isnt_one_path_segment_is_dropped`). Found while writing `adb_sync`'s listing property.
- **ADB, ours, fixed**: a sync payload or shell frame length straight off the wire sized a `Vec` (4 GiB per packet).
  Capped before allocating; `crates/cmdr-adb/DETAILS.md` § The wire contract.
- **LZ4 content checksum, `twox-hash` before 2.1.3, fixed upstream**: `XxHash32::finish` added the input length with a
  plain `+`, so an overflow-checked build (this lane's `-a`) panicked on any input whose converged accumulators sit
  within its length of `u32::MAX`. Release builds wrap, which is the spec's answer, so the shipped app never hit it; the
  lane did because `fuzz/Cargo.lock` lagged the root's 2.1.5. `cmdr-adb` now requires 2.1.5, so no lockfile can resolve
  the old one, and `fuzz-lock-in-step` (fast lane) fails on any shared crate drifting between the two locks. Regression:
  `a_content_checksum_whose_length_add_wraps_still_verifies` and the 16-byte brute-forced seed
  `seeds/adb_lz4/checksum-length-wraps.bin`.
- **PDF, `pdf-extract` 0.12.0, guarded in our wrapper**: a page that is its own `Parent` with no `Resources` recursed
  forever in `get_inherited` (stack overflow, uncontainable). `parent_chain_ends` in `inspect/pdf.rs` skips such pages.
  Worth reporting upstream.
- **xz dictionary, `lzma-rust2`, bounded in our wrapper**: a block header names its LZMA2 dictionary and the decoder
  allocated and zeroed it up front (4 GiB from 40 bytes). `lzma-rust2` 0.21.0 added `XzReader::new_mem_limit`;
  `format::XZ_MEMORY_LIMIT_KIB` sets it (`crates/cmdr-archive/src/read/DETAILS.md` § Resource caps).
- **xz index, fixed upstream in `lzma-rust2` 0.22.0**: the index's record count is a varint the reader passed straight
  to `try_reserve_exact`, so 23 bytes reserved ~3 GiB. David's hasenbanck/lzma-rust2#129 caps the reservation. The input
  is the committed seed `seeds/archive_index/xz-index-huge-count.bin`, and `archive_index` runs under the default
  per-allocation cap, so a regression fails the lane.

## Deliberately not fuzzed here

- **SMB**: the protocol layer is the `smb2` crate, which has its own 18 targets and a weekly fuzz workflow.
- **MTP**: `mtp-rs` parses PTP and fuzzes every device-facing parser in its own `crates/mtp-rs/fuzz/` (10 targets,
  weekly workflow). Both repos keep their targets single-threaded and input-only so they qualify for OSS Verify's
  proofs.
- **SFTP**: `russh` / `russh-sftp` parse the wire; Cmdr's SFTP code maps typed results. `known_hosts.rs` reads the
  user's own file, not an attacker's.
- **Spreadsheets** (`crates/cmdr-tools/src/read/inspect/spreadsheet/`): safe Rust over `quick-xml` and the archive
  reader (`archive_index` fuzzes its directory), with a cap on every growth. Its own tests flip bytes through a whole
  workbook and hit each cap.
- **Git**: `gix` parses repos and fuzzes upstream.
- **The ADB host messages** (`host:devices-l`, features): split-and-trim over a 16-bit-length message; nothing to find.
- **Thumbnails**: the native ImageIO / Vision backend in `cmdr-index`, not Rust code.
