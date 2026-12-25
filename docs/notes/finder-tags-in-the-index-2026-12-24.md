# Finder tags in the drive index: what reading them costs a scan (2026-12-24)

Search by Finder tag (#2162) wants every file's tags in the drive index. The bar: a full scan stays within about 5% of
today's time and finds every tag. **No way of reading them during the scan meets it**, so a pass of its own reads them
afterwards (`crates/cmdr-index/src/indexing/lifecycle/DETAILS.md` § "The tag pass").

Measured on macOS 27.0.1, M1, ten cores, APFS, warm cache, with the real scanner and its SQLite writer on a release
build (the bench is in git: `scanner/tag_read_bench.rs` at `e79532f808`). The machine was shared and busy (load 14 to
32), so single rounds swing a lot: read the medians and bests together, and don't quote a digit after the comma.

## The ways

- **The value outright**, one `getxattr` per file. Finds every tag. Synthetic tree: 446 → 7,637 ms at best. A source
  tree: 677 → 5,807 ms. A `getxattr` that finds nothing is slow (11 to 24 µs a file), and more threads don't help.
- **Only files the bulk listing says have attributes.** The listing can carry `ATTR_CMNEXT_EXT_FLAGS`, and its
  `EF_NO_XATTRS` bit was never wrong in about 100,000 sampled entries. ❌ But macOS puts `com.apple.provenance` on
  nearly every file an app writes, so for a person's files the bit rules out almost nothing (0 of 40,000 test files, 25
  of 20,000 in a `~/Library`). It helps for system files and some app bundles.
- **Names first**: that bit, then `listxattr`, then `getxattr` only where the tags attribute is named. Finds every tag.
  The cheapest one, and how the pass reads. Below.
- **One Spotlight question, reads where it can't answer.** The question itself takes 70 ms. ❌ It can't be trusted to
  find every tag, and it doesn't say where it's blind: it missed files in a hidden folder, a `.noindex` folder, and an
  app bundle, a hidden file, and once a fresh tag in an ordinary folder for at least 15 seconds. Reading only the places
  a name gives away wouldn't save much either: 64% of the entries in this account's home are in such places, 99% of
  `/Applications`.

## Names first against no tag read

Nine interleaved rounds each, best and median of the whole scan:

- 160,000 entries with real folder shapes, 1% of files tagged: 1,272 → 1,460 ms, 1,407 → 1,605 ms (**+14%**)
- 204,000 synthetic entries, 1% tagged: 756 → 868 ms, 930 → 1,164 ms (**+25%**)
- `/Applications`, 233,000 entries: 1,693 → 2,052 ms, 2,213 → 2,372 ms (**+7%**)
- `~/Library`, 513,000 entries: 4,804 → 8,823 ms, 5,888 → 9,471 ms (**+61%**)

Naming files relative to their open folder (`pthread_fchdir_np`) instead of by full path made no dependable difference:
a bit faster on four threads, slower on eight.

## The pass after the scan

Same machine (load 11 to 14), `crates/cmdr-index/src/indexing/lifecycle/tag_pass/bench.rs`. The scan reads no tags, as
before #2162.

- `/Applications`, 233,000 entries: scan 1.2 s, then the pass 2.8 s
- `~/Library`, 514,000 entries: scan 4.4 s, then the pass 8.5 to 9.5 s (16.7 s while folders were being opened flat out)

So 12 to 33 µs an entry: one thread at low priority, where the scan spreads over several. That's one to three minutes
for six million entries (an estimate), with a warm cache; a cold one is slower, and wasn't measured.

**Nobody waits on it.** Opening 400 folders over and over (names, stats, tags, and the index's rows), three rounds each,
with nothing running and during the pass:

- `/Applications`: median 0.04 to 0.05 ms against 0.05 to 0.06 ms, p99 0.2 to 0.3 ms against 0.3 to 0.4 ms
- `~/Library`: median 0.08 to 0.12 ms against 0.06 to 0.11 ms, p99 2.2 to 2.5 ms against 2.2 to 4.1 ms
